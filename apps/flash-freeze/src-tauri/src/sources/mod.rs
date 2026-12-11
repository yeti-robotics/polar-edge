//! Other ways logs get in: a folder or USB stick, drag and drop, and the
//! Driver Station's log folder. Every file is copied to staging (so the stick
//! can be pulled out) and goes through the same queue and duplicate check.

pub mod watcher;

use std::path::{Path, PathBuf};

use md5::{Digest, Md5};
use serde::Serialize;

use crate::drive::{md5_file, DriveApi};
use crate::error::Result;
use crate::logmeta::{is_log_file, is_temp_name, LogMeta, Source};
use crate::queue::{JobState, Queue};
use crate::sync::Library;

/// How deep to look inside a chosen folder for logs.
const MAX_DEPTH: usize = 3;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub queued: usize,
    pub duplicates: usize,
    pub skipped: Vec<String>,
}

/// Every `.wpilog` file in `paths` (files, or folders searched a few levels deep).
pub fn find_logs(paths: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let p = e.path();
            if p.is_dir() && depth < MAX_DEPTH {
                walk(&p, depth + 1, out);
            } else if p.is_file() && is_log_file(&name) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            walk(p, 0, &mut out);
        } else if p.is_file() && p.file_name().is_some_and(|n| is_log_file(&n.to_string_lossy())) {
            out.push(p.clone());
        }
    }
    out.dedup();
    out
}

/// Copy `src` to `dest` and return the md5 of what was written, in one pass.
fn copy_with_md5(src: &Path, dest: &Path) -> Result<String> {
    use std::io::{Read, Write};
    let mut input = std::fs::File::open(src)?;
    let mut out = std::fs::File::create(dest)?;
    let mut h = Md5::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    out.sync_all()?;
    Ok(format!("{:x}", h.finalize()))
}

/// Import logs from files or folders. Same bytes arriving twice are stored once.
pub fn import<D: DriveApi>(lib: &Library<D>, queue: &Queue, paths: &[PathBuf], source: Source, skip_temp: bool) -> Result<ImportReport> {
    let mut report = ImportReport::default();
    for path in find_logs(paths) {
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if skip_temp && is_temp_name(&name) {
            report.skipped.push(format!("{name}: temporary file the robot never named"));
            continue;
        }
        // Check before copying: a duplicate costs one read, not a copy.
        let md5 = md5_file(&path)?;
        let stage_dir = lib.staging_dir().join(ulid::Ulid::new().to_string());
        std::fs::create_dir_all(&stage_dir)?;
        let staged = stage_dir.join(crate::download::safe_name(&name));
        if lib.index.log_with_md5(&md5)?.is_none() {
            let copied = copy_with_md5(&path, &staged)?;
            if copied != md5 {
                let _ = std::fs::remove_dir_all(&stage_dir);
                report.skipped.push(format!("{name}: the file changed while copying; try again"));
                continue;
            }
        }
        let size = std::fs::metadata(&path)?.len();
        let meta = LogMeta::from_filename(&name, None, source);
        let job = queue.enqueue(lib, &staged, &name, &md5, size, meta, None)?;
        if job.state == JobState::Duplicate {
            let _ = std::fs::remove_dir_all(&stage_dir);
        }
        if job.state == JobState::Duplicate {
            report.duplicates += 1;
        } else {
            report.queued += 1;
        }
    }
    Ok(report)
}

/// A USB drive or SD card with logs on it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbVolume {
    pub path: PathBuf,
    pub name: String,
    pub log_count: usize,
}

