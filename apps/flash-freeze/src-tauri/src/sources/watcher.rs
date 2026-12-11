//! Watches the Driver Station's log folder and offers new logs. Only offered
//! where a Driver Station folder exists on this computer:
//! - 2026 DS (Windows): "Upload WPILogs" saves to
//!   `C:\Users\Public\Documents\FRC\Log Files\WPILogs` (WPILib docs).
//! - 2027 DS: logs go to `Public Documents\firstds` on Windows or `~/.firstds`
//!   elsewhere (FirstDriverStation-Public docs/Logging.md). How the 2027 DS names
//!   its files is not documented yet, so they are matched by extension only.
//!
//! Files from here are labeled `driver_station`, never mixed up with robot logs.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::logmeta::is_log_file;

/// Driver Station log folders that exist on this computer.
pub fn ds_folders() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if cfg!(windows) {
        let public = std::env::var_os("PUBLIC").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Users\\Public"));
        candidates.push(public.join("Documents").join("FRC").join("Log Files").join("WPILogs"));
        candidates.push(public.join("Documents").join("firstds"));
    } else if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join(".firstds"));
    }
    candidates.into_iter().filter(|p| p.is_dir()).collect()
}

/// Remembers what it has seen. A file is offered once it stops growing
/// between two looks, and only once.
#[derive(Debug, Default)]
pub struct DsWatch {
    /// path -> size at the last look; `None` once offered.
    seen: HashMap<PathBuf, Option<u64>>,
    primed: bool,
}

impl DsWatch {
    /// Mark what is already there as seen, so only files that appear later are offered.
    pub fn prime(&mut self, files: &[(PathBuf, u64)]) {
        for (p, _) in files {
            self.seen.insert(p.clone(), None);
        }
        self.primed = true;
    }

    /// Feed the current listing; returns files that are new and done growing.
    pub fn poll(&mut self, files: &[(PathBuf, u64)]) -> Vec<PathBuf> {
        if !self.primed {
            self.prime(files);
            return vec![];
        }
        let mut ready = Vec::new();
        for (p, size) in files {
            match self.seen.get(p) {
                None => {
                    self.seen.insert(p.clone(), Some(*size));
                }
                Some(Some(prev)) if prev == size => {
                    ready.push(p.clone());
                    self.seen.insert(p.clone(), None);
                }
                Some(Some(_)) => {
                    self.seen.insert(p.clone(), Some(*size));
                }
                Some(None) => {}
            }
        }
        ready
    }
}

/// `.wpilog` files directly in the given folders, with sizes.
pub fn list(folders: &[PathBuf]) -> Vec<(PathBuf, u64)> {
    let mut out = Vec::new();
    for f in folders {
        if let Ok(rd) = std::fs::read_dir(f) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if is_log_file(&name) && !name.starts_with('.') {
                    if let Ok(m) = e.metadata() {
                        out.push((e.path(), m.len()));
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_new_files_once_they_stop_growing() {
        let mut w = DsWatch::default();
        let old = (PathBuf::from("old.wpilog"), 10);
        assert!(w.poll(std::slice::from_ref(&old)).is_empty(), "existing files are not offered");
        let new1 = (PathBuf::from("new.wpilog"), 100);
        assert!(w.poll(&[old.clone(), new1]).is_empty(), "first sighting");
        let new2 = (PathBuf::from("new.wpilog"), 200);
        assert!(w.poll(&[old.clone(), new2.clone()]).is_empty(), "still growing");
        assert_eq!(w.poll(&[old.clone(), new2.clone()]), [PathBuf::from("new.wpilog")]);
        assert!(w.poll(&[old, new2]).is_empty(), "offered only once");
    }
}
