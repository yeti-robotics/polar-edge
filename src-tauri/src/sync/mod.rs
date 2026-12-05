//! The open logs library: one Drive folder, its local catalog, and the
//! operations people run on it (refresh, edit tags and notes, trash).

pub mod crawl;

use std::path::PathBuf;

use crate::drive::{Account, DriveApi, RemoteFile};
use crate::error::{Error, Result};
use crate::index::{Index, LogRow};
use crate::logmeta::{clean_tags, LogMeta};

pub use crawl::CrawlStats;

pub struct Library<D: DriveApi> {
    pub drive: D,
    pub index: Index,
    /// The logs root folder on Drive.
    pub root_id: String,
    pub root_name: String,
    /// The shared drive the root is in, when the user is a member.
    pub scope: Option<String>,
    /// Per-library local data (the catalog lives here).
    pub data_dir: PathBuf,
    /// Where pulled and imported logs wait for upload.
    pub staging: PathBuf,
    /// Downloaded and already-uploaded logs, ready to open.
    pub cache: PathBuf,
    pub me: Account,
}

/// The editable fields of one log, as the detail drawer sends them.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MetaEdit {
    pub kind: String,
    pub event: Option<String>,
    pub match_label: Option<String>,
    pub tags: Vec<String>,
    pub notes: String,
    pub controller: String,
}

impl<D: DriveApi> Library<D> {
    pub fn staging_dir(&self) -> PathBuf {
        self.staging.clone()
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.cache.clone()
    }

    /// Catch the catalog up with Drive's change feed (a full crawl the first time).
    pub async fn refresh(&self) -> Result<CrawlStats> {
        crawl::poll_changes(&self.drive, &self.index, self.scope.as_deref(), &self.root_id).await
    }

    /// The `2027/` style folder for a year, created if it isn't there. Logs are
    /// never moved after upload, so retagging never touches the folder tree.
    pub async fn year_folder(&self, year: &str) -> Result<String> {
        if let Some(id) = self.index.folder_named(&self.root_id, year)? {
            return Ok(id);
        }
        // Another PC may have made it since our last poll: look before creating.
        self.refresh().await?;
        if let Some(id) = self.index.folder_named(&self.root_id, year)? {
            return Ok(id);
        }
        let f = self.drive.create_folder(&self.root_id, year).await?;
        self.index.apply_remote(std::slice::from_ref(&f), &[])?;
        Ok(f.id)
    }

    /// Save edits to one log's metadata in Drive, then in the catalog.
    pub async fn edit_meta(&self, file_id: &str, edit: MetaEdit) -> Result<LogRow> {
        let current: RemoteFile = self.drive.get_file(file_id).await?;
        if !current.can_edit {
            return Err(Error::NotAllowed("you can view this log but not edit it in Drive".into()));
        }
        let old = LogMeta::from_remote(&current);
        let tidy = |s: Option<String>| s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let new = LogMeta {
            kind: crate::logmeta::Kind::parse(&edit.kind).unwrap_or(old.kind),
            event: tidy(edit.event),
            match_label: tidy(edit.match_label).map(|m| m.to_uppercase()),
            tags: clean_tags(&edit.tags),
            notes: edit.notes.trim_end().to_string(),
            controller: crate::logmeta::Controller::parse(&edit.controller).unwrap_or(old.controller),
            ..old.clone()
        };
        new.validate().map_err(Error::Config)?;
        let patch = old.patch_to(&new);
        let updated = if patch.app_properties.is_empty() && patch.description.is_none() {
            current
        } else {
            self.drive.update_metadata(file_id, patch).await?
        };
        self.index.apply_remote(std::slice::from_ref(&updated), &[])?;
        tracing::info!(file = %updated.name, "log details saved");
        self.index.log(file_id)?.ok_or_else(|| Error::NotFound(file_id.into()))
    }

