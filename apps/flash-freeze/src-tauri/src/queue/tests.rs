//! Queue and pull integration tests against the fake Drive and fake robots.
//! No Google account or robot needed.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::runner::{recover, tick, AppLibrary};
use super::*;
use crate::drive::fake::FakeDrive;
use crate::logmeta::{Controller, Source};
use crate::robot::fake::{demo_wpilog, FakeRobots};
use crate::robot::profiles::{default_profile, HostOs};
use crate::robot::pull::{self, PullOptions, Status};
use crate::robot::RobotEnv;
use crate::sync::tests::app_library;

pub(crate) fn events() -> (EventSink, Arc<Mutex<Vec<QueueEvent>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let l = log.clone();
    (Arc::new(move |e| l.lock().unwrap().push(e)), log)
}

/// Run the queue until nothing is queued or running. Backoff timers are
/// fast-forwarded so retry tests take milliseconds, not minutes.
pub(crate) async fn wait_idle(lib: &Arc<AppLibrary>, queue: &Arc<Queue>) {
    for _ in 0..1000 {
        for mut j in lib.index.jobs_in(&[JobState::Queued]).unwrap() {
            if j.next_attempt_ms > now_ms() {
                j.next_attempt_ms = 0;
                lib.index.put_job(&j).unwrap();
            }
        }
        tick(queue, lib).unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        let queued = lib.index.jobs_in(&[JobState::Queued, JobState::Uploading, JobState::Verifying]).unwrap();
        if queue.running_count() == 0 && queued.is_empty() {
            return;
        }
    }
    panic!("queue never went idle: {:?}", lib.index.jobs().unwrap().iter().map(|j| (&j.name, j.state, &j.error)).collect::<Vec<_>>());
}

/// Put a file in the library's staging folder and queue it, as a source would.
fn stage(lib: &AppLibrary, queue: &Queue, name: &str, bytes: &[u8]) -> Job {
    let dir = lib.staging_dir().join(ulid::Ulid::new().to_string());
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    let md5 = crate::drive::md5_file(&p).unwrap();
    queue.enqueue(lib, &p, name, &md5, bytes.len() as u64, LogMeta::from_filename(name, None, Source::Folder), None).unwrap()
}

fn big(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

#[tokio::test]
async fn uploads_verify_and_land_in_the_year_folder() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    let lib = app_library(drive.clone(), dir.path());
    let (sink, log) = events();
    let queue = Arc::new(Queue::new(2, 0, sink));
    let job = stage(&lib, &queue, "FRC_20260321_141503_NCWAK_Q12.wpilog", &big(3_000_000, 1));
    wait_idle(&lib, &queue).await;

    let done = lib.index.job(&job.id).unwrap().unwrap();
    assert_eq!(done.state, JobState::Done, "{:?}", done.error);
    let f = drive.get_file(done.drive_file_id.as_deref().unwrap()).await.unwrap();
    assert_eq!(f.md5.as_deref(), Some(job.md5.as_str()));
    let year = lib.index.folder_named(&lib.root_id, "2026").unwrap().expect("2026 folder made");
    assert_eq!(f.parent.as_deref(), Some(year.as_str()));
    assert_eq!(f.prop("ffEvent"), Some("NCWAK"));
    assert_eq!(f.prop("ffBy"), Some("casey@team.org"));
    assert!(lib.index.log(&f.id).unwrap().is_some(), "in the catalog at once, no poll needed");
    assert!(log.lock().unwrap().iter().any(|e| matches!(e, QueueEvent::Verified { .. })), "the UI is told to freeze the row");
    let cached = crate::download::cache_path(&lib.cache_dir(), &f.id, &f.name);
    assert!(cached.exists(), "the staged copy becomes the cached copy");
    assert!(!job.src.exists());
}

