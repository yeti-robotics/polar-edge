//! SSH/SFTP to a real robot, using the pure-Rust `russh` and `russh-sftp`
//! crates (no OpenSSL or libssh2, so Windows builds need nothing extra).
//! API checked against the installed russh 0.66 and russh-sftp 4.0 sources.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use md5::{Digest, Md5};
use russh::client;
use russh::keys::PublicKeyOrCertificate;
use russh_sftp::client::SftpSession;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{login_refused_message, unreachable_message, LogSource, Profile, RobotFile};
use crate::error::{Error, Result};
use crate::logmeta::{is_log_file, Controller};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const READ_BUF: usize = 256 * 1024;

struct Client;

impl client::Handler for Client {
    type Error = russh::Error;

    /// Robots are reimaged often and get new host keys, and the connection is a
    /// cable or the robot's own network, so any host key is accepted. The key
    /// type is logged for troubleshooting.
    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> std::result::Result<bool, Self::Error> {
        if let PublicKeyOrCertificate::PublicKey { key, .. } = key {
            tracing::debug!(algorithm = %key.algorithm(), "robot host key");
        }
        Ok(true)
    }
}

pub struct SftpSource {
    controller: Controller,
    address: String,
    log_dirs: Vec<String>,
    sftp: SftpSession,
    _handle: client::Handle<Client>,
}

fn robot_err(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Robot(format!("{what}: {e}"))
}

impl SftpSource {
    pub async fn connect(profile: &Profile, address: &str) -> Result<Self> {
        let config = client::Config { inactivity_timeout: Some(Duration::from_secs(60)), ..Default::default() };
        let mut handle = tokio::time::timeout(CONNECT_TIMEOUT, client::connect(Arc::new(config), (address, 22), Client))
            .await
            .map_err(|_| Error::Robot(unreachable_message(profile.controller)))?
            .map_err(|e| robot_err("SSH connection failed", e))?;

        if !authenticate(&mut handle, profile).await? {
            return Err(Error::Robot(login_refused_message(profile)));
        }
        let channel = handle.channel_open_session().await.map_err(|e| robot_err("SSH channel failed", e))?;
        channel.request_subsystem(true, "sftp").await.map_err(|e| robot_err("SFTP not available", e))?;
        let sftp = SftpSession::new(channel.into_stream()).await.map_err(|e| robot_err("SFTP start failed", e))?;
        tracing::info!(address, controller = profile.controller.as_str(), "connected to the robot");
        Ok(Self { controller: profile.controller, address: address.to_string(), log_dirs: profile.log_dirs.clone(), sftp, _handle: handle })
    }
}

/// Password first. The roboRIO's `lvuser` has a blank password, which some
/// servers expect as "none" or keyboard-interactive auth instead, so those are
/// tried next. Real-robot behavior is unverified; see docs/TESTING.md.
async fn authenticate(handle: &mut client::Handle<Client>, p: &Profile) -> Result<bool> {
    let fail = |e: russh::Error| robot_err("SSH login failed", e);
    if handle.authenticate_password(&p.username, &p.password).await.map_err(fail)?.success() {
        return Ok(true);
    }
    if p.password.is_empty() && handle.authenticate_none(&p.username).await.map_err(fail)?.success() {
        return Ok(true);
    }
    let mut reply = handle.authenticate_keyboard_interactive_start(&p.username, None).await.map_err(fail)?;
    for _ in 0..4 {
        match reply {
            client::KeyboardInteractiveAuthResponse::Success => return Ok(true),
            client::KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            client::KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let answers = prompts.iter().map(|_| p.password.clone()).collect();
                reply = handle.authenticate_keyboard_interactive_respond(answers).await.map_err(fail)?;
            }
        }
    }
    Ok(false)
}

impl LogSource for SftpSource {
    fn controller(&self) -> Controller {
        self.controller
    }

    fn address(&self) -> &str {
        &self.address
    }

    async fn list(&self) -> Result<Vec<RobotFile>> {
        let mut out = Vec::new();
        for dir in &self.log_dirs {
            let entries = match self.sftp.read_dir(dir.as_str()).await {
                Ok(e) => e,
                Err(e) => {
                    tracing::debug!(dir, %e, "log folder not readable; skipping");
                    continue;
                }
            };
            for entry in entries {
                let name = entry.file_name();
                let meta = entry.metadata();
                if meta.is_dir() || name.starts_with('.') || !is_log_file(&name) {
                    continue;
                }
                let path = format!("{}/{}", dir.trim_end_matches('/'), name);
                if out.iter().any(|f: &RobotFile| f.path == path) {
                    continue;
                }
                out.push(RobotFile { path, name, dir: dir.clone(), size: meta.size.unwrap_or(0), mtime: meta.mtime.unwrap_or(0) as i64 });
            }
        }
        Ok(out)
    }

    async fn stat(&self, path: &str) -> Result<Option<(u64, i64)>> {
        match self.sftp.metadata(path).await {
            Ok(m) => Ok(Some((m.size.unwrap_or(0), m.mtime.unwrap_or(0) as i64))),
            Err(_) => Ok(None),
        }
    }

    async fn fetch(&self, path: &str, dest: &Path, progress: &(dyn Fn(u64) + Send + Sync)) -> Result<String> {
        let mut src = self.sftp.open(path).await.map_err(|e| robot_err("couldn't open the log on the robot", e))?;
        let mut out = tokio::fs::File::create(dest).await?;
        let mut hasher = Md5::new();
        let mut buf = vec![0u8; READ_BUF];
        let mut total = 0u64;
        loop {
            let n = src.read(&mut buf).await.map_err(|e| robot_err("copy from the robot failed", e))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n]).await?;
            total += n as u64;
            progress(total);
        }
        out.sync_all().await?;
        Ok(format!("{:x}", hasher.finalize()))
    }

    async fn remove(&self, path: &str) -> Result<()> {
        self.sftp.remove_file(path).await.map_err(|e| robot_err("couldn't delete the log on the robot", e))
    }
}
