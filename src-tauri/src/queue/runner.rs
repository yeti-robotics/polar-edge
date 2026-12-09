//! Runs queued jobs, a few at a time. `tick` starts whatever is ready; the app
//! calls it whenever the queue wakes (new job, job finished, setting changed)
//! and once a second for backoff timers.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{backoff, now_ms, remove_staged, Job, JobState, Queue, QueueEvent};
use crate::drive::{Backend, DriveApi, NewFile, RemoteFile, UploadCtl, UploadStatus};
use crate::error::{Error, Result};
use crate::logmeta::props;
use crate::sync::Library;

pub type AppLibrary = Library<Backend>;

const PROGRESS_EVERY: Duration = Duration::from_millis(200);

enum Outcome {
    Finished,
    Stopped(u64),
}

/// After a crash or restart, jobs caught mid-upload go back to the queue. Their
/// upload sessions are kept, so they continue from where Drive stopped.
pub fn recover(lib: &AppLibrary) -> Result<usize> {
    let stuck = lib.index.jobs_in(&[JobState::Uploading, JobState::Verifying])?;
    for mut j in stuck.iter().cloned() {
        j.state = JobState::Queued;
        j.next_attempt_ms = 0;
        lib.index.put_job(&j)?;
    }
    if !stuck.is_empty() {
        tracing::info!(count = stuck.len(), "resuming uploads interrupted last time");
    }
    Ok(stuck.len())
}

/// Start every job that is ready, up to the parallel limit. Returns how many started.
pub fn tick(queue: &Arc<Queue>, lib: &Arc<AppLibrary>) -> Result<usize> {
    if queue.is_paused() {
        return Ok(0);
    }
    let free = queue.parallel().saturating_sub(queue.running_count());
    if free == 0 {
        return Ok(0);
    }
    let now = now_ms();
    let ready: Vec<Job> = lib.index.jobs_in(&[JobState::Queued])?.into_iter().filter(|j| j.next_attempt_ms <= now).take(free).collect();
    let mut started = 0;
    for job in ready {
        if let Some(stop) = queue.start_running(&job.id) {
            started += 1;
            tokio::spawn(run_job(queue.clone(), lib.clone(), job.id, stop));
        }
    }
    Ok(started)
}

/// Milliseconds until the next backed-off job is due, if any.
pub fn next_due_in(lib: &AppLibrary) -> Option<i64> {
    let now = now_ms();
    lib.index.jobs_in(&[JobState::Queued]).ok()?.iter().map(|j| (j.next_attempt_ms - now).max(0)).min()
}

async fn run_job(queue: Arc<Queue>, lib: Arc<AppLibrary>, id: String, stop: Arc<AtomicBool>) {
    let result = attempt(&queue, &lib, &id, stop).await;
    queue.finish_running(&id);
    let Ok(Some(mut job)) = lib.index.job(&id) else { return };
    match result {
        Ok(Outcome::Finished) => return,
        Ok(Outcome::Stopped(at)) => {
            job.bytes_sent = at;
            // Paused or cancelled by the user: they already set the state.
            if matches!(job.state, JobState::Uploading | JobState::Verifying) {
                job.state = JobState::Queued;
            }
        }
        Err(e) => {
            if matches!(e, Error::Cancelled(_)) || !matches!(job.state, JobState::Uploading | JobState::Verifying) {
                return; // paused or cancelled meanwhile
            }
            job.attempts += 1;
            job.error = Some(e.to_string());
            if e.is_transient() {
                let wait = backoff::delay(job.attempts);
                job.state = JobState::Queued;
                job.next_attempt_ms = now_ms() + wait.as_millis() as i64;
                tracing::warn!(file = %job.name, attempt = job.attempts, %e, ?wait, "upload failed; retrying");
            } else if matches!(e, Error::SignInExpired) {
                job.state = JobState::Queued;
                job.next_attempt_ms = now_ms() + 60_000;
            } else {
                job.state = JobState::Failed;
                tracing::error!(file = %job.name, %e, "upload failed");
            }
        }
    }
    let _ = lib.index.put_job(&job);
    queue.emit(QueueEvent::Changed { job: Box::new(job) });
}

/// Write the runner's copy of a job, unless the user paused or cancelled it
/// meanwhile: their choice wins and this attempt stops.
fn save(queue: &Queue, lib: &AppLibrary, job: &Job) -> Result<()> {
    if let Some(current) = lib.index.job(&job.id)? {
        if matches!(current.state, JobState::Paused | JobState::Cancelled) {
            return Err(Error::Cancelled(format!("{} was {} by you", job.name, current.state.as_str())));
        }
    }
    lib.index.put_job(job)?;
    queue.emit(QueueEvent::Changed { job: Box::new(job.clone()) });
    Ok(())
}