#[tokio::test]
async fn the_same_bytes_upload_again_after_the_uploaded_log_left_drive() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    let lib = app_library(drive.clone(), dir.path());
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(2, 0, sink));
    let bytes = big(300_000, 7);
    let first = stage(&lib, &queue, "FRC_20260321_141503_NCWAK_Q12.wpilog", &bytes);
    wait_idle(&lib, &queue).await;
    let done = lib.index.job(&first.id).unwrap().unwrap();
    assert_eq!(done.state, JobState::Done, "{:?}", done.error);

    // Someone trashes it in Drive and the catalog catches up.
    let id = done.drive_file_id.clone().unwrap();
    drive.trash_file(&id).await.unwrap();
    lib.index.apply_remote(&[], std::slice::from_ref(&id)).unwrap();
    assert!(lib.index.log_with_md5(&first.md5).unwrap().is_none());

    let again = stage(&lib, &queue, "FRC_20260321_141503_NCWAK_Q12.wpilog", &bytes);
    assert_ne!(again.state, JobState::Duplicate, "a finished upload is not a pending one");
    wait_idle(&lib, &queue).await;
    let redone = lib.index.job(&again.id).unwrap().unwrap();
    assert_eq!(redone.state, JobState::Done, "{:?}", redone.error);

    // Still deduplicated while the first copy is waiting to upload.
    drive.fail_next_requests(1000);
    let other = big(300_000, 9);
    let a = stage(&lib, &queue, "FRC_20260322_101010_NCWAK_Q13.wpilog", &other);
    let b = stage(&lib, &queue, "FRC_20260322_101010_NCWAK_Q13.wpilog", &other);
    assert_ne!(a.state, JobState::Duplicate);
    assert_eq!(b.state, JobState::Duplicate, "same bytes already queued");
    drive.fail_next_requests(0);
}

#[tokio::test]
async fn an_uploaded_log_carries_its_mode_times_and_serial_into_drive() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    let lib = app_library(drive.clone(), dir.path());
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(2, 0, sink));

    // Disabled 0-20 s, auto 20-35 s, teleop 35-170 s, then disabled to the end at 200 s.
    let mut w = crate::wpilog::tests::Writer::new();
    let en = w.start("/DriverStation/Enabled", "boolean");
    let au = w.start("/DriverStation/Autonomous", "boolean");
    let serial = w.start("/SystemStats/SerialNumber", "string");
    let v = w.start("/Battery/Voltage", "double");
    w.text(serial, 0.0, "03260A73");
    w.bool(en, 0.0, false);
    w.bool(au, 0.0, false);
    w.bool(au, 20.0, true);
    w.bool(en, 20.0, true);
    w.bool(au, 35.0, false);
    w.bool(en, 170.0, false);
    w.noise(v, 200.0);

    let job = stage(&lib, &queue, "akit_26-05-01_15-51-52_hopper_q83.wpilog", &w.out);
    wait_idle(&lib, &queue).await;
    let done = lib.index.job(&job.id).unwrap().unwrap();
    assert_eq!(done.state, JobState::Done, "{:?}", done.error);

    let f = drive.get_file(done.drive_file_id.as_deref().unwrap()).await.unwrap();
    assert_eq!(f.prop("ffModes"), Some("50,15,135,0"));
    assert_eq!(f.prop("ffSerial"), Some("03260A73"));
    let row = lib.index.log(&f.id).unwrap().unwrap();
    assert_eq!(row.modes.map(|m| (m.disabled, m.auto, m.teleop)), Some((50, 15, 135)));
    assert_eq!(row.serial.as_deref(), Some("03260A73"));
    assert_eq!(lib.unread_counts().unwrap().readable, 0, "nothing left for the scan button");
}

#[tokio::test]
async fn a_file_that_is_not_a_wpilog_still_uploads() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    let lib = app_library(drive.clone(), dir.path());
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(1, 0, sink));
    let job = stage(&lib, &queue, "FRC_20260321_141503.wpilog", b"just some bytes");
    wait_idle(&lib, &queue).await;
    let done = lib.index.job(&job.id).unwrap().unwrap();
    assert_eq!(done.state, JobState::Done);
    let f = drive.get_file(done.drive_file_id.as_deref().unwrap()).await.unwrap();
    assert_eq!(f.prop("ffModes"), Some("0,0,0,0"), "marked as read, so the scan won't fetch it again");
    assert_eq!(f.prop("ffSerial"), None);
}

