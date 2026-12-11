//! The upload queue. Every way a log gets in (robot pull, USB, folder import,
//! Driver Station watcher, drag and drop) ends in `Queue::enqueue`, so they all
//! share one duplicate check and one crash-safe journal.
//!
//! A job's life: queued, uploading (resumable session saved in the journal),
//! verifying (Drive's md5 must equal ours, or the upload is thrown away and
//! retried), then done. Transient failures wait with backoff and try again;
//! killing the app at any point resumes from the journal on the next start.

pub mod backoff;
pub mod journal;
pub mod runner;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::drive::{DriveApi, Throttle};
use crate::error::{Error, Result};
use crate::logmeta::{Controller, LogMeta};
use crate::sync::Library;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Uploading,
    Verifying,
    /// Stored in Drive and verified.
    Done,
    /// Already in Drive (same checksum); nothing uploaded.
    Duplicate,
    /// Needs a person: a permanent error, or retry by hand.
    Failed,
    /// Paused by the user (this job only).
    Paused,
    Cancelled,
}

impl JobState {
    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Uploading => "uploading",
            JobState::Verifying => "verifying",
            JobState::Done => "done",
            JobState::Duplicate => "duplicate",
            JobState::Failed => "failed",
            JobState::Paused => "paused",
            JobState::Cancelled => "cancelled",
        }
    }

    pub fn is_finished(self) -> bool {
        matches!(self, JobState::Done | JobState::Duplicate | JobState::Cancelled)
    }
}

/// Where a robot log came from, so the pulled ledger can be updated once it is
/// verified in Drive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RobotRef {
    pub controller: Controller,
    pub remote_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub name: String,
    /// The staged copy being uploaded (inside the library's staging folder).
    pub src: PathBuf,
    pub size: u64,
    pub md5: String,
    pub meta: LogMeta,
    pub robot: Option<RobotRef>,
    pub state: JobState,
    pub attempts: u32,
    /// Unix ms; the job waits until then before its next try.
    pub next_attempt_ms: i64,
    /// The resumable upload session, kept so a restart continues it.
    pub session: Option<String>,
    pub bytes_sent: u64,
    pub drive_file_id: Option<String>,
    pub duplicate_of: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub finished_at: Option<String>,
}

impl Job {
    pub fn new(name: String, src: PathBuf, size: u64, md5: String, meta: LogMeta, robot: Option<RobotRef>) -> Self {
        Self {
            id: ulid::Ulid::new().to_string(),
            name,
            src,
            size,
            md5,
            meta,
            robot,
            state: JobState::Queued,
            attempts: 0,
            next_attempt_ms: 0,
            session: None,
            bytes_sent: 0,
            drive_file_id: None,
            duplicate_of: None,
            error: None,
            created_at: chrono::Utc::now().to_rfc3339(),
            finished_at: None,
        }
    }

    /// The Drive year folder for this log: from its own timestamp, else today.
    pub fn year(&self) -> String {
        self.meta
            .log_time_utc
            .as_deref()
            .and_then(|t| t.get(0..4))
            .filter(|y| y.chars().all(|c| c.is_ascii_digit()))
            .map(String::from)
            .unwrap_or_else(|| chrono::Utc::now().format("%Y").to_string())
    }
}

/// What the queue tells the UI.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum QueueEvent {
    /// A job changed state (or was added).
    #[serde(rename_all = "camelCase")]
    Changed { job: Box<Job> },
    /// Upload progress; sent at most a few times a second per job.
    #[serde(rename_all = "camelCase")]
    Progress { job_id: String, bytes_sent: u64, size: u64, bytes_per_sec: f64 },
    /// Stored in Drive and the checksum matched. The UI plays the freeze.
    #[serde(rename_all = "camelCase")]
    Verified { job_id: String, drive_file_id: String },
}

pub type EventSink = Arc<dyn Fn(QueueEvent) + Send + Sync>;

/// The queue's live controls, shared by the runner and the commands.
pub struct Queue {
    pub throttle: Arc<Throttle>,
    paused: AtomicBool,
    parallel: AtomicUsize,
    /// Stop flags of the jobs uploading right now.
    running: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub(crate) wake: Notify,
    events: EventSink,
}

impl Queue {
    pub fn new(parallel: usize, bytes_per_sec: u64, events: EventSink) -> Self {
        Self {
            throttle: Arc::new(Throttle::new(bytes_per_sec)),
            paused: AtomicBool::new(false),
            parallel: AtomicUsize::new(parallel.clamp(1, 8)),
            running: Mutex::new(HashMap::new()),
            wake: Notify::new(),
            events,
        }
    }

