//! Background loops: the workspace watcher, the upload queue, the robot
//! watcher, and the Driver Station folder watcher. None of them block the UI;
//! they tell it what changed through events.

use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use super::AppState;
use crate::queue::runner;
use crate::robot::pull::{PullOptions, Status};
use crate::robot::{effective_profile, LogSource, RobotEnv};

/// How often the robot watcher looks for the robot.
const ROBOT_PROBE: Duration = Duration::from_secs(4);
/// How often a connected robot is re-listed.
const ROBOT_RESCAN: Duration = Duration::from_secs(20);
const DS_POLL: Duration = Duration::from_secs(10);

pub fn spawn_all(app: AppHandle) {
    spawn_catalog_poller(app.clone());
    spawn_queue(app.clone());
    spawn_robot_watch(app.clone());
    spawn_ds_watch(app);
}

fn watch_records(root: &std::path::Path, signal: std::sync::Arc<tokio::sync::Notify>) -> notify::Result<notify::RecommendedWatcher> {
    use notify::{RecursiveMode, Watcher};
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        if result.is_ok_and(|e| !e.kind.is_access() && e.paths.iter().any(|p| p.extension().is_some_and(|ext| ext == "json"))) {
            signal.notify_one();
        }
    })?;
    watcher.watch(&root.join(".flash-freeze/records"), RecursiveMode::NonRecursive)?;
    Ok(watcher)
}

fn spawn_catalog_poller(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        loop {
            let current = state.library.read().await.clone();
            let Some(lib) = current else {
                state.workspace_wake.notified().await;
                continue;
            };
            let signal = std::sync::Arc::new(tokio::sync::Notify::new());
            let mut watcher = None;
            loop {
                // Some network mounts have no watcher support. Periodic scans
                // work independently and reattach after a disconnect.
                if watcher.is_none() {
                    watcher = watch_records(&lib.root, signal.clone()).ok();
                }
                if state.refresh_catalog(&app).await.is_err() {
                    watcher = None;
                }
                let seconds = state.config.read().await.reconcile_seconds.clamp(2, 3600);
                tokio::select! {
                    _=state.workspace_wake.notified()=>break,
                    _=lib.wake.notified()=>{},
                    _=signal.notified()=>tokio::time::sleep(Duration::from_millis(350)).await,
                    _=tokio::time::sleep(Duration::from_secs(seconds))=>{}
                }
            }
        }
    });
}

fn spawn_queue(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        loop {
            if let Some(lib) = state.library.read().await.as_ref() {
                if let Err(e) = runner::tick(&state.queue, lib) {
                    tracing::warn!(%e, "queue tick failed");
                }
            }
            tokio::select! {
                _ = state.queue.wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    });
}

/// Scan the robot and update the status bar. Returns the number of new logs.
pub async fn scan_now(app: &AppHandle) -> crate::error::Result<usize> {
    let state = app.state::<AppState>();
    let lib = state.library().await?;
    let cfg = state.config.read().await.clone();
    let profile = effective_profile(cfg.controller, cfg.team_number, cfg.profile_override(cfg.controller));
    let env = state.robots.read().await.clone();
    let _g = state.robot_lock.lock().await;
    let conn = env.connect(&profile).await?;
    let settle = if matches!(env, RobotEnv::Fake(_)) { Duration::ZERO } else { Duration::from_secs(2) };
    let logs = crate::robot::pull::scan(&conn, &lib, &PullOptions { skip_temp: cfg.skip_temp, settle }).await?;
    let new = logs.iter().filter(|l| l.status == Status::New).count();
    let total = logs.len();
    let address = conn.address().to_string();
    state.set_robot_files(logs);
    state.set_robot_status(app, |s| {
        s.controller = cfg.controller;
        s.state = "found".into();
        s.address = Some(address);
        s.new_count = Some(new);
        s.total = Some(total);
        s.message = None;
    });
    let _ = app.emit("robot-files", ());
    Ok(new)
}

fn spawn_robot_watch(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut last_scan: Option<std::time::Instant> = None;
        let mut was_found = false;
        let mut last_controller = None;
        loop {
            let state = app.state::<AppState>();
            let cfg = state.config.read().await.clone();
            if last_controller != Some(cfg.controller) {
                last_controller = Some(cfg.controller);
                was_found = false;
                last_scan = None;
            }
            let has_library = state.library.read().await.is_some();
            let pulling = state.robot.lock().unwrap_or_else(|e| e.into_inner()).pulling;
            if has_library && !pulling {
                let profile = effective_profile(cfg.controller, cfg.team_number, cfg.profile_override(cfg.controller));
                let env = state.robots.read().await.clone();
                match env.find(&profile).await {
                    Some(addr) => {
                        let due = !was_found || last_scan.is_none_or(|t| t.elapsed() >= ROBOT_RESCAN);
                        if !was_found {
                            tracing::info!(address = %addr, controller = cfg.controller.as_str(), "robot found");
                            state.set_robot_status(&app, |s| {
                                s.controller = cfg.controller;
                                s.state = "found".into();
                                s.address = Some(addr.clone());
                                s.message = None;
                            });
                        }
                        was_found = true;
                        if due {
                            last_scan = Some(std::time::Instant::now());
                            match scan_now(&app).await {
                                Ok(new) if new > 0 && cfg.auto_pull => {
                                    if let Err(e) = super::robot_ops::start_pull(app.clone(), None).await {
                                        tracing::warn!(%e, "auto pull failed to start");
                                    }
                                }
                                Ok(_) => {}
                                Err(e) => state.set_robot_status(&app, |s| {
                                    s.state = "error".into();
                                    s.message = Some(e.to_string());
                                }),
                            }
                        }
                    }
                    None => {
                        if was_found || state.robot.lock().unwrap_or_else(|e| e.into_inner()).state != "none" {
                            state.set_robot_files(Vec::new());
                            state.set_robot_status(&app, |s| {
                                s.controller = cfg.controller;
                                s.state = "none".into();
                                s.address = None;
                                s.new_count = None;
                                s.total = None;
                                s.message = None;
                            });
                            let _ = app.emit("robot-files", ());
                        }
                        was_found = false;
                    }
                }
            }
            tokio::select! {
                _ = state.robot_wake.notified() => { was_found = false; }
                _ = tokio::time::sleep(ROBOT_PROBE) => {}
            }
        }
    });
}

fn spawn_ds_watch(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            let state = app.state::<AppState>();
            let enabled = state.config.read().await.watch_driver_station && state.library.read().await.is_some();
            let folders = crate::sources::watcher::ds_folders();
            if enabled && !folders.is_empty() {
                let listing = crate::sources::watcher::list(&folders);
                let ready = state.ds.lock().unwrap_or_else(|e| e.into_inner()).poll(&listing);
                if !ready.is_empty() {
                    let _ = app.emit("ds-offer", &ready);
                }
            }
            tokio::time::sleep(DS_POLL).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn native_watcher_notices_a_published_record() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = crate::sync::tests::library(tmp.path(), "pc");
        let signal = std::sync::Arc::new(tokio::sync::Notify::new());
        let _watcher = watch_records(&lib.root, signal.clone()).unwrap();
        lib.import_robots(&crate::robotmap::RobotMap::parse("ABC = Ice")).unwrap();
        tokio::time::timeout(Duration::from_secs(8), signal.notified()).await.unwrap();
    }
}
