//! Verified, on-demand workspace copies.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::error::{Error, Result};
use crate::sync::sha256_file;
use crate::sync::Library;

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
async fn cached_ok_blocking(path: PathBuf, size: u64, sha256: Option<String>) -> bool {
    tokio::task::spawn_blocking(move || cached_ok(&path, size, sha256.as_deref())).await.unwrap_or(false)
}

/// A file name that is safe on Windows and macOS (workspace allows anything).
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

/// Where a workspace file lives in the cache: one folder per workspace id, so two logs
/// with the same name never collide.
pub fn cache_path(cache: &Path, file_id: &str, name: &str) -> PathBuf {
    cache.join(safe_name(file_id)).join(safe_name(name))
}

/// Is the cached copy complete and correct?
fn cached_ok(path: &Path, size: u64, sha256: Option<&str>) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if meta.len() != size {
        return false;
    }
    match sha256 {
        Some(want) => sha256_file(path).is_ok_and(|got| got == want),
        None => true,
    }
}

impl Library {
    /// The local path of a log, downloading (and verifying) it first if needed.
    pub async fn ensure_local(&self, file_id: &str) -> Result<PathBuf> {
        let row = self.index.log(file_id)?.ok_or_else(|| Error::NotFound("that log isn't in the catalog".into()))?;
        let dest = cache_path(&self.cache_dir(), &row.id, &row.name);
        if cached_ok_blocking(dest.clone(), row.size_bytes, row.sha256.clone()).await {
            return Ok(dest);
        }
        // Anyone else downloading this log waits here, then finds it already done.
        let lock = download_lock(&dest);
        let _turn = lock.lock().await;
        if cached_ok_blocking(dest.clone(), row.size_bytes, row.sha256.clone()).await {
            return Ok(dest);
        }
        let dir = dest.parent().expect("cache path has a folder");
        std::fs::create_dir_all(dir)?;
        self.copy_verified(&row.id, &dest).await?;
        Ok(dest)
    }
}