    pub fn emit(&self, e: QueueEvent) {
        (self.events)(e);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn parallel(&self) -> usize {
        self.parallel.load(Ordering::Relaxed)
    }

    pub fn set_parallel(&self, n: usize) {
        self.parallel.store(n.clamp(1, 8), Ordering::Relaxed);
        self.wake.notify_one();
    }

    pub fn running_count(&self) -> usize {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub(crate) fn start_running(&self, id: &str) -> Option<Arc<AtomicBool>> {
        let mut r = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if r.contains_key(id) {
            return None;
        }
        let flag = Arc::new(AtomicBool::new(false));
        r.insert(id.to_string(), flag.clone());
        Some(flag)
    }

    pub(crate) fn finish_running(&self, id: &str) {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        self.wake.notify_one();
    }

    fn stop(&self, id: &str) {
        if let Some(f) = self.running.lock().unwrap_or_else(|e| e.into_inner()).get(id) {
            f.store(true, Ordering::Relaxed);
        }
    }

    /// Pause everything. Running uploads stop at the next piece and keep their
    /// place; resuming continues them.
    pub fn pause_all(&self) {
        self.paused.store(true, Ordering::Relaxed);
        for f in self.running.lock().unwrap_or_else(|e| e.into_inner()).values() {
            f.store(true, Ordering::Relaxed);
        }
    }

    pub fn resume_all(&self) {
        self.paused.store(false, Ordering::Relaxed);
        self.wake.notify_one();
    }

    /// Add a staged file to the queue. If the same bytes are already in Drive
    /// (or already waiting to upload), the job is recorded as a duplicate and
    /// the staged copy is removed. A finished upload doesn't count: if its file
    /// has since left Drive, the same bytes must be uploadable again.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue<D: DriveApi>(
        &self,
        lib: &Library<D>,
        staged: &Path,
        name: &str,
        md5: &str,
        size: u64,
        meta: LogMeta,
        robot: Option<RobotRef>,
    ) -> Result<Job> {
        let mut job = Job::new(name.to_string(), staged.to_path_buf(), size, md5.to_string(), meta, robot);
        if let Some(existing) = lib.index.log_with_md5(md5)? {
            job.state = JobState::Duplicate;
            job.duplicate_of = Some(existing.id);
        } else if let Some(other) =
            lib.index.jobs()?.into_iter().find(|j| {
                j.md5 == md5 && matches!(j.state, JobState::Queued | JobState::Uploading | JobState::Verifying | JobState::Paused)
            })
        {
            job.state = JobState::Duplicate;
            job.duplicate_of = other.drive_file_id.or(Some(other.id));
        }
        if job.state == JobState::Duplicate {
            job.finished_at = Some(chrono::Utc::now().to_rfc3339());
            remove_staged(lib, staged);
            tracing::info!(file = %name, "already in Drive; skipped");
        }
        lib.index.put_job(&job)?;
        self.emit(QueueEvent::Changed { job: Box::new(job.clone()) });
        self.wake.notify_one();
        Ok(job)
    }

    fn update<D: DriveApi>(&self, lib: &Library<D>, id: &str, f: impl FnOnce(&mut Job) -> Result<()>) -> Result<Job> {
        let mut job = lib.index.job(id)?.ok_or_else(|| Error::NotFound("that upload".into()))?;
        f(&mut job)?;
        lib.index.put_job(&job)?;
        self.emit(QueueEvent::Changed { job: Box::new(job.clone()) });
        self.wake.notify_one();
        Ok(job)
    }

    pub fn pause_job<D: DriveApi>(&self, lib: &Library<D>, id: &str) -> Result<Job> {
        self.stop(id);
        self.update(lib, id, |j| {
            if !j.state.is_finished() {
                j.state = JobState::Paused;
            }
            Ok(())
        })
    }

    pub fn resume_job<D: DriveApi>(&self, lib: &Library<D>, id: &str) -> Result<Job> {
        self.update(lib, id, |j| {
            if matches!(j.state, JobState::Paused | JobState::Failed) {
                j.state = JobState::Queued;
                j.next_attempt_ms = 0;
                j.attempts = 0;
                j.error = None;
            }
            Ok(())
        })
    }

    /// Stop and drop a job. The staged copy is deleted (the original is still
    /// on the robot or USB stick), and a robot log shows as New again.
    pub fn cancel_job<D: DriveApi>(&self, lib: &Library<D>, id: &str) -> Result<Job> {
        self.stop(id);
        let job = self.update(lib, id, |j| {
            if j.state == JobState::Done {
                return Err(Error::Conflict("that log is already stored in Drive".into()));
            }
            j.state = JobState::Cancelled;
            j.session = None;
            j.finished_at = Some(chrono::Utc::now().to_rfc3339());
            Ok(())
        })?;
        remove_staged(lib, &job.src);
        if let Some(r) = &job.robot {
            lib.index.forget_pulled(r.controller, &r.remote_path)?;
        }
        Ok(job)
    }
}

/// Delete a staged copy, but only if it is inside this library's staging folder.
pub(crate) fn remove_staged<D: DriveApi>(lib: &Library<D>, path: &Path) {
    if path.starts_with(lib.staging_dir()) {
        let _ = std::fs::remove_file(path);
    }
}

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
pub(crate) mod tests;
