//! In-memory Drive used by tests, the benchmark, and demo mode. Several
//! `FakeDrive` handles can share one state with different signed-in users
//! (`as_user`), which is how tests simulate two PCs on the same shared drive.
//!
//! It mimics the parts of Drive the app relies on: a change feed, resumable
//! upload sessions that keep the bytes received so far, md5 checksums,
//! `appProperties`, and per-user `canTrash`. Faults can be injected to test
//! dropped connections, server errors, expired sessions, and corrupted uploads.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use md5::{Digest, Md5};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::*;
use crate::error::{Error, Result};

const PIECE: usize = 256 * 1024;

/// What a signed-in user may do in the shared drive, like Drive's roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Content manager (Drive's `fileOrganizer`): add, edit, and trash.
    Manager,
    /// Contributor (Drive's `writer`): add and edit, but not trash. Per the
    /// Drive docs, trashing in a shared drive needs `fileOrganizer` or higher.
    Contributor,
    /// Viewer: read only.
    Viewer,
}

struct Entry {
    file: RemoteFile,
    content: Option<Vec<u8>>,
}

struct Session {
    meta: NewFile,
    size: u64,
    received: u64,
    hasher: Md5,
    content: Option<Vec<u8>>,
    user: String,
}

struct State {
    entries: BTreeMap<String, Entry>,
    /// (sequence number, file id): the change feed.
    changes: Vec<(u64, String)>,
    seq: u64,
    next_id: u64,
    sessions: HashMap<String, Session>,
    roles: HashMap<String, Role>,
    restricted: std::collections::HashSet<String>,
    page_size: usize,
    /// Keep uploaded bytes (tests and demo) or only their checksum (benchmark).
    store_content: bool,
    /// Simulated network speed for uploads, bytes per second; 0 is instant.
    upload_bps: u64,
    // Fault injection.
    fail_requests: usize,
    drop_upload_after: Option<u64>,
    corrupt_next_upload: bool,
    expire_sessions: bool,
}

#[derive(Clone)]
pub struct FakeDrive {
    state: Arc<Mutex<State>>,
    user: String,
    pub drive_id: String,
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn md5_hex(bytes: &[u8]) -> String {
    format!("{:x}", Md5::digest(bytes))
}

impl FakeDrive {
    pub fn new(user: &str) -> Self {
        let drive_id = "drive-root".to_string();
        let mut state = State {
            entries: BTreeMap::new(),
            changes: Vec::new(),
            seq: 0,
            next_id: 0,
            sessions: HashMap::new(),
            roles: HashMap::new(),
            restricted: Default::default(),
            page_size: 100,
            store_content: true,
            upload_bps: 0,
            fail_requests: 0,
            drop_upload_after: None,
            corrupt_next_upload: false,
            expire_sessions: false,
        };
        let root = blank(&drive_id, "Team Logs", None, FOLDER_MIME, user);
        state.entries.insert(drive_id.clone(), Entry { file: root, content: None });
        Self { state: Arc::new(Mutex::new(state)), user: user.to_string(), drive_id }
    }

