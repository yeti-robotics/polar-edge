//! Rebuildable catalog and an independent durable local journal.
mod query;

use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};

pub use query::{Facet, Facets, LogFilter, LogRow, QueryResult, SortKey};

use crate::error::Result;
use crate::logmeta::is_log_file;
use crate::sync::Manifest;

const SCHEMA_VERSION: i64 = 2;

/// Columns added to `logs` after the first release. A catalog made by an older
/// version gets them added in place (the values are NULL until a log is read).
const ADDED_COLUMNS: &[(&str, &str)] =
    &[("serial", "TEXT"), ("mode_disabled", "INTEGER"), ("mode_auto", "INTEGER"), ("mode_teleop", "INTEGER"), ("mode_test", "INTEGER")];

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = FULL;

CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);

CREATE TABLE IF NOT EXISTS logs (
    log_id TEXT PRIMARY KEY,
    relative_path TEXT,
    name TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    sha256 TEXT,
    created_time TEXT NOT NULL,
    modified_time TEXT NOT NULL,
    log_time_utc TEXT,
    kind TEXT NOT NULL,
    event TEXT,
    match_label TEXT,
    tags TEXT NOT NULL DEFAULT '[]',
    notes TEXT NOT NULL DEFAULT '',
    uploader_name TEXT,
    uploader_email TEXT,
    controller TEXT NOT NULL,
    source TEXT NOT NULL,
    revisions TEXT,
    -- Read from inside the log; NULL until the log has been read.
    serial TEXT,
    mode_disabled INTEGER,
    mode_auto INTEGER,
    mode_teleop INTEGER,
    mode_test INTEGER,
    -- Derived columns for fast filtering and sorting.
    sort_time TEXT NOT NULL,
    match_sort TEXT NOT NULL DEFAULT '',
    tags_norm TEXT NOT NULL DEFAULT '|',
    search TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS logs_sha256 ON logs(sha256);
CREATE INDEX IF NOT EXISTS logs_sort_time ON logs(sort_time);
CREATE INDEX IF NOT EXISTS logs_event ON logs(event);
CREATE INDEX IF NOT EXISTS logs_name ON logs(name);
CREATE INDEX IF NOT EXISTS logs_parent ON logs(relative_path);

"#;
const JOURNAL: &str = r#"
PRAGMA journal_mode=WAL;
PRAGMA synchronous=FULL;
CREATE TABLE IF NOT EXISTS conflicts(entity TEXT PRIMARY KEY, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS records(
 digest TEXT PRIMARY KEY, entity TEXT NOT NULL, body BLOB NOT NULL,
 pending INTEGER NOT NULL, dirty INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS dirty_entities ON records(entity) WHERE dirty=1;
CREATE INDEX IF NOT EXISTS outbox ON records(digest) WHERE pending=1;
CREATE INDEX IF NOT EXISTS records_entity ON records(entity);
CREATE TABLE IF NOT EXISTS jobs (
    id TEXT PRIMARY KEY,
    payload TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS jobs_state ON jobs(state);

CREATE TABLE IF NOT EXISTS pulled_ledger (
    controller TEXT NOT NULL,
    remote_path TEXT NOT NULL,
    name TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    mtime INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    job_id TEXT,
    pulled_at TEXT NOT NULL,
    workspace_verified INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (controller, remote_path)
);
"#;

pub struct Index {
    conn: Mutex<Connection>,
    journal: Mutex<Connection>,
}

/// `Q12` sorts as `2Q000012`, so matches order naturally within an event:
/// test, practice, qualification, then eliminations.
pub fn match_sort_key(label: Option<&str>) -> String {
    let Some(l) = label else { return String::new() };
    let (letter, num): (String, String) = l.chars().partition(|c| !c.is_ascii_digit());
    let rank = match letter.to_ascii_uppercase().as_str() {
        "T" => '0',
        "P" => '1',
        "Q" => '2',
        "E" | "F" => '3',
        _ => '4',
    };
    format!("{rank}{letter}{num:0>6}")
}

impl Index {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?, Connection::open(path.with_extension("journal.sqlite"))?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?, Connection::open_in_memory()?)
    }

    fn init(conn: Connection, journal: Connection) -> Result<Self> {
        conn.execute_batch(SCHEMA)?;
        journal.execute_batch(JOURNAL)?;
        let have: HashSet<String> =
            conn.prepare("PRAGMA table_info(logs)")?.query_map([], |r| r.get::<_, String>(1))?.collect::<rusqlite::Result<_>>()?;
        for (col, ty) in ADDED_COLUMNS {
            if !have.contains(*col) {
                conn.execute(&format!("ALTER TABLE logs ADD COLUMN {col} {ty}"), [])?;
            }
        }
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let ix = Self { conn: Mutex::new(conn), journal: Mutex::new(journal) };
        if ix.meta("schema_version")?.as_deref() != Some(&SCHEMA_VERSION.to_string()) {
            ix.set_meta("schema_version", &SCHEMA_VERSION.to_string())?;
        }
        Ok(ix)
    }

    pub(crate) fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        // A panic while holding the lock leaves the connection usable; SQLite
        // transactions roll back on their own.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn().query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute("INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2", [key, value])?;
        Ok(())
    }

    pub(crate) fn journal(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.journal.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn apply_remote(&self, upserts: &[Manifest], removals: &[String]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut log = tx.prepare_cached(
                "INSERT INTO logs(log_id, relative_path, name, size_bytes, sha256, created_time, modified_time,
                    log_time_utc, kind, event, match_label, tags, notes, uploader_name, uploader_email,
                    controller, source, revisions, sort_time, match_sort, tags_norm, search,
                    serial, mode_disabled, mode_auto, mode_teleop, mode_test)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22,
                    ?23, ?24, ?25, ?26, ?27)
                 ON CONFLICT(log_id) DO UPDATE SET relative_path = ?2, name = ?3, size_bytes = ?4, sha256 = ?5,
                    created_time = ?6, modified_time = ?7, log_time_utc = ?8, kind = ?9, event = ?10,
                    match_label = ?11, tags = ?12, notes = ?13, uploader_name = ?14, uploader_email = ?15,
                    controller = ?16, source = ?17, revisions = ?18,
                    sort_time = ?19, match_sort = ?20, tags_norm = ?21, search = ?22, serial = ?23, mode_disabled = ?24,
                    mode_auto = ?25, mode_teleop = ?26, mode_test = ?27",
            )?;
            let mut drop_log = tx.prepare_cached("DELETE FROM logs WHERE log_id = ?1")?;
            for f in upserts {
                if !is_log_file(&f.name) {
                    continue;
                }
                let m = &f.meta;
                let tags_json = serde_json::to_string(&m.tags)?;
                let tags_norm = format!("|{}|", m.tags.iter().map(|t| t.to_lowercase()).collect::<Vec<_>>().join("|"));
                let search = format!(
                    "{} {} {} {} {} {}",
                    f.name,
                    m.event.as_deref().unwrap_or(""),
                    m.match_label.as_deref().unwrap_or(""),
                    m.tags.join(" "),
                    m.notes,
                    m.uploader_name.as_deref().unwrap_or(""),
                )
                .to_lowercase();
                let sort_time = m.log_time_utc.clone().unwrap_or_else(|| f.created_time.clone());
                log.execute(params![
                    f.id,
                    f.path,
                    f.name,
                    f.size as i64,
                    f.id,
                    f.created_time,
                    f.created_time,
                    m.log_time_utc,
                    m.kind.as_str(),
                    m.event,
                    m.match_label,
                    tags_json,
                    m.notes,
                    m.uploader_name,
                    m.uploader_email,
                    m.controller.as_str(),
                    m.source.as_str(),
                    serde_json::to_string(&f.revisions)?,
                    sort_time,
                    match_sort_key(m.match_label.as_deref()),
                    tags_norm,
                    search,
                    m.serial,
                    m.modes.map(|x| x.disabled),
                    m.modes.map(|x| x.auto),
                    m.modes.map(|x| x.teleop),
                    m.modes.map(|x| x.test),
                ])?;
            }
            for id in removals {
                drop_log.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn log_count(&self) -> Result<u64> {
        Ok(self.conn().query_row("SELECT COUNT(*) FROM logs", [], |r| r.get::<_, i64>(0))? as u64)
    }

    pub fn log(&self, id: &str) -> Result<Option<LogRow>> {
        let conn = self.conn();
        let mut st = conn.prepare_cached(&format!("SELECT {} FROM logs WHERE log_id = ?1", query::COLUMNS))?;
        Ok(st.query_row([id], query::row).optional()?)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub(crate) fn remote(id: &str, _parent: &str, name: &str) -> Manifest {
        Manifest {
            revisions: Default::default(),
            schema: 1,
            id: id.into(),
            name: name.into(),
            path: name.into(),
            size: 1000,
            created_time: "2026-03-01T00:00:00Z".into(),
            meta: crate::logmeta::LogMeta::from_filename(name, None, Default::default()),
        }
    }
    #[test]
    fn match_labels_sort_naturally() {
        let mut v = vec!["Q12", "Q2", "E1", "P3", "Q101"];
        v.sort_by_key(|l| match_sort_key(Some(l)));
        assert_eq!(v, ["P3", "Q2", "Q12", "Q101", "E1"]);
    }
}
