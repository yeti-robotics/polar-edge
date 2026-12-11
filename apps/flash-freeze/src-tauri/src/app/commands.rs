//! Tauri commands: the UI's API. Inputs from the UI are validated here.

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;

use super::config::{folder_id_from_input, is_valid_id, AppConfig};
use super::{AppState, RobotStatus, SyncStatus};
use crate::drive::auth::Auth;
use crate::drive::http::BrowseFolder;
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
    /// This build can sign in with Google (a client is built in or configured).
    pub sign_in_available: bool,
    pub account: Option<String>,
    pub account_name: Option<String>,
    pub sign_in_expired: bool,
    pub restoring: bool,
    pub demo: bool,
    pub library_open: bool,
    pub folder_id: Option<String>,
    pub folder_name: Option<String>,
    pub shared_drive: bool,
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
    let account = state.account.read().await.clone();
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
        sign_in_available: state.oauth_client().await.is_some(),
        account: account.as_ref().map(|a| a.email.clone()),
        account_name: account.as_ref().map(|a| a.name.clone()),
        sign_in_expired: state.sign_in_expired.load(std::sync::atomic::Ordering::Relaxed),
        restoring: state.restoring.load(std::sync::atomic::Ordering::Relaxed),
        demo: state.is_demo(),
        library_open: lib.is_some(),
        folder_id: lib.as_ref().map(|l| l.root_id.clone()),
        folder_name: lib.as_ref().map(|l| l.root_name.clone()),
        shared_drive: lib.as_ref().is_some_and(|l| l.scope.is_some()),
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
    // The OAuth override and folder are not edited from this form.
    config.oauth = old.oauth.clone();
    config.folder_id = old.folder_id.clone();
    config.folder_name = old.folder_name.clone();
    config.validate().map_err(Error::Config)?;
    config.save(&state.config_path)?;
    state.queue.throttle.set_rate(config.bandwidth_limit_kbps as u64 * 1000);
    state.queue.set_parallel(config.parallel_uploads as usize);
    let controller_changed = config.controller != old.controller || config.team_number != old.team_number;
    *state.config.write().await = config;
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

/// Sign in with Google in the browser (PKCE, loopback redirect).
#[tauri::command]
pub async fn sign_in(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    let client =
        state.oauth_client().await.ok_or_else(|| Error::Config("this build has no Google sign-in set up (see docs/SETUP.md)".into()))?;
    let opener = app.clone();
    let auth = Auth::sign_in(client, move |url| {
        if let Err(e) = opener.opener().open_url(url, None::<&str>) {
            tracing::error!(%e, "could not open the browser");
        }
    })
    .await?;
    state.set_auth(std::sync::Arc::new(auth)).await?;
    let _ = app.emit("status-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn sign_out(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    state.sign_out().await?;
    let _ = app.emit("status-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn start_demo(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    state.open_demo().await?;
    let _ = app.emit("status-changed", ());
    let _ = app.emit("catalog-changed", ());
    Ok(())
}

/// Where the folder picker starts: your shared drives, My Drive, and folders shared with you.
#[derive(Serialize)]
pub struct Location {
    id: String,
    name: String,
    /// shared_drive | my_drive | shared_with_me
    kind: &'static str,
}

const SHARED_WITH_ME: &str = "__shared_with_me";

#[tauri::command]
pub async fn browse_locations(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<Location>> {
    let r = state.http().await?.list_shared_drives().await;
    let drives = state.check_expired(&app, r).await?;
    let mut out: Vec<Location> = drives.into_iter().map(|d| Location { id: d.id, name: d.name, kind: "shared_drive" }).collect();
    out.push(Location { id: "root".into(), name: "My Drive".into(), kind: "my_drive" });
    out.push(Location { id: SHARED_WITH_ME.into(), name: "Shared with me".into(), kind: "shared_with_me" });
    Ok(out)
}

#[tauri::command]
pub async fn browse_folders(app: AppHandle, state: State<'_, AppState>, parent_id: String) -> Result<Vec<BrowseFolder>> {
    let drive = state.http().await?;
    let r = if parent_id == SHARED_WITH_ME {
        drive.shared_with_me_folders().await
    } else if parent_id == "root" || is_valid_id(&parent_id) {
        drive.child_folders(&parent_id).await
    } else {
        return Err(Error::Config("invalid folder".into()));
    };
    state.check_expired(&app, r).await
}

/// Use this folder as the logs root. `input` is a folder link or id.
#[tauri::command]
pub async fn choose_folder(app: AppHandle, state: State<'_, AppState>, input: String) -> Result<()> {
    let folder_id = folder_id_from_input(&input).ok_or_else(|| Error::Config("that doesn't look like a Drive folder link".into()))?;
    let r = state.open_folder(&folder_id).await;
    state.check_expired(&app, r).await?;
    let _ = app.emit("status-changed", ());
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = tauri::Manager::state::<AppState>(&app2);
        let _ = state.refresh_catalog(&app2).await;
    });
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
    let r = lib.edit_meta(&id, edit).await;
    let row = state.check_expired(&app, r).await?;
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
    let r = lib.add_tags(&ids, &tags).await;
    let summary = state.check_expired(&app, r).await?;
    let _ = app.emit("catalog-changed", ());
    Ok(summary)
}

/// Move a log to Drive's trash (only when Drive allows this user to).
#[tauri::command]
pub async fn trash_log(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<()> {
    let lib = state.library().await?;
    let r = lib.trash(&id).await;
    state.check_expired(&app, r).await?;
    let _ = app.emit("catalog-changed", ());
    Ok(())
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
    let r = lib.ensure_local(&id).await;
    let path = state.check_expired(&app, r).await?;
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
    let r = lib.ensure_local(&id).await;
    let path = state.check_expired(&app, r).await?;
    app.opener().reveal_item_in_dir(&path).map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
    Ok(path)
}

#[tauri::command]
pub async fn sync_now(app: AppHandle, state: State<'_, AppState>) -> Result<crate::sync::CrawlStats> {
    let r = state.refresh_catalog(&app).await;
    state.check_expired(&app, r).await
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