#[tokio::test]
async fn killing_the_app_mid_upload_resumes_without_loss_or_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.sqlite");
    let drive = FakeDrive::new("casey@team.org");
    drive.set_upload_speed(20_000_000); // slow enough to kill part way
    let bytes = big(8_000_000, 7);
    let job_id;
    {
        let lib = app_library(drive.clone(), dir.path());
        let lib = Arc::new(crate::sync::Library { index: crate::index::Index::open(&db).unwrap(), ..Arc::try_unwrap(lib).ok().unwrap() });
        let (sink, _) = events();
        let queue = Arc::new(Queue::new(1, 0, sink));
        job_id = stage(&lib, &queue, "FRC_20260321_141503_NCWAK_Q12.wpilog", &bytes).id;
        tick(&queue, &lib).unwrap();
        // Wait until some bytes are on the server, then "kill" everything.
        for _ in 0..200 {
            if lib.index.job(&job_id).unwrap().unwrap().session.is_some() && drive.open_sessions() == 1 {
                tokio::time::sleep(Duration::from_millis(80)).await;
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        queue.pause_all(); // the closest a test gets to pulling the plug: tasks stop mid-chunk
        tokio::time::sleep(Duration::from_millis(50)).await;
        let j = lib.index.job(&job_id).unwrap().unwrap();
        assert!(j.session.is_some(), "the session was journaled before the bytes");
        // Simulate the crash leaving the row mid-upload.
        let mut stuck = j.clone();
        stuck.state = JobState::Uploading;
        lib.index.put_job(&stuck).unwrap();
    }
    assert!(drive.all_files().is_empty(), "nothing finished before the kill");

    // Restart: a new app on the same database.
    drive.set_upload_speed(0);
    let lib = app_library(drive.clone(), dir.path());
    let lib = Arc::new(crate::sync::Library { index: crate::index::Index::open(&db).unwrap(), ..Arc::try_unwrap(lib).ok().unwrap() });
    assert_eq!(recover(&lib).unwrap(), 1);
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(1, 0, sink));
    wait_idle(&lib, &queue).await;

    let j = lib.index.job(&job_id).unwrap().unwrap();
    assert_eq!(j.state, JobState::Done, "{:?}", j.error);
    let files = drive.files_named("FRC_20260321_141503_NCWAK_Q12.wpilog");
    assert_eq!(files.len(), 1, "stored once");
    assert_eq!(drive.content(&files[0].id).unwrap(), bytes, "byte for byte");
}

#[tokio::test]
async fn unplugged_wifi_retries_and_resumes_from_the_server_offset() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    let lib = app_library(drive.clone(), dir.path());
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(1, 0, sink));
    let bytes = big(5_000_000, 3);
    drive.drop_upload_after(2_000_000);
    let job = stage(&lib, &queue, "FRC_20260315_183012.wpilog", &bytes);
    wait_idle(&lib, &queue).await;
    let j = lib.index.job(&job.id).unwrap().unwrap();
    assert_eq!(j.state, JobState::Done);
    assert_eq!(j.attempts, 1, "one failed attempt, then success");
    let f = &drive.files_named("FRC_20260315_183012.wpilog")[0];
    assert_eq!(drive.content(&f.id).unwrap(), bytes);
}

#[tokio::test]
async fn a_checksum_mismatch_is_never_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    let lib = app_library(drive.clone(), dir.path());
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(1, 0, sink));
    drive.corrupt_next_upload();
    let job = stage(&lib, &queue, "FRC_20260315_183012.wpilog", &big(600_000, 9));
    wait_idle(&lib, &queue).await;
    let j = lib.index.job(&job.id).unwrap().unwrap();
    assert_eq!(j.state, JobState::Done);
    assert_eq!(j.attempts, 1, "the mangled upload was retried");
    let files = drive.files_named("FRC_20260315_183012.wpilog");
    assert_eq!(files.len(), 1, "the bad copy went to the trash");
    assert_eq!(files[0].md5.as_deref(), Some(job.md5.as_str()));
}

