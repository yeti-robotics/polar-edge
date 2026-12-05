//! The SPEC.md section 9 benchmark: a synthetic 10,000 log catalog and a 70 MB
//! upload against the fake Drive. Run it in release mode:
//!
//!     cargo run --release --example bench
//!
//! It prints the numbers; it does not fail. Memory is sampled with `ps`, so
//! the peak RSS line is skipped on Windows.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use flashfreeze_lib::drive::fake::FakeDrive;
use flashfreeze_lib::drive::{Account, Backend, RemoteFile};
use flashfreeze_lib::index::{Index, LogFilter, SortKey};
use flashfreeze_lib::logmeta::{LogMeta, Source};
use flashfreeze_lib::queue::{runner, JobState, Queue};
use flashfreeze_lib::sync::Library;

const LOGS: usize = 10_000;
const RUNS: usize = 25;
const EVENTS: [&str; 8] = ["NCWAK", "NCJOH", "NCASH", "NCMEC", "NCCMP", "CMPTX", "RAMPRIOT", "NCPEM"];
const TAGS: [&str; 10] = ["auto", "brownout", "comms", "vision", "climb", "defense", "swerve", "intake jam", "tuning", "new driver"];
const PEOPLE: [&str; 6] = ["Casey Rivera", "Jordan Lee", "Riley Chen", "Sam Ortiz", "Alex Kim", "Morgan Patel"];

fn synthetic(i: usize) -> RemoteFile {
    let day = 1 + (i % 28);
    let month = 1 + (i / 28) % 12;
    let year = 2019 + (i / 336) % 8;
    let event = EVENTS[i % EVENTS.len()];
    let name = if i.is_multiple_of(3) {
        format!("FRC_{year}{month:02}{day:02}_{:02}{:02}{:02}.wpilog", i % 24, i % 60, (i * 7) % 60)
    } else {
        format!("FRC_{year}{month:02}{day:02}_{:02}{:02}{:02}_{event}_Q{}.wpilog", i % 24, i % 60, (i * 7) % 60, 1 + i % 80)
    };
    let mut meta = LogMeta::from_filename(&name, None, Source::Robot);
    meta.tags = (0..(i % 4)).map(|k| TAGS[(i + k * 3) % TAGS.len()].to_string()).collect();
    meta.notes = if i.is_multiple_of(5) { format!("Note {i}: lost comms near the bump, check the radio.") } else { String::new() };
    meta.uploader_email = Some(format!("p{}@team.org", i % PEOPLE.len()));
    meta.uploader_name = Some(PEOPLE[i % PEOPLE.len()].to_string());
    RemoteFile {
        id: format!("id{i:06}"),
        name,
        parent: Some(format!("y{year}")),
        mime_type: "application/octet-stream".into(),
        md5: Some(format!("{:032x}", i * 7919)),
        size: Some(5_000_000 + (i as u64 * 7_777) % 65_000_000),
        created_time: format!("{year}-{month:02}-{day:02}T12:00:00Z"),
        modified_time: format!("{year}-{month:02}-{day:02}T12:00:00Z"),
        trashed: false,
        app_properties: meta.to_properties(&format!("{:032x}", i * 7919), "bench"),
        description: (!meta.notes.is_empty()).then(|| meta.notes.clone()),
        can_trash: i.is_multiple_of(2),
        can_edit: true,
        last_modifier_name: None,
        last_modifier_email: None,
        web_view_link: None,
    }
}

fn stats(mut v: Vec<Duration>) -> String {
    v.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    format!("median {:7.2} ms   p95 {:7.2} ms   max {:7.2} ms", ms(v[v.len() / 2]), ms(v[v.len() * 95 / 100]), ms(*v.last().unwrap()))
}

