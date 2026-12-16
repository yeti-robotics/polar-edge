//! The only shared state is immutable files. Names of metadata files authenticate
//! their bytes against partial delivery (they do not authenticate the writer).
use super::{CrawlStats, Library, Manifest, Record};
use crate::error::{Error, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
pub(super) const MAX_RECORD: usize = 1024 * 1024;
const META: &str = ".flash-freeze";
pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}
pub(super) fn hash_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
pub(super) fn relative(s: &str) -> bool {
    !s.contains(['\\', ':', '\0']) && s.split('/').all(|part| !matches!(part, "" | "." | "..") && !part.ends_with([' ', '.']))
}
fn directory(root: &Path, part: &str, create: bool) -> Result<PathBuf> {
    let dir = root.join(part);
    if create {
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    if !dir.symlink_metadata()?.is_dir() {
        return Err(Error::Config(format!("Expected a directory at {}", dir.display())));
    }
    Ok(dir)
}
fn read_small(path: &Path) -> Result<Vec<u8>> {
    let m = path.symlink_metadata()?;
    if !m.is_file() || m.len() > MAX_RECORD as u64 {
        return Err(Error::Config("Invalid record file".into()));
    }
    let mut buf = vec![];
    File::open(path)?.take(MAX_RECORD as u64 + 1).read_to_end(&mut buf)?;
    Ok(buf)
}
fn publish_bytes(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let mut tmp = NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    let dest = dir.join(name);
    match tmp.persist_noclobber(&dest) {
        Ok(_) => {}
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.error.into()),
    }
    if read_small(&dest)? != bytes {
        return Err(Error::Checksum(dest.display().to_string()));
    }
    Ok(())
}
fn marker(meta: &Path) -> Result<String> {
    let b = read_small(&meta.join("workspace-v1"))?;
    let id = String::from_utf8_lossy(&b);
    if !hash_id(&id) {
        return Err(Error::Network("Incomplete workspace marker. Wait for synchronization.".into()));
    }
    Ok(id.into_owned())
}
pub fn initialize(root: &Path) -> Result<String> {
    if !root.is_absolute() || !root.is_dir() {
        return Err(Error::Config("Choose an accessible folder".into()));
    }
    let meta = directory(root, META, true)?;
    if !meta.join("workspace-v1").try_exists()? {
        for item in fs::read_dir(&meta)? {
            let n = item?.file_name();
            let n = n.to_string_lossy();
            if n.starts_with("workspace-") || n == "records" {
                return Err(Error::Config("Unknown or incomplete workspace. Wait for the original marker.".into()));
            }
        }
        let id = digest(&rand::random::<[u8; 32]>());
        publish_bytes(&meta, "workspace-v1", id.as_bytes())?;
    }
    let id = marker(&meta)?;
    let records = directory(&meta, "records", true)?;
    fs::read_dir(&records)?;
    NamedTempFile::new_in(records).map_err(|e| Error::Config(format!("Workspace is not writable: {e}")))?;
    Ok(id)
}
impl Library {
    pub(super) fn check(&self) -> Result<PathBuf> {
        let meta = directory(&self.root, META, false)?;
        if marker(&meta)? != self.root_id {
            return Err(Error::Network("Different workspace mounted. Reconnect the original folder.".into()));
        }
        directory(&meta, "records", false)
    }
    pub fn refresh(&self) -> Result<CrawlStats> {
        let dir = self.check()?;
        let known = {
            let c = self.index.journal();
            let mut st = c.prepare("SELECT digest FROM records")?;
            let k = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<HashSet<_>>>()?;
            k
        };
        let mut rows = vec![];
        let mut problem = None;
        for item in fs::read_dir(&dir)? {
            let path = item?.path();
            if path.extension().is_none_or(|s| s != "json") {
                continue;
            }
            let Some(key) = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.get(..64)).filter(|s| hash_id(s)) else { continue };
            if known.contains(key) {
                continue;
            }
            let parsed =
                read_small(&path).ok().filter(|b| digest(b) == key).and_then(|b| Some((serde_json::from_slice::<Record>(&b).ok()?, b)));
            match parsed {
                Some((record, b)) if record.valid() => rows.push((record.entity().into(), b)),
                _ => problem = Some(Error::Config(format!("Incomplete or unsupported record {}. Will retry.", path.display()))),
            }
        }
        let upserted = self.ingest(rows, false)?;
        self.flush()?;
        if let Some(e) = problem {
            return Err(e);
        }
        Ok(CrawlStats { upserted, ..Default::default() })
    }
    pub fn flush(&self) -> Result<()> {
        let dir = self.check()?;
        let pending = {
            let c = self.index.journal();
            let mut st = c.prepare("SELECT digest,body FROM records WHERE pending=1")?;
            let v = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            v
        };
        let mut failure = None;
        for (key, body) in pending {
            if let Err(e) = publish_bytes(&dir, &format!("{key}.json"), &body) {
                if !matches!(e, Error::Checksum(_)) {
                    return Err(e);
                }
                // A damaged destination must not starve unrelated edits.
                failure = Some(e);
                continue;
            }
            self.index.journal().execute("UPDATE records SET pending=0 WHERE digest=?", [key])?;
        }
        failure.map_or(Ok(()), Err)
    }
    pub fn log_dir(&self, year: &str, id: &str) -> Result<PathBuf> {
        self.check()?;
        if !hash_id(id) || year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::Config("Invalid publication path".into()));
        }
        directory(&directory(&self.root, year, true)?, id, true)
    }
    pub(super) fn source(&self, m: &Manifest) -> Result<PathBuf> {
        self.check()?;
        if !relative(&m.path) {
            return Err(Error::Config("Invalid log path".into()));
        }
        let mut path = self.root.clone();
        for part in m.path.split('/') {
            path.push(part);
            if path.symlink_metadata()?.is_symlink() {
                return Err(Error::Config("Linked workspace paths are not supported".into()));
            }
        }
        if !path.is_file() {
            return Err(Error::NotFound(m.name.clone()));
        }
        Ok(path)
    }
    pub fn verified_copy(&self, id: &str) -> Result<Option<String>> {
        for m in self.manifests(id)? {
            if let Ok(p) = self.source(&m) {
                if sha256_file(&p).is_ok_and(|v| v == id) {
                    return Ok(Some(id.into()));
                }
            }
        }
        Ok(None)
    }
    pub async fn copy_verified(&self, id: &str, dest: &Path) -> Result<()> {
        // The staged file is also usable when the laptop is offline.
        let mut paths: Vec<_> = self.index.jobs()?.into_iter().filter(|j| j.sha256 == id && j.src.is_file()).map(|j| j.src).collect();
        for m in self.manifests(id)? {
            if let Ok(p) = self.source(&m) {
                paths.push(p)
            }
        }
        let dest = dest.to_owned();
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut failure = Error::NotFound("The log has not arrived yet. Check the workspace and try again.".into());
            for src in paths {
                let tmp = NamedTempFile::new_in(dest.parent().unwrap())?;
                if let Err(e) = fs::copy(src, tmp.path()) {
                    failure = e.into();
                    continue;
                }
                if sha256_file(tmp.path())? != id {
                    failure = Error::Checksum("Workspace bytes differ from the manifest".into());
                    continue;
                }
                tmp.as_file().sync_all()?;
                tmp.persist(&dest).map_err(|e| e.error)?;
                return Ok(());
            }
            Err(failure)
        })
        .await
        .map_err(|e| Error::Io(io::Error::other(e)))?
    }
    pub fn publish_manifest(&self, m: Manifest) -> Result<()> {
        let record = Record::Log(Box::new(m));
        let body = serde_json::to_vec(&record)?;
        let key = digest(&body);
        self.commit(vec![record])?;
        publish_bytes(&self.check()?, &format!("{key}.json"), &body)?;
        self.index.journal().execute("UPDATE records SET pending=0 WHERE digest=?", [key])?;
        Ok(())
    }
}