    /// Move a log to Drive's trash. Only when Drive says this user may; never a
    /// permanent delete.
    pub async fn trash(&self, file_id: &str) -> Result<()> {
        let f = self.drive.get_file(file_id).await?;
        if !f.can_trash {
            return Err(Error::NotAllowed("Drive says you can't move this log to the trash".into()));
        }
        self.drive.trash_file(file_id).await?;
        self.index.apply_remote(&[], &[file_id.to_string()])?;
        tracing::info!(file = %f.name, "moved to Drive trash");
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::drive::fake::{FakeDrive, Role};
    use std::collections::BTreeMap;

    pub(crate) fn library(drive: FakeDrive, dir: &std::path::Path) -> Library<FakeDrive> {
        let me = Account { email: "casey@team.org".into(), name: "Casey".into() };
        Library {
            root_id: drive.drive_id.clone(),
            root_name: "Team Logs".into(),
            drive,
            index: Index::in_memory().unwrap(),
            scope: None,
            data_dir: dir.to_path_buf(),
            staging: dir.join("staging"),
            cache: dir.join("cache"),
            me,
        }
    }

    /// A library on the app's `Backend` type, as the queue runner needs.
    pub(crate) fn app_library(drive: FakeDrive, dir: &std::path::Path) -> std::sync::Arc<Library<crate::drive::Backend>> {
        let l = library(drive.clone(), dir);
        std::sync::Arc::new(Library {
            drive: crate::drive::Backend::Fake(drive),
            index: l.index,
            root_id: l.root_id,
            root_name: l.root_name,
            scope: None,
            data_dir: l.data_dir,
            staging: l.staging,
            cache: l.cache,
            me: l.me,
        })
    }

    #[tokio::test]
    async fn tag_edits_on_one_pc_show_on_another() {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeDrive::new("casey@team.org");
        let root = drive.drive_id.clone();
        let id = drive.seed_file(&root, "FRC_20260321_141503_NCWAK_Q12.wpilog", b"x", BTreeMap::new(), None);
        let pc_a = library(drive.clone(), dir.path());
        let pc_b = library(drive.as_user("jordan@team.org"), dir.path());
        pc_a.refresh().await.unwrap();
        pc_b.refresh().await.unwrap();

        let edit = MetaEdit {
            kind: "match".into(),
            event: Some("NCWAK".into()),
            match_label: Some("q12".into()),
            tags: vec!["brownout".into(), " auto ".into()],
            notes: "Lost comms at 1:12".into(),
            controller: "roborio".into(),
        };
        let row = pc_a.edit_meta(&id, edit).await.unwrap();
        assert_eq!(row.tags, ["brownout", "auto"]);
        assert_eq!(row.match_label.as_deref(), Some("Q12"));

        // One change-feed poll later, PC B sees it.
        pc_b.refresh().await.unwrap();
        let seen = pc_b.index.log(&id).unwrap().unwrap();
        assert_eq!(seen.tags, ["brownout", "auto"]);
        assert_eq!(seen.notes, "Lost comms at 1:12");
    }

    #[tokio::test]
    async fn trash_only_when_drive_allows_it() {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeDrive::new("lead@team.org");
        let root = drive.drive_id.clone();
        let id = drive.seed_file(&root, "FRC_20260315_183012.wpilog", b"x", BTreeMap::new(), None);
        drive.set_role("student@team.org", Role::Contributor);
        let student = library(drive.as_user("student@team.org"), dir.path());
        student.refresh().await.unwrap();
        assert!(!student.index.log(&id).unwrap().unwrap().can_trash, "the catalog knows the button must hide");
        assert!(matches!(student.trash(&id).await, Err(Error::NotAllowed(_))));
        assert_eq!(drive.files_named("FRC_20260315_183012.wpilog").len(), 1, "nothing was deleted");

        let lead = library(drive.clone(), dir.path());
        lead.refresh().await.unwrap();
        lead.trash(&id).await.unwrap();
        assert!(drive.files_named("FRC_20260315_183012.wpilog").is_empty());
        assert!(lead.index.log(&id).unwrap().is_none());
    }

    #[tokio::test]
    async fn year_folders_are_reused() {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeDrive::new("a@team.org");
        let lib = library(drive.clone(), dir.path());
        let a = lib.year_folder("2027").await.unwrap();
        let b = lib.year_folder("2027").await.unwrap();
        assert_eq!(a, b);
        // A second PC finds the folder the first one made.
        let other = library(drive.as_user("b@team.org"), dir.path());
        assert_eq!(other.year_folder("2027").await.unwrap(), a);
    }

    #[tokio::test]
    async fn rejects_bad_edits() {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeDrive::new("a@team.org");
        let root = drive.drive_id.clone();
        let id = drive.seed_file(&root, "FRC_20260315_183012.wpilog", b"x", BTreeMap::new(), None);
        let lib = library(drive, dir.path());
        let edit = MetaEdit { kind: "match".into(), event: Some("E".repeat(200)), ..Default::default() };
        assert!(matches!(lib.edit_meta(&id, edit).await, Err(Error::Config(_))));
    }
}
