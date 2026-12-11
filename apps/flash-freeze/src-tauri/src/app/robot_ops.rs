//! Robot commands: the control system toggle, scanning, and pulling.

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use super::{AppState, RobotStatus};
use crate::error::{Error, Result};
use crate::logmeta::Controller;
use crate::robot::pull::{self, RobotLog};
use crate::robot::{effective_profile, Profile};

#[tauri::command]
pub fn robot_status(state: State<'_, AppState>) -> RobotStatus {
    state.robot.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The profile in use (defaults plus Settings overrides), for the Robot view
/// and Settings. The password is never sent to the window.
#[tauri::command]
pub async fn robot_profile(state: State<'_, AppState>, controller: Option<Controller>) -> Result<Profile> {
    let cfg = state.config.read().await.clone();
    let c = controller.unwrap_or(cfg.controller);
    let mut p = effective_profile(c, cfg.team_number, cfg.profile_override(c));
    p.password = if p.password.is_empty() { String::new() } else { "set".into() };
    Ok(p)
}

/// Flip the control system toggle.
#[tauri::command]
pub async fn set_controller(app: AppHandle, state: State<'_, AppState>, controller: Controller) -> Result<RobotStatus> {
    if controller == Controller::Unknown {
        return Err(Error::Config("pick roboRIO or Systemcore".into()));
    }
    {
        let mut cfg = state.config.write().await;
        cfg.controller = controller;
        cfg.save(&state.config_path)?;
    }
    state.set_robot_files(Vec::new());
    state.set_robot_status(&app, |s| {
        *s = RobotStatus { controller, state: "searching".into(), ..Default::default() };
    });
    let _ = app.emit("robot-files", ());
    state.robot_wake.notify_one();
    tracing::info!(controller = controller.as_str(), "control system changed");
    Ok(state.robot.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

/// List the robot's logs now. Returns the last listing if a pull is running.
#[tauri::command]
pub async fn scan_robot(app: AppHandle, state: State<'_, AppState>, refresh: bool) -> Result<Vec<RobotLog>> {
    let pulling = state.robot.lock().unwrap_or_else(|e| e.into_inner()).pulling;
    if refresh && !pulling {
        if let Err(e) = super::loops::scan_now(&app).await {
            state.set_robot_status(&app, |s| {
                s.state = if matches!(e, Error::Robot(_)) { "none".into() } else { "error".into() };
                s.message = Some(e.to_string());
            });
            return Err(e);
        }
    }
    Ok(state.robot_files.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PullProgress {
    name: String,
    bytes: u64,
    size: u64,
    index: usize,
    total: usize,
}

/// Pull logs: the given paths, or every new one. Runs in the background and
/// reports through `pull-progress`, `pull-done` and `pull-error` events.
#[tauri::command]
pub async fn pull_robot(app: AppHandle, paths: Option<Vec<String>>) -> Result<()> {
    start_pull(app, paths).await
}

pub async fn start_pull(app: AppHandle, paths: Option<Vec<String>>) -> Result<()> {
    let state = app.state::<AppState>();
    {
        let mut s = state.robot.lock().unwrap_or_else(|e| e.into_inner());
        if s.pulling {
            return Err(Error::Conflict("a pull is already running".into()));
        }
        s.pulling = true;
    }
    let _ = app.emit("robot-status", state.robot.lock().unwrap_or_else(|e| e.into_inner()).clone());
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let result = run_pull(&app, paths).await;
        state.set_robot_status(&app, |s| s.pulling = false);
        match result {
            Ok(report) => {
                tracing::info!(copied = report.copied, queued = report.queued, duplicates = report.duplicates, "pull finished");
                let _ = app.emit("pull-done", &report);
            }
            Err(e) => {
                tracing::warn!(%e, "pull failed");
                let _ = app.emit("pull-error", e.to_string());
            }
        }
        let _ = super::loops::scan_now(&app).await;
    });
    Ok(())
}

async fn run_pull(app: &AppHandle, paths: Option<Vec<String>>) -> Result<pull::PullReport> {
    let state = app.state::<AppState>();
    let lib = state.library().await?;
    let cfg = state.config.read().await.clone();
    let profile = effective_profile(cfg.controller, cfg.team_number, cfg.profile_override(cfg.controller));
    let env = state.robots.read().await.clone();
    let _g = state.robot_lock.lock().await;
    let conn = env.connect(&profile).await?;
    let chosen = match paths {
        Some(p) => p,
        None => {
            let opts = pull::PullOptions {
                skip_temp: cfg.skip_temp,
                settle: if matches!(env, crate::robot::RobotEnv::Fake(_)) {
                    std::time::Duration::ZERO
                } else {
                    std::time::Duration::from_secs(2)
                },
            };
            pull::scan(&conn, &lib, &opts).await?.into_iter().filter(|l| l.selected).map(|l| l.file.path).collect()
        }
    };
    let total = chosen.len();
    let names: Vec<String> = chosen.clone();
    let progress_app = app.clone();
    let on_file = move |name: &str, bytes: u64, size: u64| {
        let index = names.iter().position(|p| p.ends_with(name)).unwrap_or(0);
        let _ = progress_app.emit("pull-progress", PullProgress { name: name.to_string(), bytes, size, index, total });
    };
    let mut report = pull::pull(&conn, &lib, &state.queue, &chosen, &on_file).await?;
    if cfg.free_robot_space {
        report.freed = pull::free_space(&conn, &lib).await?;
    }
    Ok(report)
}
