use crate::{Activity, RequestId, RequestInfo, Status, requests, store};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, params};
use std::path::Path;

/// Inspect committed profile state from a separate process. Opening a reader
/// neither creates a store nor starts, recovers or interrupts any computation.
pub struct AnalysisReader(Connection);
impl AnalysisReader {
    pub fn open(profile: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(
            profile.join("analysis.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .context("Could not open this profile's analysis store for reading")?;
        let app: u32 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        ensure!(
            app == store::APP_ID && version == store::VERSION,
            "Unsupported analysis database"
        );
        db.execute_batch(store::MEMBER_STATUS)?;
        db.pragma_update(None, "query_only", true)?;
        Ok(Self(db))
    }
    pub fn requests(&self, after: Option<RequestId>, limit: usize) -> Result<Vec<RequestInfo>> {
        requests::list(&self.0, after, limit)
    }
    pub fn request(&self, id: RequestId) -> Result<RequestInfo> {
        requests::info(&self.0, id)
    }
    pub fn status(&self, id: RequestId) -> Result<Status> {
        store::status(&self.0, id)
    }
    pub fn activity(
        &self,
        id: RequestId,
        after_recording: Option<i64>,
        limit: usize,
    ) -> Result<Vec<Activity>> {
        activity(&self.0, id, after_recording, limit)
    }
}

pub(crate) fn activity(
    db: &Connection,
    id: RequestId,
    after_recording: Option<i64>,
    limit: usize,
) -> Result<Vec<Activity>> {
    ensure!((1..=1024).contains(&limit), "Invalid activity page size");
    let mut stmt = db.prepare("SELECT recording,state,attempt,completed,total,available,detail,bound,work_state
            FROM member_status WHERE request=?1 AND (?2 IS NULL OR recording>?2) ORDER BY recording LIMIT ?3")?;
    Ok(stmt
        .query_map(params![id.0, after_recording, limit as i64], |r| {
            Ok(Activity {
                bound: r.get(7)?,
                work_state: r.get(8)?,
                recording: r.get(0)?,
                state: r.get(1)?,
                attempt: r.get::<_, i64>(2)? as u64,
                completed: r.get::<_, i64>(3)? as u64,
                total: r.get::<_, Option<i64>>(4)?.map(|v| v as u64),
                available: r.get(5)?,
                detail: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}
