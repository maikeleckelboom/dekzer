use crate::{Activity, Output, RequestId, RequestInfo, Status, Target, requests, store};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params};
use std::path::Path;

#[derive(Debug, Clone, Copy, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactState {
    Absent,
    Partial,
    Committed,
}
/// Metadata for this exact bound target and producer. Opening the typed artifact
/// verifies its payload. The current locator may have changed since binding.
#[derive(Debug, serde::Serialize)]
pub struct Availability {
    pub output: Output,
    pub artifact: ArtifactState,
    pub producer: String,
    pub work_state: Option<String>,
    pub detail: Option<String>,
}
pub(crate) fn availability(
    db: &Connection,
    target: &Target,
    output: Output,
) -> Result<Availability> {
    let producer = output.engine().producer();
    let key = store::recipe_key(&target.spec, output)?;
    let row=db.query_row("SELECT j.state,j.detail,EXISTS(SELECT 1 FROM artifacts a WHERE a.job=j.id AND a.product=?2),
        ?2=3 AND EXISTS(SELECT 1 FROM stem_chunks s WHERE s.job=j.id) FROM jobs j WHERE j.key=?1",
        params![key,output as i64],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    let (work_state, detail, full, partial) = row.unwrap_or((None, None, false, false));
    let artifact = if full {
        ArtifactState::Committed
    } else if partial {
        ArtifactState::Partial
    } else {
        ArtifactState::Absent
    };
    Ok(Availability {
        output,
        artifact,
        producer,
        work_state,
        detail,
    })
}

/// Inspect committed profile state from a separate process. Opening a reader
/// neither creates a store nor starts, recovers or interrupts any computation.
pub struct AnalysisReader(Connection);
impl AnalysisReader {
    pub fn open(profile: &Path) -> Result<Self> {
        let db = open(profile)?;
        db.pragma_update(None, "query_only", true)?;
        Ok(Self(db))
    }
    pub fn requests(&self, after: Option<RequestId>, limit: usize) -> Result<Vec<RequestInfo>> {
        requests::list(&self.0, after, limit)
    }
    pub fn request(&self, id: RequestId) -> Result<RequestInfo> {
        requests::info(&self.0, id)
    }
    pub fn availability(&self, target: &Target, output: Output) -> Result<Availability> {
        availability(&self.0, target, output)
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

pub(crate) fn open(profile: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        profile.join("analysis.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .context("Could not open this profile's analysis store for reading")?;
    let app: u32 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    ensure!(
        app == store::APP_ID && matches!(version, store::VERSION | store::SINGLE_PRODUCT_VERSION),
        "Unsupported analysis database"
    );
    // A read-only client can inspect a v3 store before the executor has
    // installed the additive workload metadata.
    if version == store::SINGLE_PRODUCT_VERSION {
        db.execute_batch(
            "CREATE TEMP TABLE request_batches(request INTEGER PRIMARY KEY,batch INTEGER);
            CREATE TEMP TABLE request_retries(request INTEGER PRIMARY KEY)",
        )?;
    }
    db.execute_batch(store::MEMBER_STATUS)?;
    Ok(db)
}

pub(crate) fn activity(
    db: &Connection,
    id: RequestId,
    after_recording: Option<i64>,
    limit: usize,
) -> Result<Vec<Activity>> {
    ensure!((1..=1024).contains(&limit), "Invalid activity page size");
    let fence = if after_recording.is_some() {
        "AND recording>?2"
    } else {
        ""
    };
    let mut stmt = db.prepare(&format!(
        "SELECT {ACTIVITY_COLUMNS}
            FROM member_status s WHERE request=?1 {fence} ORDER BY recording LIMIT ?3"
    ))?;
    Ok(stmt
        .query_map(params![id.0, after_recording, limit as i64], activity_row)?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) const ACTIVITY_COLUMNS: &str = "s.recording,s.state,s.attempt,s.completed,s.total,s.available,s.detail,s.bound,s.work_state,s.needs_reconciliation";

pub(crate) fn activity_row(r: &Row<'_>) -> rusqlite::Result<Activity> {
    Ok(Activity {
        recording: r.get(0)?,
        state: r.get(1)?,
        attempt: r.get::<_, i64>(2)? as u64,
        completed: r.get::<_, i64>(3)? as u64,
        total: r.get::<_, Option<i64>>(4)?.map(|v| v as u64),
        available: r.get(5)?,
        detail: r.get(6)?,
        bound: r.get(7)?,
        work_state: r.get(8)?,
        needs_reconciliation: r.get(9)?,
    })
}
