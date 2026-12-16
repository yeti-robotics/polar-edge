//! Per-computer settings, stored as JSON in the app config folder. Nobody edits
//! this by hand: everything is in the Settings screen. Copied from Permafrost
//! and trimmed to what Flash Freeze needs.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::logmeta::Controller;
use crate::robot::ProfileOverride;

pub const DEFAULT_TEAM: u32 = 3506;

fn default_team() -> u32 {
    DEFAULT_TEAM
}
fn default_true() -> bool {
    true
}
fn default_parallel() -> u8 {
    2
}
fn default_theme() -> String {
    "system".into()
}
fn default_controller() -> Controller {
    Controller::Roborio
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default)]
    pub workspace: Option<PathBuf>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub display_name: String,
    #[serde(default = "device")]
    pub device_id: String,
    #[serde(default = "interval")]
    pub reconcile_seconds: u64,
    #[serde(default = "default_team")]
    pub team_number: u32,
    /// The control system toggle.
    #[serde(default = "default_controller")]
    pub controller: Controller,
    #[serde(default)]
    pub roborio: ProfileOverride,
    #[serde(default)]
    pub systemcore: ProfileOverride,
    /// AdvantageScope app or exe; unset means find it, or use the file association.
    #[serde(default)]
    pub advantagescope_path: Option<PathBuf>,
    #[serde(default)]
    pub staging_dir: Option<PathBuf>,
    #[serde(default)]
    pub cache_dir: Option<PathBuf>,
    /// Pull new logs as soon as the robot is found.
    #[serde(default)]
    pub auto_pull: bool,
    /// Skip `..._TBD_...` leftovers when pulling and importing.
    #[serde(default = "default_true")]
    pub skip_temp: bool,
    #[serde(default = "default_parallel")]
    pub parallel_uploads: u8,
    /// Upload limit in kilobytes per second; 0 means no limit.
    #[serde(default)]
    pub bandwidth_limit_kbps: u32,
    /// "system", "dark" or "light".
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Offer new files from the Driver Station log folder.
    #[serde(default = "default_true")]
    pub watch_driver_station: bool,
    #[serde(default)]
    pub first_run_done: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        serde_json::from_str("{}").expect("defaults")
    }
}

fn device() -> String {
    ulid::Ulid::new().to_string()
}
fn interval() -> u64 {
    15
}
impl AppConfig {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn profile_override(&self, c: Controller) -> &ProfileOverride {
        match c {
            Controller::Systemcore => &self.systemcore,
            _ => &self.roborio,
        }
    }

    /// Check values coming from the Settings form.
    pub fn validate(&self) -> std::result::Result<(), String> {
        if !(1..=9999).contains(&self.team_number) {
            return Err("Team numbers run from 1 to 9999.".into());
        }
        if !(2..=3600).contains(&self.reconcile_seconds) {
            return Err("Choose a refresh interval between 2 and 3600 seconds.".into());
        }
        for p in [&self.staging_dir, &self.cache_dir, &self.advantagescope_path].into_iter().flatten() {
            if !p.is_absolute() {
                return Err(format!("Use a full path, not {}.", p.display()));
            }
        }
        if !(1..=8).contains(&self.parallel_uploads) {
            return Err("Parallel uploads can be 1 to 8.".into());
        }
        if !matches!(self.theme.as_str(), "system" | "dark" | "light") {
            return Err("Theme is system, dark, or light.".into());
        }
        for ov in [&self.roborio, &self.systemcore] {
            if let Some(a) = &ov.address {
                if a.trim().chars().any(|c| c.is_whitespace() || c == '/') {
                    return Err(format!("{a} isn't a robot address. Use a name like robot.local or an IP."));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sensible() {
        let c = AppConfig::default();
        assert_eq!(c.team_number, 3506);
        assert_eq!(c.controller, Controller::Roborio);
        assert!(c.skip_temp && c.watch_driver_station);
        assert_eq!(c.parallel_uploads, 2);
        assert!(c.validate().is_ok());
    }

    #[test]
    fn validates_settings() {
        let mut c = AppConfig { team_number: 0, ..Default::default() };
        assert!(c.validate().is_err());
        c.team_number = 3506;
        c.staging_dir = Some("relative".into());
        assert!(c.validate().is_err());
        c.staging_dir = None;
        c.roborio.address = Some("http://x".into());
        assert!(c.validate().is_err());
    }

    #[test]
    fn round_trips_and_tolerates_old_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.json");
        let c = AppConfig { controller: Controller::Systemcore, ..Default::default() };
        c.save(&p).unwrap();
        assert_eq!(AppConfig::load(&p).controller, Controller::Systemcore);
        std::fs::write(&p, br#"{"folderId":"0Abc"}"#).unwrap();
        assert_eq!(AppConfig::load(&p).team_number, 3506, "missing fields take defaults");
    }
}
