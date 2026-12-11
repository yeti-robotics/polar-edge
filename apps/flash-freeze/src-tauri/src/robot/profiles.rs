//! Control system profiles: where each robot keeps its logs and how to log in.
//! Every value here is a default; Settings can override any of them.
//!
//! Sources, checked 2026-12-04:
//! - roboRIO: WPILib "Downloading and Processing Data Logs" (stable): user `lvuser`,
//!   blank password, `roborio-TEAM-frc.local`, logs in `/home/lvuser/logs` or `/u/logs`.
//!   USB address 172.22.11.2 and static 10.TE.AM.2 from WPILib networking docs.
//! - Systemcore: WPILib 2027 docs, the SystemcoreTesting repo, and AdvantageScope's
//!   downloader: user and password `systemcore`, `robot.local`, Wi-Fi access point
//!   172.30.0.1, USB 172.26.0.1 (Windows) or 172.27.0.1 (macOS and Linux). One 2027
//!   troubleshooting page says 172.28.0.1 / 172.29.0.1 instead, so those are tried
//!   too. Logs in `/home/systemcore/logs`, or `/u/logs` with a USB drive
//!   (SystemcoreTesting lists mounts as `/U`, so `/U/logs` is tried as well).

use serde::{Deserialize, Serialize};

use crate::logmeta::Controller;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub controller: Controller,
    /// Addresses to try, in order.
    pub addresses: Vec<String>,
    pub username: String,
    pub password: String,
    /// Log folders to read, in order. Missing folders are skipped.
    pub log_dirs: Vec<String>,
}

/// User overrides for one profile, from Settings. Empty fields use the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProfileOverride {
    /// Tried before the defaults.
    pub address: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    /// Replaces the default folders when not empty.
    pub log_dirs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    Windows,
    Mac,
    Linux,
}

impl HostOs {
    pub fn current() -> Self {
        if cfg!(windows) {
            HostOs::Windows
        } else if cfg!(target_os = "macos") {
            HostOs::Mac
        } else {
            HostOs::Linux
        }
    }
}

/// `10.TE.AM.2` for a team number (3506 is 10.35.6.2, 254 is 10.2.54.2).
pub fn team_static_address(team: u32) -> String {
    format!("10.{}.{}.2", team / 100, team % 100)
}

pub fn default_profile(controller: Controller, team: u32, os: HostOs) -> Profile {
    match controller {
        Controller::Systemcore => {
            let usb: &[&str] = match os {
                HostOs::Windows => &["172.26.0.1", "172.28.0.1"],
                HostOs::Mac | HostOs::Linux => &["172.27.0.1", "172.29.0.1"],
            };
            let mut addresses = vec!["robot.local".to_string(), "172.30.0.1".to_string()];
            addresses.extend(usb.iter().map(|s| s.to_string()));
            addresses.push(team_static_address(team));
            Profile {
                controller,
                addresses,
                username: "systemcore".into(),
                password: "systemcore".into(),
                log_dirs: vec!["/home/systemcore/logs".into(), "/u/logs".into(), "/U/logs".into()],
            }
        }
        // roboRIO is the default for anything unknown.
        _ => Profile {
            controller: Controller::Roborio,
            addresses: vec![format!("roboRIO-{team}-FRC.local"), team_static_address(team), "172.22.11.2".into()],
            username: "lvuser".into(),
            password: String::new(),
            log_dirs: vec!["/u/logs".into(), "/home/lvuser/logs".into()],
        },
    }
}

/// The profile to use: defaults with the user's overrides applied.
pub fn effective_profile(controller: Controller, team: u32, ov: &ProfileOverride) -> Profile {
    let mut p = default_profile(controller, team, HostOs::current());
    if let Some(a) = ov.address.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        p.addresses.retain(|x| x != a);
        p.addresses.insert(0, a.to_string());
    }
    if let Some(u) = ov.username.as_ref().filter(|s| !s.trim().is_empty()) {
        p.username = u.trim().to_string();
    }
    if let Some(pw) = &ov.password {
        p.password = pw.clone();
    }
    let dirs: Vec<String> = ov.log_dirs.iter().map(|d| d.trim().to_string()).filter(|d| d.starts_with('/')).collect();
    if !dirs.is_empty() {
        p.log_dirs = dirs;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roborio_defaults() {
        let p = default_profile(Controller::Roborio, 3506, HostOs::Windows);
        assert_eq!(p.addresses, ["roboRIO-3506-FRC.local", "10.35.6.2", "172.22.11.2"]);
        assert_eq!((p.username.as_str(), p.password.as_str()), ("lvuser", ""));
        assert_eq!(p.log_dirs, ["/u/logs", "/home/lvuser/logs"]);
    }

    #[test]
    fn systemcore_picks_the_usb_address_by_os() {
        let win = default_profile(Controller::Systemcore, 3506, HostOs::Windows);
        let mac = default_profile(Controller::Systemcore, 3506, HostOs::Mac);
        assert_eq!(win.addresses[..3], ["robot.local", "172.30.0.1", "172.26.0.1"]);
        assert_eq!(mac.addresses[..3], ["robot.local", "172.30.0.1", "172.27.0.1"]);
        assert!(mac.addresses.contains(&"172.29.0.1".to_string()), "the alternate doc address is tried too");
        assert_eq!((mac.username.as_str(), mac.password.as_str()), ("systemcore", "systemcore"));
        assert_eq!(mac.log_dirs[0], "/home/systemcore/logs");
    }

    #[test]
    fn team_addresses() {
        assert_eq!(team_static_address(3506), "10.35.6.2");
        assert_eq!(team_static_address(254), "10.2.54.2");
        assert_eq!(team_static_address(9999), "10.99.99.2");
    }

    #[test]
    fn overrides_win() {
        let ov = ProfileOverride {
            address: Some(" 10.35.6.2 ".into()),
            username: Some("admin".into()),
            password: Some("pw".into()),
            log_dirs: vec!["/media/sda1/logs".into(), "relative".into()],
        };
        let p = effective_profile(Controller::Roborio, 3506, &ov);
        assert_eq!(p.addresses[0], "10.35.6.2");
        assert_eq!(p.addresses.iter().filter(|a| *a == "10.35.6.2").count(), 1);
        assert_eq!((p.username.as_str(), p.password.as_str()), ("admin", "pw"));
        assert_eq!(p.log_dirs, ["/media/sda1/logs"], "relative paths are ignored");
    }
}
