//! Explicit in-place indexing of legacy files. Never run by reconciliation.
use super::{sha256_file, Library, Manifest};
use crate::{
    error::{Error, Result},
    logmeta::{LogMeta, Source},
};
use serde::Serialize;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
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
}

impl Library {
    fn legacy(&self) -> Result<Vec<PathBuf>> {
        self.check()?;
        let known: HashSet<_> = {
            let c = self.index.journal();
            let mut st = c.prepare(
                "SELECT json_extract(CAST(body AS TEXT),'$.path') FROM records WHERE json_extract(CAST(body AS TEXT),'$.type')='log'",
            )?;
            let set = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<_>>()?;
            set
        };
        Ok(crate::sources::find_logs(std::slice::from_ref(&self.root))
            .into_iter()
            .filter(|p| {
                let rel = p.strip_prefix(&self.root).unwrap();
                !rel.iter().any(|s| super::storage::hash_id(&s.to_string_lossy()))
                    && !known.contains(&rel.to_string_lossy().replace('\\', "/"))
            })
            .collect())
    }
    pub fn unread_counts(&self) -> Result<UnreadCounts> {
        Ok(UnreadCounts { readable: self.legacy()?.len() as u32 })
    }
    pub fn index_existing(&self, path: &Path, mut meta: LogMeta, created_time: String, expected: Option<&str>) -> Result<String> {
        let name = path.file_name().and_then(|s| s.to_str()).ok_or_else(|| Error::Config("Invalid legacy filename".into()))?.to_owned();
        let rel =
            path.strip_prefix(&self.root).map_err(|_| Error::Config("Outside workspace".into()))?.to_string_lossy().replace('\\', "/");
        let mut m = Manifest {
            schema: 1,
            id: String::new(),
            name,
            path: rel,
            size: 0,
            created_time,
            meta: Default::default(),
            revisions: Default::default(),
        };
        let src = self.source(&m)?;
        let before = src.metadata()?;
        m.id = sha256_file(&src)?;
        if expected.is_some_and(|hash| hash != m.id) {
            return Err(Error::Conflict("File changed since legacy matching".into()));
        }
        m.size = before.len();
        let a = crate::wpilog::analyze(&src)?;
        if src.metadata()?.len() != m.size || sha256_file(&src)? != m.id {
            return Err(Error::Conflict("File changed during indexing".into()));
        }
        meta.modes = Some(a.modes);
        meta.serial = a.serial.or(meta.serial);
        m.meta = meta;
        let id = m.id.clone();
        self.import_record(m)?;
        Ok(id)
    }
    pub async fn scan_logs(&self, stop: &AtomicBool, report: &(dyn Fn(ScanStatus) + Sync)) -> Result<ScanStatus> {
        let todo = self.legacy()?;
        let mut st = ScanStatus { running: true, total: todo.len() as u32, ..Default::default() };
        for path in todo {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            st.current = Some(name.clone());
            report(st.clone());
            let meta = LogMeta::from_filename(&name, None, Source::Manual);
            match self.index_existing(&path, meta, String::new(), None) {
                Ok(_) => st.done += 1,
                Err(e) => {
                    st.failed += 1;
                    st.last_error = Some(e.to_string())
                }
            }
            tokio::task::yield_now().await;
        }
        st.running = false;
        st.current = None;
        report(st.clone());
        Ok(st)
    }
}
