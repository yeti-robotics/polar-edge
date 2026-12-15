//! Pretend robots for tests and demo mode: an in-memory roboRIO and Systemcore
//! with their own addresses, logins, log folders, and file naming. They check
//! the login like a real robot would, so a test can prove each profile uses its
//! own. Files can be set to keep growing, like a log still being written.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use md5::{Digest, Md5};
use tokio::io::AsyncWriteExt;

use super::profiles::{default_profile, HostOs};
use super::{login_refused_message, LogSource, Profile, RobotFile};
use crate::error::{Error, Result};
use crate::logmeta::{is_log_file, Controller};

struct FakeFile {
    bytes: Vec<u8>,
    mtime: i64,
    /// Grows each time it is looked at, like the log of a running robot program.
    growing: bool,
}

struct State {
    controller: Controller,
    addresses: Vec<String>,
    username: String,
    password: String,
    reachable: bool,
    files: BTreeMap<String, FakeFile>,
    /// Simulated copy speed in bytes per second; 0 is instant.
    read_bps: u64,
    logins: Vec<String>,
    removed: Vec<String>,
}

#[derive(Clone)]
pub struct FakeRobot {
    state: Arc<Mutex<State>>,
}

impl FakeRobot {
    pub fn new(controller: Controller, addresses: &[&str], username: &str, password: &str) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                controller,
                addresses: addresses.iter().map(|s| s.to_string()).collect(),
                username: username.into(),
                password: password.into(),
                reachable: true,
                files: BTreeMap::new(),
                read_bps: 0,
                logins: Vec::new(),
                removed: Vec::new(),
            })),
        }
    }

    /// A roboRIO for team 3506 as WPILib documents it.
    pub fn roborio() -> Self {
        let profile = default_profile(Controller::Roborio, 3506, HostOs::current());
        Self::new(profile.controller, &["roboRIO-3506-FRC.local", "172.22.11.2"], &profile.username, &profile.password)
    }

    /// A Systemcore as the 2027 docs describe it.
    pub fn systemcore() -> Self {
        let profile = default_profile(Controller::Systemcore, 3506, HostOs::current());
        Self::new(profile.controller, &["robot.local", "172.30.0.1"], &profile.username, &profile.password)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn controller(&self) -> Controller {
        self.lock().controller
    }
    pub fn set_reachable(&self, on: bool) {
        self.lock().reachable = on;
    }
    pub fn is_reachable(&self) -> bool {
        self.lock().reachable
    }
    pub fn set_read_speed(&self, bps: u64) {
        self.lock().read_bps = bps;
    }
    pub fn add_file(&self, path: &str, bytes: Vec<u8>, mtime: i64) {
        self.lock().files.insert(path.into(), FakeFile { bytes, mtime, growing: false });
    }
    pub fn add_growing_file(&self, path: &str, bytes: Vec<u8>, mtime: i64) {
        self.lock().files.insert(path.into(), FakeFile { bytes, mtime, growing: true });
    }
    pub fn has_file(&self, path: &str) -> bool {
        self.lock().files.contains_key(path)
    }
    pub fn file_count(&self) -> usize {
        self.lock().files.len()
    }
    /// Usernames that tried to log in, in order.
    pub fn logins(&self) -> Vec<String> {
        self.lock().logins.clone()
    }
    pub fn removed(&self) -> Vec<String> {
        self.lock().removed.clone()
    }

    fn answering(&self, profile: &Profile) -> Option<String> {
        let s = self.lock();
        if !s.reachable {
            return None;
        }
        profile.addresses.iter().find(|a| s.addresses.iter().any(|b| b.eq_ignore_ascii_case(a))).cloned()
    }

    fn connect(&self, profile: &Profile, addr: &str) -> Result<FakeConn> {
        let mut s = self.lock();
        s.logins.push(profile.username.clone());
        if profile.username != s.username || profile.password != s.password {
            return Err(Error::Robot(login_refused_message(profile)));
        }
        Ok(FakeConn { robot: self.clone(), controller: s.controller, address: addr.into(), log_dirs: profile.log_dirs.clone() })
    }
}

/// Both pretend robots. The control system toggle decides which profile is
/// used, and each robot only answers its own profile's addresses.
#[derive(Clone)]
pub struct FakeRobots {
    pub roborio: FakeRobot,
    pub systemcore: FakeRobot,
}

