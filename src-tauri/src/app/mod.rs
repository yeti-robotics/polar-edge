//! App state shared by the Tauri commands, and the background loops.
//!
//! Setup is three steps: a Google account (`auth`), a logs folder (`library`),
//! and a control system. Demo mode swaps in a fake Drive and fake robots.

pub mod advantagescope;
pub mod commands;
pub mod config;
pub mod demo;
pub mod insight_ops;
pub mod logging;
pub mod loops;
pub mod queue_ops;
pub mod robot_ops;
pub mod smoke;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{Emitter, Manager};
use tokio::sync::RwLock;

use crate::drive::auth::{Auth, OAuthClient};
use crate::drive::http::HttpDrive;
use crate::drive::{Account, Backend, DriveApi};
use crate::error::{Error, Result};
use crate::index::Index;
use crate::logmeta::Controller;
use crate::queue::runner::{self, AppLibrary};
use crate::queue::Queue;
use crate::robot::RobotEnv;
use crate::robotmap::RobotMap;
use crate::sources::watcher::DsWatch;
use crate::sync::{Library, ScanStatus};
use config::AppConfig;

/// What the status bar says about the robot.
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RobotStatus {
    pub controller: Controller,
    /// searching | found | none | error
    pub state: String,
    pub address: Option<String>,
    /// Logs on the robot not yet pulled or in Drive (known after a scan).
    pub new_count: Option<usize>,
    pub total: Option<usize>,
    pub message: Option<String>,
    pub pulling: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub syncing: bool,
    /// RFC 3339 time of the last good change-feed poll.
    pub last_ok: Option<String>,
    pub last_error: Option<String>,
}

pub struct AppState {
    pub auth: RwLock<Option<Arc<Auth>>>,
    pub account: RwLock<Option<Account>>,
    pub library: RwLock<Option<Arc<AppLibrary>>>,
    pub config: RwLock<AppConfig>,
    pub config_path: PathBuf,
    pub data_dir: PathBuf,
    pub demo: AtomicBool,
    pub restoring: AtomicBool,
    pub sign_in_expired: AtomicBool,
    pub queue: Arc<Queue>,
    pub robots: RwLock<RobotEnv>,
    pub robot: Mutex<RobotStatus>,
    pub sync: Mutex<SyncStatus>,
    /// Serializes catalog refreshes (background poll and Sync now).
    pub sync_lock: tokio::sync::Mutex<()>,
    /// One robot session at a time: scans and pulls never overlap.
    pub robot_lock: tokio::sync::Mutex<()>,
    /// Wakes the robot watcher early (control system changed, Pull pressed).
    pub robot_wake: tokio::sync::Notify,
    pub ds: Mutex<DsWatch>,
    /// The last robot listing, for the Robot view.
    pub robot_files: Mutex<Vec<crate::robot::pull::RobotLog>>,
    /// Reading the inside of logs already in Drive (Settings, Scan existing logs).
    pub scan: Mutex<ScanStatus>,
    pub scan_stop: AtomicBool,
    /// The team's robot names as last read from Drive: (logs folder, when, names).
    pub robot_map: Mutex<Option<(String, std::time::Instant, RobotMap)>>,
}

/// Where the log file and crash reports go.
pub fn log_dir(app: &tauri::AppHandle) -> PathBuf {
    app.path()
        .app_log_dir()
        .or_else(|_| app.path().app_data_dir().map(|d| d.join("logs")))
        .unwrap_or_else(|_| PathBuf::from("flash-freeze-logs"))
}

impl AppState {
    pub fn new(app: &tauri::AppHandle) -> Self {
        let data_dir = app.path().app_data_dir().unwrap_or_else(|_| PathBuf::from(".flash-freeze-data"));
        let config_path = app.path().app_config_dir().unwrap_or_else(|_| data_dir.clone()).join("config.json");
        let handle = app.clone();
        let sink: crate::queue::EventSink = Arc::new(move |e| {
            let _ = handle.emit("queue-event", &e);
        });
        Self::with_paths(data_dir, config_path, sink)
    }

