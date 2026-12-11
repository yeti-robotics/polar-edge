//! The team's robot names, kept in Drive as `.flash-freeze/robots.txt` inside the
//! logs folder (see `robotmap`). It lives in Drive, not on this computer, so every
//! laptop shows the same names. The catalog skips non-log files, so the folder
//! never shows up as logs.

use super::Library;
use crate::drive::{DriveApi, RemoteFile};
use crate::error::{Error, Result};
use crate::robotmap::RobotMap;

pub const META_DIR: &str = ".flash-freeze";
pub const ROBOTS_FILE: &str = "robots.txt";
/// A names file bigger than this isn't one of ours.
const MAX_FILE_BYTES: u64 = 1 << 20;

impl<D: DriveApi> Library<D> {
    async fn children_of(&self, parent: &str) -> Result<Vec<RemoteFile>> {
        let mut all = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let page = self.drive.list_children(self.scope.as_deref(), &[parent.to_string()], token.as_deref()).await?;
            all.extend(page.files);
            match page.next_page_token {
                Some(t) => token = Some(t),
                None => return Ok(all),
            }
        }
    }

    /// The `.flash-freeze` folder, asked of Drive (not the catalog) so a teammate's
    /// brand new folder is found and a deleted one isn't.
    async fn meta_dir(&self) -> Result<Option<RemoteFile>> {
        Ok(self.children_of(&self.root_id).await?.into_iter().find(|f| f.is_folder() && f.name == META_DIR))
    }

    async fn robots_file(&self, dir: &str) -> Result<Option<RemoteFile>> {
        Ok(self.children_of(dir).await?.into_iter().find(|f| !f.is_folder() && f.name == ROBOTS_FILE))
    }

    /// The team's robot names. Empty when nobody has saved any yet.
    pub async fn load_robot_map(&self) -> Result<RobotMap> {
        let Some(dir) = self.meta_dir().await? else { return Ok(RobotMap::default()) };
        let Some(file) = self.robots_file(&dir.id).await? else { return Ok(RobotMap::default()) };
        if file.size.unwrap_or(0) > MAX_FILE_BYTES {
            return Err(Error::Config(format!("{META_DIR}/{ROBOTS_FILE} in Drive is too big to be a list of robots.")));
        }
        std::fs::create_dir_all(&self.data_dir)?;
        let tmp = self.data_dir.join(format!("robots-{}.part", ulid::Ulid::new()));
        let got = self.drive.download_file(&file.id, &tmp).await;
        let text = got.and_then(|()| Ok(std::fs::read_to_string(&tmp)?));
        let _ = std::fs::remove_file(&tmp);
        Ok(RobotMap::parse(&text?))
    }

    /// Write the names to Drive, making the `.flash-freeze` folder and file if needed.
    pub async fn save_robot_map(&self, map: &RobotMap) -> Result<()> {
        let text = map.to_text();
        let dir = match self.meta_dir().await? {
            Some(d) => d,
            None => {
                let d = self.drive.create_folder(&self.root_id, META_DIR).await.map_err(not_allowed)?;
                self.index.apply_remote(std::slice::from_ref(&d), &[])?;
                d
            }
        };
        match self.robots_file(&dir.id).await? {
            Some(f) => self.drive.update_text_file(&f.id, &text).await.map_err(not_allowed)?,
            None => self.drive.create_text_file(&dir.id, ROBOTS_FILE, &text).await.map_err(not_allowed)?,
        };
        tracing::info!(robots = map.robots.len(), "robot names saved to Drive");
        Ok(())
    }
}

/// Drive says no to someone who can only view the folder: say it plainly.
fn not_allowed(e: Error) -> Error {
    match e {
        Error::Drive { status: 403, .. } if !e.is_transient() => {
            Error::NotAllowed("you can view the robot names but Drive won't let you change them".into())
        }
        e => e,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::library;
    use super::*;
    use crate::drive::fake::{FakeDrive, Role};
    use crate::robotmap::RobotEntry;

    fn map(pairs: &[(&str, &str)]) -> RobotMap {
        RobotMap { robots: pairs.iter().map(|(s, n)| RobotEntry { serial: (*s).into(), name: (*n).into() }).collect() }
    }

    #[tokio::test]
    async fn names_are_saved_in_a_dot_folder_and_shared() {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeDrive::new("casey@team.org");
        let a = library(drive.clone(), dir.path());
        assert_eq!(a.load_robot_map().await.unwrap(), RobotMap::default(), "nothing saved yet");

        a.save_robot_map(&map(&[("03260A73", "Hopper")])).await.unwrap();
        // It is a real text file in a .flash-freeze folder inside the logs folder.
        let files = drive.files_named(ROBOTS_FILE);
        assert_eq!(files.len(), 1);
        assert!(String::from_utf8(drive.content(&files[0].id).unwrap()).unwrap().contains("03260A73 = Hopper"));
        assert_eq!(files[0].mime_type, "text/plain");
        let folders: Vec<_> = a.children_of(&a.root_id).await.unwrap().into_iter().filter(|f| f.name == META_DIR).collect();
        assert_eq!(folders.len(), 1);

        // Another PC reads it; saving again edits the same file rather than adding another.
        let b_dir = tempfile::tempdir().unwrap();
        let b = library(drive.as_user("jordan@team.org"), b_dir.path());
        assert_eq!(b.load_robot_map().await.unwrap(), map(&[("03260A73", "Hopper")]));
        b.save_robot_map(&map(&[("03260A73", "Hopper"), ("0319C2D4", "Practice bot")])).await.unwrap();
        assert_eq!(drive.files_named(ROBOTS_FILE).len(), 1);
        assert_eq!(a.load_robot_map().await.unwrap().robots.len(), 2);

        // The folder never shows up in the catalog as logs.
        a.refresh().await.unwrap();
        assert_eq!(a.index.log_count().unwrap(), 0);
    }

    #[tokio::test]
    async fn a_viewer_cannot_change_the_names_and_is_told_why() {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeDrive::new("lead@team.org");
        library(drive.clone(), dir.path()).save_robot_map(&map(&[("03260A73", "Hopper")])).await.unwrap();
        drive.set_role("viewer@team.org", Role::Viewer);
        let v_dir = tempfile::tempdir().unwrap();
        let viewer = library(drive.as_user("viewer@team.org"), v_dir.path());
        assert_eq!(viewer.load_robot_map().await.unwrap().robots.len(), 1, "they can still read it");
        assert!(matches!(viewer.save_robot_map(&map(&[])).await, Err(Error::NotAllowed(_))));
    }
}
