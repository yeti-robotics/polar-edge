//! Getting logs off the robot. A `LogSource` lists, copies, and (only when the
//! user allows it, after a verified upload) deletes log files. `SftpSource`
//! talks to a real roboRIO or Systemcore over SSH/SFTP; `FakeRobot` stands in
//! for either in tests and demo mode.

pub mod fake;
pub mod ledger;
pub mod profiles;
pub mod pull;
pub mod sftp;

use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::error::{Error, Result};
use crate::logmeta::Controller;
pub use profiles::{effective_profile, Profile, ProfileOverride};

/// How long to wait for port 22 on each candidate address.
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RobotFile {
    /// Full remote path, e.g. `/home/lvuser/logs/FRC_20260315_183012.wpilog`.
    pub path: String,
    pub name: String,
    /// The log folder it was found in.
    pub dir: String,
    pub size: u64,
    /// Unix seconds, from the robot's clock.
    pub mtime: i64,
}

#[allow(async_fn_in_trait)]
pub trait LogSource: Send + Sync {
    fn controller(&self) -> Controller;
    fn address(&self) -> &str;
    /// Every `.wpilog` file in the profile's log folders. Missing folders are skipped.
    async fn list(&self) -> Result<Vec<RobotFile>>;
    /// Current (size, mtime) of a file, or `None` if it is gone.
    async fn stat(&self, path: &str) -> Result<Option<(u64, i64)>>;
    /// Copy a file to `dest`, streaming. Returns the md5 of the bytes written.
    async fn fetch(&self, path: &str, dest: &Path, progress: &(dyn Fn(u64) + Send + Sync)) -> Result<String>;
    async fn remove(&self, path: &str) -> Result<()>;
}

/// An open connection to a robot.
pub enum RobotConn {
    Sftp(sftp::SftpSource),
    Fake(fake::FakeConn),
}

macro_rules! delegate {
    ($self:ident, $r:ident => $e:expr) => {
        match $self {
            RobotConn::Sftp($r) => $e,
            RobotConn::Fake($r) => $e,
        }
    };
}

impl LogSource for RobotConn {
    fn controller(&self) -> Controller {
        delegate!(self, r => r.controller())
    }
    fn address(&self) -> &str {
        delegate!(self, r => r.address())
    }
    async fn list(&self) -> Result<Vec<RobotFile>> {
        delegate!(self, r => r.list().await)
    }
    async fn stat(&self, path: &str) -> Result<Option<(u64, i64)>> {
        delegate!(self, r => r.stat(path).await)
    }
    async fn fetch(&self, path: &str, dest: &Path, progress: &(dyn Fn(u64) + Send + Sync)) -> Result<String> {
        delegate!(self, r => r.fetch(path, dest, progress).await)
    }
    async fn remove(&self, path: &str) -> Result<()> {
        delegate!(self, r => r.remove(path).await)
    }
}

/// Real robots on the network, or the demo's pretend ones.
#[derive(Clone)]
pub enum RobotEnv {
    Network,
    Fake(fake::FakeRobots),
}

/// Plain-language reasons, in the app's voice.
pub fn unreachable_message(controller: Controller) -> String {
    let cable = match controller {
        Controller::Systemcore => "Plug in over USB or ethernet, or join the Systemcore's own Wi-Fi in the shop.",
        _ => "Plug in over ethernet or USB in the pits.",
    };
    format!("Can't reach the robot. On the field? The radio blocks this. {cable}")
}

pub fn login_refused_message(profile: &Profile) -> String {
    let name = controller_label(profile.controller);
    format!("The robot answered but refused the {name} login ({}). Check the login in Settings.", profile.username)
}

pub fn controller_label(c: Controller) -> &'static str {
    match c {
        Controller::Systemcore => "Systemcore",
        _ => "roboRIO",
    }
}

/// Is something listening on port 22 at `addr`?
pub async fn probe(addr: &str) -> bool {
    matches!(tokio::time::timeout(PROBE_TIMEOUT, tokio::net::TcpStream::connect((addr, 22))).await, Ok(Ok(_)))
}

impl RobotEnv {
    /// The first address (in profile order) where this profile's robot answers.
    pub async fn find(&self, profile: &Profile) -> Option<String> {
        match self {
            RobotEnv::Fake(f) => f.answering(profile),
            RobotEnv::Network => {
                let checks = profile.addresses.iter().map(|a| async move { probe(a).await.then(|| a.clone()) });
                futures_util::future::join_all(checks).await.into_iter().flatten().next()
            }
        }
    }

    /// Find the robot and log in.
    pub async fn connect(&self, profile: &Profile) -> Result<RobotConn> {
        let addr = self.find(profile).await.ok_or_else(|| Error::Robot(unreachable_message(profile.controller)))?;
        match self {
            RobotEnv::Fake(f) => f.connect(profile, &addr).map(RobotConn::Fake),
            RobotEnv::Network => sftp::SftpSource::connect(profile, &addr).await.map(RobotConn::Sftp),
        }
    }
}
