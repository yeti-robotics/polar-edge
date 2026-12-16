//! Tauri commands: the UI's API. Inputs from the UI are validated here.

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;

use super::config::AppConfig;
use super::{AppState, RobotStatus, SyncStatus};
use crate::error::{Error, Result};
use crate::index::{Facets, LogFilter, LogRow, QueryResult};
use crate::queue::JobState;
use crate::sync::{MetaEdit, TagSummary};

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct QueueSummary {
    pub waiting: usize,
    pub active: usize,
    pub failed: usize,
    pub paused: bool,
    pub bytes_left: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub version: &'static str,
    pub pending: u64,
    pub display_name: String,
    pub restoring: bool,
    pub demo: bool,
    pub library_open: bool,
    pub folder_id: Option<String>,
    pub folder_name: Option<String>,
    /// Where the open library keeps pulled logs waiting for upload, and downloaded
    /// logs. These are the real folders in use, not the Settings overrides.
    pub staging_dir: Option<String>,
    pub cache_dir: Option<String>,
    pub log_count: u64,
    pub team_number: u32,
    pub controller: crate::logmeta::Controller,
    pub first_run_done: bool,
    pub theme: String,
    pub sync: SyncStatus,
    pub robot: RobotStatus,
    pub queue: QueueSummary,
}

#[tauri::command]
pub async fn get_status(state: State<'_, AppState>) -> Result<Status> {
    let cfg = state.config.read().await.clone();
    let lib = state.library.read().await.clone();
    let mut queue = QueueSummary { paused: state.queue.is_paused(), ..Default::default() };
    if let Some(l) = &lib {
        for j in l.index.jobs()? {
            match j.state {
                JobState::Queued | JobState::Paused => {
                    queue.waiting += 1;
                    queue.bytes_left += j.size.saturating_sub(j.bytes_sent);
                }
                JobState::Uploading | JobState::Verifying => {
                    queue.active += 1;
                    queue.bytes_left += j.size.saturating_sub(j.bytes_sent);
                }
                JobState::Failed => queue.failed += 1,
                _ => {}
            }
        }
    }
    Ok(Status {
        version: env!("CARGO_PKG_VERSION"),
        pending: lib.as_ref().map(|l| l.pending()).transpose()?.unwrap_or_default(),
        display_name: cfg.display_name,
        restoring: state.restoring.load(std::sync::atomic::Ordering::Relaxed),
        demo: state.is_demo(),
        library_open: lib.is_some(),
        folder_id: lib.as_ref().map(|l| l.root_id.clone()),
        folder_name: lib.as_ref().map(|l| l.root_name.clone()),
        staging_dir: lib.as_ref().map(|l| l.staging_dir().display().to_string()),
        cache_dir: lib.as_ref().map(|l| l.cache_dir().display().to_string()),
        log_count: match &lib {
            Some(l) => l.index.log_count()?,
            None => 0,
        },
        team_number: cfg.team_number,
        controller: cfg.controller,
        first_run_done: cfg.first_run_done || state.is_demo(),
        theme: cfg.theme.clone(),
        sync: state.sync.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        robot: state.robot.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        queue,
    })
}

/// The UI calls this once it has rendered; the start-up smoke test waits for it.
#[tauri::command]
pub fn frontend_ready(app: AppHandle) -> bool {
    super::smoke::mark_ui_ready(&app)
}

/// The UI's smoke-test driver reports what it clicked through (smoke mode only).
#[tauri::command]
pub fn smoke_report(app: AppHandle, steps: Vec<super::smoke::UiStep>) {
    super::smoke::set_ui_steps(&app, steps);
}

#[tauri::command]
pub async fn get_config(state: State<'_, AppState>) -> Result<AppConfig> {
    let mut cfg = state.config.read().await.clone();
    // Robot passwords stay in Rust; the form shows whether one is set.
    for ov in [&mut cfg.roborio, &mut cfg.systemcore] {
        if ov.password.is_some() {
            ov.password = Some("\u{0}set".into());
        }
    }
    Ok(cfg)
}

