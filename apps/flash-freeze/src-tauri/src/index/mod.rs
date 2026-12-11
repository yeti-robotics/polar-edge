//! Local SQLite catalog of the logs folder. Drive is the source of truth; this
//! file is a cache that can be rebuilt from Drive at any time (delete it and
//! the next sync crawls again). The UI reads only from here, so browsing never
//! waits on the network. Kept current by `sync`.
//!
//! The same file also holds two local-only tables: `jobs` (the upload queue's
//! journal, see `queue::journal`) and `pulled_ledger` (robot files already
//! copied, see `robot::ledger`).
//!
//! Adapted from Permafrost's index: the CAD file schema is replaced by the log schema.

mod query;

use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};

pub use query::{Facet, Facets, LogFilter, LogRow, QueryResult, SortKey};

use crate::drive::RemoteFile;
use crate::error::Result;
use crate::logmeta::{is_log_file, LogMeta};

const SCHEMA_VERSION: i64 = 2;

/// Columns added to `logs` after the first release. A catalog made by an older
/// version gets them added in place (the values are NULL until a log is read).
const ADDED_COLUMNS: &[(&str, &str)] =
    &[("serial", "TEXT"), ("mode_disabled", "INTEGER"), ("mode_auto", "INTEGER"), ("mode_teleop", "INTEGER"), ("mode_test", "INTEGER")];

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;

CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);