impl FakeRobots {
    pub fn new() -> Self {
        Self { roborio: FakeRobot::roborio(), systemcore: FakeRobot::systemcore() }
    }

    pub fn get(&self, c: Controller) -> &FakeRobot {
        match c {
            Controller::Systemcore => &self.systemcore,
            _ => &self.roborio,
        }
    }

    pub(super) fn answering(&self, profile: &Profile) -> Option<String> {
        self.roborio.answering(profile).or_else(|| self.systemcore.answering(profile))
    }

    pub(super) fn connect(&self, profile: &Profile, addr: &str) -> Result<FakeConn> {
        let robot = if self.roborio.answering(profile).as_deref() == Some(addr) { &self.roborio } else { &self.systemcore };
        robot.connect(profile, addr)
    }
}

impl Default for FakeRobots {
    fn default() -> Self {
        Self::new()
    }
}

pub struct FakeConn {
    robot: FakeRobot,
    controller: Controller,
    address: String,
    log_dirs: Vec<String>,
}

fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

impl LogSource for FakeConn {
    fn controller(&self) -> Controller {
        self.controller
    }

    fn address(&self) -> &str {
        &self.address
    }

    async fn list(&self) -> Result<Vec<RobotFile>> {
        let s = self.robot.lock();
        let mut out = Vec::new();
        for dir in &self.log_dirs {
            for (path, f) in s.files.iter().filter(|(p, _)| parent_dir(p) == dir.trim_end_matches('/')) {
                let name = path.rsplit('/').next().unwrap_or(path).to_string();
                if name.starts_with('.') || !is_log_file(&name) {
                    continue;
                }
                out.push(RobotFile { path: path.clone(), name, dir: dir.clone(), size: f.bytes.len() as u64, mtime: f.mtime });
            }
        }
        Ok(out)
    }

    async fn stat(&self, path: &str) -> Result<Option<(u64, i64)>> {
        let mut s = self.robot.lock();
        let Some(f) = s.files.get_mut(path) else { return Ok(None) };
        if f.growing {
            f.bytes.extend_from_slice(&[0u8; 4096]);
            f.mtime += 1;
        }
        Ok(Some((f.bytes.len() as u64, f.mtime)))
    }

    async fn fetch(&self, path: &str, dest: &Path, progress: &(dyn Fn(u64) + Send + Sync)) -> Result<String> {
        let (bytes, bps) = {
            let s = self.robot.lock();
            let f = s.files.get(path).ok_or_else(|| Error::NotFound(path.into()))?;
            (f.bytes.clone(), s.read_bps)
        };
        let mut out = tokio::fs::File::create(dest).await?;
        let mut h = Md5::new();
        let mut done = 0u64;
        for piece in bytes.chunks(256 * 1024) {
            if bps > 0 {
                tokio::time::sleep(Duration::from_secs_f64(piece.len() as f64 / bps as f64)).await;
            }
            h.update(piece);
            out.write_all(piece).await?;
            done += piece.len() as u64;
            progress(done);
        }
        out.sync_all().await?;
        Ok(format!("{:x}", h.finalize()))
    }

    async fn remove(&self, path: &str) -> Result<()> {
        let mut s = self.robot.lock();
        s.files.remove(path).ok_or_else(|| Error::NotFound(path.into()))?;
        s.removed.push(path.into());
        Ok(())
    }
}

