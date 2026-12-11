//! Queue commands, and importing from folders, USB drives, the Driver Station
//! folder, and drag and drop.

use std::path::PathBuf;

use tauri::State;

use super::AppState;
use crate::error::{Error, Result};
use crate::logmeta::Source;
use crate::queue::Job;
use crate::sources::{self, ImportReport, UsbVolume};

#[tauri::command]
pub async fn list_jobs(state: State<'_, AppState>) -> Result<Vec<Job>> {
    let Some(lib) = state.library.read().await.clone() else { return Ok(vec![]) };
    let mut jobs = lib.index.jobs()?;
    jobs.reverse(); // newest first
    Ok(jobs)
}

#[tauri::command]
pub fn pause_all(state: State<'_, AppState>) {
    state.queue.pause_all();
}

#[tauri::command]
pub fn resume_all(state: State<'_, AppState>) {
    state.queue.resume_all();
}

#[tauri::command]
pub async fn pause_job(state: State<'_, AppState>, id: String) -> Result<Job> {
    state.queue.pause_job(&*state.library().await?, &id)
}

#[tauri::command]
pub async fn resume_job(state: State<'_, AppState>, id: String) -> Result<Job> {
    state.queue.resume_job(&*state.library().await?, &id)
}

#[tauri::command]
pub async fn cancel_job(state: State<'_, AppState>, id: String) -> Result<Job> {
    state.queue.cancel_job(&*state.library().await?, &id)
}

#[tauri::command]
pub async fn clear_finished(state: State<'_, AppState>) -> Result<usize> {
    state.library().await?.index.clear_finished_jobs()
}

/// Upload limit in KB/s (0 = no limit). Takes effect at once and is saved.
#[tauri::command]
pub async fn set_bandwidth(state: State<'_, AppState>, kbps: u32) -> Result<()> {
    state.queue.throttle.set_rate(kbps as u64 * 1000);
    let mut cfg = state.config.write().await;
    cfg.bandwidth_limit_kbps = kbps;
    cfg.save(&state.config_path)
}

#[tauri::command]
pub async fn set_parallel(state: State<'_, AppState>, n: u8) -> Result<()> {
    if !(1..=8).contains(&n) {
        return Err(Error::Config("parallel uploads can be 1 to 8".into()));
    }
    state.queue.set_parallel(n as usize);
    let mut cfg = state.config.write().await;
    cfg.parallel_uploads = n;
    cfg.save(&state.config_path)
}

/// Import files or folders. `source` is usb, folder, driver_station or manual (drag and drop).
#[tauri::command]
pub async fn import_paths(state: State<'_, AppState>, paths: Vec<PathBuf>, source: Source) -> Result<ImportReport> {
    if paths.iter().any(|p| !p.is_absolute()) {
        return Err(Error::Config("use full paths".into()));
    }
    let lib = state.library().await?;
    let skip_temp = state.config.read().await.skip_temp;
    let queue = state.queue.clone();
    // Hashing and copying are disk work: keep them off the async workers.
    tauri::async_runtime::spawn_blocking(move || sources::import(&lib, &queue, &paths, source, skip_temp))
        .await
        .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?
}

#[tauri::command]
pub async fn usb_volumes() -> Vec<UsbVolume> {
    tauri::async_runtime::spawn_blocking(sources::usb_volumes).await.unwrap_or_default()
}

/// Driver Station log folders on this computer (empty when there is no Driver Station).
#[tauri::command]
pub fn ds_folders() -> Vec<PathBuf> {
    sources::watcher::ds_folders()
}
