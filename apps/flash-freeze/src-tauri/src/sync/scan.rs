//! Reading the inside of logs that are already in Drive, so their Driver Station
//! mode times and serial numbers show up too. New uploads are read as they go
//! (see `queue::runner`); this catches up the ones from before.
//!
//! Each log is downloaded, read, and the results saved to the file's Drive
//! properties (so the whole team sees them). A log that wasn't already in the
//! download cache is deleted again afterwards: reading a whole season must not
//! fill the disk.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use serde::Serialize;

use super::Library;
use crate::download::cache_path;
use crate::drive::DriveApi;
use crate::error::{Error, Result};
use crate::logmeta::LogMeta;

/// Logs read at once: each is a download, so a few is plenty.
const PARALLEL: usize = 3;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStatus {
    pub running: bool,
    /// Logs this scan set out to read.
    pub total: u32,
    pub done: u32,
    pub failed: u32,
    /// The log being read now.
    pub current: Option<String>,
    pub last_error: Option<String>,
}

/// What a scan would do right now.
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UnreadCounts {
    /// Logs not read yet that this person can save results to.
    pub readable: u32,
    /// Logs not read yet that Drive won't let this person edit, so they're left for someone who can.
    pub locked: u32,
}

fn guard(m: &Mutex<ScanStatus>) -> std::sync::MutexGuard<'_, ScanStatus> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl<D: DriveApi> Library<D> {
    pub fn unread_counts(&self) -> Result<UnreadCounts> {
        let unread = self.index.unscanned()?;
        let readable = unread.iter().filter(|(_, can_edit)| *can_edit).count() as u32;
        Ok(UnreadCounts { readable, locked: unread.len() as u32 - readable })
    }

    /// Read every log that hasn't been read, newest first. `report` hears about
    /// each step. Stops early when `stop` is raised. One log failing never stops
    /// the rest; an expired sign-in does.
    pub async fn scan_logs(&self, stop: &AtomicBool, report: &(dyn Fn(ScanStatus) + Sync)) -> Result<ScanStatus> {
        let todo: Vec<String> = self.index.unscanned()?.into_iter().filter(|(_, can_edit)| *can_edit).map(|(id, _)| id).collect();
        let status = Mutex::new(ScanStatus { running: true, total: todo.len() as u32, ..Default::default() });
        let fatal: Mutex<Option<Error>> = Mutex::new(None);
        let next = AtomicUsize::new(0);
        report(guard(&status).clone());

        let worker = || async {
            loop {
                if stop.load(Ordering::Relaxed) || fatal.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                    break;
                }
                let Some(id) = todo.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                guard(&status).current = self.index.log(id).ok().flatten().map(|r| r.name);
                let result = self.read_one(id).await;
                let snapshot = {
                    let mut s = guard(&status);
                    match result {
                        Ok(()) => s.done += 1,
                        Err(Error::SignInExpired) => *fatal.lock().unwrap_or_else(|e| e.into_inner()) = Some(Error::SignInExpired),
                        Err(e) => {
                            tracing::warn!(log = ?s.current, %e, "could not read a log");
                            s.failed += 1;
                            s.last_error = Some(e.to_string());
                        }
                    }
                    s.clone()
                };
                report(snapshot);
            }
        };
        futures_util::future::join_all((0..PARALLEL).map(|_| worker())).await;

        let mut done = guard(&status).clone();
        done.running = false;
        done.current = None;
        tracing::info!(read = done.done, failed = done.failed, of = done.total, "log scan finished");
        report(done.clone());
        match fatal.into_inner().unwrap_or_else(|e| e.into_inner()) {
            Some(e) => Err(e),
            None => Ok(done),
        }
    }

    /// Download one log (unless it's already cached), read it, and save what it says.
    async fn read_one(&self, id: &str) -> Result<()> {
        let row = self.index.log(id)?.ok_or_else(|| Error::NotFound(id.into()))?;
        let cached = cache_path(&self.cache_dir(), &row.id, &row.name);
        let was_cached = cached.exists();
        let path = self.ensure_local(id).await?;
        let reading = {
            let path = path.clone();
            tokio::task::spawn_blocking(move || crate::wpilog::analyze(&path)).await
        };
        if !was_cached {
            let _ = std::fs::remove_file(&path);
            if let Some(dir) = path.parent() {
                let _ = std::fs::remove_dir(dir);
            }
        }
        let analysis = reading.map_err(|e| Error::Io(std::io::Error::other(e.to_string())))??;

        // Read the file from Drive, not the catalog: a teammate may have edited it since.
        let current = self.drive.get_file(id).await?;
        if !current.can_edit {
            return Err(Error::NotAllowed("you can view this log but not edit it in Drive".into()));
        }
        let old = LogMeta::from_remote(&current);
        let new = LogMeta { modes: Some(analysis.modes), serial: analysis.serial.or_else(|| old.serial.clone()), ..old.clone() };
        self.commit_meta(current, &old, &new).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::library;
    use super::*;
    use crate::drive::fake::FakeDrive;
    use crate::logmeta::{props, Modes, Source};
    use crate::wpilog::tests::Writer;

    /// A log where the robot is enabled at 10 s for `drove` seconds, and which runs `total` seconds.
    fn log_bytes(total: f64, drove: f64, serial: Option<&str>) -> Vec<u8> {
        let mut w = Writer::new();
        let en = w.start("/DriverStation/Enabled", "boolean");
        let ser = serial.map(|_| w.start("/SystemStats/SerialNumber", "string"));
        let v = w.start("/Battery/Voltage", "double");
        w.bool(en, 0.0, false);
        if let (Some(id), Some(s)) = (ser, serial) {
            w.text(id, 0.0, s);
        }
        w.bool(en, 10.0, true);
        w.bool(en, 10.0 + drove, false);
        w.noise(v, total);
        w.out
    }

    fn seed(drive: &FakeDrive, name: &str, bytes: &[u8]) -> String {
        let m = LogMeta::from_filename(name, None, Source::Robot);
        let root = drive.drive_id.clone();
        drive.seed_file(&root, name, bytes, m.to_properties(&format!("md5-{name}"), "J"), None)
    }

    #[tokio::test]
    async fn reads_old_logs_saves_to_drive_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeDrive::new("casey@team.org");
        let sat = seed(&drive, "FRC_20260321_141503.wpilog", &log_bytes(1300.0, 5.0, Some("03260a73")));
        let drove = seed(&drive, "FRC_20260321_150000_NCWAK_Q13.wpilog", &log_bytes(300.0, 150.0, None));
        let junk = seed(&drive, "FRC_20260322_150000.wpilog", b"definitely not a log");
        let lib = library(drive.clone(), dir.path());
        lib.refresh().await.unwrap();
        assert_eq!(lib.unread_counts().unwrap(), UnreadCounts { readable: 3, locked: 0 });

        let seen = Mutex::new(Vec::new());
        let status = lib.scan_logs(&AtomicBool::new(false), &|s| seen.lock().unwrap().push(s)).await.unwrap();
        assert_eq!((status.total, status.done, status.failed, status.running), (3, 3, 0, false));
        assert!(seen.lock().unwrap().first().unwrap().running);
        assert!(!seen.lock().unwrap().last().unwrap().running);

        let row = lib.index.log(&sat).unwrap().unwrap();
        assert_eq!(row.modes, Some(Modes { disabled: 1295, auto: 0, teleop: 5, test: 0 }));
        assert_eq!(row.serial.as_deref(), Some("03260A73"));
        assert_eq!(lib.index.log(&drove).unwrap().unwrap().modes.unwrap().enabled(), 150);
        assert_eq!(lib.index.log(&junk).unwrap().unwrap().modes, Some(Modes::default()), "unreadable counts as read");

        // The results are in Drive, so another PC sees them after one poll.
        let other_dir = tempfile::tempdir().unwrap();
        let other = library(drive.as_user("jordan@team.org"), other_dir.path());
        other.refresh().await.unwrap();
        assert_eq!(other.index.log(&sat).unwrap().unwrap().serial.as_deref(), Some("03260A73"));
        assert!(drive.all_files().iter().any(|f| f.app_properties.get(props::MODES).is_some_and(|m| m == "1295,0,5,0")));

        // Nothing is left in the download cache, and a second scan has nothing to do.
        let left: Vec<_> = std::fs::read_dir(lib.cache_dir()).map(|d| d.flatten().collect()).unwrap_or_default();
        assert!(left.is_empty(), "{left:?}");
        assert_eq!(lib.unread_counts().unwrap().readable, 0);
        let again = lib.scan_logs(&AtomicBool::new(false), &|_| {}).await.unwrap();
        assert_eq!(again.total, 0);
    }

    #[tokio::test]
    async fn leaves_alone_logs_you_cannot_edit_and_stops_when_told() {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeDrive::new("lead@team.org");
        let locked = seed(&drive, "FRC_20260321_141503.wpilog", &log_bytes(100.0, 20.0, None));
        let free = seed(&drive, "FRC_20260322_141503.wpilog", &log_bytes(100.0, 20.0, None));
        drive.restrict(&locked);
        let lib = library(drive.clone(), dir.path());
        lib.refresh().await.unwrap();
        assert_eq!(lib.unread_counts().unwrap(), UnreadCounts { readable: 1, locked: 1 });

        // Raised before it starts: nothing is read.
        let none = lib.scan_logs(&AtomicBool::new(true), &|_| {}).await.unwrap();
        assert_eq!(none.done, 0);
        let s = lib.scan_logs(&AtomicBool::new(false), &|_| {}).await.unwrap();
        assert_eq!((s.total, s.done), (1, 1));
        assert!(lib.index.log(&free).unwrap().unwrap().modes.is_some());
        assert!(lib.index.log(&locked).unwrap().unwrap().modes.is_none());
    }

    #[tokio::test]
    async fn keeps_a_log_that_was_already_downloaded() {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeDrive::new("a@team.org");
        let id = seed(&drive, "FRC_20260321_141503.wpilog", &log_bytes(100.0, 20.0, None));
        let lib = library(drive.clone(), dir.path());
        lib.refresh().await.unwrap();
        let p = lib.ensure_local(&id).await.unwrap();
        lib.scan_logs(&AtomicBool::new(false), &|_| {}).await.unwrap();
        assert!(p.exists(), "a copy you already had is yours to keep");
    }
}
