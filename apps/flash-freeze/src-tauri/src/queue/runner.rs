//! Runs queued jobs, a few at a time. `tick` starts whatever is ready; the app
//! calls it whenever the queue wakes (new job, job finished, setting changed)
//! and once a second for backoff timers.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{backoff, now_ms, Job, JobState, Queue, QueueEvent};
use crate::error::{Error, Result};
use crate::sync::Library;

pub type AppLibrary = Library;

const PROGRESS_EVERY: Duration = Duration::from_millis(200);

enum Outcome {
    Finished,
    Stopped(u64),
}

/// After a crash or restart, jobs caught mid-upload go back to the queue.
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
    job.bytes_sent = 0;
    job.state = JobState::Uploading;
    save(queue, lib, &job)?;

    let local_size = std::fs::metadata(&job.src)
        .map(|m| m.len())
        .map_err(|_| Error::NotFound(format!("the staged copy of {} is gone; import it again", job.name)))?;
    if local_size != job.size {
        return Err(Error::Conflict(format!("the staged copy of {} changed size", job.name)));
    }

    use crate::sync::{sha256_file, Manifest};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let year = job.year();
    let dir = lib.log_dir(&year, &job.sha256)?;
    let name = crate::download::safe_name(&job.name);
    let dest = dir.join(&name);
    let tmp = tempfile::NamedTempFile::new_in(&dir)?;
    let mut out = tokio::fs::File::from_std(tmp.reopen()?);
    let mut src = tokio::fs::File::open(&job.src).await?;
    let mut buf = vec![0; 65536];
    let mut sent = 0;
    let progress = progress_reporter(queue.clone(), job.id.clone(), job.size);
    loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(Outcome::Stopped(sent));
        }
        let n = src.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        queue.throttle.take(n).await;
        out.write_all(&buf[..n]).await?;
        sent += n as u64;
        progress(sent);
    }
    out.flush().await?;
    out.sync_all().await?;
    drop(out);
    job.state = JobState::Verifying;
    job.bytes_sent = sent;
    save(queue, lib, &job)?;
    let expected = job.sha256.clone();
    let verify = dest.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        if sha256_file(tmp.path())? != expected {
            return Err(Error::Checksum("Staging or workspace data changed".into()));
        }
        if verify.is_symlink() {
            return Err(Error::Conflict("Refusing a linked log destination".into()));
        }
        match tmp.persist_noclobber(&verify) {
            Ok(_) => {}
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.error.into()),
        }
        if sha256_file(&verify)? != expected {
            return Err(Error::Conflict(format!("Damaged workspace copy at {}. Staging retained.", verify.display())));
        }
        Ok(())
    })
    .await
    .map_err(|e| Error::Io(std::io::Error::other(e)))??;
    read_inside(&mut job).await;
    job.meta.uploader_name.get_or_insert_with(|| lib.author.clone());
    let manifest = Manifest {
        schema: 1,
        id: job.sha256.clone(),
        path: format!("{year}/{}/{name}", job.sha256),
        name: job.name.clone(),
        size: job.size,
        created_time: job.created_at.clone(),
        meta: job.meta.clone(),
        revisions: Default::default(),
    };
    let publisher = lib.clone();
    tokio::task::spawn_blocking(move || publisher.publish_manifest(manifest)).await.map_err(|e| Error::Io(std::io::Error::other(e)))??;
    if let Some(r) = &job.robot {
        lib.index.mark_pulled_verified(r.controller, &r.remote_path)?;
    }
    job.log_id = Some(job.sha256.clone());
    job.state = JobState::Done;
    job.error = None;
    job.finished_at = Some(chrono::Utc::now().to_rfc3339());
    save(queue, lib, &job)?;
    queue.emit(QueueEvent::Verified { job_id: job.id, log_id: job.sha256 });
    Ok(Outcome::Finished)
}

/// Read the Driver Station mode times and the serial number out of the staged log,
/// so they go to workspace with it. A log that can't be read still uploads without them.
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
