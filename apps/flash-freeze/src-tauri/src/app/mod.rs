//! Tauri state and workspace lifecycle.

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

use crate::error::{Error, Result};
use crate::logmeta::Controller;
use crate::queue::runner::{self, AppLibrary};
use crate::queue::Queue;
use crate::robot::RobotEnv;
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
    /// Logs on the robot not yet pulled or in the workspace (known after a scan).
    pub new_count: Option<usize>,
    pub total: Option<usize>,
    pub message: Option<String>,
    pub pulling: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub syncing: bool,
    /// RFC 3339 time of the last good workspace scan.
    pub last_ok: Option<String>,
    pub last_error: Option<String>,
}

pub struct AppState {
    pub library: RwLock<Option<Arc<AppLibrary>>>,
    pub config: RwLock<AppConfig>,
    pub config_path: PathBuf,
    pub data_dir: PathBuf,
    pub demo: AtomicBool,
    pub restoring: AtomicBool,
    pub queue: Arc<Queue>,
    pub robots: RwLock<RobotEnv>,
    pub robot: Mutex<RobotStatus>,
    pub sync: Mutex<SyncStatus>,
    /// Serializes catalog refreshes (background poll and Sync now).
    pub sync_lock: tokio::sync::Mutex<()>,
    /// One robot session at a time: scans and pulls never overlap.
    pub robot_lock: tokio::sync::Mutex<()>,
    /// Wakes the robot watcher early (control system changed, Pull pressed).
    pub workspace_wake: tokio::sync::Notify,
    pub robot_wake: tokio::sync::Notify,
    pub ds: Mutex<DsWatch>,
    /// The last robot listing, for the Robot view.
    pub robot_files: Mutex<Vec<crate::robot::pull::RobotLog>>,
    /// Reading the inside of logs already in the workspace (Settings, Scan existing logs).
    pub scan: Mutex<ScanStatus>,
    pub scan_stop: AtomicBool,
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
            if matches!(&e, crate::queue::QueueEvent::Verified { .. }) {
                let _ = handle.emit("catalog-changed", ());
            }
            let _ = handle.emit("queue-event", &e);
        });
        if smoke::requested().is_some() {
            let dir = std::env::temp_dir().join(format!("flash-freeze-smoke-{}", ulid::Ulid::new()));
            return Self::with_paths(dir.clone(), dir.join("config.json"), sink);
        }
        Self::with_paths(data_dir, config_path, sink)
    }

    pub fn with_paths(data_dir: PathBuf, config_path: PathBuf, sink: crate::queue::EventSink) -> Self {
        let config = AppConfig::load(&config_path);
        let queue = Arc::new(Queue::new(config.parallel_uploads as usize, config.bandwidth_limit_kbps as u64 * 1000, sink));
        Self {
            library: RwLock::new(None),
            robot: Mutex::new(RobotStatus { controller: config.controller, state: "searching".into(), ..Default::default() }),
            config: RwLock::new(config),
            config_path,
            data_dir,
            demo: AtomicBool::new(false),
            restoring: AtomicBool::new(false),
            queue,
            robots: RwLock::new(RobotEnv::Network),
            sync: Mutex::new(SyncStatus::default()),
            sync_lock: Default::default(),
            robot_lock: Default::default(),
            workspace_wake: Default::default(),
            robot_wake: Default::default(),
            ds: Mutex::new(DsWatch::default()),
            robot_files: Mutex::new(Vec::new()),
            scan: Mutex::new(ScanStatus::default()),
            scan_stop: AtomicBool::new(false),
        }
    }

    pub fn is_demo(&self) -> bool {
        self.demo.load(Ordering::Relaxed)
    }

    pub async fn library(&self) -> Result<Arc<AppLibrary>> {
        self.library.read().await.clone().ok_or_else(|| Error::Config("pick a logs folder first".into()))
    }

    pub async fn open_folder(&self, root: PathBuf, name: String, restore: bool) -> Result<()> {
        let _guard = self.sync_lock.lock().await;
        let _robot = self.robot_lock.lock().await;
        let mut active = self.library.write().await;
        let mut cfg = self.config.read().await.clone();
        if name.trim().is_empty() || name.len() > 120 {
            return Err(Error::Config("Enter a display name".into()));
        }
        if !restore && (self.queue.running_count() != 0 || self.robot.lock().unwrap().pulling || self.scan.lock().unwrap().running) {
            return Err(Error::Config("Pause active transfers and finish the current scan or pull first".into()));
        }
        let data = self.data_dir.join("workspaces");
        let device = cfg.device_id.clone();
        let saved = cfg.workspace_id.clone();
        let paths = cfg.clone();
        let lib = tauri::async_runtime::spawn_blocking(move || -> Result<_> {
            let root = if restore { root } else { root.canonicalize()? };
            std::fs::create_dir_all(&data)?;
            let local = data.canonicalize()?;
            if local.starts_with(&root) || root.starts_with(&local) {
                return Err(Error::Config("Choose a team folder separate from local app data".into()));
            }
            let id = if restore {
                saved.ok_or_else(|| Error::Config("Missing workspace identity".into()))?
            } else {
                crate::sync::initialize(&root)?
            };
            let mut lib = Library::open(&root, &id, &local, &name, &device)?;
            for (custom, target) in [(&paths.staging_dir, &mut lib.staging), (&paths.cache_dir, &mut lib.cache)] {
                if let Some(dir) = custom {
                    std::fs::create_dir_all(dir)?;
                    let dir = dir.canonicalize()?;
                    if dir.starts_with(&root) {
                        return Err(Error::Config("Choose local staging and cache folders outside the workspace".into()));
                    }
                    *target = dir.join(&id);
                }
            }
            runner::recover(&lib)?;
            Ok(lib)
        })
        .await
        .map_err(|e| Error::Io(std::io::Error::other(e)))??;
        if cfg.workspace_id.as_deref() != Some(lib.root_id.as_str()) {
            // Never carry automatic robot transfers over to another team.
            cfg.auto_pull = false;
        }
        cfg.workspace = Some(lib.root.clone());
        cfg.workspace_id = Some(lib.root_id.clone());
        cfg.display_name = lib.author.clone();
        cfg.save(&self.config_path)?;
        *self.config.write().await = cfg;
        *active = Some(Arc::new(lib));
        *self.sync.lock().unwrap() = SyncStatus::default();
        *self.scan.lock().unwrap() = ScanStatus::default();
        self.set_robot_files(vec![]);
        self.demo.store(false, Ordering::Relaxed);
        *self.robots.write().await = RobotEnv::Network;
        self.queue.resume_all();
        self.robot_wake.notify_one();
        self.workspace_wake.notify_one();
        Ok(())
    }
    pub async fn open_demo(&self) -> Result<()> {
        let dir = self.data_dir.join("demo").join(ulid::Ulid::new().to_string());
        let (lib, robots) = demo::build(&dir).await?;
        *self.library.write().await = Some(Arc::new(lib));
        *self.robots.write().await = RobotEnv::Fake(robots);
        self.workspace_wake.notify_one();
        self.demo.store(true, Ordering::Relaxed);
        self.robot_wake.notify_one();
        self.queue.wake.notify_one();
        Ok(())
    }

    pub async fn leave_demo(&self) -> Result<()> {
        if self.demo.swap(false, Ordering::Relaxed) {
            *self.library.write().await = None;
            self.workspace_wake.notify_one();
            *self.robots.write().await = RobotEnv::Network;
            let cfg = self.config.read().await.clone();
            if let Some(path) = cfg.workspace {
                self.open_folder(path, cfg.display_name, true).await?
            }
        }
        Ok(())
    }

    /// One catalog refresh, telling the window when it starts and stops.
    pub async fn refresh_catalog(&self, app: &tauri::AppHandle) -> Result<crate::sync::CrawlStats> {
        let _g = self.sync_lock.lock().await;
        let lib = self.library().await?;
        self.sync.lock().unwrap_or_else(|e| e.into_inner()).syncing = true;
        let _ = app.emit("sync-state", true);
        let r = tauri::async_runtime::spawn_blocking(move || lib.refresh())
            .await
            .map_err(|e| Error::Io(std::io::Error::other(e)))
            .and_then(|r| r);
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
        if r.is_err() {
            let _ = app.emit("catalog-changed", ());
        }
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

/// Restore the saved workspace at startup so the app opens straight to the catalog.
pub fn restore_session(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        if std::env::var_os("FLASHFREEZE_DEMO").is_some() {
            if let Err(e) = state.open_demo().await {
                tracing::error!(%e, "demo mode failed");
            }
        } else {
            let cfg = state.config.read().await.clone();
            if let Some(root) = cfg.workspace {
                state.restoring.store(true, Ordering::Relaxed);
                if let Err(e) = state.open_folder(root, cfg.display_name, true).await {
                    tracing::error!(%e,"Could not restore workspace");
                    state.sync.lock().unwrap().last_error = Some(e.to_string());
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
            commands::start_demo,
            commands::leave_demo,
            commands::conflicts,
            commands::resolve,
            commands::choose_folder,
            commands::query_logs,
            commands::catalog_facets,
            commands::get_log,
            commands::edit_log,
            commands::log_ids,
            commands::tag_logs,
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

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn switching_and_restarting_offline_keep_local_work_separate() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("team");
        let second = tmp.path().join("other");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&second).unwrap();
        let app = || AppState::with_paths(tmp.path().join("local"), tmp.path().join("config.json"), Arc::new(|_| {}));
        let state = app();
        state.open_folder(root.clone(), "Casey".into(), false).await.unwrap();
        let a = state.library().await.unwrap();
        let input = tmp.path().join("run.wpilog");
        std::fs::write(&input, b"log").unwrap();
        crate::sources::import(&a, &state.queue, &[input], Default::default(), true).unwrap();
        a.save_robot_map(&Default::default(), &crate::robotmap::RobotMap::parse("ABC = Hopper")).unwrap();
        state.open_folder(second, "Sam".into(), false).await.unwrap();
        let b = state.library().await.unwrap();
        assert_ne!(a.root_id, b.root_id);
        assert!(b.index.jobs().unwrap().is_empty());
        assert_eq!(b.pending().unwrap(), 0);
        assert!(b.robot_map().unwrap().robots.is_empty());
        let device = a.device.clone();
        drop(a);
        drop(b);
        state.open_folder(root.clone(), "Casey".into(), false).await.unwrap();
        drop(state);
        std::fs::rename(root, tmp.path().join("parked")).unwrap();
        let state = app();
        let cfg = state.config.read().await.clone();
        assert_eq!(cfg.device_id, device);
        assert_eq!(cfg.reconcile_seconds, 15);
        state.open_folder(cfg.workspace.unwrap(), cfg.display_name, true).await.unwrap();
        let a = state.library().await.unwrap();
        assert_eq!(a.pending().unwrap(), 1);
        assert_eq!(a.index.jobs().unwrap().len(), 1);
        assert!(a.refresh().is_err());
    }
}
