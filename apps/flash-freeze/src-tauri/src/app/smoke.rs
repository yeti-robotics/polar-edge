//! Start-up smoke test, run by CI on Windows, Apple Silicon, and Intel Macs.
//!
//! `FLASHFREEZE_SMOKE=<result.json>` runs the real app (window, webview, IPC,
//! SQLite, file system) in demo mode, checks the main features, waits for the
//! UI driver (`src/smokeDriver.ts`) to click through every screen, writes the
//! result, and exits: 0 if everything worked, 1 otherwise. Nothing touches
//! Google Drive or a robot. `FLASHFREEZE_SMOKE_HOLD_SECS` keeps the window up
//! for a screenshot; `FLASHFREEZE_SMOKE_REQUIRE_SIGNIN` fails a build that has
//! no Google client compiled in.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Manager};
use tokio::sync::Notify;

use super::AppState;
use crate::drive::Backend;
use crate::logmeta::{Controller, Source};
use crate::queue::JobState;
use crate::robot::pull::{self, PullOptions};
use crate::robot::{effective_profile, ProfileOverride};

const ENV: &str = "FLASHFREEZE_SMOKE";
const HOLD_ENV: &str = "FLASHFREEZE_SMOKE_HOLD_SECS";
const UI_TIMEOUT: Duration = Duration::from_secs(90);
const UI_DRIVE_TIMEOUT: Duration = Duration::from_secs(150);

#[derive(Default)]
pub struct Smoke {
    ui_ready: AtomicBool,
    notify: Notify,
    ui_steps: std::sync::Mutex<Option<Vec<UiStep>>>,
    ui_done: Notify,
}

/// One thing the UI driver clicked through.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct UiStep {
    name: String,
    ok: bool,
    detail: Option<String>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct SmokeResult {
    ok: bool,
    os: &'static str,
    arch: &'static str,
    version: &'static str,
    /// Only whether a client id of the right shape is compiled in; never the id.
    sign_in_built_in: bool,
    catalog_logs: u64,
    filter_ms: f64,
    features: Vec<String>,
    ui_ready: bool,
    ui_steps_passed: usize,
    ui_steps: Vec<UiStep>,
    elapsed_ms: u128,
    error: Option<String>,
}

