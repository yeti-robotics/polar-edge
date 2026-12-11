//! The pulled ledger: robot files already copied off, so an unchanged file is
//! never copied twice, plus whether its upload was verified in Drive (the only
//! condition under which freeing robot space may delete it).

use rusqlite::{params, OptionalExtension};
use serde::Serialize;

use crate::error::Result;
use crate::index::Index;
use crate::logmeta::Controller;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PulledEntry {
    pub remote_path: String,
    pub name: String,
    pub size: u64,
    pub mtime: i64,
    pub md5: String,
    pub job_id: Option<String>,
    pub verified_in_drive: bool,
}

impl Index {
    pub fn record_pulled(&self, controller: Controller, e: &PulledEntry) -> Result<()> {
        self.conn().execute(
            "INSERT INTO pulled_ledger(controller, remote_path, name, size_bytes, mtime, md5, job_id, pulled_at, verified_in_drive)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(controller, remote_path) DO UPDATE SET name = ?3, size_bytes = ?4, mtime = ?5, md5 = ?6,
                job_id = ?7, pulled_at = ?8, verified_in_drive = ?9",
            params![
                controller.as_str(),
                e.remote_path,
                e.name,
                e.size as i64,
                e.mtime,
                e.md5,
                e.job_id,
                chrono::Utc::now().to_rfc3339(),
                e.verified_in_drive as i64
            ],
        )?;
        Ok(())
    }

    pub fn pulled(&self, controller: Controller, remote_path: &str) -> Result<Option<PulledEntry>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT remote_path, name, size_bytes, mtime, md5, job_id, verified_in_drive FROM pulled_ledger
                 WHERE controller = ?1 AND remote_path = ?2",
                params![controller.as_str(), remote_path],
                |r| {
                    Ok(PulledEntry {
                        remote_path: r.get(0)?,
                        name: r.get(1)?,
                        size: r.get::<_, i64>(2)? as u64,
                        mtime: r.get(3)?,
                        md5: r.get(4)?,
                        job_id: r.get(5)?,
                        verified_in_drive: r.get::<_, i64>(6)? != 0,
                    })
                },
            )
            .optional()?)
    }

    pub fn mark_pulled_verified(&self, controller: Controller, remote_path: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE pulled_ledger SET verified_in_drive = 1 WHERE controller = ?1 AND remote_path = ?2",
            params![controller.as_str(), remote_path],
        )?;
        Ok(())
    }

    pub fn forget_pulled(&self, controller: Controller, remote_path: &str) -> Result<()> {
        self.conn()
            .execute("DELETE FROM pulled_ledger WHERE controller = ?1 AND remote_path = ?2", params![controller.as_str(), remote_path])?;
        Ok(())
    }
}