#[tokio::test]
async fn server_errors_back_off_then_succeed_and_permanent_errors_stop() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    let lib = app_library(drive.clone(), dir.path());
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(1, 0, sink));
    drive.fail_next_requests(3);
    let job = stage(&lib, &queue, "FRC_20260315_183012.wpilog", &big(100_000, 1));
    wait_idle(&lib, &queue).await;
    let j = lib.index.job(&job.id).unwrap().unwrap();
    assert_eq!(j.state, JobState::Done);
    assert!(j.attempts >= 1);

    // A viewer can't upload: that needs a person, not endless retries.
    drive.set_role("casey@team.org", crate::drive::fake::Role::Viewer);
    let j2 = stage(&lib, &queue, "FRC_20260316_183012.wpilog", &big(1000, 2));
    wait_idle(&lib, &queue).await;
    let j2 = lib.index.job(&j2.id).unwrap().unwrap();
    assert_eq!(j2.state, JobState::Failed);
    assert!(j2.error.as_deref().unwrap_or_default().contains("insufficient"));
}

#[tokio::test]
async fn an_expired_session_starts_over_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    let lib = app_library(drive.clone(), dir.path());
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(1, 0, sink));
    let bytes = big(400_000, 4);
    let mut job = stage(&lib, &queue, "FRC_20260315_183012.wpilog", &bytes);
    job.session = Some("https://fake.upload/session/stale".into());
    job.attempts = 1;
    lib.index.put_job(&job).unwrap();
    wait_idle(&lib, &queue).await;
    assert_eq!(lib.index.job(&job.id).unwrap().unwrap().state, JobState::Done);
    assert_eq!(drive.files_named("FRC_20260315_183012.wpilog").len(), 1);
}

#[tokio::test]
async fn a_lost_create_response_is_found_by_the_job_key() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    let lib = app_library(drive.clone(), dir.path());
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(1, 0, sink));
    let job = stage(&lib, &queue, "FRC_20260315_183012.wpilog", &big(300_000, 5));
    wait_idle(&lib, &queue).await;
    // Pretend the app never heard back: forget the result and run again.
    let mut j = lib.index.job(&job.id).unwrap().unwrap();
    let cached = crate::download::cache_path(&lib.cache_dir(), j.drive_file_id.as_deref().unwrap(), &j.name);
    std::fs::copy(&cached, &j.src).unwrap();
    j.state = JobState::Queued;
    j.drive_file_id = None;
    j.session = None;
    j.attempts = 1;
    lib.index.put_job(&j).unwrap();
    lib.index.apply_remote(&[], &[cached.parent().unwrap().file_name().unwrap().to_string_lossy().to_string()]).unwrap();
    wait_idle(&lib, &queue).await;
    assert_eq!(drive.files_named("FRC_20260315_183012.wpilog").len(), 1, "no second copy");
}

#[tokio::test]
async fn pause_resume_and_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    drive.set_upload_speed(4_000_000);
    let lib = app_library(drive.clone(), dir.path());
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(1, 0, sink));
    let a = stage(&lib, &queue, "FRC_20260315_183012.wpilog", &big(2_000_000, 1));
    let b = stage(&lib, &queue, "FRC_20260316_183012.wpilog", &big(2_000_000, 2));

    queue.pause_all();
    assert_eq!(tick(&queue, &lib).unwrap(), 0, "nothing starts while paused");
    queue.resume_all();
    tick(&queue, &lib).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    queue.pause_job(&lib, &a.id).unwrap();
    queue.cancel_job(&lib, &b.id).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(lib.index.job(&a.id).unwrap().unwrap().state, JobState::Paused);
    assert_eq!(lib.index.job(&b.id).unwrap().unwrap().state, JobState::Cancelled);
    assert!(!b.src.exists(), "a cancelled job's staged copy is removed");

    drive.set_upload_speed(0);
    queue.resume_job(&lib, &a.id).unwrap();
    wait_idle(&lib, &queue).await;
    assert_eq!(lib.index.job(&a.id).unwrap().unwrap().state, JobState::Done);
    assert_eq!(drive.all_files().len(), 1);
    assert_eq!(lib.index.clear_finished_jobs().unwrap(), 2);
}