pub fn requested() -> Option<PathBuf> {
    std::env::var_os(ENV).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Called by the UI once it has rendered and talked to Rust. Returns whether
/// this is a smoke run, in which case the UI drives itself and reports back.
pub fn mark_ui_ready(app: &AppHandle) -> bool {
    match app.try_state::<Smoke>() {
        Some(s) => {
            s.ui_ready.store(true, Ordering::SeqCst);
            s.notify.notify_one();
            true
        }
        None => false,
    }
}

pub fn set_ui_steps(app: &AppHandle, steps: Vec<UiStep>) {
    if let Some(s) = app.try_state::<Smoke>() {
        *s.ui_steps.lock().unwrap_or_else(|e| e.into_inner()) = Some(steps);
        s.ui_done.notify_one();
    }
}

pub fn start(app: AppHandle, out: PathBuf) {
    app.manage(Smoke::default());
    tauri::async_runtime::spawn(async move {
        let started = Instant::now();
        let mut result = SmokeResult {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            version: env!("CARGO_PKG_VERSION"),
            ..Default::default()
        };
        if let Err(e) = run(&app, &mut result).await {
            result.error = Some(e);
        }
        result.ok = result.error.is_none();
        result.elapsed_ms = started.elapsed().as_millis();
        let json = serde_json::to_string_pretty(&result).unwrap_or_default();
        println!("flash-freeze smoke test result:\n{json}");
        if let Err(e) = std::fs::write(&out, &json) {
            eprintln!("could not write {}: {e}", out.display());
        }
        let hold = std::env::var(HOLD_ENV).ok().and_then(|s| s.parse().ok()).unwrap_or(0u64).min(120);
        tokio::time::sleep(Duration::from_secs(hold)).await;
        app.exit(if result.ok { 0 } else { 1 });
    });
}

async fn run(app: &AppHandle, r: &mut SmokeResult) -> Result<(), String> {
    let state = app.state::<AppState>();
    state.open_demo().await.map_err(|e| format!("open demo: {e}"))?;
    let lib = state.library().await.map_err(|e| e.to_string())?;
    if let Backend::Fake(d) = &lib.drive {
        d.set_upload_speed(0); // full speed for the checks
    }
    r.catalog_logs = lib.index.log_count().map_err(|e| e.to_string())?;
    if r.catalog_logs == 0 {
        return Err("the demo catalog is empty".into());
    }
    let t = Instant::now();
    let q = lib
        .index
        .query(&crate::index::LogFilter { text: Some("auto".into()), event: Some("NCWAK".into()), ..Default::default() })
        .map_err(|e| e.to_string())?;
    r.filter_ms = t.elapsed().as_secs_f64() * 1000.0;
    if q.total == 0 {
        return Err("filtering the catalog found nothing".into());
    }
    r.features.push(format!("catalog: {} logs, filter {:.2} ms", r.catalog_logs, r.filter_ms));

    // Pull from both pretend robots, each with its own profile.
    let robots = match &*state.robots.read().await {
        crate::robot::RobotEnv::Fake(f) => f.clone(),
        crate::robot::RobotEnv::Network => return Err("demo robots missing".into()),
    };
    for c in [Controller::Roborio, Controller::Systemcore] {
        robots.get(c).set_read_speed(0);
        let profile = effective_profile(c, 3506, &ProfileOverride::default());
        let env = crate::robot::RobotEnv::Fake(robots.clone());
        let conn = env.connect(&profile).await.map_err(|e| format!("{c:?} connect: {e}"))?;
        let logs = pull::scan(&conn, &lib, &PullOptions { skip_temp: true, settle: Duration::ZERO }).await.map_err(|e| e.to_string())?;
        let chosen: Vec<String> = logs.iter().filter(|l| l.selected).map(|l| l.file.path.clone()).collect();
        if chosen.is_empty() {
            return Err(format!("{c:?}: no new logs to pull"));
        }
        let rep = pull::pull(&conn, &lib, &state.queue, &chosen, &|_, _, _| {}).await.map_err(|e| e.to_string())?;
        r.features.push(format!("pull {}: {} copied with login {}", c.as_str(), rep.copied, profile.username));
    }
    wait_for_uploads(&state, &lib).await?;
    let done = lib.index.jobs_in(&[JobState::Done]).map_err(|e| e.to_string())?.len();
    r.features.push(format!("upload: {done} stored and verified"));

    // The same file by a second route is stored once.
    let any = lib.index.query(&Default::default()).map_err(|e| e.to_string())?.rows.into_iter().next().ok_or("no logs")?;
    let local = lib.ensure_local(&any.id).await.map_err(|e| format!("download: {e}"))?;
    r.features.push("download: staged and md5-verified".into());
    let report = crate::sources::import(&lib, &state.queue, &[local], Source::Manual, true).map_err(|e| e.to_string())?;
    if report.duplicates != 1 || report.queued != 0 {
        return Err(format!("duplicate check failed: {report:?}"));
    }
    r.features.push("duplicates: a second arrival is stored once".into());

    wait_for_ui(app, r).await?;
    check_sign_in(r)
}

async fn wait_for_uploads(state: &AppState, lib: &crate::queue::runner::AppLibrary) -> Result<(), String> {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let pending = lib.index.jobs_in(&[JobState::Queued, JobState::Uploading, JobState::Verifying]).map_err(|e| e.to_string())?;
        if pending.is_empty() && state.queue.running_count() == 0 {
            let failed = lib.index.jobs_in(&[JobState::Failed]).map_err(|e| e.to_string())?;
            return match failed.first() {
                Some(f) => Err(format!("upload failed: {} {:?}", f.name, f.error)),
                None => Ok(()),
            };
        }
        if Instant::now() > end {
            return Err(format!("uploads didn't finish: {} left", pending.len()));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Wait for the UI to load, click through the screens, and report each step.
async fn wait_for_ui(app: &AppHandle, r: &mut SmokeResult) -> Result<(), String> {
    let smoke = app.state::<Smoke>();
    if !smoke.ui_ready.load(Ordering::SeqCst) {
        tokio::time::timeout(UI_TIMEOUT, smoke.notify.notified())
            .await
            .map_err(|_| "the UI never reported it was ready (webview didn't load?)".to_string())?;
    }
    r.ui_ready = true;
    let reported = smoke.ui_steps.lock().unwrap_or_else(|e| e.into_inner()).is_some();
    if !reported {
        tokio::time::timeout(UI_DRIVE_TIMEOUT, smoke.ui_done.notified())
            .await
            .map_err(|_| "the UI driver never finished clicking through the app".to_string())?;
    }
    r.ui_steps = smoke.ui_steps.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default();
    r.ui_steps_passed = r.ui_steps.iter().filter(|s| s.ok).count();
    if let Some(bad) = r.ui_steps.iter().find(|s| !s.ok) {
        return Err(format!("UI step \"{}\" failed: {}", bad.name, bad.detail.clone().unwrap_or_default()));
    }
    Ok(())
}

fn check_sign_in(r: &mut SmokeResult) -> Result<(), String> {
    r.sign_in_built_in = crate::drive::auth::OAuthClient::built_in().is_some_and(|c| c.client_id.ends_with(".apps.googleusercontent.com"));
    if std::env::var_os("FLASHFREEZE_SMOKE_REQUIRE_SIGNIN").is_some() && !r.sign_in_built_in {
        return Err("this build has no Google sign-in built in (check the FLASHFREEZE_GOOGLE_CLIENT_ID/SECRET repo secrets)".into());
    }
    Ok(())
}