/// A small but real WPILog: a header and a `/Battery/Voltage` double logged at
/// 50 Hz for `seconds`, with Driver Station mode changes and a controller serial, as
/// AdvantageKit logs them. Layout from the WPILib DataLog spec (wpiutil
/// datalog.adoc): "WPILOG", version 1.0, then records of
/// [header byte][entry id][payload size][timestamp us][payload].
///
/// Every fourth seed is a log where the robot sat disabled (enabled for 3 seconds);
/// the rest run a 15 second auto and a 135 second teleop, cut short by the log's end.
/// The serial is one of three, by seed.
pub fn demo_wpilog(seconds: u32, seed: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(512 + seconds as usize * 50 * 25);
    out.extend_from_slice(b"WPILOG");
    out.extend_from_slice(&0x0100u16.to_le_bytes());
    let extra = b"Flash Freeze demo";
    out.extend_from_slice(&(extra.len() as u32).to_le_bytes());
    out.extend_from_slice(extra);
    // Header byte 0x7F: 4-byte entry id, 4-byte payload size, 8-byte timestamp.
    let mut record = |entry: u32, ts: u64, payload: &[u8]| {
        out.push(0x7F);
        out.extend_from_slice(&entry.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&ts.to_le_bytes());
        out.extend_from_slice(payload);
    };
    // Control records (entry 0), type 0 = start: entry id, name, type, metadata.
    let entries: [(u32, &str, &str); 5] = [
        (1, "/Battery/Voltage", "double"),
        (2, "/DriverStation/Enabled", "boolean"),
        (3, "/DriverStation/Autonomous", "boolean"),
        (4, "/DriverStation/Test", "boolean"),
        (5, "/SystemStats/SerialNumber", "string"),
    ];
    for (id, name, ty) in entries {
        let mut start = vec![0u8];
        start.extend_from_slice(&id.to_le_bytes());
        for s in [name, ty, ""] {
            start.extend_from_slice(&(s.len() as u32).to_le_bytes());
            start.extend_from_slice(s.as_bytes());
        }
        record(0, 0, &start);
    }
    record(5, 0, ["03260A73", "0319C2D4", "03260B11"][(seed % 3) as usize].as_bytes());
    // (time in microseconds, entry, on) in time order.
    let sec = |s: f64| (s.min(seconds as f64) * 1e6) as u64;
    let mut changes: Vec<(u64, u32, bool)> = vec![(0, 2, false), (0, 3, false), (0, 4, false)];
    if seed.is_multiple_of(4) {
        changes.extend([(sec(20.0), 2, true), (sec(23.0), 2, false)]);
    } else {
        let start = 10.0 + ((seed * 7) % 50) as f64;
        changes.extend([(sec(start), 3, true), (sec(start), 2, true), (sec(start + 15.0), 3, false), (sec(start + 150.0), 2, false)]);
    }
    let mut next_change = 0;
    for i in 0..seconds * 50 {
        let ts = (i as u64) * 20_000;
        while next_change < changes.len() && changes[next_change].1 > 0 && changes[next_change].0 <= ts {
            let (at, entry, on) = changes[next_change];
            record(entry, at, &[on as u8]);
            next_change += 1;
        }
        let t = i as f64 / 50.0;
        let v = 12.4 - 0.6 * ((t * 0.7 + seed as f64).sin()).abs() - if i % 400 < 20 { 2.5 } else { 0.0 };
        record(1, ts, &v.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::robot::profiles::{default_profile, HostOs};

    #[test]
    fn demo_log_has_a_valid_header_and_reads_back() {
        let b = demo_wpilog(300, 1);
        assert_eq!(&b[..6], b"WPILOG");
        assert_eq!(u16::from_le_bytes([b[6], b[7]]), 0x0100);
        let a = crate::wpilog::analyze_reader(&b[..]).unwrap();
        assert_eq!((a.modes.auto, a.modes.teleop), (15, 135));
        assert!((a.modes.disabled + a.modes.enabled()).abs_diff(300) <= 1, "{:?}", a.modes);
        assert_eq!(a.serial.as_deref(), Some("0319C2D4"));
        // Every fourth log sat disabled.
        let sat = crate::wpilog::analyze_reader(&demo_wpilog(1300, 104)[..]).unwrap();
        assert_eq!((sat.modes.enabled(), sat.serial.as_deref()), (3, Some("03260B11")));
    }

    #[tokio::test]
    async fn each_robot_only_answers_its_own_profile_and_login() {
        let robots = FakeRobots::new();
        let rio = default_profile(Controller::Roborio, 3506, HostOs::Mac);
        let sc = default_profile(Controller::Systemcore, 3506, HostOs::Mac);
        assert_eq!(robots.answering(&rio).as_deref(), Some("roboRIO-3506-FRC.local"));
        assert_eq!(robots.answering(&sc).as_deref(), Some("robot.local"));
        let mut wrong = sc.clone();
        wrong.password = "nope".into();
        assert!(robots.connect(&wrong, "robot.local").is_err());
        robots.connect(&rio, "roboRIO-3506-FRC.local").unwrap();
        assert_eq!(robots.roborio.logins(), ["lvuser"]);
        assert_eq!(robots.systemcore.logins(), ["systemcore"]);
    }
}
