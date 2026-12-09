//! Catalog queries: filter, search, sort, and the facet lists that feed the
//! filter menus. Target: under 50 ms over 10,000 logs (see `examples/bench.rs`).

use rusqlite::types::Value;
use rusqlite::Row;
use serde::{Deserialize, Serialize};

use super::Index;
use crate::error::Result;
use crate::logmeta::Modes;

pub(super) const COLUMNS: &str = "drive_file_id, name, size_bytes, md5, drive_created_time, log_time_utc, sort_time, kind, \
event, match_label, tags, notes, uploader_name, uploader_email, can_trash, can_edit, controller, source, web_link, \
serial, mode_disabled, mode_auto, mode_teleop, mode_test";

/// Seconds enabled (auto, teleop and test together), as SQL. NULL for a log nobody has read.
const ENABLED_SQL: &str = "(mode_auto + mode_teleop + mode_test)";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogRow {
    pub id: String,
    pub name: String,
    pub size_bytes: u64,
    pub md5: Option<String>,
    pub created_time: String,
    pub log_time_utc: Option<String>,
    /// The log time when the name has one, else when it reached Drive.
    pub sort_time: String,
    pub kind: String,
    pub event: Option<String>,
    pub match_label: Option<String>,
    pub tags: Vec<String>,
    pub notes: String,
    pub uploader_name: Option<String>,
    pub uploader_email: Option<String>,
    pub can_trash: bool,
    pub can_edit: bool,
    pub controller: String,
    pub source: String,
    pub web_link: Option<String>,
    /// The controller serial logged by the robot code, when the log has been read.
    pub serial: Option<String>,
    /// Seconds in each Driver Station mode; `None` until the log has been read.
    pub modes: Option<Modes>,
}