async fn attempt(queue: &Arc<Queue>, lib: &Arc<AppLibrary>, id: &str, stop: Arc<AtomicBool>) -> Result<Outcome> {
    let Some(mut job) = lib.index.job(id)? else { return Ok(Outcome::Finished) };
    if job.state != JobState::Queued {
        return Ok(Outcome::Finished);
    }
    job.state = JobState::Uploading;
    save(queue, lib, &job)?;

    let local_size = std::fs::metadata(&job.src)
        .map(|m| m.len())
        .map_err(|_| Error::NotFound(format!("the staged copy of {} is gone; import it again", job.name)))?;
    if local_size != job.size {
        return Err(Error::Conflict(format!("the staged copy of {} changed size", job.name)));
    }

    let file = match job.drive_file_id.clone() {
        Some(fid) => lib.drive.get_file(&fid).await?,
        None => {
            if let Some(dup) = find_duplicate(lib, &job).await? {
                job.state = JobState::Duplicate;
                job.duplicate_of = Some(dup);
                job.session = None;
                job.finished_at = Some(chrono::Utc::now().to_rfc3339());
                remove_staged(lib, &job.src);
                save(queue, lib, &job)?;
                return Ok(Outcome::Finished);
            }
            match upload(queue, lib, &mut job, stop.clone()).await? {
                Ok(f) => f,
                Err(at) => return Ok(Outcome::Stopped(at)),
            }
        }
    };

    // Verify: Drive's checksum must equal ours. A mismatch is never accepted.
    job.state = JobState::Verifying;
    job.drive_file_id = Some(file.id.clone());
    job.session = None;
    job.bytes_sent = job.size;
    save(queue, lib, &job)?;
    if file.md5.as_deref() != Some(job.md5.as_str()) {
        tracing::error!(file = %job.name, drive = ?file.md5, local = %job.md5, "checksum mismatch after upload; trashing the bad copy");
        if let Err(e) = lib.drive.trash_file(&file.id).await {
            tracing::warn!(%e, "could not trash the mismatched upload");
        }
        job.drive_file_id = None;
        save(queue, lib, &job)?;
        return Err(Error::Checksum(format!("Drive's copy of {} didn't match; uploading again", job.name)));
    }

    lib.index.apply_remote(std::slice::from_ref(&file), &[])?;
    keep_in_cache(lib, &job, &file);
    if let Some(r) = &job.robot {
        lib.index.mark_pulled_verified(r.controller, &r.remote_path)?;
    }
    job.state = JobState::Done;
    job.error = None;
    job.finished_at = Some(chrono::Utc::now().to_rfc3339());
    save(queue, lib, &job)?;
    queue.emit(QueueEvent::Verified { job_id: job.id.clone(), drive_file_id: file.id.clone() });
    tracing::info!(file = %job.name, "stored in Drive and verified");
    Ok(Outcome::Finished)
}

/// Is this exact file (same md5) already in the logs folder? Checks the
/// catalog, then asks Drive, since another PC may have uploaded it since the
/// last poll.
async fn find_duplicate(lib: &AppLibrary, job: &Job) -> Result<Option<String>> {
    if let Some(row) = lib.index.log_with_md5(&job.md5)? {
        return Ok(Some(row.id));
    }
    let known = lib.index.known_ids()?;
    let found = lib.drive.find_by_property(lib.scope.as_deref(), props::MD5, &job.md5).await?;
    let in_tree = |f: &RemoteFile| f.parent.as_deref().is_some_and(|p| p == lib.root_id || known.contains(p));
    // Our own crashed attempt is not a duplicate; it is picked up by the job key.
    match found.into_iter().find(|f| in_tree(f) && f.prop(props::JOB) != Some(job.id.as_str())) {
        Some(f) => {
            lib.index.apply_remote(std::slice::from_ref(&f), &[])?;
            Ok(Some(f.id))
        }
        None => Ok(None),
    }
}