    pub fn with_paths(data_dir: PathBuf, config_path: PathBuf, sink: crate::queue::EventSink) -> Self {
        let config = AppConfig::load(&config_path);
        let queue = Arc::new(Queue::new(config.parallel_uploads as usize, config.bandwidth_limit_kbps as u64 * 1000, sink));
        Self {
            auth: RwLock::new(None),
            account: RwLock::new(None),
            library: RwLock::new(None),
            robot: Mutex::new(RobotStatus { controller: config.controller, state: "searching".into(), ..Default::default() }),
            config: RwLock::new(config),
            config_path,
            data_dir,
            demo: AtomicBool::new(false),
            restoring: AtomicBool::new(false),
            sign_in_expired: AtomicBool::new(false),
            queue,
            robots: RwLock::new(RobotEnv::Network),
            sync: Mutex::new(SyncStatus::default()),
            sync_lock: Default::default(),
            robot_lock: Default::default(),
            robot_wake: Default::default(),
            ds: Mutex::new(DsWatch::default()),
            robot_files: Mutex::new(Vec::new()),
            scan: Mutex::new(ScanStatus::default()),
            scan_stop: AtomicBool::new(false),
            robot_map: Mutex::new(None),
        }
    }

    pub fn is_demo(&self) -> bool {
        self.demo.load(Ordering::Relaxed)
    }

    /// The Google OAuth client: built into the app, or an override from config.
    pub async fn oauth_client(&self) -> Option<OAuthClient> {
        self.config.read().await.oauth.clone().or_else(OAuthClient::built_in)
    }

    pub async fn library(&self) -> Result<Arc<AppLibrary>> {
        self.library.read().await.clone().ok_or_else(|| Error::Config("pick a logs folder first".into()))
    }

    pub async fn http(&self) -> Result<HttpDrive> {
        let auth = self.auth.read().await.clone().ok_or_else(|| Error::Auth("sign in with Google first".into()))?;
        Ok(HttpDrive::new(auth))
    }

    /// Remember the Google sign-in, and open the saved logs folder if there is one.
    pub async fn set_auth(&self, auth: Arc<Auth>) -> Result<()> {
        let account = HttpDrive::new(auth.clone()).whoami().await?;
        tracing::info!("signed in to Google");
        self.sign_in_expired.store(false, Ordering::Relaxed);
        *self.auth.write().await = Some(auth.clone());
        *self.account.write().await = Some(account);
        let saved = self.config.read().await.folder_id.clone();
        if let Some(folder) = saved {
            if let Err(e) = self.open_folder_on(Backend::Http(HttpDrive::new(auth)), &folder).await {
                tracing::warn!(%e, "the saved logs folder could not be opened");
            }
        }
        Ok(())
    }

    pub async fn open_folder(&self, folder_id: &str) -> Result<()> {
        let drive = Backend::Http(self.http().await?);
        self.open_folder_on(drive, folder_id).await
    }