pub(super) fn row(r: &Row) -> rusqlite::Result<LogRow> {
    let tags: String = r.get(10)?;
    Ok(LogRow {
        id: r.get(0)?,
        name: r.get(1)?,
        size_bytes: r.get::<_, i64>(2)? as u64,
        md5: r.get(3)?,
        created_time: r.get(4)?,
        log_time_utc: r.get(5)?,
        sort_time: r.get(6)?,
        kind: r.get(7)?,
        event: r.get(8)?,
        match_label: r.get(9)?,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        notes: r.get(11)?,
        uploader_name: r.get(12)?,
        uploader_email: r.get(13)?,
        can_trash: r.get::<_, i64>(14)? != 0,
        can_edit: r.get::<_, i64>(15)? != 0,
        controller: r.get(16)?,
        source: r.get(17)?,
        web_link: r.get(18)?,
        serial: r.get(19)?,
        modes: match r.get::<_, Option<i64>>(20)? {
            None => None,
            Some(disabled) => {
                let n = |i| r.get::<_, Option<i64>>(i).map(|v| v.unwrap_or(0).clamp(0, u32::MAX as i64) as u32);
                Some(Modes { disabled: disabled.clamp(0, u32::MAX as i64) as u32, auto: n(21)?, teleop: n(22)?, test: n(23)? })
            }
        },
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    #[default]
    Time,
    Name,
    Event,
    Match,
    Size,
    Uploader,
    Kind,
    /// Time spent enabled, most driving first when descending.
    Enabled,
    /// Time spent disabled.
    Disabled,
}

impl SortKey {
    fn sql(self) -> &'static str {
        match self {
            SortKey::Time => "sort_time",
            SortKey::Name => "name COLLATE NOCASE",
            SortKey::Event => "event COLLATE NOCASE",
            SortKey::Match => "event COLLATE NOCASE, match_sort",
            SortKey::Size => "size_bytes",
            SortKey::Uploader => "uploader_name COLLATE NOCASE",
            SortKey::Kind => "kind",
            SortKey::Enabled => ENABLED_SQL,
            SortKey::Disabled => "mode_disabled",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LogFilter {
    /// Free text over name, event, match, tags, notes, and uploader.
    pub text: Option<String>,
    pub event: Option<String>,
    /// `match`, `practice` or `unknown`.
    pub kind: Option<String>,
    pub tag: Option<String>,
    pub uploader: Option<String>,
    /// A controller serial number (see `Facets::serials`): the logs from one robot.
    pub serial: Option<String>,
    /// Inclusive dates, `YYYY-MM-DD`, compared with the log time.
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    /// Seconds enabled, at least this (inclusive). Logs not read yet never match.
    pub enabled_min: Option<u32>,
    /// Seconds enabled, under this (exclusive).
    pub enabled_max: Option<u32>,
    pub sort: SortKey,
    pub desc: bool,
    /// Rows to return (the UI pages as it scrolls). 0 means 500.
    pub limit: u32,
    pub offset: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryResult {
    /// Matching rows in the whole catalog.
    pub total: u64,
    pub rows: Vec<LogRow>,
    /// Logs in the catalog, filtered or not.
    pub catalog_size: u64,
    pub elapsed_us: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Facet {
    pub value: String,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Facets {
    pub events: Vec<Facet>,
    pub tags: Vec<Facet>,
    pub uploaders: Vec<Facet>,
    /// Controller serial numbers found in logs, most used first.
    pub serials: Vec<Facet>,
}

fn nonempty(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

impl LogFilter {
    fn where_clause(&self) -> (String, Vec<Value>) {
        let mut clauses: Vec<String> = Vec::new();
        let mut args: Vec<Value> = Vec::new();
        let mut push = |sql: &str, v: Value| {
            args.push(v);
            clauses.push(sql.replace('?', &format!("?{}", args.len())));
        };
        if let Some(t) = nonempty(&self.text) {
            // Every word must appear somewhere; `instr` avoids LIKE's escaping rules.
            for word in t.to_lowercase().split_whitespace() {
                push("instr(search, ?) > 0", word.to_string().into());
            }
        }
        if let Some(e) = nonempty(&self.event) {
            push("event = ? COLLATE NOCASE", e.to_string().into());
        }
        if let Some(k) = nonempty(&self.kind) {
            push("kind = ?", k.to_string().into());
        }
        if let Some(t) = nonempty(&self.tag) {
            push("instr(tags_norm, ?) > 0", format!("|{}|", t.to_lowercase()).into());
        }
        if let Some(u) = nonempty(&self.uploader) {
            // Both placeholders become the same numbered argument.
            push("(uploader_email = ? OR uploader_name = ?)", u.to_string().into());
        }
        if let Some(r) = nonempty(&self.serial) {
            push("serial = ? COLLATE NOCASE", r.to_string().into());
        }
        if let Some(d) = nonempty(&self.date_from) {
            push("sort_time >= ?", d.to_string().into());
        }
        if let Some(d) = nonempty(&self.date_to) {
            // Inclusive: everything on that day sorts before the next day.
            push("sort_time < ?", format!("{d}~").into());
        }
        // Numbers go in as numbers: SQLite sorts any text above any integer.
        if let Some(n) = self.enabled_min {
            push(&format!("{ENABLED_SQL} >= ?"), (n as i64).into());
        }
        if let Some(n) = self.enabled_max {
            push(&format!("{ENABLED_SQL} < ?"), (n as i64).into());
        }
        let sql = if clauses.is_empty() { String::new() } else { format!("WHERE {}", clauses.join(" AND ")) };
        (sql, args)
    }
}

impl LogFilter {
    fn order_by(&self) -> String {
        let dir = if self.desc { "DESC" } else { "ASC" };
        self.sort.sql().split(", ").map(|c| format!("{c} {dir}")).collect::<Vec<_>>().join(", ")
    }
}

impl Index {
    /// Ids of every log the filter matches, in list order. The list pages as
    /// it scrolls, so "select everything shown" has to ask for the rest here.
    /// Paging (`limit`, `offset`) is ignored.
    pub fn log_ids(&self, f: &LogFilter) -> Result<Vec<String>> {
        let (where_sql, args) = f.where_clause();
        let sql = format!("SELECT drive_file_id FROM logs {where_sql} ORDER BY {}, sort_time DESC, drive_file_id", f.order_by());
        let conn = self.conn();
        let mut st = conn.prepare_cached(&sql)?;
        let ids =
            st.query_map(rusqlite::params_from_iter(args.iter()), |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids)
    }

    pub fn query(&self, f: &LogFilter) -> Result<QueryResult> {
        let started = std::time::Instant::now();
        let (where_sql, args) = f.where_clause();
        let order = f.order_by();
        let limit = if f.limit == 0 { 500 } else { f.limit.min(5000) };
        let conn = self.conn();
        let total: i64 = conn
            .prepare_cached(&format!("SELECT COUNT(*) FROM logs {where_sql}"))?
            .query_row(rusqlite::params_from_iter(args.iter()), |r| r.get(0))?;
        let catalog_size: i64 = conn.prepare_cached("SELECT COUNT(*) FROM logs")?.query_row([], |r| r.get(0))?;
        let sql = format!(
            "SELECT {COLUMNS} FROM logs {where_sql} ORDER BY {order}, sort_time DESC, drive_file_id LIMIT {limit} OFFSET {}",
            f.offset
        );
        let mut st = conn.prepare_cached(&sql)?;
        let rows = st.query_map(rusqlite::params_from_iter(args.iter()), row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(QueryResult { total: total as u64, rows, catalog_size: catalog_size as u64, elapsed_us: started.elapsed().as_micros() as u64 })
    }

    /// Values for the filter menus, most used first.
    pub fn facets(&self) -> Result<Facets> {
        let conn = self.conn();
        let count_by = |sql: &str| -> Result<Vec<Facet>> {
            let mut st = conn.prepare_cached(sql)?;
            let v = st
                .query_map([], |r| Ok(Facet { value: r.get(0)?, count: r.get::<_, i64>(1)? as u64 }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(v)
        };
        let events = count_by(
            "SELECT event, COUNT(*) c FROM logs WHERE event IS NOT NULL AND event <> '' GROUP BY event COLLATE NOCASE ORDER BY MAX(sort_time) DESC",
        )?;
        let uploaders = count_by(
            "SELECT COALESCE(uploader_name, uploader_email), COUNT(*) c FROM logs WHERE COALESCE(uploader_name, uploader_email) IS NOT NULL GROUP BY 1 ORDER BY c DESC, 1",
        )?;
        let mut tag_counts: std::collections::BTreeMap<String, (String, u64)> = Default::default();
        let mut st = conn.prepare_cached("SELECT tags FROM logs WHERE tags <> '[]'")?;
        for json in st.query_map([], |r| r.get::<_, String>(0))? {
            for t in serde_json::from_str::<Vec<String>>(&json?).unwrap_or_default() {
                tag_counts.entry(t.to_lowercase()).or_insert((t, 0)).1 += 1;
            }
        }
        let mut tags: Vec<Facet> = tag_counts.into_values().map(|(value, count)| Facet { value, count }).collect();
        tags.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
        let serials = count_by("SELECT serial, COUNT(*) c FROM logs WHERE serial IS NOT NULL GROUP BY serial ORDER BY c DESC, serial")?;
        Ok(Facets { events, tags, uploaders, serials })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::remote;
    use super::*;
    use crate::logmeta::{LogMeta, Modes, Source};

    fn seeded() -> Index {
        let ix = Index::in_memory().unwrap();
        let mk = |id: &str, name: &str, tags: &[&str], notes: &str, by: &str| {
            let mut f = remote(id, "y", name);
            let mut m = LogMeta::from_filename(name, None, Source::Robot);
            m.tags = tags.iter().map(|t| t.to_string()).collect();
            m.uploader_email = Some(format!("{by}@team.org"));
            m.uploader_name = Some(by.to_string());
            f.app_properties = m.to_properties(&format!("md5-{id}"), "J");
            f.description = Some(notes.into());
            f
        };
        ix.apply_remote(
            &[
                mk("a", "FRC_20260321_141503_NCWAK_Q12.wpilog", &["auto", "Brownout"], "lost comms", "Casey"),
                mk("b", "FRC_20260321_150000_NCWAK_Q2.wpilog", &["auto"], "", "Jordan"),
                mk("c", "FRC_20260315_183012.wpilog", &[], "drive practice", "Casey"),
                mk("d", "WPILIB_20270306_154210_NCASH_Q1.wpilog", &["vision"], "", "Riley"),
            ],
            &[],
        )
        .unwrap();
        ix
    }

    fn ids(r: &QueryResult) -> Vec<&str> {
        r.rows.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn filters_and_searches() {
        let ix = seeded();
        let all = ix.query(&LogFilter::default()).unwrap();
        assert_eq!((all.total, all.catalog_size), (4, 4));
        assert_eq!(ids(&all), ["c", "a", "b", "d"], "oldest first by log time");

        let q = |f: LogFilter| ids(&ix.query(&f).unwrap()).into_iter().map(String::from).collect::<Vec<_>>();
        assert_eq!(q(LogFilter { event: Some("ncwak".into()), sort: SortKey::Match, ..Default::default() }), ["b", "a"]);
        assert_eq!(q(LogFilter { kind: Some("practice".into()), ..Default::default() }), ["c"]);
        assert_eq!(q(LogFilter { tag: Some("brownout".into()), ..Default::default() }), ["a"]);
        assert_eq!(q(LogFilter { text: Some("LOST comms".into()), ..Default::default() }), ["a"], "notes are searched");
        assert_eq!(q(LogFilter { text: Some("q12".into()), ..Default::default() }), ["a"]);
        assert_eq!(q(LogFilter { uploader: Some("Casey".into()), sort: SortKey::Time, desc: true, ..Default::default() }), ["a", "c"]);
        assert_eq!(
            q(LogFilter { date_from: Some("2026-03-21".into()), date_to: Some("2026-03-21".into()), ..Default::default() }).len(),
            2
        );
        assert!(q(LogFilter { text: Some("nothing-like-this".into()), ..Default::default() }).is_empty());
    }

    #[test]
    fn lists_every_matching_id_whatever_the_page() {
        let ix = seeded();
        let ids = |f: &LogFilter| ix.log_ids(f).unwrap();
        // The page window is ignored: all four, newest first.
        let paged = LogFilter { limit: 1, offset: 1, sort: SortKey::Time, desc: true, ..Default::default() };
        assert_eq!(ids(&paged), ["d", "b", "a", "c"]);
        // Filters apply, so "everything shown" and "everything selected" agree.
        let casey = LogFilter { uploader: Some("Casey".into()), sort: SortKey::Time, desc: true, ..Default::default() };
        assert_eq!(ids(&casey), ["a", "c"]);
        let same = ix.query(&casey).unwrap();
        assert_eq!(same.rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), ids(&casey));
        assert!(ids(&LogFilter { text: Some("no-such-log".into()), ..Default::default() }).is_empty());
    }

    #[test]
    fn sorts_by_any_column_and_pages() {
        let ix = seeded();
        let newest = ix.query(&LogFilter { desc: true, ..Default::default() }).unwrap();
        assert_eq!(newest.rows[0].id, "d");
        let by_name = ix.query(&LogFilter { sort: SortKey::Name, ..Default::default() }).unwrap();
        assert_eq!(by_name.rows[0].name, "FRC_20260315_183012.wpilog");
        let page = ix.query(&LogFilter { limit: 2, offset: 2, ..Default::default() }).unwrap();
        assert_eq!((page.total, page.rows.len()), (4, 2));
    }

    /// Logs that have been read: (id, name, modes, serial). `None` modes = not read yet.
    fn with_modes() -> Index {
        let ix = Index::in_memory().unwrap();
        let rows: [(&str, &str, Option<Modes>, Option<&str>); 4] = [
            ("sat", "FRC_20260321_141503.wpilog", Some(Modes { disabled: 1200, auto: 0, teleop: 4, test: 0 }), Some("03260A73")),
            (
                "match",
                "FRC_20260321_150000_NCWAK_Q2.wpilog",
                Some(Modes { disabled: 300, auto: 15, teleop: 135, test: 0 }),
                Some("03260A73"),
            ),
            ("drive", "FRC_20260322_100000.wpilog", Some(Modes { disabled: 600, auto: 0, teleop: 180, test: 30 }), Some("0319C2D4")),
            ("new", "FRC_20260323_100000.wpilog", None, None),
        ];
        let files: Vec<_> = rows
            .iter()
            .map(|(id, name, modes, serial)| {
                let mut f = remote(id, "y", name);
                let mut m = LogMeta::from_filename(name, None, Source::Robot);
                m.modes = *modes;
                m.serial = serial.map(String::from);
                f.app_properties = m.to_properties("md5", "J");
                f
            })
            .collect();
        ix.apply_remote(&files, &[]).unwrap();
        ix
    }

    #[test]
    fn filters_and_sorts_by_time_spent_enabled() {
        let ix = with_modes();
        let q = |f: LogFilter| ix.query(&f).unwrap().rows.into_iter().map(|r| r.id).collect::<Vec<_>>();
        // Sat disabled: under 30 s enabled. A log nobody has read never claims to be either.
        assert_eq!(q(LogFilter { enabled_max: Some(30), ..Default::default() }), ["sat"]);
        assert_eq!(q(LogFilter { enabled_min: Some(30), sort: SortKey::Enabled, desc: true, ..Default::default() }), ["drive", "match"]);
        assert_eq!(q(LogFilter { enabled_min: Some(60), enabled_max: Some(200), ..Default::default() }), ["match"]);
        assert_eq!(q(LogFilter { sort: SortKey::Disabled, desc: true, ..Default::default() }), ["sat", "drive", "match", "new"]);
        assert_eq!(q(LogFilter::default()).len(), 4, "no filter, no exclusions");
    }

    #[test]
    fn filters_to_one_robot() {
        let ix = with_modes();
        let q = |f: LogFilter| ix.query(&f).unwrap().rows.into_iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(q(LogFilter { serial: Some("03260A73".into()), ..Default::default() }), ["sat", "match"]);
        assert_eq!(q(LogFilter { serial: Some("0319c2d4".into()), ..Default::default() }), ["drive"], "case doesn't matter");
        assert_eq!(q(LogFilter { serial: Some("03260A73".into()), enabled_min: Some(30), ..Default::default() }), ["match"]);
        assert!(q(LogFilter { serial: Some("NOPE".into()), ..Default::default() }).is_empty());
    }

    #[test]
    fn rows_carry_modes_and_serial_and_unread_logs_are_listed() {
        let ix = with_modes();
        let r = ix.log("match").unwrap().unwrap();
        assert_eq!(r.modes, Some(Modes { disabled: 300, auto: 15, teleop: 135, test: 0 }));
        assert_eq!(r.serial.as_deref(), Some("03260A73"));
        let new = ix.log("new").unwrap().unwrap();
        assert_eq!((new.modes, new.serial), (None, None));
        assert_eq!(ix.unscanned().unwrap(), [("new".to_string(), true)]);
        let f = ix.facets().unwrap();
        assert_eq!(f.serials, [Facet { value: "03260A73".into(), count: 2 }, Facet { value: "0319C2D4".into(), count: 1 }]);
    }

    #[test]
    fn a_catalog_from_before_mode_times_is_upgraded_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.sqlite");
        {
            let ix = Index::open(&path).unwrap();
            ix.apply_remote(&[remote("a", "y", "FRC_20260321_141503_NCWAK_Q12.wpilog")], &[]).unwrap();
            // Put it back the way the previous release left it.
            let conn = ix.conn();
            for col in ["serial", "mode_disabled", "mode_auto", "mode_teleop", "mode_test"] {
                conn.execute(&format!("ALTER TABLE logs DROP COLUMN {col}"), []).unwrap();
            }
        }
        let ix = Index::open(&path).unwrap();
        let r = ix.log("a").unwrap().unwrap();
        assert_eq!((r.modes, r.serial, r.match_label.as_deref()), (None, None, Some("Q12")), "old rows survive, unread");
        assert_eq!(ix.query(&LogFilter { enabled_min: Some(1), ..Default::default() }).unwrap().total, 0);
    }

    #[test]
    fn lists_facets() {
        let f = seeded().facets().unwrap();
        assert_eq!(f.events.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), ["NCASH", "NCWAK"]);
        assert_eq!(f.tags[0], Facet { value: "auto".into(), count: 2 });
        assert_eq!(f.uploaders[0], Facet { value: "Casey".into(), count: 2 });
    }
}
