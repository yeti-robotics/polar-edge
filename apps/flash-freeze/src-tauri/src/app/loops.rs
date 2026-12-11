//! Background loops: the change-feed poller, the upload queue, the robot
//! watcher, and the Driver Station folder watcher. None of them block the UI;
//! they tell it what changed through events.

use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use super::AppState;
use crate::error::Error;
use crate::queue::runner;
use crate::robot::pull::{PullOptions, Status};
use crate::robot::{effective_profile, LogSource, RobotEnv};

/// How often the catalog asks Drive what changed.
pub const POLL: Duration = Duration::from_secs(10);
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

/// The longest the catalog poller waits between tries while Drive is unreachable.
const POLL_OFFLINE_MAX: Duration = Duration::from_secs(120);

/// How long to wait before the next catalog poll. A network failure doubles the
/// wait (up to `POLL_OFFLINE_MAX`) so a PC with no internet, like one on the
/// robot's network in the pits, isn't retrying Drive every few seconds; anything
/// else goes back to the normal rhythm.
fn next_poll_wait(current: Duration, network_down: bool) -> Duration {
    if network_down {
        (current * 2).min(POLL_OFFLINE_MAX)
    } else {
        POLL
    }
}

/// A quick check that Google can be reached at all, so an offline poll costs one
/// short connect instead of Drive's full retry sequence.
async fn drive_reachable() -> bool {
    let connect = tokio::net::TcpStream::connect(("www.googleapis.com", 443));
    matches!(tokio::time::timeout(Duration::from_secs(3), connect).await, Ok(Ok(_)))
}

fn spawn_catalog_poller(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut wait = POLL;
        let mut offline = false;
        loop {
            let state = app.state::<AppState>();
            if state.library.read().await.is_some() {
                if offline && !drive_reachable().await {
                    wait = next_poll_wait(wait, true);
                } else {
                    match state.refresh_catalog(&app).await {
                        Ok(_) => {
                            offline = false;
                            wait = POLL;
                        }
                        Err(Error::SignInExpired) => {
                            state.expire_sign_in(&app).await;
                            offline = false;
                            wait = POLL;
                        }
                        Err(e) => {
                            offline = matches!(e, Error::Network(_));
                            wait = next_poll_wait(wait, offline);
                            tracing::warn!(%e, retry_in_secs = wait.as_secs(), "catalog refresh failed");
                        }
                    }
                }
            }
            tokio::time::sleep(wait).await;
        }
    });
}

fn spawn_queue(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        loop {
            if let Some(lib) = state.library.read().await.clone() {
                if let Err(e) = runner::tick(&state.queue, &lib) {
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
    // Uploads verify after the pull that queued them, so cleanup has to happen on
    // later looks at the robot too, not only at the end of the pull.
    if cfg.free_robot_space {
        match crate::robot::pull::free_space(&conn, &lib).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(freed = n, "freed robot space after uploads verified"),
            Err(e) => tracing::warn!(%e, "could not free robot space"),
        }
    }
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

    #[test]
    fn the_poll_backs_off_while_offline_and_recovers_at_once() {
        let mut wait = POLL;
        let mut seen = Vec::new();
        for _ in 0..6 {
            wait = next_poll_wait(wait, true);
            seen.push(wait.as_secs());
        }
        assert_eq!(seen, [20, 40, 80, 120, 120, 120], "doubles, then holds at the cap");
        assert_eq!(next_poll_wait(wait, false), POLL, "back to normal once Drive answers");
    }
}