    /// Open a Drive folder as the logs library and remember it.
    pub async fn open_folder_on(&self, drive: Backend, folder_id: &str) -> Result<()> {
        let me = self.account.read().await.clone().ok_or_else(|| Error::Auth("sign in with Google first".into()))?;
        let info = drive.folder_info(folder_id).await?;
        if !info.is_folder {
            return Err(Error::Config("that link isn't a folder".into()));
        }
        let cfg = self.config.read().await.clone();
        let lib_dir = self.data_dir.join("libraries").join(&info.id);
        std::fs::create_dir_all(&lib_dir)?;
        let staging = cfg.staging_dir.clone().map(|d| d.join(&info.id)).unwrap_or_else(|| lib_dir.join("staging"));
        let cache = cfg.cache_dir.clone().map(|d| d.join(&info.id)).unwrap_or_else(|| lib_dir.join("cache"));
        let lib = Library {
            drive,
            index: Index::open(&lib_dir.join("index.sqlite"))?,
            root_id: info.id.clone(),
            root_name: info.name.clone(),
            scope: info.drive_id,
            data_dir: lib_dir,
            staging,
            cache,
            me,
        };
        runner::recover(&lib)?;
        tracing::info!(folder = %info.name, shared_drive = ?lib.scope, "logs folder opened");
        let mut cfg = cfg;
        cfg.folder_id = Some(info.id);
        cfg.folder_name = Some(info.name);
        cfg.save(&self.config_path)?;
        *self.config.write().await = cfg;
        *self.library.write().await = Some(Arc::new(lib));
        self.demo.store(false, Ordering::Relaxed);
        *self.robots.write().await = RobotEnv::Network;
        self.queue.wake.notify_one();
        Ok(())
    }

    /// Start the demo: a fake Drive full of logs and two fake robots.
    pub async fn open_demo(&self) -> Result<()> {
        static OPENS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = OPENS.fetch_add(1, Ordering::Relaxed);
        let demo_root = self.data_dir.join("demo");
        let dir = demo_root.join(format!("demo-{}-{n}", std::process::id()));
        let (lib, robots) = demo::build(&dir).await?;
        *self.account.write().await = Some(lib.me.clone());
        *self.library.write().await = Some(Arc::new(lib));
        *self.robots.write().await = RobotEnv::Fake(robots);
        self.demo.store(true, Ordering::Relaxed);
        if let Ok(rd) = std::fs::read_dir(&demo_root) {
            for e in rd.flatten().filter(|e| e.path() != dir) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        self.robot_wake.notify_one();
        self.queue.wake.notify_one();
        Ok(())
    }

    /// Google rejected the saved sign-in: forget it and go back to sign in.
    /// The upload journal is kept for when they sign in again.
    pub async fn expire_sign_in(&self, app: &tauri::AppHandle) {
        tracing::warn!("Google sign-in expired or was revoked");
        let _ = self.sign_out().await;
        self.sign_in_expired.store(true, Ordering::Relaxed);
        let _ = app.emit("status-changed", ());
    }

    pub async fn check_expired<T>(&self, app: &tauri::AppHandle, r: Result<T>) -> Result<T> {
        if matches!(r, Err(Error::SignInExpired)) {
            self.expire_sign_in(app).await;
        }
        r
    }

    /// Sign out of Google, or just leave the demo (which never touches a real sign-in).
    pub async fn sign_out(&self) -> Result<()> {
        let was_demo = self.demo.swap(false, Ordering::Relaxed);
        self.queue.pause_all();
        *self.library.write().await = None;
        *self.robots.write().await = RobotEnv::Network;
        self.robot_files.lock().unwrap_or_else(|e| e.into_inner()).clear();
        if !was_demo {
            Auth::sign_out()?;
            *self.auth.write().await = None;
            *self.account.write().await = None;
        } else {
            *self.account.write().await = None;
            let auth = self.auth.read().await.clone();
            if let Some(auth) = auth {
                if let Err(e) = self.set_auth(auth).await {
                    tracing::warn!(%e, "could not reopen the signed-in account after the demo");
                }
            }
        }
        self.queue.resume_all();
        Ok(())
    }

    /// One catalog refresh, telling the window when it starts and stops.
    pub async fn refresh_catalog(&self, app: &tauri::AppHandle) -> Result<crate::sync::CrawlStats> {
        let lib = self.library().await?;
        let _g = self.sync_lock.lock().await;
        self.sync.lock().unwrap_or_else(|e| e.into_inner()).syncing = true;
        let _ = app.emit("sync-state", true);
        let r = tokio::time::timeout(std::time::Duration::from_secs(300), lib.refresh())
            .await
            .unwrap_or_else(|_| Err(Error::Network("the catalog refresh took too long; it will try again".into())));
        {
            let mut s = self.sync.lock().unwrap_or_else(|e| e.into_inner());
            s.syncing = false;
            match &r {
                Ok(_) => {
                    s.last_ok = Some(chrono::Utc::now().to_rfc3339());
                    s.last_error = None;
                }
                Err(e) => s.last_error = Some(e.to_string()),
            }
        }
        let _ = app.emit("sync-state", false);
        if let Ok(stats) = &r {
            if stats.upserted + stats.removed > 0 || stats.full {
                let _ = app.emit("catalog-changed", stats);
            }
        }
        r
    }

    pub fn set_robot_status(&self, app: &tauri::AppHandle, f: impl FnOnce(&mut RobotStatus)) {
        let snapshot = {
            let mut s = self.robot.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut s);
            s.clone()
        };
        let _ = app.emit("robot-status", &snapshot);
    }

