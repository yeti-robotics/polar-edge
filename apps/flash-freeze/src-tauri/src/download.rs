//! Downloads to the local cache, adapted from Permafrost's staged download:
//! the file lands in a `.part` file, is checked against Drive's md5, and only
//! then is renamed into place. A dropped connection never leaves a half file
//! that looks complete.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::drive::{md5_file, DriveApi};
use crate::error::{Error, Result};
use crate::sync::Library;

const ATTEMPTS: usize = 3;

/// One lock per cache file. Open and Reveal on the same log (or a second click
/// while the first is still downloading) must share one download: two writers on
/// the same `.part` file delete and corrupt each other's bytes, fail the checksum,
/// and retry until one happens to win.
fn download_lock(dest: &Path) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut map = LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    map.entry(dest.to_path_buf()).or_default().clone()
}

/// `cached_ok`, off the async threads: hashing a 40 MB log takes real time.
async fn cached_ok_blocking(path: PathBuf, size: u64, md5: Option<String>) -> bool {
    tokio::task::spawn_blocking(move || cached_ok(&path, size, md5.as_deref())).await.unwrap_or(false)
}

/// A file name that is safe on Windows and macOS (Drive allows anything).
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c })
        .collect();
    let trimmed = cleaned.trim_end_matches(['.', ' ']).to_string();
    if trimmed.is_empty() {
        "log.wpilog".into()
    } else {
        trimmed
    }
}

/// Where a Drive file lives in the cache: one folder per Drive id, so two logs
/// with the same name never collide.
pub fn cache_path(cache: &Path, file_id: &str, name: &str) -> PathBuf {
    cache.join(safe_name(file_id)).join(safe_name(name))
}

/// Is the cached copy complete and correct?
fn cached_ok(path: &Path, size: u64, md5: Option<&str>) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if meta.len() != size {
        return false;
    }
    match md5 {
        Some(want) => md5_file(path).is_ok_and(|got| got == want),
        None => true,
    }
}

impl<D: DriveApi> Library<D> {
    /// The local path of a log, downloading (and verifying) it first if needed.
    pub async fn ensure_local(&self, file_id: &str) -> Result<PathBuf> {
        let row = self.index.log(file_id)?.ok_or_else(|| Error::NotFound("that log isn't in the catalog".into()))?;
        let dest = cache_path(&self.cache_dir(), &row.id, &row.name);
        if cached_ok_blocking(dest.clone(), row.size_bytes, row.md5.clone()).await {
            return Ok(dest);
        }
        // Anyone else downloading this log waits here, then finds it already done.
        let lock = download_lock(&dest);
        let _turn = lock.lock().await;
        if cached_ok_blocking(dest.clone(), row.size_bytes, row.md5.clone()).await {
            return Ok(dest);
        }
        let dir = dest.parent().expect("cache path has a folder");
        std::fs::create_dir_all(dir)?;
        let part = dest.with_extension("wpilog.part");
        let mut last = None;
        for attempt in 1..=ATTEMPTS {
            let _ = std::fs::remove_file(&part);
            match self.drive.download_file(&row.id, &part).await {
                Ok(()) if cached_ok_blocking(part.clone(), row.size_bytes, row.md5.clone()).await => {
                    std::fs::rename(&part, &dest)?;
                    tracing::info!(file = %row.name, "downloaded and verified");
                    return Ok(dest);
                }
                Ok(()) => last = Some(Error::Checksum(format!("the download of {} didn't match Drive", row.name))),
                Err(e) if e.is_transient() => last = Some(e),
                Err(e) => {
                    let _ = std::fs::remove_file(&part);
                    return Err(e);
                }
            }
            tracing::warn!(file = %row.name, attempt, "download failed; retrying");
        }
        let _ = std::fs::remove_file(&part);
        Err(last.unwrap_or_else(|| Error::Network("download failed".into())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drive::fake::FakeDrive;
    use crate::sync::tests::library;
    use std::collections::BTreeMap;

    #[test]
    fn names_are_safe_everywhere() {
        assert_eq!(safe_name("a/b:c?.wpilog"), "a_b_c_.wpilog");
        assert_eq!(safe_name("trailing. "), "trailing");
        assert_eq!(safe_name(""), "log.wpilog");
    }

    #[tokio::test]
    async fn downloads_once_verified_then_reuses_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeDrive::new("a@team.org");
        let root = drive.drive_id.clone();
        let bytes = vec![7u8; 300_000];
        let id = drive.seed_file(&root, "FRC_20260315_183012.wpilog", &bytes, BTreeMap::new(), None);
        let lib = library(drive.clone(), dir.path());
        lib.refresh().await.unwrap();

        drive.fail_next_requests(1); // one hiccup, then success
        let p = lib.ensure_local(&id).await.unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), bytes);
        assert!(!p.with_extension("wpilog.part").exists(), "no partial file left behind");

        // A damaged cached copy is replaced, not trusted.
        std::fs::write(&p, vec![0u8; 300_000]).unwrap();
        let p2 = lib.ensure_local(&id).await.unwrap();
        assert_eq!(std::fs::read(&p2).unwrap(), bytes);
    }

    #[tokio::test]
    async fn simultaneous_requests_share_one_download() {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeDrive::new("a@team.org");
        let root = drive.drive_id.clone();
        let bytes = vec![9u8; 400_000];
        let id = drive.seed_file(&root, "akit_26-04-30_21-05-14_hopper_q48.wpilog", &bytes, BTreeMap::new(), None);
        let lib = std::sync::Arc::new(library(drive.clone(), dir.path()));
        lib.refresh().await.unwrap();

        // Open, Reveal, and impatient re-clicks all land at once.
        let jobs: Vec<_> = (0..8)
            .map(|_| {
                let (lib, id) = (lib.clone(), id.clone());
                tokio::spawn(async move { lib.ensure_local(&id).await })
            })
            .collect();
        for j in jobs {
            let p = j.await.unwrap().expect("every caller gets the verified file");
            assert_eq!(std::fs::read(&p).unwrap(), bytes);
        }
    }
}