    /// Another handle on the same drive, signed in as someone else.
    pub fn as_user(&self, user: &str) -> Self {
        Self { state: self.state.clone(), user: user.to_string(), drive_id: self.drive_id.clone() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_role(&self, user: &str, role: Role) {
        self.lock().roles.insert(user.to_string(), role);
    }
    pub fn set_page_size(&self, n: usize) {
        self.lock().page_size = n.max(1);
    }
    pub fn set_store_content(&self, on: bool) {
        self.lock().store_content = on;
    }
    pub fn set_upload_speed(&self, bytes_per_sec: u64) {
        self.lock().upload_bps = bytes_per_sec;
    }
    /// Fail the next `n` requests of any kind with a 503.
    pub fn fail_next_requests(&self, n: usize) {
        self.lock().fail_requests = n;
    }
    /// Cut the connection after this many bytes of the next upload attempt (wifi unplugged).
    pub fn drop_upload_after(&self, bytes: u64) {
        self.lock().drop_upload_after = Some(bytes);
    }
    /// Store the next upload with the wrong checksum, as if bytes got mangled on the way.
    pub fn corrupt_next_upload(&self) {
        self.lock().corrupt_next_upload = true;
    }
    /// Forget every open upload session (as if a week passed).
    pub fn expire_sessions(&self) {
        let mut s = self.lock();
        s.sessions.clear();
        s.expire_sessions = true;
    }

    pub fn open_sessions(&self) -> usize {
        self.lock().sessions.len()
    }

    pub fn content(&self, file_id: &str) -> Option<Vec<u8>> {
        self.lock().entries.get(file_id)?.content.clone()
    }

    /// Every non-trashed file (not folder) with this name.
    pub fn files_named(&self, name: &str) -> Vec<RemoteFile> {
        let s = self.lock();
        s.entries.values().filter(|e| !e.file.trashed && !e.file.is_folder() && e.file.name == name).map(|e| self.view(&s, e)).collect()
    }

    /// Every non-trashed, non-folder file.
    pub fn all_files(&self) -> Vec<RemoteFile> {
        let s = self.lock();
        s.entries.values().filter(|e| !e.file.trashed && !e.file.is_folder()).map(|e| self.view(&s, e)).collect()
    }

    pub fn seed_folder(&self, parent: &str, name: &str) -> String {
        let mut s = self.lock();
        let id = next_id(&mut s);
        let f = blank(&id, name, Some(parent), FOLDER_MIME, &self.user);
        commit(&mut s, Entry { file: f, content: None });
        id
    }

    /// Add a file as if this user uploaded it, with the given properties.
    pub fn seed_file(
        &self,
        parent: &str,
        name: &str,
        bytes: &[u8],
        props: BTreeMap<String, String>,
        description: Option<String>,
    ) -> String {
        let mut s = self.lock();
        let id = next_id(&mut s);
        let mut f = blank(&id, name, Some(parent), "application/octet-stream", &self.user);
        f.md5 = Some(md5_hex(bytes));
        f.size = Some(bytes.len() as u64);
        f.app_properties = props;
        f.description = description;
        let content = s.store_content.then(|| bytes.to_vec());
        commit(&mut s, Entry { file: f, content });
        id
    }

    /// Change a file's properties as another app or person would.
    pub fn external_patch(&self, file_id: &str, key: &str, value: &str) {
        let mut s = self.lock();
        let mut e = s.entries.remove(file_id).expect("file exists");
        e.file.app_properties.insert(key.into(), value.into());
        e.file.modified_time = now();
        commit(&mut s, e);
    }

    /// The file as this handle's user sees it (capabilities depend on the user).
    fn view(&self, s: &State, e: &Entry) -> RemoteFile {
        let role = s.roles.get(&self.user).copied().unwrap_or(Role::Manager);
        let mut f = e.file.clone();
        f.can_edit = role != Role::Viewer;
        // A file can also be locked down on its own (see `restrict`).
        f.can_trash = role == Role::Manager && !self.restricted(s, &e.file.id);
        f.can_edit = f.can_edit && !self.restricted(s, &e.file.id);
        f.web_view_link = Some(format!("https://drive.google.com/file/d/{}/view", f.id));
        f
    }

    fn restricted(&self, s: &State, id: &str) -> bool {
        s.restricted.contains(id)
    }

    /// Make one file read-only for everyone (like a mentor locking a reference log).
    pub fn restrict(&self, file_id: &str) {
        self.lock().restricted.insert(file_id.to_string());
    }

    fn get(&self, s: &State, id: &str) -> Result<RemoteFile> {
        s.entries.get(id).filter(|e| !e.file.trashed).map(|e| self.view(s, e)).ok_or_else(|| Error::NotFound(id.into()))
    }

    fn check_fault(s: &mut State) -> Result<()> {
        if s.fail_requests > 0 {
            s.fail_requests -= 1;
            return Err(Error::Drive { status: 503, message: "backendError".into() });
        }
        Ok(())
    }

    fn finish_session(&self, s: &mut State, session: &str) -> RemoteFile {
        let sess = s.sessions.remove(session).expect("session exists");
        let id = next_id(s);
        let mut f = blank(&id, &sess.meta.name, Some(&sess.meta.parent_id), "application/octet-stream", &sess.user);
        let mut md5 = format!("{:x}", sess.hasher.finalize());
        if std::mem::take(&mut s.corrupt_next_upload) {
            md5 = md5_hex(b"mangled in transit");
        }
        f.md5 = Some(md5);
        f.size = Some(sess.size);
        f.app_properties = sess.meta.app_properties.clone();
        f.description = sess.meta.description.clone();
        commit(s, Entry { file: f, content: sess.content });
        self.get(s, &id).expect("just created")
    }

    fn status_of(&self, s: &State, session: &str) -> UploadStatus {
        match s.sessions.get(session) {
            Some(sess) => UploadStatus::Partial(sess.received),
            None => UploadStatus::Expired,
        }
    }
}

fn next_id(s: &mut State) -> String {
    s.next_id += 1;
    format!("f{}", s.next_id)
}

fn blank(id: &str, name: &str, parent: Option<&str>, mime: &str, user: &str) -> RemoteFile {
    RemoteFile {
        id: id.into(),
        name: name.into(),
        parent: parent.map(String::from),
        mime_type: mime.into(),
        md5: None,
        size: None,
        created_time: now(),
        modified_time: now(),
        trashed: false,
        app_properties: BTreeMap::new(),
        description: None,
        can_trash: true,
        can_edit: true,
        last_modifier_name: Some(display_name(user)),
        last_modifier_email: Some(user.into()),
        web_view_link: None,
    }
}

/// "jordan.lee@demo.team" becomes "Jordan Lee".
fn display_name(email: &str) -> String {
    let local = email.split('@').next().unwrap_or(email);
    local
        .split(['.', '_'])
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn commit(s: &mut State, e: Entry) {
    s.seq += 1;
    let seq = s.seq;
    s.changes.push((seq, e.file.id.clone()));
    s.entries.insert(e.file.id.clone(), e);
}

impl DriveApi for FakeDrive {
    async fn whoami(&self) -> Result<Account> {
        Ok(Account { email: self.user.clone(), name: display_name(&self.user) })
    }

    async fn folder_info(&self, id: &str) -> Result<FolderInfo> {
        let s = self.lock();
        let f = self.get(&s, id)?;
        Ok(FolderInfo { is_folder: f.is_folder(), id: f.id, name: f.name, drive_id: None })
    }

    async fn list_children(&self, _scope: Option<&str>, parents: &[String], page_token: Option<&str>) -> Result<FilePage> {
        let mut s = self.lock();
        Self::check_fault(&mut s)?;
        let all: Vec<&Entry> =
            s.entries.values().filter(|e| !e.file.trashed && e.file.parent.as_ref().is_some_and(|p| parents.contains(p))).collect();
        let start: usize = page_token.and_then(|t| t.parse().ok()).unwrap_or(0);
        let end = (start + s.page_size).min(all.len());
        let files = all[start..end].iter().map(|e| self.view(&s, e)).collect();
        Ok(FilePage { files, next_page_token: (end < all.len()).then(|| end.to_string()) })
    }

    async fn start_page_token(&self, _scope: Option<&str>) -> Result<String> {
        Ok(self.lock().seq.to_string())
    }

    async fn list_changes(&self, _scope: Option<&str>, page_token: &str) -> Result<ChangePage> {
        let mut s = self.lock();
        Self::check_fault(&mut s)?;
        let after: u64 = page_token.parse().unwrap_or(0);
        let mut seen = std::collections::HashSet::new();
        let mut changes = Vec::new();
        for (seq, id) in s.changes.iter().rev() {
            if *seq <= after {
                break;
            }
            if seen.insert(id.clone()) {
                let file = s.entries.get(id).map(|e| self.view(&s, e));
                let removed = file.as_ref().is_none_or(|f| f.trashed);
                changes.push(Change { file_id: id.clone(), removed, file });
            }
        }
        changes.reverse();
        Ok(ChangePage { changes, next_page_token: None, new_start_page_token: Some(s.seq.to_string()) })
    }

    async fn get_file(&self, file_id: &str) -> Result<RemoteFile> {
        let mut s = self.lock();
        Self::check_fault(&mut s)?;
        self.get(&s, file_id)
    }

    async fn find_by_property(&self, _scope: Option<&str>, key: &str, value: &str) -> Result<Vec<RemoteFile>> {
        let mut s = self.lock();
        Self::check_fault(&mut s)?;
        Ok(s.entries.values().filter(|e| !e.file.trashed && e.file.prop(key) == Some(value)).map(|e| self.view(&s, e)).collect())
    }

    async fn download_file(&self, file_id: &str, dest: &Path) -> Result<()> {
        let bytes = {
            let mut s = self.lock();
            Self::check_fault(&mut s)?;
            s.entries.get(file_id).filter(|e| !e.file.trashed).and_then(|e| e.content.clone())
        };
        let bytes = bytes.ok_or_else(|| Error::NotFound(file_id.into()))?;
        tokio::fs::write(dest, bytes).await?;
        Ok(())
    }

    async fn create_folder(&self, parent_id: &str, name: &str) -> Result<RemoteFile> {
        let mut s = self.lock();
        Self::check_fault(&mut s)?;
        self.get(&s, parent_id)?;
        let id = next_id(&mut s);
        let f = blank(&id, name, Some(parent_id), FOLDER_MIME, &self.user);
        commit(&mut s, Entry { file: f, content: None });
        self.get(&s, &id)
    }

    async fn create_text_file(&self, parent_id: &str, name: &str, text: &str) -> Result<RemoteFile> {
        let mut s = self.lock();
        Self::check_fault(&mut s)?;
        if s.roles.get(&self.user) == Some(&Role::Viewer) {
            return Err(Error::Drive { status: 403, message: "insufficientFilePermissions".into() });
        }
        self.get(&s, parent_id)?;
        let id = next_id(&mut s);
        let mut f = blank(&id, name, Some(parent_id), "text/plain", &self.user);
        f.md5 = Some(md5_hex(text.as_bytes()));
        f.size = Some(text.len() as u64);
        commit(&mut s, Entry { file: f, content: Some(text.as_bytes().to_vec()) });
        self.get(&s, &id)
    }

    async fn update_text_file(&self, file_id: &str, text: &str) -> Result<RemoteFile> {
        let mut s = self.lock();
        Self::check_fault(&mut s)?;
        let me = self.get(&s, file_id)?;
        if !me.can_edit {
            return Err(Error::Drive { status: 403, message: "insufficientFilePermissions".into() });
        }
        let mut e = s.entries.remove(file_id).expect("checked above");
        e.file.md5 = Some(md5_hex(text.as_bytes()));
        e.file.size = Some(text.len() as u64);
        e.file.modified_time = now();
        e.file.last_modifier_email = Some(self.user.clone());
        e.file.last_modifier_name = Some(display_name(&self.user));
        e.content = Some(text.as_bytes().to_vec());
        commit(&mut s, e);
        self.get(&s, file_id)
    }

    async fn begin_upload(&self, meta: &NewFile, size: u64) -> Result<String> {
        let mut s = self.lock();
        Self::check_fault(&mut s)?;
        if s.roles.get(&self.user) == Some(&Role::Viewer) {
            return Err(Error::Drive { status: 403, message: "insufficientFilePermissions".into() });
        }
        self.get(&s, &meta.parent_id)?;
        s.next_id += 1;
        let session = format!("https://fake.upload/session/{}", s.next_id);
        let content = s.store_content.then(Vec::new);
        s.sessions.insert(
            session.clone(),
            Session { meta: meta.clone(), size, received: 0, hasher: Md5::new(), content, user: self.user.clone() },
        );
        Ok(session)
    }

    async fn query_upload(&self, session: &str, _size: u64) -> Result<UploadStatus> {
        let mut s = self.lock();
        Self::check_fault(&mut s)?;
        Ok(self.status_of(&s, session))
    }

    async fn upload_from(&self, session: &str, src: &Path, size: u64, offset: u64, ctl: &UploadCtl) -> Result<UploadStatus> {
        let (bps, drop_after) = {
            let mut s = self.lock();
            Self::check_fault(&mut s)?;
            match s.sessions.get(session) {
                None => return Ok(UploadStatus::Expired),
                // Like Drive, the client must continue from where the server is.
                Some(sess) if sess.received != offset => return Ok(UploadStatus::Partial(sess.received)),
                Some(_) => {}
            }
            (s.upload_bps, s.drop_upload_after.take())
        };
        let mut file = tokio::fs::File::open(src).await?;
        file.seek(std::io::SeekFrom::Start(offset)).await?;
        let mut pos = offset;
        let mut sent_this_call = 0u64;
        while pos < size {
            if ctl.stopped() {
                return Ok(self.status_of(&self.lock(), session));
            }
            let n = PIECE.min((size - pos) as usize);
            if let Some(t) = &ctl.throttle {
                t.take(n).await;
            }
            if bps > 0 {
                tokio::time::sleep(Duration::from_secs_f64(n as f64 / bps as f64)).await;
            }
            if drop_after.is_some_and(|limit| sent_this_call + n as u64 > limit) {
                return Err(Error::Network("connection reset (simulated wifi drop)".into()));
            }
            let mut buf = vec![0u8; n];
            file.read_exact(&mut buf).await?;
            {
                let mut s = self.lock();
                let Some(sess) = s.sessions.get_mut(session) else { return Ok(UploadStatus::Expired) };
                sess.hasher.update(&buf);
                if let Some(c) = sess.content.as_mut() {
                    c.extend_from_slice(&buf);
                }
                sess.received += n as u64;
            }
            pos += n as u64;
            sent_this_call += n as u64;
            ctl.progress(pos);
        }
        let mut s = self.lock();
        if !s.sessions.contains_key(session) {
            return Ok(UploadStatus::Expired);
        }
        Ok(UploadStatus::Done(Box::new(self.finish_session(&mut s, session))))
    }

    async fn update_metadata(&self, file_id: &str, patch: MetadataPatch) -> Result<RemoteFile> {
        let mut s = self.lock();
        Self::check_fault(&mut s)?;
        let me = self.get(&s, file_id)?;
        if !me.can_edit {
            return Err(Error::Drive { status: 403, message: "insufficientFilePermissions".into() });
        }
        let mut e = s.entries.remove(file_id).expect("checked above");
        for (k, v) in patch.app_properties {
            match v {
                Some(v) => e.file.app_properties.insert(k, v),
                None => e.file.app_properties.remove(&k),
            };
        }
        if let Some(d) = patch.description {
            e.file.description = (!d.is_empty()).then_some(d);
        }
        e.file.modified_time = now();
        e.file.last_modifier_email = Some(self.user.clone());
        e.file.last_modifier_name = Some(display_name(&self.user));
        commit(&mut s, e);
        self.get(&s, file_id)
    }

    async fn trash_file(&self, file_id: &str) -> Result<()> {
        let mut s = self.lock();
        Self::check_fault(&mut s)?;
        let me = self.get(&s, file_id)?;
        if !me.can_trash {
            return Err(Error::Drive { status: 403, message: "insufficientFilePermissions".into() });
        }
        let mut e = s.entries.remove(file_id).expect("checked above");
        e.file.trashed = true;
        commit(&mut s, e);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    async fn write_tmp(bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.wpilog");
        tokio::fs::write(&p, bytes).await.unwrap();
        (dir, p)
    }

    fn meta(parent: &str) -> NewFile {
        NewFile { parent_id: parent.into(), name: "FRC_20260315_183012.wpilog".into(), ..Default::default() }
    }

    #[tokio::test]
    async fn resumable_upload_survives_a_drop() {
        let drive = FakeDrive::new("a@team.org");
        let bytes: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        let (_d, src) = write_tmp(&bytes).await;
        let size = bytes.len() as u64;
        let session = drive.begin_upload(&meta(&drive.drive_id), size).await.unwrap();

        drive.drop_upload_after(300_000);
        let err = drive.upload_from(&session, &src, size, 0, &UploadCtl::default()).await.unwrap_err();
        assert!(err.is_transient());
        let UploadStatus::Partial(at) = drive.query_upload(&session, size).await.unwrap() else { panic!("expected partial") };
        assert!(at > 0 && at < size);

        let seen = Arc::new(AtomicU64::new(0));
        let s2 = seen.clone();
        let ctl =
            UploadCtl { on_progress: Some(Arc::new(move |b| s2.store(b, std::sync::atomic::Ordering::Relaxed))), ..Default::default() };
        let UploadStatus::Done(f) = drive.upload_from(&session, &src, size, at, &ctl).await.unwrap() else { panic!("expected done") };
        assert_eq!(f.md5.as_deref(), Some(md5_hex(&bytes).as_str()), "resumed upload is byte-identical");
        assert_eq!(drive.content(&f.id).unwrap(), bytes);
        assert_eq!(seen.load(std::sync::atomic::Ordering::Relaxed), size);
    }

    #[tokio::test]
    async fn capabilities_follow_roles() {
        let drive = FakeDrive::new("lead@team.org");
        let id = drive.seed_file(&drive.drive_id.clone(), "a.wpilog", b"a", BTreeMap::new(), None);
        let student = drive.as_user("student@team.org");
        drive.set_role("student@team.org", Role::Contributor);
        assert!(!student.get_file(&id).await.unwrap().can_trash, "contributors can't trash in a shared drive");
        assert!(student.trash_file(&id).await.is_err());
        drive.set_role("mentor@team.org", Role::Viewer);
        assert!(!drive.as_user("mentor@team.org").get_file(&id).await.unwrap().can_edit);
        assert!(drive.get_file(&id).await.unwrap().can_trash);
    }

    #[test]
    fn names_people_from_emails() {
        assert_eq!(display_name("jordan.lee@demo.team"), "Jordan Lee");
        assert_eq!(display_name("you@demo.team"), "You");
    }
}