fn rss_kb() -> Option<u64> {
    if cfg!(windows) {
        return None;
    }
    let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

#[tokio::main]
async fn main() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("index.sqlite");
    println!("Flash Freeze benchmark ({} {}, {} logs)\n", std::env::consts::OS, std::env::consts::ARCH, LOGS);

    // Build the catalog once, as a first crawl would.
    let t = Instant::now();
    {
        let ix = Index::open(&db).unwrap();
        let mut folders: Vec<RemoteFile> = (2019..2027)
            .map(|y| {
                let mut f = synthetic(0);
                f.id = format!("y{y}");
                f.name = y.to_string();
                f.mime_type = flashfreeze_lib::drive::FOLDER_MIME.into();
                f.parent = Some("root".into());
                f
            })
            .collect();
        folders.extend((0..LOGS).map(synthetic));
        ix.apply_remote(&folders, &[]).unwrap();
    }
    println!("index build (first crawl write)      {:8.1} ms", t.elapsed().as_secs_f64() * 1000.0);

    // Launch to usable catalog: open the file and run the first page query.
    let t = Instant::now();
    let ix = Index::open(&db).unwrap();
    let first = ix.query(&LogFilter { sort: SortKey::Time, desc: true, limit: 400, ..Default::default() }).unwrap();
    println!(
        "open + first page (launch path)      {:8.1} ms   ({} rows of {})",
        t.elapsed().as_secs_f64() * 1000.0,
        first.rows.len(),
        first.total
    );

    let cases: Vec<(&str, LogFilter)> = vec![
        ("no filter, newest first", LogFilter { desc: true, ..Default::default() }),
        ("text \"q12\"", LogFilter { text: Some("q12".into()), ..Default::default() }),
        ("text \"lost comms radio\" (3 words)", LogFilter { text: Some("lost comms radio".into()), ..Default::default() }),
        ("event NCWAK, sorted by match", LogFilter { event: Some("NCWAK".into()), sort: SortKey::Match, ..Default::default() }),
        ("tag brownout + practice", LogFilter { tag: Some("brownout".into()), kind: Some("practice".into()), ..Default::default() }),
        (
            "uploader + date range + by size",
            LogFilter {
                uploader: Some("Riley Chen".into()),
                date_from: Some("2022-01-01".into()),
                date_to: Some("2024-12-31".into()),
                sort: SortKey::Size,
                desc: true,
                ..Default::default()
            },
        ),
        (
            "everything at once",
            LogFilter {
                text: Some("comms".into()),
                kind: Some("match".into()),
                controller: Some("roborio".into()),
                tag: Some("auto".into()),
                ..Default::default()
            },
        ),
    ];
    println!("\nfilter and search over {LOGS} logs, {RUNS} runs each (query + first 500 rows):");
    for (name, f) in &cases {
        let mut times = Vec::new();
        let mut total = 0;
        for _ in 0..RUNS {
            let t = Instant::now();
            let r = ix.query(f).unwrap();
            times.push(t.elapsed());
            total = r.total;
        }
        println!("  {name:<36} {}   ({total} match)", stats(times));
    }
    let mut times = Vec::new();
    for _ in 0..RUNS {
        let t = Instant::now();
        ix.facets().unwrap();
        times.push(t.elapsed());
    }
    println!("  {:<36} {}", "filter menus (facets)", stats(times));
    let page = ix.query(&LogFilter { limit: 400, ..Default::default() }).unwrap();
    let mut times = Vec::new();
    for _ in 0..RUNS {
        let t = Instant::now();
        let _ = serde_json::to_vec(&page).unwrap();
        times.push(t.elapsed());
    }
    println!("  {:<36} {}", "serialize a 400 row page for the UI", stats(times));

    // A 70 MB log through staging and the upload queue, against the fake Drive.
    println!("\n70 MB log, fake Drive (no network: this measures the app, not the wifi):");
    let size: usize = 70 * 1024 * 1024;
    let src = dir.path().join("FRC_20260321_141503_NCWAK_Q12.wpilog");
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&src).unwrap();
        let chunk: Vec<u8> = (0..1024 * 1024).map(|i| (i * 31 % 251) as u8).collect();
        for _ in 0..70 {
            f.write_all(&chunk).unwrap();
        }
    }
    let drive = FakeDrive::new("bench@team.org");
    drive.set_store_content(false); // keep only the checksum, like a real server
    let lib = Arc::new(Library {
        root_id: drive.drive_id.clone(),
        drive: Backend::Fake(drive.clone()),
        index: Index::open(&dir.path().join("lib.sqlite")).unwrap(),
        root_name: "Bench".into(),
        scope: None,
        data_dir: dir.path().to_path_buf(),
        staging: dir.path().join("staging"),
        cache: dir.path().join("cache"),
        me: Account { email: "bench@team.org".into(), name: "Bench".into() },
    });
    let queue = Arc::new(Queue::new(1, 0, Arc::new(|_| {})));

    let peak = Arc::new(AtomicU64::new(rss_kb().unwrap_or(0)));
    let base = peak.load(Ordering::Relaxed);
    let stop = Arc::new(AtomicBool::new(false));
    let sampler = {
        let (peak, stop) = (peak.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Some(kb) = rss_kb() {
                    peak.fetch_max(kb, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        })
    };

    let t = Instant::now();
    let report = flashfreeze_lib::sources::import(&lib, &queue, std::slice::from_ref(&src), Source::Manual, true).unwrap();
    let staged = t.elapsed();
    assert_eq!(report.queued, 1);
    let t = Instant::now();
    runner::tick(&queue, &lib).unwrap();
    loop {
        let jobs = lib.index.jobs().unwrap();
        if jobs.iter().all(|j| j.state.is_finished() || j.state == JobState::Failed) && queue.running_count() == 0 {
            assert!(jobs.iter().all(|j| j.state == JobState::Done), "{:?}", jobs.iter().map(|j| (&j.state, &j.error)).collect::<Vec<_>>());
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let uploaded = t.elapsed();
    stop.store(true, Ordering::Relaxed);
    sampler.join().unwrap();
    let mb = size as f64 / 1e6;
    println!("  checksum + copy to staging           {:8.1} ms   ({:.0} MB/s)", staged.as_secs_f64() * 1000.0, mb / staged.as_secs_f64());
    println!(
        "  upload + verify (fake Drive)         {:8.1} ms   ({:.0} MB/s)",
        uploaded.as_secs_f64() * 1000.0,
        mb / uploaded.as_secs_f64()
    );
    let stored = drive.all_files();
    println!("  stored once, md5 verified            {}", stored.len() == 1 && stored[0].md5.is_some());
    if base > 0 {
        let peak = peak.load(Ordering::Relaxed);
        println!(
            "  process RSS before / peak            {:.1} MB / {:.1} MB  (growth {:.1} MB for a {:.0} MB file)",
            base as f64 / 1024.0,
            peak as f64 / 1024.0,
            peak.saturating_sub(base) as f64 / 1024.0,
            mb
        );
    }
}