/// Removable drives that have `.wpilog` files: `/Volumes/*` on macOS (not the
/// system disk), drive letters other than C: on Windows, `/media` and `/run/media` on Linux.
pub fn usb_volumes() -> Vec<UsbVolume> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for letter in b'D'..=b'Z' {
            let p = PathBuf::from(format!("{}:\\", letter as char));
            if p.exists() {
                roots.push(p);
            }
        }
    } else {
        let mut bases = vec![PathBuf::from("/Volumes"), PathBuf::from("/media"), PathBuf::from("/run/media")];
        if let Some(user) = std::env::var_os("USER") {
            bases.push(PathBuf::from("/media").join(&user));
            bases.push(PathBuf::from("/run/media").join(user));
        }
        for base in bases {
            if let Ok(rd) = std::fs::read_dir(&base) {
                for e in rd.flatten() {
                    let p = e.path();
                    // The macOS system volume shows up as a link to /.
                    if p.is_dir() && std::fs::canonicalize(&p).map(|c| c != Path::new("/")).unwrap_or(false) {
                        roots.push(p);
                    }
                }
            }
        }
    }
    roots
        .into_iter()
        .filter_map(|root| {
            let n = find_logs(std::slice::from_ref(&root)).len();
            (n > 0).then(|| UsbVolume {
                name: root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| root.display().to_string()),
                path: root,
                log_count: n,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drive::fake::FakeDrive;
    use crate::queue::EventSink;
    use std::sync::Arc;

    fn quiet() -> EventSink {
        Arc::new(|_| {})
    }

    #[test]
    fn finds_logs_in_folders_and_files() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        std::fs::create_dir_all(logs.join("old")).unwrap();
        std::fs::write(logs.join("FRC_20260315_183012.wpilog"), b"a").unwrap();
        std::fs::write(logs.join("old").join("FRC_20250315_183012.wpilog"), b"b").unwrap();
        std::fs::write(logs.join("notes.txt"), b"c").unwrap();
        std::fs::write(logs.join(".hidden.wpilog"), b"d").unwrap();
        assert_eq!(find_logs(&[dir.path().to_path_buf()]).len(), 2);
        assert_eq!(find_logs(&[logs.join("FRC_20260315_183012.wpilog")]).len(), 1);
    }

    #[tokio::test]
    async fn the_same_file_by_two_routes_is_stored_once() {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeDrive::new("a@team.org");
        let lib = crate::sync::tests::app_library(drive.clone(), &dir.path().join("data"));
        let usb = dir.path().join("usb").join("logs");
        let ds = dir.path().join("ds");
        std::fs::create_dir_all(&usb).unwrap();
        std::fs::create_dir_all(&ds).unwrap();
        let bytes = crate::robot::fake::demo_wpilog(3, 1);
        std::fs::write(usb.join("FRC_20260321_141503_NCWAK_Q12.wpilog"), &bytes).unwrap();
        std::fs::write(ds.join("FRC_20260321_141503_NCWAK_Q12.wpilog"), &bytes).unwrap();
        std::fs::write(usb.join("FRC_TBD_0a1b2c3d.wpilog"), b"temp").unwrap();

        let queue = Arc::new(Queue::new(2, 0, quiet()));
        let r1 = import(&lib, &queue, &[dir.path().join("usb")], Source::Usb, true).unwrap();
        assert_eq!((r1.queued, r1.duplicates, r1.skipped.len()), (1, 0, 1));
        // Arriving again by another route while the first is still queued.
        let r2 = import(&lib, &queue, std::slice::from_ref(&ds), Source::DriverStation, true).unwrap();
        assert_eq!((r2.queued, r2.duplicates), (0, 1));

        crate::queue::runner::tick(&queue, &lib).unwrap();
        crate::queue::tests::wait_idle(&lib, &queue).await;
        assert_eq!(drive.files_named("FRC_20260321_141503_NCWAK_Q12.wpilog").len(), 1);

        // And once it is in Drive, a third arrival is a duplicate too.
        let r3 = import(&lib, &queue, &[ds], Source::DriverStation, true).unwrap();
        assert_eq!((r3.queued, r3.duplicates), (0, 1));
        assert_eq!(drive.all_files().len(), 1);
    }
}