#[tokio::test]
async fn runs_jobs_in_parallel_up_to_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    drive.set_upload_speed(10_000_000);
    let lib = app_library(drive.clone(), dir.path());
    let peak = Arc::new(AtomicUsize::new(0));
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(3, 0, sink));
    for i in 0..6 {
        stage(&lib, &queue, &format!("FRC_2026031{i}_183012.wpilog"), &big(500_000, i as u8));
    }
    for _ in 0..400 {
        tick(&queue, &lib).unwrap();
        peak.fetch_max(queue.running_count(), Ordering::Relaxed);
        if lib.index.jobs_in(&[JobState::Done]).unwrap().len() == 6 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(drive.all_files().len(), 6);
    assert_eq!(peak.load(Ordering::Relaxed), 3);
}

#[tokio::test]
async fn bandwidth_limit_slows_uploads() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    let lib = app_library(drive.clone(), dir.path());
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(1, 2_000_000, sink));
    let started = std::time::Instant::now();
    stage(&lib, &queue, "FRC_20260315_183012.wpilog", &big(1_500_000, 1));
    wait_idle(&lib, &queue).await;
    assert!(started.elapsed() >= Duration::from_millis(400), "{:?}", started.elapsed());
}

async fn pull_from(controller: Controller) {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    let lib = app_library(drive.clone(), dir.path());
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(2, 0, sink));
    let robots = FakeRobots::new();
    let (prefix, home) = match controller {
        Controller::Systemcore => ("WPILIB", "/home/systemcore/logs"),
        _ => ("FRC", "/home/lvuser/logs"),
    };
    let robot = robots.get(controller);
    robot.add_file(&format!("{home}/{prefix}_20261120_183012.wpilog"), demo_wpilog(5, 1), 100);
    robot.add_file(&format!("{home}/{prefix}_20261121_141503_NCWAK_Q12.wpilog"), demo_wpilog(6, 2), 200);
    robot.add_file(&format!("/u/logs/{prefix}_20261122_101010.wpilog"), demo_wpilog(4, 3), 300);
    robot.add_file(&format!("{home}/{prefix}_TBD_0a1b2c3d4e5f6a7b.wpilog"), demo_wpilog(1, 4), 400);
    robot.add_growing_file(&format!("{home}/{prefix}_20261123_090000.wpilog"), demo_wpilog(2, 5), 500);

    let env = RobotEnv::Fake(robots.clone());
    let profile = default_profile(controller, 3506, HostOs::Mac);
    let conn = env.connect(&profile).await.unwrap();
    let opts = PullOptions { skip_temp: true, settle: Duration::ZERO };
    let logs = pull::scan(&conn, &lib, &opts).await.unwrap();
    let count = |s: Status| logs.iter().filter(|l| l.status == s).count();
    assert_eq!((count(Status::New), count(Status::Temp), count(Status::Writing)), (3, 1, 1), "{logs:?}");

    let chosen: Vec<String> = logs.iter().filter(|l| l.selected).map(|l| l.file.path.clone()).collect();
    let report = pull::pull(&conn, &lib, &queue, &chosen, &|_, _, _| {}).await.unwrap();
    assert_eq!((report.copied, report.queued), (3, 3));
    wait_idle(&lib, &queue).await;
    assert_eq!(drive.all_files().len(), 3);
    let q12 = lib.index.query(&crate::index::LogFilter { text: Some("Q12".into()), ..Default::default() }).unwrap();
    assert_eq!(q12.rows[0].controller, controller.as_str(), "control system comes from the profile used");
    assert_eq!(q12.rows[0].source, "robot");

    // Running it again does nothing.
    let again = pull::scan(&conn, &lib, &opts).await.unwrap();
    assert!(again.iter().all(|l| l.status != Status::New), "{again:?}");
    let r2 = pull::pull(&conn, &lib, &queue, &[], &|_, _, _| {}).await.unwrap();
    assert_eq!(r2.copied, 0);

    // Free robot space is off by default; when run, it deletes only verified files.
    let freed = pull::free_space(&conn, &lib).await.unwrap();
    assert_eq!(freed, 3);
    assert!(robot.has_file(&format!("{home}/{prefix}_TBD_0a1b2c3d4e5f6a7b.wpilog")), "never-pulled files stay");
    assert_eq!(robot.file_count(), 2);
}

