//! Local journal, immutable workspace records and a derived SQLite catalog.
mod events;
mod scan;
mod storage;
#[cfg(test)]
pub(crate) mod tests;
use crate::{
    error::{Error, Result},
    index::Index,
    logmeta::LogMeta,
};
pub use events::{Conflict, MetaEdit, RobotSnapshot, TagSummary};
pub use scan::{ScanStatus, UnreadCounts};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};
pub use storage::{initialize, sha256_file};

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Manifest {
    #[serde(skip)]
    pub revisions: events::Revisions,
    pub schema: u8,
    pub id: String,
    pub path: String,
    pub name: String,
    pub size: u64,
    pub created_time: String,
    pub meta: LogMeta,
}
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Record {
    Log(Box<Manifest>),
    Edit(events::Event),
}
impl Record {
    fn entity(&self) -> &str {
        match self {
            Self::Log(m) => &m.id,
            Self::Edit(e) => &e.entity,
        }
    }
    fn valid(&self) -> bool {
        match self {
            Self::Log(m) => {
                m.schema == 1
                    && storage::hash_id(&m.id)
                    && storage::relative(&m.path)
                    && crate::logmeta::is_log_file(&m.path)
                    && crate::logmeta::is_log_file(&m.name)
                    && !m.name.contains(['/', '\\'])
                    && m.size <= i64::MAX as u64
                    && m.meta.tags.is_empty()
                    && m.meta.notes.is_empty()
            }
            Self::Edit(e) => e.valid(),
        }
    }
}
#[derive(Default, Serialize)]
pub struct CrawlStats {
    pub upserted: usize,
    pub removed: usize,
    pub full: bool,
}
pub struct Library {
    pub root: PathBuf,
    pub root_id: String,
    pub root_name: String,
    pub index: Index,
    pub staging: PathBuf,
    pub cache: PathBuf,
    pub author: String,
    pub device: String,
    gate: Mutex<()>,
    pub wake: tokio::sync::Notify,
}
impl Library {
    pub fn open(root: &Path, id: &str, data: &Path, author: &str, device: &str) -> Result<Self> {
        if !storage::hash_id(id) || author.trim().is_empty() || device.is_empty() {
            return Err(Error::Config("Invalid workspace or missing display name".into()));
        }
        let dir = data.join(id);
        if dir.starts_with(root) || root.starts_with(data) {
            return Err(Error::Config("Keep app data outside the workspace".into()));
        }
        std::fs::create_dir_all(&dir)?;
        let index = Index::open(&dir.join("catalog.sqlite"))?;
        let lib = Self {
            root: root.into(),
            root_id: id.into(),
            root_name: root.display().to_string(),
            index,
            staging: dir.join("staging"),
            cache: dir.join("cache"),
            author: author.trim().into(),
            device: device.into(),
            gate: Mutex::new(()),
            wake: Default::default(),
        };
        if lib.index.log_count()? == 0 {
            lib.index.journal().execute("UPDATE records SET dirty=1", [])?;
        }
        lib.project()?;
        Ok(lib)
    }
    pub fn staging_dir(&self) -> PathBuf {
        self.staging.clone()
    }
    pub fn cache_dir(&self) -> PathBuf {
        self.cache.clone()
    }
    pub fn pending(&self) -> Result<u64> {
        Ok(self.index.journal().query_row("SELECT count(*) FROM records WHERE pending=1", [], |r| r.get(0))?)
    }
    fn records(&self, entity: &str) -> Result<Vec<(String, Record)>> {
        let c = self.index.journal();
        let mut st = c.prepare_cached("SELECT digest,body FROM records WHERE entity=? ORDER BY digest")?;
        let mut out = vec![];
        for row in st.query_map([entity], |r| Ok((r.get(0)?, r.get::<_, Vec<u8>>(1)?)))? {
            let (k, v) = row?;
            out.push((k, serde_json::from_slice(&v)?));
        }
        Ok(out)
    }
    fn commit(&self, records: Vec<Record>) -> Result<usize> {
        let mut rows = vec![];
        for record in records {
            let bytes = serde_json::to_vec(&record)?;
            if !record.valid() || bytes.len() > storage::MAX_RECORD {
                return Err(Error::Config("Invalid or oversized workspace record".into()));
            }
            rows.push((record.entity().to_owned(), bytes));
        }
        let n = self.ingest(rows, true)?;
        if n > 0 {
            self.wake.notify_one()
        }
        Ok(n)
    }
    fn ingest(&self, rows: Vec<(String, Vec<u8>)>, local: bool) -> Result<usize> {
        let _lock = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        if !rows.is_empty() {
            let mut c = self.index.journal();
            let tx = c.transaction()?;
            for (entity, bytes) in rows {
                tx.execute(
                    "INSERT OR IGNORE INTO records(digest,entity,body,pending) VALUES(?,?,?,?)",
                    rusqlite::params![storage::digest(&bytes), entity, bytes, local],
                )?;
            }
            tx.commit()?;
        }
        self.project()
    }
    // Dirty flags are cleared only after the catalog transaction commits. Replaying
    // after a crash between databases is idempotent.
    fn project(&self) -> Result<usize> {
        let dirty = {
            let c = self.index.journal();
            let mut st = c.prepare("SELECT DISTINCT entity FROM records WHERE dirty=1")?;
            let ids = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            ids
        };
        if dirty.is_empty() {
            return Ok(0);
        }
        let mut logs = vec![];
        let mut conflicts = vec![];
        for id in &dirty {
            let state = self.state(id)?;
            conflicts.push((id, state.conflicts(id)));
            if let Some(m) = state.manifest {
                logs.push(*m)
            }
        }
        self.index.apply_remote(&logs, &[])?;
        let mut c = self.index.journal();
        let tx = c.transaction()?;
        for (id, items) in conflicts {
            if items.is_empty() {
                tx.execute("DELETE FROM conflicts WHERE entity=?", [id])?;
            } else {
                tx.execute("INSERT OR REPLACE INTO conflicts VALUES(?,?)", rusqlite::params![id, serde_json::to_string(&items)?])?;
            }
            tx.execute("UPDATE records SET dirty=0 WHERE entity=? AND dirty=1", [id])?;
        }
        tx.commit()?;
        Ok(dirty.len())
    }
    pub fn manifests(&self, id: &str) -> Result<Vec<Manifest>> {
        Ok(self
            .records(id)?
            .into_iter()
            .filter_map(|(_, r)| match r {
                Record::Log(m) => Some(*m),
                _ => None,
            })
            .collect())
    }
}
