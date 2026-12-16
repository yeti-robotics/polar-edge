//! Offline migration from a consistent backup of the old local SQLite catalog.
//! No OAuth, tokens, API calls, log moves or writes to the old library.
use flashfreeze_lib::{
    logmeta::{Controller, Kind, LogMeta, Source},
    robotmap::RobotMap,
    sync::{initialize, Library},
};
use md5::{Digest, Md5};
use rusqlite::{Connection, OpenFlags};
use std::{collections::HashMap, fs, io::Read, path::Path};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 {
        return Err("Usage: migrate <legacy-backup.sqlite> <workspace>".into());
    }
    let root = Path::new(&args[1]).canonicalize()?;
    let old = Connection::open_with_flags(&args[0], OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tmp = tempfile::tempdir()?;
    let id = initialize(&root)?;
    let lib = Library::open(&root, &id, tmp.path(), "Legacy import", "migration")?;
    migrate(&old, &lib)
}

fn migrate(old: &Connection, lib: &Library) -> Result<()> {
    let mut rows=old.prepare("SELECT name, size_bytes, md5, drive_created_time, log_time_utc, kind, event, match_label, tags, notes, uploader_name, uploader_email, controller, source, serial FROM logs ORDER BY drive_file_id")?;
    let mut rows = rows.query([])?;
    let mut by_name = HashMap::<_, Vec<_>>::new();
    for path in flashfreeze_lib::sources::find_logs(std::slice::from_ref(&lib.root)) {
        by_name.entry((path.file_name().unwrap().to_string_lossy().into_owned(), path.metadata()?.len())).or_default().push(path);
    }
    let mut count = 0;
    let mut missing = 0;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let size: u64 = row.get(1)?;
        let want: Option<String> = row.get(2)?;
        let mut matches = vec![];
        for path in by_name.get(&(name.clone(), size)).into_iter().flatten() {
            let mut hash = Md5::new();
            let mut sha = sha2::Sha256::new();
            let mut file = fs::File::open(path)?;
            let mut buf = [0; 65536];
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hash.update(&buf[..n]);
                sha.update(&buf[..n]);
            }
            if want.as_deref() == Some(&format!("{:x}", hash.finalize())) {
                matches.push((path, format!("{:x}", sha.finalize())))
            }
        }
        if matches.len() != 1 {
            eprintln!("Unmatched or ambiguous: {name} ({size} bytes, {want:?})");
            missing += 1;
            continue;
        }
        let (path, expected) = &matches[0];
        let meta = LogMeta {
            log_time_utc: row.get(4)?,
            kind: Kind::parse(&row.get::<_, String>(5)?).ok_or("invalid legacy kind")?,
            event: row.get(6)?,
            match_label: row.get(7)?,
            tags: serde_json::from_str(&row.get::<_, String>(8)?)?,
            notes: row.get(9)?,
            uploader_name: row.get(10)?,
            uploader_email: row.get(11)?,
            controller: Controller::parse(&row.get::<_, String>(12)?).ok_or("invalid legacy controller")?,
            source: Source::parse(&row.get::<_, String>(13)?).ok_or("invalid legacy source")?,
            serial: row.get(14)?,
            modes: None,
        };
        lib.index_existing(path, meta, row.get(3)?, Some(expected))?;
        count += 1;
    }
    let robots = lib.root.join(".flash-freeze/robots.txt");
    if robots.try_exists()? {
        if !robots.symlink_metadata()?.is_file() {
            return Err("Expected regular robots.txt".into());
        }
        let text = fs::read_to_string(&robots)?;
        let map = RobotMap::parse(&text);
        if text.lines().filter(|s| !s.trim().is_empty() && !s.trim_start().starts_with('#')).count() != map.robots.len() {
            return Err("Duplicate or malformed robot mapping. Review robots.txt.".into());
        }
        lib.import_robots(&RobotMap::from_form(&map.robots)?)?;
    }
    lib.flush()?;
    println!("Imported {count} catalog rows. {missing} require review.");
    if missing > 0 {
        return Err("Keep the export and resolve unmatched files before switching over".into());
    }
    Ok(())
}

#[test]
fn repeated_import_is_idempotent_and_preserves_metadata() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("team");
    fs::create_dir(&root)?;
    let id = initialize(&root)?;
    let lib = Library::open(&root, &id, &tmp.path().join("local"), "Import", "device")?;
    let bytes = flashfreeze_lib::robot::fake::demo_wpilog(4, 3);
    let path = root.join("match.wpilog");
    fs::write(&path, &bytes)?;
    fs::write(root.join(".flash-freeze/robots.txt"), "ABC = Ice")?;
    let old = Connection::open_in_memory()?;
    old.execute_batch("CREATE TABLE logs(drive_file_id,name,size_bytes,md5,drive_created_time,log_time_utc,kind,event,match_label,tags,notes,uploader_name,uploader_email,controller,source,serial)")?;
    old.execute("INSERT INTO logs VALUES('a','match.wpilog',?,?,'2026',NULL,'match','NCCMP','Q1','[\"auto\"]','hello','Casey',NULL,'roborio','robot',NULL)",rusqlite::params![bytes.len(),format!("{:x}",Md5::digest(&bytes))])?;
    migrate(&old, &lib)?;
    migrate(&old, &lib)?;
    let log = lib.index.log(&flashfreeze_lib::sync::sha256_file(&path)?)?.unwrap();
    assert_eq!(log.notes, "hello");
    assert_eq!(log.tags, ["auto"]);
    assert_eq!(log.event.as_deref(), Some("NCCMP"));
    assert_eq!(log.revisions["notes"].len(), 1);
    assert_eq!(lib.robot_map()?.robots[0].name, "Ice");
    assert_eq!(fs::read(path)?, bytes);
    Ok(())
}