#[tauri::command]
pub async fn save_config(app: AppHandle, state: State<'_, AppState>, config: AppConfig) -> Result<()> {
    let mut config = config;
    let old = state.config.read().await.clone();
    // Keep passwords the form didn't change.
    for (new, prev) in [(&mut config.roborio, &old.roborio), (&mut config.systemcore, &old.systemcore)] {
        if new.password.as_deref() == Some("\u{0}set") {
            new.password = prev.password.clone();
        }
    }
    config.workspace = old.workspace;
    config.workspace_id = old.workspace_id;
    config.device_id = old.device_id;
    config.display_name = old.display_name;
    config.validate().map_err(Error::Config)?;
    config.save(&state.config_path)?;
    state.queue.throttle.set_rate(config.bandwidth_limit_kbps as u64 * 1000);
    state.queue.set_parallel(config.parallel_uploads as usize);
    let controller_changed = config.controller != old.controller || config.team_number != old.team_number;
    *state.config.write().await = config;
    state.workspace_wake.notify_one();
    if controller_changed {
        state.robot_wake.notify_one();
    }
    let _ = app.emit("status-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn finish_first_run(
    app: AppHandle,
    state: State<'_, AppState>,
    team_number: u32,
    controller: crate::logmeta::Controller,
) -> Result<()> {
    {
        let mut cfg = state.config.write().await;
        cfg.team_number = team_number;
        cfg.controller = controller;
        cfg.first_run_done = true;
        cfg.validate().map_err(Error::Config)?;
        cfg.save(&state.config_path)?;
    }
    state.robot_wake.notify_one();
    let _ = app.emit("status-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn leave_demo(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    state.leave_demo().await?;
    let _ = app.emit("status-changed", ());
    Ok(())
}
#[tauri::command]
pub async fn conflicts(state: State<'_, AppState>) -> Result<Vec<crate::sync::Conflict>> {
    state.library().await?.conflicts()
}
#[tauri::command]
pub async fn resolve(
    app: AppHandle,
    state: State<'_, AppState>,
    entity: String,
    field: String,
    parents: Vec<String>,
    choice: String,
) -> Result<()> {
    state.library().await?.resolve(&entity, &field, parents, &choice)?;
    let _ = app.emit("catalog-changed", ());
    let _ = app.emit("robots-changed", ());
    Ok(())
}
#[tauri::command]
pub async fn start_demo(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    state.open_demo().await?;
    let _ = app.emit("status-changed", ());
    let _ = app.emit("catalog-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn choose_folder(app: AppHandle, state: State<'_, AppState>, input: PathBuf, name: String) -> Result<()> {
    state.open_folder(input, name, false).await?;
    let _ = app.emit("status-changed", ());
    let _ = app.emit("catalog-changed", ());
    Ok(())
}
#[tauri::command]
pub async fn query_logs(state: State<'_, AppState>, filter: LogFilter) -> Result<QueryResult> {
    let lib = state.library().await?;
    lib.index.query(&filter)
}

#[tauri::command]
pub async fn catalog_facets(state: State<'_, AppState>) -> Result<Facets> {
    state.library().await?.index.facets()
}

#[tauri::command]
pub async fn get_log(state: State<'_, AppState>, id: String) -> Result<Option<LogRow>> {
    state.library().await?.index.log(&id)
}

#[tauri::command]
pub async fn edit_log(app: AppHandle, state: State<'_, AppState>, id: String, edit: MetaEdit) -> Result<LogRow> {
    let lib = state.library().await?;
    let row = lib.edit_meta(&id, edit)?;
    let _ = app.emit("catalog-changed", ());
    Ok(row)
}

/// Every log id the filter matches, not just the page the list has loaded.
#[tauri::command]
pub async fn log_ids(state: State<'_, AppState>, filter: LogFilter) -> Result<Vec<String>> {
    let lib = state.library().await?;
    lib.index.log_ids(&filter)
}

/// Add tags to many logs at once. Each log keeps the tags it already has.
#[tauri::command]
pub async fn tag_logs(app: AppHandle, state: State<'_, AppState>, ids: Vec<String>, tags: Vec<String>) -> Result<TagSummary> {
    // The UI sends ids it got from the catalog; cap the batch anyway.
    if ids.len() > 20_000 {
        return Err(Error::Config("That's too many logs to tag at once.".into()));
    }
    let lib = state.library().await?;
    let summary = tauri::async_runtime::spawn_blocking(move || lib.add_tags(&ids, &tags))
        .await
        .map_err(|e| Error::Io(std::io::Error::other(e)))??;
    let _ = app.emit("catalog-changed", ());
    Ok(summary)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    path: PathBuf,
    /// advantagescope | default_app
    with: &'static str,
}

/// Download (verified) if needed, then open in AdvantageScope.
#[tauri::command]
pub async fn open_log(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<Opened> {
    let lib = state.library().await?;
    let path = lib.ensure_local(&id).await?;
    let configured = state.config.read().await.advantagescope_path.clone();
    let scope_app = configured.filter(|p| p.exists()).or_else(super::advantagescope::find_installed);
    if let Some(a) = scope_app {
        if super::advantagescope::launch(&a, &path).is_ok() {
            tracing::info!(file = %path.display(), "opened in AdvantageScope");
            return Ok(Opened { path, with: "advantagescope" });
        }
    }
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| Error::NotFound(format!("no app is set to open .wpilog files ({e}). Set the AdvantageScope path in Settings")))?;
    Ok(Opened { path, with: "default_app" })
}

/// Download (verified) if needed, then show it in Finder or Explorer.
#[tauri::command]
pub async fn reveal_log(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<PathBuf> {
    let lib = state.library().await?;
    let path = lib.ensure_local(&id).await?;
    app.opener().reveal_item_in_dir(&path).map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
    Ok(path)
}

#[tauri::command]
pub async fn sync_now(app: AppHandle, state: State<'_, AppState>) -> Result<crate::sync::CrawlStats> {
    state.refresh_catalog(&app).await
}

#[tauri::command]
pub async fn open_logs_folder(app: AppHandle) -> Result<()> {
    let dir = super::log_dir(&app);
    std::fs::create_dir_all(&dir)?;
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(|e| Error::Io(std::io::Error::other(e.to_string())))
}

/// A crash report from a previous run the user hasn't been told about.
#[tauri::command]
pub async fn take_new_crash_report(app: AppHandle) -> Result<Option<PathBuf>> {
    Ok(super::logging::take_new_crash_report(&super::log_dir(&app)))
}
