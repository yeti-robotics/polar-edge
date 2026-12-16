//! Queue and pull integration tests against the local workspace and fake robots.
//! No Google account or robot needed.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::runner::{recover, tick, AppLibrary};
use super::*;
use crate::logmeta::{Controller, Source};
use crate::robot::fake::{demo_wpilog, FakeRobots};
use crate::robot::profiles::{default_profile, HostOs};
use crate::robot::pull::{self, PullOptions, Status};
use crate::robot::RobotEnv;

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
    let sha256 = crate::sync::sha256_file(&p).unwrap();
    queue.enqueue(lib, &p, name, &sha256, bytes.len() as u64, LogMeta::from_filename(name, None, Source::Folder), None).unwrap()
}

fn big(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

#[tokio::test]
async fn pause_resume_and_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let lib = crate::sync::tests::library(dir.path(), "pc");
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(1, 4_000_000, sink));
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
    assert!(b.src.exists(), "a cancelled job's staged copy is retained");

    queue.resume_job(&lib, &a.id).unwrap();
    wait_idle(&lib, &queue).await;
    assert_eq!(lib.index.job(&a.id).unwrap().unwrap().state, JobState::Done);
    assert_eq!(lib.index.log_count().unwrap(), 1);
    assert_eq!(lib.index.clear_finished_jobs().unwrap(), 2);
}

#[tokio::test]
async fn runs_jobs_in_parallel_up_to_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let lib = crate::sync::tests::library(dir.path(), "pc");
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
    assert_eq!(lib.index.log_count().unwrap(), 6);
    assert_eq!(peak.load(Ordering::Relaxed), 3);
}

#[tokio::test]
async fn bandwidth_limit_slows_uploads() {
    let dir = tempfile::tempdir().unwrap();
    let lib = crate::sync::tests::library(dir.path(), "pc");
    let (sink, _) = events();
    let queue = Arc::new(Queue::new(1, 2_000_000, sink));
    let started = std::time::Instant::now();
    stage(&lib, &queue, "FRC_20260315_183012.wpilog", &big(1_500_000, 1));
    wait_idle(&lib, &queue).await;
    assert!(started.elapsed() >= Duration::from_millis(400), "{:?}", started.elapsed());
}

async fn pull_from(controller: Controller) {
    let dir = tempfile::tempdir().unwrap();
    let lib = crate::sync::tests::library(dir.path(), "pc");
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
    assert_eq!(lib.index.log_count().unwrap(), 3);
    let q12 = lib.index.query(&crate::index::LogFilter { text: Some("Q12".into()), ..Default::default() }).unwrap();
    assert_eq!(q12.rows[0].controller, controller.as_str(), "control system comes from the profile used");
    assert_eq!(q12.rows[0].source, "robot");

    // Running it again does nothing.
    let again = pull::scan(&conn, &lib, &opts).await.unwrap();
    assert!(again.iter().all(|l| l.status != Status::New), "{again:?}");
    let r2 = pull::pull(&conn, &lib, &queue, &[], &|_, _, _| {}).await.unwrap();
    assert_eq!(r2.copied, 0);

    assert_eq!(robot.file_count(), 5);
    assert!(robot.removed().is_empty());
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
async fn simultaneous_identical_imports_and_filename_collisions() {
    let tmp = tempfile::tempdir().unwrap();
    let a = crate::sync::tests::library(tmp.path(), "a");
    let b = crate::sync::tests::library(tmp.path(), "b");
    let qa = Arc::new(Queue::new(2, 0, events().0));
    let qb = Arc::new(Queue::new(2, 0, events().0));
    let name = "akit_26-04-11_21-50-36_nccmp_q80.wpilog";
    let job = stage(&a, &qa, name, b"same");
    stage(&b, &qb, name, b"same");
    stage(&a, &qa, name, b"diff");
    tokio::join!(wait_idle(&a, &qa), wait_idle(&b, &qb));
    for lib in [&a, &b] {
        lib.refresh().unwrap();
        assert_eq!(lib.index.log_count().unwrap(), 2);
        assert!(lib.index.jobs().unwrap().iter().all(|j| j.state == JobState::Done));
    }
    assert_eq!(stage(&a, &qa, "alias.wpilog", b"same").state, JobState::Duplicate);
    assert_eq!(std::fs::read(a.root.join("2026").join(job.sha256).join(name)).unwrap(), b"same");
}
#[tokio::test]
async fn crash_after_rename_disconnection_and_catalog_rebuild() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = crate::sync::tests::library(tmp.path(), "a");
    let queue = Arc::new(Queue::new(1, 0, events().0));
    let mut job = stage(&lib, &queue, "FRC_20260315_183012.wpilog", b"test");
    let dir = lib.log_dir("2026", &job.sha256).unwrap();
    std::fs::copy(&job.src, dir.join(&job.name)).unwrap();
    std::fs::write(dir.join(".part"), "truncated").unwrap();
    job.state = JobState::Verifying;
    lib.index.put_job(&job).unwrap();
    let catalog = lib.staging.parent().unwrap().join("catalog.sqlite");
    drop(lib);
    std::fs::remove_file(catalog).unwrap();
    let lib = crate::sync::tests::library(tmp.path(), "a");
    assert_eq!(recover(&lib).unwrap(), 1);
    let parked = tmp.path().join("offline");
    std::fs::rename(&lib.root, &parked).unwrap();
    tick(&queue, &lib).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let pending = lib.index.job(&job.id).unwrap().unwrap();
    assert!(pending.error.is_some() && pending.src.exists());
    std::fs::rename(parked, &lib.root).unwrap();
    wait_idle(&lib, &queue).await;
    assert_eq!(lib.index.job(&job.id).unwrap().unwrap().state, JobState::Done);
    assert_eq!(lib.index.log_count().unwrap(), 1);
    assert!(job.src.exists());
}
