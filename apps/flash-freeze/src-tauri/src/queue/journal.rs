//! The queue's persisted journal: every job is a row in the catalog database,
//! rewritten on every state change. SQLite's WAL makes each write atomic, so
//! after a crash or kill the queue reopens exactly where it was.

use rusqlite::{params, OptionalExtension};

use super::{Job, JobState};
use crate::error::Result;
use crate::index::Index;

impl Index {
    pub fn put_job(&self, job: &Job) -> Result<()> {
        let payload = serde_json::to_string(job)?;
        self.conn().execute(
            "INSERT INTO jobs(id, payload, state, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET payload = ?2, state = ?3, updated_at = ?5",
            params![job.id, payload, job.state.as_str(), job.created_at, chrono::Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn job(&self, id: &str) -> Result<Option<Job>> {
        let payload: Option<String> = self.conn().query_row("SELECT payload FROM jobs WHERE id = ?1", [id], |r| r.get(0)).optional()?;
        Ok(payload.and_then(|p| serde_json::from_str(&p).ok()))
    }

    /// Every job, oldest first.
    pub fn jobs(&self) -> Result<Vec<Job>> {
        let conn = self.conn();
        let mut st = conn.prepare_cached("SELECT payload FROM jobs ORDER BY created_at, id")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for p in rows {
            match serde_json::from_str::<Job>(&p?) {
                Ok(j) => out.push(j),
                Err(e) => tracing::warn!(%e, "skipping an unreadable queue entry"),
            }
        }
        Ok(out)
    }

    pub fn jobs_in(&self, states: &[JobState]) -> Result<Vec<Job>> {
        Ok(self.jobs()?.into_iter().filter(|j| states.contains(&j.state)).collect())
    }

    pub fn delete_job(&self, id: &str) -> Result<()> {
        self.conn().execute("DELETE FROM jobs WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Forget finished jobs (stored, skipped as duplicates, cancelled).
    pub fn clear_finished_jobs(&self) -> Result<usize> {
        Ok(self.conn().execute("DELETE FROM jobs WHERE state IN ('done', 'duplicate', 'cancelled')", [])?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logmeta::LogMeta;

    #[test]
    fn round_trips_and_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.sqlite");
        let mut job = Job::new("FRC_20260315_183012.wpilog".into(), dir.path().join("a"), 70 << 20, "abc".into(), LogMeta::default(), None);
        job.state = JobState::Uploading;
        job.session = Some("https://upload/session/1".into());
        job.bytes_sent = 8 << 20;
        {
            let ix = Index::open(&path).unwrap();
            ix.put_job(&job).unwrap();
        } // the app is killed here
        let ix = Index::open(&path).unwrap();
        let back = ix.job(&job.id).unwrap().unwrap();
        assert_eq!(back.session, job.session);
        assert_eq!(back.bytes_sent, 8 << 20);
        assert_eq!(ix.jobs_in(&[JobState::Uploading]).unwrap().len(), 1);

        let mut done = back.clone();
        done.state = JobState::Done;
        ix.put_job(&done).unwrap();
        assert_eq!(ix.clear_finished_jobs().unwrap(), 1);
        assert!(ix.jobs().unwrap().is_empty());
    }
}