CREATE TABLE IF NOT EXISTS folders (
    id TEXT PRIMARY KEY,
    parent_id TEXT,
    name TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS folders_parent ON folders(parent_id);

CREATE TABLE IF NOT EXISTS logs (
    drive_file_id TEXT PRIMARY KEY,
    parent_id TEXT,
    name TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    md5 TEXT,
    drive_created_time TEXT NOT NULL,
    modified_time TEXT NOT NULL,
    log_time_utc TEXT,
    kind TEXT NOT NULL,
    event TEXT,
    match_label TEXT,
    tags TEXT NOT NULL DEFAULT '[]',
    notes TEXT NOT NULL DEFAULT '',
    uploader_name TEXT,
    uploader_email TEXT,
    can_trash INTEGER NOT NULL DEFAULT 0,
    can_edit INTEGER NOT NULL DEFAULT 0,
    controller TEXT NOT NULL,
    source TEXT NOT NULL,
    web_link TEXT,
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
CREATE INDEX IF NOT EXISTS logs_md5 ON logs(md5);
CREATE INDEX IF NOT EXISTS logs_sort_time ON logs(sort_time);
CREATE INDEX IF NOT EXISTS logs_event ON logs(event);
CREATE INDEX IF NOT EXISTS logs_name ON logs(name);
CREATE INDEX IF NOT EXISTS logs_parent ON logs(parent_id);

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
    md5 TEXT NOT NULL,
    job_id TEXT,
    pulled_at TEXT NOT NULL,
    verified_in_drive INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (controller, remote_path)
);
"#;

pub struct Index {
    conn: Mutex<Connection>,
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
        Self::init(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(SCHEMA)?;
        let have: HashSet<String> =
            conn.prepare("PRAGMA table_info(logs)")?.query_map([], |r| r.get::<_, String>(1))?.collect::<rusqlite::Result<_>>()?;
        for (col, ty) in ADDED_COLUMNS {
            if !have.contains(*col) {
                conn.execute(&format!("ALTER TABLE logs ADD COLUMN {col} {ty}"), [])?;
            }
        }
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let ix = Self { conn: Mutex::new(conn) };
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

    /// Apply a batch of Drive updates and removals in one transaction. Folders
    /// are kept to follow the tree; `.wpilog` files become catalog rows; other
    /// files are ignored.
    pub fn apply_remote(&self, upserts: &[RemoteFile], removals: &[String]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut folder = tx.prepare_cached(
                "INSERT INTO folders(id, parent_id, name) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET parent_id = ?2, name = ?3",
            )?;
            let mut log = tx.prepare_cached(
                "INSERT INTO logs(drive_file_id, parent_id, name, size_bytes, md5, drive_created_time, modified_time,
                    log_time_utc, kind, event, match_label, tags, notes, uploader_name, uploader_email, can_trash,
                    can_edit, controller, source, web_link, sort_time, match_sort, tags_norm, search,
                    serial, mode_disabled, mode_auto, mode_teleop, mode_test)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24,
                    ?25, ?26, ?27, ?28, ?29)
                 ON CONFLICT(drive_file_id) DO UPDATE SET parent_id = ?2, name = ?3, size_bytes = ?4, md5 = ?5,
                    drive_created_time = ?6, modified_time = ?7, log_time_utc = ?8, kind = ?9, event = ?10,
                    match_label = ?11, tags = ?12, notes = ?13, uploader_name = ?14, uploader_email = ?15,
                    can_trash = ?16, can_edit = ?17, controller = ?18, source = ?19, web_link = ?20,
                    sort_time = ?21, match_sort = ?22, tags_norm = ?23, search = ?24, serial = ?25, mode_disabled = ?26,
                    mode_auto = ?27, mode_teleop = ?28, mode_test = ?29",
            )?;
            let mut drop_log = tx.prepare_cached("DELETE FROM logs WHERE drive_file_id = ?1")?;
            let mut drop_folder = tx.prepare_cached("DELETE FROM folders WHERE id = ?1")?;
            for f in upserts {
                if f.is_folder() {
                    folder.execute(params![f.id, f.parent, f.name])?;
                    continue;
                }
                if !is_log_file(&f.name) {
                    continue;
                }
                let m = LogMeta::from_remote(f);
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
                    f.parent,
                    f.name,
                    f.size.unwrap_or(0) as i64,
                    f.md5,
                    f.created_time,
                    f.modified_time,
                    m.log_time_utc,
                    m.kind.as_str(),
                    m.event,
                    m.match_label,
                    tags_json,
                    m.notes,
                    m.uploader_name,
                    m.uploader_email,
                    f.can_trash as i64,
                    f.can_edit as i64,
                    m.controller.as_str(),
                    m.source.as_str(),
                    f.web_view_link,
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
                drop_folder.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn clear_remote(&self) -> Result<()> {
        self.conn().execute_batch("DELETE FROM logs; DELETE FROM folders;")?;
        Ok(())
    }

    /// Ids of every folder and log the catalog knows.
    pub fn known_ids(&self) -> Result<HashSet<String>> {
        let conn = self.conn();
        let mut out = HashSet::new();
        for sql in ["SELECT id FROM folders", "SELECT drive_file_id FROM logs"] {
            let mut st = conn.prepare_cached(sql)?;
            for id in st.query_map([], |r| r.get::<_, String>(0))? {
                out.insert(id?);
            }
        }
        Ok(out)
    }

    /// (id, parent id, is folder) for every known item, for walking the tree.
    pub fn tree_edges(&self) -> Result<Vec<(String, Option<String>, bool)>> {
        let conn = self.conn();
        let mut out = Vec::new();
        let mut st = conn.prepare_cached("SELECT id, parent_id FROM folders")?;
        for r in st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, true)))? {
            out.push(r?);
        }
        let mut st = conn.prepare_cached("SELECT drive_file_id, parent_id FROM logs")?;
        for r in st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, false)))? {
            out.push(r?);
        }
        Ok(out)
    }

    /// A folder named `name` directly inside `parent`, if the catalog knows one.
    pub fn folder_named(&self, parent: &str, name: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT id FROM folders WHERE parent_id = ?1 AND name = ?2 ORDER BY id LIMIT 1", [parent, name], |r| r.get(0))
            .optional()?)
    }

    pub fn log_count(&self) -> Result<u64> {
        Ok(self.conn().query_row("SELECT COUNT(*) FROM logs", [], |r| r.get::<_, i64>(0))? as u64)
    }

    /// A log already in the catalog with this checksum (the duplicate check).
    pub fn log_with_md5(&self, md5: &str) -> Result<Option<LogRow>> {
        let conn = self.conn();
        let mut st = conn.prepare_cached(&format!("SELECT {} FROM logs WHERE md5 = ?1 LIMIT 1", query::COLUMNS))?;
        Ok(st.query_row([md5], query::row).optional()?)
    }

    /// A log with this exact name and size (how robot files are matched to Drive).
    pub fn log_named(&self, name: &str, size: u64) -> Result<Option<LogRow>> {
        let conn = self.conn();
        let mut st = conn.prepare_cached(&format!("SELECT {} FROM logs WHERE name = ?1 AND size_bytes = ?2 LIMIT 1", query::COLUMNS))?;
        Ok(st.query_row(params![name, size as i64], query::row).optional()?)
    }

    /// Logs nobody has read the inside of yet, newest first: (id, you may edit it).
    pub fn unscanned(&self) -> Result<Vec<(String, bool)>> {
        let conn = self.conn();
        let mut st = conn.prepare_cached("SELECT drive_file_id, can_edit FROM logs WHERE mode_disabled IS NULL ORDER BY sort_time DESC")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn log(&self, id: &str) -> Result<Option<LogRow>> {
        let conn = self.conn();
        let mut st = conn.prepare_cached(&format!("SELECT {} FROM logs WHERE drive_file_id = ?1", query::COLUMNS))?;
        Ok(st.query_row([id], query::row).optional()?)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeMap;

    pub(crate) fn remote(id: &str, parent: &str, name: &str) -> RemoteFile {
        RemoteFile {
            id: id.into(),
            name: name.into(),
            parent: Some(parent.into()),
            mime_type: "application/octet-stream".into(),
            md5: Some(format!("md5-{id}")),
            size: Some(1000),
            created_time: "2026-03-01T00:00:00Z".into(),
            modified_time: "2026-03-01T00:00:00Z".into(),
            trashed: false,
            app_properties: BTreeMap::new(),
            description: None,
            can_trash: true,
            can_edit: true,
            last_modifier_name: Some("Casey".into()),
            last_modifier_email: Some("casey@team.org".into()),
            web_view_link: None,
        }
    }

    #[test]
    fn stores_logs_and_folders_but_ignores_other_files() {
        let ix = Index::in_memory().unwrap();
        let mut year = remote("y", "root", "2026");
        year.mime_type = crate::drive::FOLDER_MIME.into();
        ix.apply_remote(&[year, remote("a", "y", "FRC_20260321_141503_NCWAK_Q12.wpilog"), remote("b", "y", "notes.txt")], &[]).unwrap();
        assert_eq!(ix.log_count().unwrap(), 1);
        assert_eq!(ix.folder_named("root", "2026").unwrap().as_deref(), Some("y"));
        let row = ix.log("a").unwrap().unwrap();
        assert_eq!((row.event.as_deref(), row.match_label.as_deref()), (Some("NCWAK"), Some("Q12")));
        assert_eq!(ix.log_with_md5("md5-a").unwrap().unwrap().id, "a");
        assert_eq!(ix.log_named("FRC_20260321_141503_NCWAK_Q12.wpilog", 1000).unwrap().unwrap().id, "a");
        assert!(ix.log_named("FRC_20260321_141503_NCWAK_Q12.wpilog", 999).unwrap().is_none());
        ix.apply_remote(&[], &["a".into(), "y".into()]).unwrap();
        assert_eq!(ix.log_count().unwrap(), 0);
        assert!(ix.known_ids().unwrap().is_empty());
    }

    #[test]
    fn match_labels_sort_naturally() {
        let mut v = vec!["Q12", "Q2", "E1", "P3", "Q101"];
        v.sort_by_key(|l| match_sort_key(Some(l)));
        assert_eq!(v, ["P3", "Q2", "Q12", "Q101", "E1"]);
    }
}
