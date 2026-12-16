//! Local history of pulls. Never used to delete robot files.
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
    pub sha256: String,
    pub job_id: Option<String>,
    pub workspace_verified: bool,
}

impl Index {
    pub fn record_pulled(&self, controller: Controller, e: &PulledEntry) -> Result<()> {
        self.journal().execute(
            "INSERT INTO pulled_ledger(controller, remote_path, name, size_bytes, mtime, sha256, job_id, pulled_at, workspace_verified)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(controller, remote_path) DO UPDATE SET name = ?3, size_bytes = ?4, mtime = ?5, sha256 = ?6,
                job_id = ?7, pulled_at = ?8, workspace_verified = ?9",
            params![
                controller.as_str(),
                e.remote_path,
                e.name,
                e.size as i64,
                e.mtime,
                e.sha256,
                e.job_id,
                chrono::Utc::now().to_rfc3339(),
                e.workspace_verified as i64
            ],
        )?;
        Ok(())
    }

    pub fn pulled(&self, controller: Controller, remote_path: &str) -> Result<Option<PulledEntry>> {
        Ok(self
            .journal()
            .query_row(
                "SELECT remote_path, name, size_bytes, mtime, sha256, job_id, workspace_verified FROM pulled_ledger
                 WHERE controller = ?1 AND remote_path = ?2",
                params![controller.as_str(), remote_path],
                |r| {
                    Ok(PulledEntry {
                        remote_path: r.get(0)?,
                        name: r.get(1)?,
                        size: r.get::<_, i64>(2)? as u64,
                        mtime: r.get(3)?,
                        sha256: r.get(4)?,
                        job_id: r.get(5)?,
                        workspace_verified: r.get::<_, i64>(6)? != 0,
                    })
                },
            )
            .optional()?)
    }

    pub fn mark_pulled_verified(&self, controller: Controller, remote_path: &str) -> Result<()> {
        self.journal().execute(
            "UPDATE pulled_ledger SET workspace_verified = 1 WHERE controller = ?1 AND remote_path = ?2",
            params![controller.as_str(), remote_path],
        )?;
        Ok(())
    }

    pub fn forget_pulled(&self, controller: Controller, remote_path: &str) -> Result<()> {
        self.journal()
            .execute("DELETE FROM pulled_ledger WHERE controller = ?1 AND remote_path = ?2", params![controller.as_str(), remote_path])?;
        Ok(())
    }
}
