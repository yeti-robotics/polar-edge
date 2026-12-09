//! Google Drive access. `DriveApi` is the seam between the app and the network:
//! `HttpDrive` talks to Google, `FakeDrive` is an in-memory stand-in used by
//! tests, the benchmark, and demo mode.
//!
//! Adapted from Permafrost's drive layer. Flash Freeze adds per-file
//! `appProperties` and `description` edits, `capabilities.canTrash`, and a
//! resumable upload whose session survives an app restart.

pub mod auth;
pub mod fake;
pub mod http;
pub mod throttle;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::Result;
pub use throttle::Throttle;

pub const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
/// Drive's limit for one app property: key plus value, in UTF-8 bytes.
/// Source: https://developers.google.com/workspace/drive/api/guides/properties
pub const PROPERTY_MAX_BYTES: usize = 124;
/// Drive allows at most 30 private properties per file from one app (same source).
pub const MAX_APP_PROPERTIES: usize = 30;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteFile {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    pub mime_type: String,
    pub md5: Option<String>,
    pub size: Option<u64>,
    pub created_time: String,
    pub modified_time: String,
    pub trashed: bool,
    pub app_properties: BTreeMap<String, String>,
    pub description: Option<String>,
    /// `capabilities.canTrash`: the signed-in user may move this file to the trash.
    pub can_trash: bool,
    /// `capabilities.canEdit`: the signed-in user may change its metadata.
    pub can_edit: bool,
    pub last_modifier_name: Option<String>,
    pub last_modifier_email: Option<String>,
    pub web_view_link: Option<String>,
}

impl RemoteFile {
    pub fn is_folder(&self) -> bool {
        self.mime_type == FOLDER_MIME
    }

    pub fn prop(&self, key: &str) -> Option<&str> {
        self.app_properties.get(key).map(String::as_str)
    }
}

/// The signed-in Google account. The email identifies them; the name is for display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Account {
    pub email: String,
    /// Falls back to the email when Google doesn't give a name.
    pub name: String,
}

/// The logs root: any folder, in a shared drive, My Drive, or shared with you.
/// `drive_id` is set only when the folder is inside a shared drive the user is
/// a member of; listing then uses that drive's change feed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderInfo {
    pub id: String,
    pub name: String,
    pub is_folder: bool,
    pub drive_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FilePage {
    pub files: Vec<RemoteFile>,
    pub next_page_token: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Change {
    pub file_id: String,
    pub removed: bool,
    pub file: Option<RemoteFile>,
}

#[derive(Debug, Clone)]
pub struct ChangePage {
    pub changes: Vec<Change>,
    pub next_page_token: Option<String>,
    pub new_start_page_token: Option<String>,
}

/// A partial metadata update. `None` values in `app_properties` delete the key
/// (Drive clears entries sent as null).
#[derive(Debug, Clone, Default)]
pub struct MetadataPatch {
    pub app_properties: BTreeMap<String, Option<String>>,
    /// `Some("")` clears the description.
    pub description: Option<String>,
}

impl MetadataPatch {
    pub fn set(mut self, key: &str, value: impl Into<String>) -> Self {
        self.app_properties.insert(key.to_string(), Some(value.into()));
        self
    }

    pub fn unset(mut self, key: &str) -> Self {
        self.app_properties.insert(key.to_string(), None);
        self
    }
}

/// What a new file is created with.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NewFile {
    pub parent_id: String,
    pub name: String,
    pub app_properties: BTreeMap<String, String>,
    pub description: Option<String>,
}

/// Where a resumable upload stands on the server.
#[derive(Debug, Clone, PartialEq)]
pub enum UploadStatus {
    /// The server has this many bytes; continue from here.
    Partial(u64),
    /// Finished; the server created this file.
    Done(Box<RemoteFile>),
    /// The session is gone (sessions expire after a week, or the server dropped
    /// it). Start a new one from byte 0.
    Expired,
}

/// Knobs for one upload attempt: progress reports, the shared bandwidth limit,
/// and a stop flag (pause or cancel) checked between pieces.
#[derive(Clone, Default)]
pub struct UploadCtl {
    pub on_progress: Option<Arc<dyn Fn(u64) + Send + Sync>>,
    pub throttle: Option<Arc<Throttle>>,
    pub stop: Arc<AtomicBool>,
}