/// Send the bytes. Returns the created file, or `Err(offset)` if stopped.
async fn upload(
    queue: &Arc<Queue>,
    lib: &AppLibrary,
    job: &mut Job,
    stop: Arc<AtomicBool>,
) -> Result<std::result::Result<RemoteFile, u64>> {
    let size = job.size;
    let mut offset = 0;
    if let Some(s) = job.session.clone() {
        match lib.drive.query_upload(&s, size).await? {
            UploadStatus::Done(f) => return Ok(Ok(*f)),
            UploadStatus::Partial(at) => offset = at,
            UploadStatus::Expired => job.session = None,
        }
    }
    if job.session.is_none() && job.attempts > 0 {
        // A previous attempt may have finished on Drive's side with the answer
        // lost (crash, dropped wifi). Its job key finds it, so no duplicate is made.
        let mine = lib.drive.find_by_property(lib.scope.as_deref(), props::JOB, &job.id).await?;
        if let Some(f) = mine.into_iter().next() {
            return Ok(Ok(f));
        }
    }
    let ctl = UploadCtl {
        on_progress: Some(progress_reporter(queue.clone(), job.id.clone(), size)),
        throttle: Some(queue.throttle.clone()),
        stop,
    };
    for _ in 0..3 {
        let session = match job.session.clone() {
            Some(s) => s,
            None => {
                read_inside(job).await;
                let parent = lib.year_folder(&job.year()).await?;
                let mut meta = job.meta.clone();
                meta.uploader_email = Some(lib.me.email.clone());
                meta.uploader_name = Some(lib.me.name.clone());
                job.meta = meta.clone();
                let new = NewFile {
                    parent_id: parent,
                    name: job.name.clone(),
                    app_properties: meta.to_properties(&job.md5, &job.id),
                    description: Some(meta.notes.clone()).filter(|n| !n.is_empty()),
                };
                let s = lib.drive.begin_upload(&new, size).await?;
                job.session = Some(s.clone());
                job.bytes_sent = 0;
                offset = 0;
                // Saved before any bytes go out, so a crash resumes this session.
                save(queue, lib, job)?;
                s
            }
        };
        match lib.drive.upload_from(&session, &job.src, size, offset, &ctl).await {
            Ok(UploadStatus::Done(f)) => return Ok(Ok(*f)),
            Ok(UploadStatus::Partial(at)) if ctl.stopped() => return Ok(Err(at)),
            Ok(UploadStatus::Partial(at)) => offset = at,
            Ok(UploadStatus::Expired) => {
                tracing::warn!(file = %job.name, "upload session expired; starting over");
                job.session = None;
            }
            Err(e) => {
                // Remember where the server is so the retry continues from there.
                if let Ok(UploadStatus::Partial(at)) = lib.drive.query_upload(&session, size).await {
                    job.bytes_sent = at;
                    let _ = save(queue, lib, job);
                }
                return Err(e);
            }
        }
    }
    Err(Error::Network("the upload kept restarting".into()))
}

/// Read the Driver Station mode times and the serial number out of the staged log,
/// so they go to Drive with it. A log that can't be read still uploads without them.
async fn read_inside(job: &mut Job) {
    if job.meta.modes.is_some() {
        return;
    }
    let src = job.src.clone();
    match tokio::task::spawn_blocking(move || crate::wpilog::analyze(&src)).await {
        Ok(Ok(a)) => {
            job.meta.modes = Some(a.modes);
            if job.meta.serial.is_none() {
                job.meta.serial = a.serial;
            }
        }
        Ok(Err(e)) => tracing::warn!(file = %job.name, %e, "could not read the log's driver station data"),
        Err(e) => tracing::warn!(file = %job.name, %e, "reading the log's driver station data failed"),
    }
}

fn progress_reporter(queue: Arc<Queue>, job_id: String, size: u64) -> Arc<dyn Fn(u64) + Send + Sync> {
    struct S {
        last_emit: Option<Instant>,
        last_bytes: u64,
        last_at: Instant,
        rate: f64,
    }
    let state = Mutex::new(S { last_emit: None, last_bytes: 0, last_at: Instant::now(), rate: 0.0 });
    Arc::new(move |bytes| {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let dt = now.duration_since(s.last_at).as_secs_f64();
        if dt > 0.05 && bytes >= s.last_bytes {
            let inst = (bytes - s.last_bytes) as f64 / dt;
            s.rate = if s.rate == 0.0 { inst } else { 0.7 * s.rate + 0.3 * inst };
            s.last_bytes = bytes;
            s.last_at = now;
        }
        if bytes < size && s.last_emit.is_some_and(|t| now.duration_since(t) < PROGRESS_EVERY) {
            return;
        }
        s.last_emit = Some(now);
        queue.emit(QueueEvent::Progress { job_id: job_id.clone(), bytes_sent: bytes, size, bytes_per_sec: s.rate });
    })
}

/// The staged copy is exactly what is in Drive now, so keep it as the cached
/// download: Open works at once, with no download.
fn keep_in_cache(lib: &AppLibrary, job: &Job, file: &RemoteFile) {
    let dest: PathBuf = crate::download::cache_path(&lib.cache_dir(), &file.id, &file.name);
    if let Some(dir) = dest.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::rename(&job.src, &dest).is_err() && std::fs::copy(&job.src, &dest).is_ok() {
        remove_staged(lib, &job.src);
    }
}
