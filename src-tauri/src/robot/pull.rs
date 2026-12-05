//! The pull flow: list the robot's logs, mark what's new, copy the new ones to
//! staging with size and checksum checks, and queue each one for upload the
//! moment it lands (so the next file copies while this one uploads).

use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;

use super::ledger::PulledEntry;
use super::{LogSource, RobotFile};
use crate::drive::DriveApi;
use crate::error::{Error, Result};
use crate::logmeta::{is_temp_name, LogMeta, Source};
use crate::queue::{Queue, RobotRef};
use crate::sync::Library;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Not pulled yet, not in Drive.
    New,
    /// Copied off before (same size and time), per the pulled ledger.
    Pulled,
    /// A log with this name and size is already in the catalog.
    InDrive,
    /// Changed while we looked: the robot is still writing it.
    Writing,
    /// A `..._TBD_...` leftover the robot never named.
    Temp,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RobotLog {
    #[serde(flatten)]
    pub file: RobotFile,
    pub status: Status,
    /// Preselected for pulling.
    pub selected: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PullOptions {
    pub skip_temp: bool,
    /// How long to wait before re-checking sizes to spot files still being written.
    pub settle: Duration,
}

/// Look at the robot and say what each log is.
pub async fn scan<S: LogSource, D: DriveApi>(src: &S, lib: &Library<D>, opts: &PullOptions) -> Result<Vec<RobotLog>> {
    let files = src.list().await?;
    let controller = src.controller();
    let mut out: Vec<RobotLog> = Vec::with_capacity(files.len());
    for f in files {
        let status = if is_temp_name(&f.name) && opts.skip_temp {
            Status::Temp
        } else if lib.index.pulled(controller, &f.path)?.is_some_and(|e| e.size == f.size && e.mtime == f.mtime) {
            Status::Pulled
        } else if lib.index.log_named(&f.name, f.size)?.is_some() {
            Status::InDrive
        } else {
            Status::New
        };
        out.push(RobotLog { selected: status == Status::New, file: f, status });
    }
    // A file still being written changes between two looks.
    if out.iter().any(|l| l.status == Status::New) {
        if !opts.settle.is_zero() {
            tokio::time::sleep(opts.settle).await;
        }
        for l in out.iter_mut().filter(|l| l.status == Status::New) {
            if src.stat(&l.file.path).await? != Some((l.file.size, l.file.mtime)) {
                l.status = Status::Writing;
                l.selected = false;
            }
        }
    }
    out.sort_by(|a, b| b.file.name.cmp(&a.file.name));
    Ok(out)
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullReport {
    pub copied: usize,
    pub queued: usize,
    pub duplicates: usize,
    pub skipped: Vec<String>,
    pub freed: usize,
}

/// Copy the chosen logs off the robot and queue them. `on_file` is told about
/// each file's copy progress: (name, bytes, size).
pub async fn pull<S: LogSource, D: DriveApi>(
    src: &S,
    lib: &Library<D>,
    queue: &Queue,
    paths: &[String],
    on_file: &(dyn Fn(&str, u64, u64) + Send + Sync),
) -> Result<PullReport> {
    let controller = src.controller();
    let mut report = PullReport::default();
    let listed = src.list().await?;
    for path in paths {
        let Some(f) = listed.iter().find(|f| &f.path == path) else {
            report.skipped.push(format!("{path}: no longer on the robot"));
            continue;
        };
        // Re-check right before copying: a file that changed is still being written.
        if src.stat(&f.path).await? != Some((f.size, f.mtime)) {
            report.skipped.push(format!("{}: still being written", f.name));
            continue;
        }
        let stage_dir: PathBuf = lib.staging_dir().join(ulid::Ulid::new().to_string());
        std::fs::create_dir_all(&stage_dir)?;
        let staged = stage_dir.join(crate::download::safe_name(&f.name));
        let part = staged.with_extension("wpilog.part");
        let name = f.name.clone();
        let size = f.size;
        let md5 = match src.fetch(&f.path, &part, &|n| on_file(&name, n, size)).await {
            Ok(m) => m,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&stage_dir);
                return Err(e);
            }
        };
        let got = std::fs::metadata(&part)?.len();
        if got != f.size {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(Error::Checksum(format!("{}: copied {got} of {} bytes", f.name, f.size)));
        }
        std::fs::rename(&part, &staged)?;
        report.copied += 1;

        let meta = LogMeta::from_filename(&f.name, Some(controller), Source::Robot);
        let job = queue.enqueue(lib, &staged, &f.name, &md5, f.size, meta, Some(RobotRef { controller, remote_path: f.path.clone() }))?;
        let duplicate = job.state == crate::queue::JobState::Duplicate;
        if duplicate {
            report.duplicates += 1;
        } else {
            report.queued += 1;
        }
        lib.index.record_pulled(
            controller,
            &PulledEntry {
                remote_path: f.path.clone(),
                name: f.name.clone(),
                size: f.size,
                mtime: f.mtime,
                md5,
                job_id: Some(job.id.clone()),
                verified_in_drive: duplicate,
            },
        )?;
    }
    Ok(report)
}

/// Free up robot space: delete robot logs whose upload is verified in Drive.
/// Only runs when the user turned the setting on. A file is deleted only if it
/// is unchanged since it was copied and the catalog's Drive checksum equals the
/// checksum of the copy.
pub async fn free_space<S: LogSource, D: DriveApi>(src: &S, lib: &Library<D>) -> Result<usize> {
    let controller = src.controller();
    let mut freed = 0;
    for f in src.list().await? {
        let Some(entry) = lib.index.pulled(controller, &f.path)? else { continue };
        if !entry.verified_in_drive || entry.size != f.size || entry.mtime != f.mtime {
            continue;
        }
        let in_drive = lib.index.log_with_md5(&entry.md5)?;
        if in_drive.as_ref().and_then(|r| r.md5.as_deref()) != Some(entry.md5.as_str()) {
            continue;
        }
        src.remove(&f.path).await?;
        lib.index.forget_pulled(controller, &f.path)?;
        tracing::info!(file = %f.name, "freed robot space (verified in Drive)");
        freed += 1;
    }
    Ok(freed)
}