impl UploadCtl {
    pub fn progress(&self, bytes_sent: u64) {
        if let Some(f) = &self.on_progress {
            f(bytes_sent);
        }
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

#[allow(async_fn_in_trait)]
pub trait DriveApi: Send + Sync {
    /// Who is signed in.
    async fn whoami(&self) -> Result<Account>;
    /// Resolve a folder id (or alias like "root") to its real id, name, and shared drive.
    async fn folder_info(&self, id: &str) -> Result<FolderInfo>;
    /// One page of the non-trashed items directly inside any of `parents`.
    async fn list_children(&self, scope: Option<&str>, parents: &[String], page_token: Option<&str>) -> Result<FilePage>;
    async fn start_page_token(&self, scope: Option<&str>) -> Result<String>;
    async fn list_changes(&self, scope: Option<&str>, page_token: &str) -> Result<ChangePage>;
    async fn get_file(&self, file_id: &str) -> Result<RemoteFile>;
    /// Non-trashed files anywhere in `scope` whose app property `key` equals `value`.
    /// Used to find a file a crashed upload already created, and duplicates by checksum
    /// (Drive cannot search by `md5Checksum`, so uploads also store it as a property).
    async fn find_by_property(&self, scope: Option<&str>, key: &str, value: &str) -> Result<Vec<RemoteFile>>;
    /// Stream the current content of a file to `dest` (written in place; callers stage it).
    async fn download_file(&self, file_id: &str, dest: &Path) -> Result<()>;
    async fn create_folder(&self, parent_id: &str, name: &str) -> Result<RemoteFile>;
    /// A small plain-text file (settings the team shares), made in one request.
    async fn create_text_file(&self, parent_id: &str, name: &str, text: &str) -> Result<RemoteFile>;
    /// Replace the content of a text file made by `create_text_file`.
    async fn update_text_file(&self, file_id: &str, text: &str) -> Result<RemoteFile>;
    /// Open a resumable upload session for a new file of `size` bytes. Returns the session URI.
    async fn begin_upload(&self, meta: &NewFile, size: u64) -> Result<String>;
    /// Ask the server how far a session got.
    async fn query_upload(&self, session: &str, size: u64) -> Result<UploadStatus>;
    /// Send `src` from `offset` to the end. Returns `Done` on success, or where
    /// the server stands if the attempt was stopped part way.
    async fn upload_from(&self, session: &str, src: &Path, size: u64, offset: u64, ctl: &UploadCtl) -> Result<UploadStatus>;
    async fn update_metadata(&self, file_id: &str, patch: MetadataPatch) -> Result<RemoteFile>;
    /// Move a file to the trash (recoverable for 30 days). Never a permanent delete.
    async fn trash_file(&self, file_id: &str) -> Result<()>;
}

/// The backend the app runs against: real Drive, or the in-memory demo.
pub enum Backend {
    Http(http::HttpDrive),
    Fake(fake::FakeDrive),
}

macro_rules! delegate {
    ($self:ident, $d:ident => $e:expr) => {
        match $self {
            Backend::Http($d) => $e,
            Backend::Fake($d) => $e,
        }
    };
}

impl DriveApi for Backend {
    async fn whoami(&self) -> Result<Account> {
        delegate!(self, d => d.whoami().await)
    }
    async fn folder_info(&self, id: &str) -> Result<FolderInfo> {
        delegate!(self, d => d.folder_info(id).await)
    }
    async fn list_children(&self, scope: Option<&str>, parents: &[String], page_token: Option<&str>) -> Result<FilePage> {
        delegate!(self, d => d.list_children(scope, parents, page_token).await)
    }
    async fn start_page_token(&self, scope: Option<&str>) -> Result<String> {
        delegate!(self, d => d.start_page_token(scope).await)
    }
    async fn list_changes(&self, scope: Option<&str>, page_token: &str) -> Result<ChangePage> {
        delegate!(self, d => d.list_changes(scope, page_token).await)
    }
    async fn get_file(&self, file_id: &str) -> Result<RemoteFile> {
        delegate!(self, d => d.get_file(file_id).await)
    }
    async fn find_by_property(&self, scope: Option<&str>, key: &str, value: &str) -> Result<Vec<RemoteFile>> {
        delegate!(self, d => d.find_by_property(scope, key, value).await)
    }
    async fn download_file(&self, file_id: &str, dest: &Path) -> Result<()> {
        delegate!(self, d => d.download_file(file_id, dest).await)
    }
    async fn create_folder(&self, parent_id: &str, name: &str) -> Result<RemoteFile> {
        delegate!(self, d => d.create_folder(parent_id, name).await)
    }
    async fn create_text_file(&self, parent_id: &str, name: &str, text: &str) -> Result<RemoteFile> {
        delegate!(self, d => d.create_text_file(parent_id, name, text).await)
    }
    async fn update_text_file(&self, file_id: &str, text: &str) -> Result<RemoteFile> {
        delegate!(self, d => d.update_text_file(file_id, text).await)
    }
    async fn begin_upload(&self, meta: &NewFile, size: u64) -> Result<String> {
        delegate!(self, d => d.begin_upload(meta, size).await)
    }
    async fn query_upload(&self, session: &str, size: u64) -> Result<UploadStatus> {
        delegate!(self, d => d.query_upload(session, size).await)
    }
    async fn upload_from(&self, session: &str, src: &Path, size: u64, offset: u64, ctl: &UploadCtl) -> Result<UploadStatus> {
        delegate!(self, d => d.upload_from(session, src, size, offset, ctl).await)
    }
    async fn update_metadata(&self, file_id: &str, patch: MetadataPatch) -> Result<RemoteFile> {
        delegate!(self, d => d.update_metadata(file_id, patch).await)
    }
    async fn trash_file(&self, file_id: &str) -> Result<()> {
        delegate!(self, d => d.trash_file(file_id).await)
    }
}

/// Lowercase hex md5 of a file, read in 1 MiB pieces so memory stays flat.
pub fn md5_file(path: &Path) -> Result<String> {
    use md5::{Digest, Md5};
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = Md5::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_builder_sets_and_clears() {
        let p = MetadataPatch::default().set("ffEvent", "NCWAK").unset("ffTags2");
        assert_eq!(p.app_properties.get("ffEvent"), Some(&Some("NCWAK".to_string())));
        assert_eq!(p.app_properties.get("ffTags2"), Some(&None));
    }

    #[test]
    fn md5_matches_known_value() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wpilog");
        std::fs::write(&p, b"hello").unwrap();
        assert_eq!(md5_file(&p).unwrap(), "5d41402abc4b2a76b9719d911017c592");
    }
}