#[tokio::test]
async fn pulls_from_a_roborio() {
    pull_from(Controller::Roborio).await;
}

#[tokio::test]
async fn pulls_from_a_systemcore() {
    pull_from(Controller::Systemcore).await;
}

#[tokio::test]
async fn the_toggle_picks_each_profiles_login_and_folders() {
    let robots = FakeRobots::new();
    robots.roborio.add_file("/home/lvuser/logs/FRC_20261120_183012.wpilog", demo_wpilog(1, 1), 1);
    robots.systemcore.add_file("/home/systemcore/logs/WPILIB_20261201_183012.wpilog", demo_wpilog(1, 1), 1);
    let env = RobotEnv::Fake(robots.clone());
    let rio = env.connect(&default_profile(Controller::Roborio, 3506, HostOs::Windows)).await.unwrap();
    let sc = env.connect(&default_profile(Controller::Systemcore, 3506, HostOs::Windows)).await.unwrap();
    use crate::robot::LogSource;
    assert_eq!(rio.list().await.unwrap()[0].name, "FRC_20261120_183012.wpilog");
    assert_eq!(sc.list().await.unwrap()[0].name, "WPILIB_20261201_183012.wpilog");
    assert_eq!(robots.roborio.logins(), ["lvuser"]);
    assert_eq!(robots.systemcore.logins(), ["systemcore"]);

    // Unplugged: a plain-language message, not a generic error.
    robots.systemcore.set_reachable(false);
    let err = env.connect(&default_profile(Controller::Systemcore, 3506, HostOs::Windows)).await.err().unwrap();
    assert!(err.to_string().contains("On the field? The radio blocks this."), "{err}");
}

#[tokio::test]
async fn free_space_never_deletes_an_unverified_or_changed_file() {
    let dir = tempfile::tempdir().unwrap();
    let drive = FakeDrive::new("casey@team.org");
    let lib = app_library(drive.clone(), dir.path());
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(1, 0, sink));
    let robots = FakeRobots::new();
    let path = "/home/lvuser/logs/FRC_20261120_183012.wpilog";
    robots.roborio.add_file(path, demo_wpilog(3, 1), 100);
    let env = RobotEnv::Fake(robots.clone());
    let conn = env.connect(&default_profile(Controller::Roborio, 3506, HostOs::Mac)).await.unwrap();

    drive.fail_next_requests(1000); // Drive is down: the upload can't verify
    pull::pull(&conn, &lib, &queue, &[path.to_string()], &|_, _, _| {}).await.unwrap();
    tick(&queue, &lib).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(pull::free_space(&conn, &lib).await.unwrap(), 0, "not verified in Drive yet");
    assert!(robots.roborio.has_file(path));

    drive.fail_next_requests(0);
    wait_idle(&lib, &queue).await;
    // The robot rewrote the file since we copied it: hands off.
    robots.roborio.add_file(path, demo_wpilog(4, 1), 101);
    assert_eq!(pull::free_space(&conn, &lib).await.unwrap(), 0);
    assert!(robots.roborio.has_file(path));
}