    pub fn set_robot_files(&self, files: Vec<crate::robot::pull::RobotLog>) {
        *self.robot_files.lock().unwrap_or_else(|e| e.into_inner()) = files;
    }
}

/// Try the saved sign-in at startup so the app opens straight to the catalog.
pub fn restore_session(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        if std::env::var_os("FLASHFREEZE_DEMO").is_some() {
            if let Err(e) = state.open_demo().await {
                tracing::error!(%e, "demo mode failed");
            }
        } else if let Some(client) = state.oauth_client().await {
            // The keychain can block (it may show a permission prompt), so ask it off the async workers.
            state.restoring.store(true, Ordering::Relaxed);
            let _ = app.emit("status-changed", ());
            let saved = tauri::async_runtime::spawn_blocking(move || Auth::from_saved(client)).await.ok().flatten();
            if let Some(auth) = saved {
                match state.set_auth(Arc::new(auth)).await {
                    Ok(()) => {}
                    Err(Error::SignInExpired) => state.expire_sign_in(&app).await,
                    Err(e) => tracing::warn!(%e, "saved sign-in could not be restored"),
                }
            }
        }
        state.restoring.store(false, Ordering::Relaxed);
        let _ = app.emit("status-changed", ());
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must be first: a second launch focuses this window and exits, so two
        // copies never share one catalog and queue.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            let log_dir = log_dir(app.handle());
            app.manage(logging::init(&log_dir));
            app.manage(AppState::new(app.handle()));
            loops::spawn_all(app.handle().clone());
            match smoke::requested() {
                Some(out) => smoke::start(app.handle().clone(), out),
                None => restore_session(app.handle().clone()),
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::get_config,
            commands::save_config,
            commands::finish_first_run,
            commands::sign_in,
            commands::sign_out,
            commands::start_demo,
            commands::browse_locations,
            commands::browse_folders,
            commands::choose_folder,
            commands::query_logs,
            commands::catalog_facets,
            commands::get_log,
            commands::edit_log,
            commands::log_ids,
            commands::tag_logs,
            commands::trash_log,
            commands::open_log,
            commands::reveal_log,
            commands::sync_now,
            commands::open_logs_folder,
            commands::take_new_crash_report,
            commands::frontend_ready,
            commands::smoke_report,
            robot_ops::robot_status,
            robot_ops::set_controller,
            robot_ops::scan_robot,
            robot_ops::pull_robot,
            robot_ops::robot_profile,
            queue_ops::list_jobs,
            queue_ops::pause_all,
            queue_ops::resume_all,
            queue_ops::pause_job,
            queue_ops::resume_job,
            queue_ops::cancel_job,
            queue_ops::clear_finished,
            queue_ops::set_bandwidth,
            queue_ops::set_parallel,
            queue_ops::import_paths,
            queue_ops::usb_volumes,
            queue_ops::ds_folders,
            insight_ops::scan_status,
            insight_ops::start_scan,
            insight_ops::stop_scan,
            insight_ops::get_robot_map,
            insight_ops::save_robot_map,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Flash Freeze");
}
