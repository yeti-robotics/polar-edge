//! Commands for what is read from inside the logs: scanning logs already in Drive
//! for their Driver Station mode times and serial numbers, and the team's robot
//! names (serial number to robot).

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use super::AppState;
use crate::error::{Error, Result};
use crate::robotmap::{RobotEntry, RobotMap};
use crate::sync::{ScanStatus, UnreadCounts};

/// Robot names change rarely, so the list screens reuse what they read for a minute.
const MAP_FRESH: Duration = Duration::from_secs(60);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanInfo {
    #[serde(flatten)]
    pub status: ScanStatus,
    /// What a scan started now would read.
    pub unread: UnreadCounts,
}

fn status_of(state: &AppState) -> ScanStatus {
    state.scan.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[tauri::command]
pub async fn scan_status(state: State<'_, AppState>) -> Result<ScanInfo> {
    let unread = match state.library.read().await.clone() {
        Some(lib) => lib.unread_counts()?,
        None => UnreadCounts::default(),
    };
    Ok(ScanInfo { status: status_of(&state), unread })
}

/// Read every log in Drive that hasn't been read, in the background. Progress
/// arrives as `scan-state` events; the list refreshes as logs are read.
#[tauri::command]
pub async fn start_scan(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    let lib = state.library().await?;
    {
        let mut s = state.scan.lock().unwrap_or_else(|e| e.into_inner());
        if s.running {
            return Ok(());
        }
        *s = ScanStatus { running: true, ..Default::default() };
    }
    state.scan_stop.store(false, Ordering::Relaxed);
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let report = |st: ScanStatus| {
            let (finished, every_tenth) = (!st.running, st.done + st.failed > 0 && (st.done + st.failed).is_multiple_of(10));
            *state.scan.lock().unwrap_or_else(|e| e.into_inner()) = st.clone();
            let _ = app.emit("scan-state", &st);
            if finished || every_tenth {
                let _ = app.emit("catalog-changed", ());
            }
        };
        let r = lib.scan_logs(&state.scan_stop, &report).await;
        // An expired sign-in sends the person back to sign in; say why the scan stopped.
        if let Err(e) = state.check_expired(&app, r).await {
            let snapshot = {
                let mut s = state.scan.lock().unwrap_or_else(|e| e.into_inner());
                s.running = false;
                s.current = None;
                s.last_error = Some(e.to_string());
                s.clone()
            };
            let _ = app.emit("scan-state", &snapshot);
        }
    });
    Ok(())
}

/// Stop after the logs being read right now.
#[tauri::command]
pub fn stop_scan(state: State<'_, AppState>) {
    state.scan_stop.store(true, Ordering::Relaxed);
}

/// The team's robot names. Cached for a minute unless `refresh` is set.
#[tauri::command]
pub async fn get_robot_map(app: AppHandle, state: State<'_, AppState>, refresh: Option<bool>) -> Result<RobotMap> {
    let lib = state.library().await?;
    if !refresh.unwrap_or(false) {
        if let Some((root, at, map)) = &*state.robot_map.lock().unwrap_or_else(|e| e.into_inner()) {
            if *root == lib.root_id && at.elapsed() < MAP_FRESH {
                return Ok(map.clone());
            }
        }
    }
    let r = lib.load_robot_map().await;
    let map = state.check_expired(&app, r).await?;
    *state.robot_map.lock().unwrap_or_else(|e| e.into_inner()) = Some((lib.root_id.clone(), Instant::now(), map.clone()));
    Ok(map)
}

/// Replace the team's robot names with what Settings sends.
#[tauri::command]
pub async fn save_robot_map(app: AppHandle, state: State<'_, AppState>, robots: Vec<RobotEntry>) -> Result<RobotMap> {
    let map = RobotMap::from_form(&robots).map_err(Error::Config)?;
    let lib = state.library().await?;
    let r = lib.save_robot_map(&map).await;
    state.check_expired(&app, r).await?;
    *state.robot_map.lock().unwrap_or_else(|e| e.into_inner()) = Some((lib.root_id.clone(), Instant::now(), map.clone()));
    let _ = app.emit("robots-changed", ());
    Ok(map)
}
