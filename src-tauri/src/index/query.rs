//! Catalog queries: filter, search, sort, and the facet lists that feed the
//! filter menus. Target: under 50 ms over 10,000 logs (see `examples/bench.rs`).

use rusqlite::types::Value;
use rusqlite::Row;
use serde::{Deserialize, Serialize};

use super::Index;
use crate::error::Result;

pub(super) const COLUMNS: &str = "drive_file_id, name, size_bytes, md5, drive_created_time, log_time_utc, sort_time, kind, \
event, match_label, tags, notes, uploader_name, uploader_email, can_trash, can_edit, controller, source, web_link";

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
    /// `roborio`, `systemcore` or `unknown`.
    pub controller: Option<String>,
    pub tag: Option<String>,
    pub uploader: Option<String>,
    /// Inclusive dates, `YYYY-MM-DD`, compared with the log time.
    pub date_from: Option<String>,
    pub date_to: Option<String>,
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
}

fn nonempty(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

impl LogFilter {
    fn where_clause(&self) -> (String, Vec<Value>) {
        let mut clauses: Vec<String> = Vec::new();
        let mut args: Vec<Value> = Vec::new();
        let mut push = |sql: &str, v: String| {
            args.push(Value::Text(v));
            clauses.push(sql.replace('?', &format!("?{}", args.len())));
        };
        if let Some(t) = nonempty(&self.text) {
            // Every word must appear somewhere; `instr` avoids LIKE's escaping rules.
            for word in t.to_lowercase().split_whitespace() {
                push("instr(search, ?) > 0", word.to_string());
            }
        }
        if let Some(e) = nonempty(&self.event) {
            push("event = ? COLLATE NOCASE", e.to_string());
        }
        if let Some(k) = nonempty(&self.kind) {
            push("kind = ?", k.to_string());
        }
        if let Some(c) = nonempty(&self.controller) {
            push("controller = ?", c.to_string());
        }
        if let Some(t) = nonempty(&self.tag) {
            push("instr(tags_norm, ?) > 0", format!("|{}|", t.to_lowercase()));
        }
        if let Some(u) = nonempty(&self.uploader) {
            // Both placeholders become the same numbered argument.
            push("(uploader_email = ? OR uploader_name = ?)", u.to_string());
        }
        if let Some(d) = nonempty(&self.date_from) {
            push("sort_time >= ?", d.to_string());
        }
        if let Some(d) = nonempty(&self.date_to) {
            // Inclusive: everything on that day sorts before the next day.
            push("sort_time < ?", format!("{d}~"));
        }
        let sql = if clauses.is_empty() { String::new() } else { format!("WHERE {}", clauses.join(" AND ")) };
        (sql, args)
    }
}

impl Index {
    pub fn query(&self, f: &LogFilter) -> Result<QueryResult> {
        let started = std::time::Instant::now();
        let (where_sql, args) = f.where_clause();
        let dir = if f.desc { "DESC" } else { "ASC" };
        let order: Vec<String> = f.sort.sql().split(", ").map(|c| format!("{c} {dir}")).collect();
        let limit = if f.limit == 0 { 500 } else { f.limit.min(5000) };
        let conn = self.conn();
        let total: i64 = conn
            .prepare_cached(&format!("SELECT COUNT(*) FROM logs {where_sql}"))?
            .query_row(rusqlite::params_from_iter(args.iter()), |r| r.get(0))?;
        let catalog_size: i64 = conn.prepare_cached("SELECT COUNT(*) FROM logs")?.query_row([], |r| r.get(0))?;
        let sql = format!(
            "SELECT {COLUMNS} FROM logs {where_sql} ORDER BY {}, sort_time DESC, drive_file_id LIMIT {limit} OFFSET {}",
            order.join(", "),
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
        Ok(Facets { events, tags, uploaders })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::remote;
    use super::*;
    use crate::logmeta::{LogMeta, Source};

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
        assert_eq!(q(LogFilter { controller: Some("systemcore".into()), ..Default::default() }), ["d"]);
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
    fn sorts_by_any_column_and_pages() {
        let ix = seeded();
        let newest = ix.query(&LogFilter { desc: true, ..Default::default() }).unwrap();
        assert_eq!(newest.rows[0].id, "d");
        let by_name = ix.query(&LogFilter { sort: SortKey::Name, ..Default::default() }).unwrap();
        assert_eq!(by_name.rows[0].name, "FRC_20260315_183012.wpilog");
        let page = ix.query(&LogFilter { limit: 2, offset: 2, ..Default::default() }).unwrap();
        assert_eq!((page.total, page.rows.len()), (4, 2));
    }

    #[test]
    fn lists_facets() {
        let f = seeded().facets().unwrap();
        assert_eq!(f.events.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), ["NCASH", "NCWAK"]);
        assert_eq!(f.tags[0], Facet { value: "auto".into(), count: 2 });
        assert_eq!(f.uploaders[0], Facet { value: "Casey".into(), count: 2 });
    }
}
