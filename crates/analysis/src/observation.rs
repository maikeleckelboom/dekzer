//! Metadata snapshots for the active profile. The writer owns the track
//! index and fences the bounded live-demand copy for aggregate snapshots.
use crate::{
    Activity, ArtifactState, CatalogPreview, Coordinator, ENGINES, Output, RequestId, RequestInfo,
    Scope, Status,
    reader::{self, ACTIVITY_COLUMNS, activity_row},
    requests, store,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params};

pub const TRACK_OBSERVATION_WINDOW: usize = 128;
pub const TRACK_OBSERVATION_PAGE: usize = 8;
pub const REQUEST_OBSERVATION_PAGE: usize = 32;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TrackKey {
    pub catalog: [u8; 16],
    pub track: i64,
}

#[derive(Debug)]
pub struct Observation<T> {
    /// Catch-up fence. Changes racing with this read can advance the sequence.
    pub sequence: u64,
    pub data: T,
}

#[derive(Debug)]
pub struct TrackObservation {
    pub key: TrackKey,
    pub products: Vec<TrackRequest>,
    pub requests: Vec<TrackRequest>,
    pub next_before: Option<RequestId>,
}

#[derive(Debug, PartialEq)]
pub struct TrackSummary {
    pub key: TrackKey,
    pub lead: Option<TrackRequest>,
    /// Current producer manifests matching the indexed default stream and exact interval.
    pub retained: Vec<Output>,
    pub paused: bool,
}

#[derive(Debug, PartialEq)]
pub struct TrackRequest {
    pub request: RequestId,
    pub output: Output,
    pub snapshot_millis: i64,
    pub sealed: bool,
    pub control: String,
    pub resolution_error: Option<String>,
    /// An explicitly named track can be observed before its binding exists.
    pub member: Option<MemberObservation>,
}

#[derive(Debug, PartialEq)]
pub struct MemberObservation {
    pub activity: Activity,
    /// Metadata for the bound output. A payload read performs fresh checks.
    pub artifact: ArtifactState,
    pub work: Option<WorkIdentity>,
}

#[derive(Debug, PartialEq)]
pub struct WorkIdentity {
    /// Shared recipe row in this snapshot. Use TrackKey for track identity.
    pub job: i64,
    pub engine: String,
    pub producer: String,
    /// A retired producer may have used a different progress unit.
    pub progress_unit: Option<&'static str>,
}

#[derive(Debug)]
pub struct RequestObservation {
    pub batch_unfinished: bool,
    pub batch_progress: Option<(u64, u64)>,
    pub paused: bool,
    pub prioritized: bool,
    pub label: Option<String>,
    pub request: RequestInfo,
    pub status: Status,
    pub members: Vec<MemberObservation>,
    pub next_after: Option<i64>,
}

#[derive(Debug)]
pub struct GlobalObservation {
    pub foreground_busy: bool,
    pub request_counts: Vec<RequestCount>,
    pub member_counts: Vec<MemberCount>,
    pub work_counts: Vec<WorkCount>,
    pub presentation_leases: u64,
    pub paused: bool,
    pub parallel: bool,
    pub lane_limit: usize,
    pub priority: Option<RequestId>,
    pub payload_bytes: u64,
    pub reclaimable_bytes: u64,
    pub request_details: Vec<(Option<String>, Status)>,
    pub storage_budget: u64,
    pub requests: Vec<RequestInfo>,
    pub next_after: Option<RequestId>,
}

#[derive(Debug)]
pub struct RequestCount {
    pub control: String,
    pub sealed: bool,
    pub resolution_failed: bool,
    pub requests: u64,
}

#[derive(Debug)]
pub struct MemberCount {
    pub output: Output,
    pub state: String,
    pub members: u64,
    pub committed: u64,
}

#[derive(Debug)]
pub struct WorkCount {
    pub engine: String,
    pub state: String,
    /// Distinct recipe rows with a durable, presentation or prerequisite owner.
    pub jobs: u64,
    /// Subset with at least one actively needed, missing product.
    pub needed_jobs: u64,
}

pub(crate) fn install(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("observation.sql"))?;
    // Each event targets a PK or indexed fan-out. Reuse the same projection
    // at bootstrap and on changes. Never query request history during paint.
    // A changed input can make its dependent request actionable again.
    // CROSS JOIN keeps the changed jobs as the outer loop. Otherwise the
    // planner can scan every member for each job event.
    let affected = |job| {
        format!("(request,recording) IN (
        WITH RECURSIVE changed(id) AS (SELECT {job} UNION SELECT d.job FROM job_dependencies d JOIN changed c ON d.prerequisite=c.id)
        SELECT m.request,m.recording FROM changed c CROSS JOIN members m ON m.job=c.id)")
    };
    let (work, committed, withdrawn) =
        (affected("new.id"), affected("new.job"), affected("old.job"));
    for (name, event, filter) in [
        (
            "declaration",
            "AFTER INSERT ON track_requests",
            "request=new.request AND recording=new.recording",
        ),
        (
            "membership",
            "AFTER UPDATE OF job,binding_state,canceled ON members",
            "request=new.request AND recording=new.recording",
        ),
        (
            "bound",
            "AFTER INSERT ON members",
            "request=new.request AND recording=new.recording",
        ),
        (
            "control",
            "AFTER UPDATE OF sealed,control,resolution_error ON requests",
            "request=new.id",
        ),
        (
            "work",
            "AFTER UPDATE OF state ON jobs WHEN old.state<>new.state",
            work.as_str(),
        ),
        ("committed", "AFTER INSERT ON artifacts", committed.as_str()),
        ("withdrawn", "AFTER DELETE ON artifacts", withdrawn.as_str()),
    ] {
        db.execute_batch(&format!(
            "CREATE TEMP TRIGGER track_rank_{name} {event} BEGIN
            UPDATE track_requests SET rank=(SELECT v.rank FROM track_ranks v
                WHERE v.request=track_requests.request AND v.recording=track_requests.recording)
            WHERE {filter}; END;"
        ))?;
    }
    let mut pending = db.prepare("SELECT catalog,id,scope FROM requests WHERE NOT sealed")?;
    let mut rows = pending.query([])?;
    while let Some(row) = rows.next()? {
        let scope = serde_json::from_str(&row.get::<_, String>(2)?)?;
        declare_tracks(db, row.get(0)?, RequestId(row.get(1)?), &scope)?;
    }
    Ok(())
}

pub(crate) fn declare_tracks(
    db: &Connection,
    catalog: [u8; 16],
    id: RequestId,
    scope: &Scope,
) -> Result<()> {
    if let Some(tracks) = scope.explicit_tracks() {
        let mut insert = db.prepare_cached(
            "INSERT INTO track_requests(catalog,recording,request,declared,product) SELECT ?1,?2,?3,1,product FROM requests WHERE id=?3
             ON CONFLICT(catalog,recording,request) DO UPDATE SET declared=1",
        )?;
        for track in tracks {
            insert.execute(params![catalog, track, id.0])?;
        }
    }
    Ok(())
}

// Neither these columns nor the status view loads the artifact or chunk data.
const WORK_COLUMNS: &str = "s.job,j.engine,j.producer,
    s.product=3 AND EXISTS(SELECT 1 FROM stem_chunks chunk WHERE chunk.job=s.job)";

fn output(row: &Row<'_>, column: usize) -> rusqlite::Result<Output> {
    let stored = row.get(column)?;
    Output::from_stored(stored).ok_or(rusqlite::Error::IntegralValueOutOfRange(column, stored))
}

fn member(row: &Row<'_>) -> rusqlite::Result<MemberObservation> {
    let activity = activity_row(row)?;
    let artifact = if activity.available {
        ArtifactState::Committed
    } else if row.get(13)? {
        ArtifactState::Partial
    } else {
        ArtifactState::Absent
    };
    let work = if let Some(job) = row.get(10)? {
        let engine: String = row.get(11)?;
        let producer: String = row.get(12)?;
        let progress_unit = ENGINES
            .iter()
            .find(|e| e.name == engine && e.producer() == producer)
            .map(|e| e.progress_unit);
        Some(WorkIdentity {
            job,
            engine,
            producer,
            progress_unit,
        })
    } else {
        None
    };
    Ok(MemberObservation {
        activity,
        artifact,
        work,
    })
}

// Apply the bound to the indexed lookup before querying member_status.
const TRACK_QUERY: &str = "WITH page AS MATERIALIZED (
            SELECT request FROM track_requests
            WHERE catalog=?1 AND recording=?2 AND request<=?3
            ORDER BY request DESC LIMIT ?4
        )
        SELECT r.id,r.product,r.snapshot_millis,r.sealed,r.control,r.resolution_error
        FROM page p JOIN requests r ON r.id=p.request ORDER BY p.request DESC";

const TRACK_LEAD: &str =
    "SELECT r.id,r.product,r.snapshot_millis,r.sealed,r.control,r.resolution_error
    FROM requests r WHERE r.id=(SELECT request FROM track_requests WHERE catalog=? AND recording=?
    ORDER BY rank,request DESC LIMIT 1)";

fn request_row(row: &Row<'_>) -> rusqlite::Result<TrackRequest> {
    Ok(TrackRequest {
        request: RequestId(row.get(0)?),
        output: output(row, 1)?,
        snapshot_millis: row.get(2)?,
        sealed: row.get(3)?,
        control: row.get(4)?,
        resolution_error: row.get(5)?,
        member: None,
    })
}

fn track_member_query() -> String {
    format!(
        "SELECT {ACTIVITY_COLUMNS},{WORK_COLUMNS}
         FROM member_status s LEFT JOIN jobs j ON j.id=s.job
         WHERE s.request=?1 AND s.recording=?2"
    )
}

impl Coordinator {
    fn aggregate_observation<T>(
        &self,
        include_leases: bool,
        read: impl FnOnce(&Connection) -> Result<T>,
    ) -> Result<Observation<T>> {
        let sequence = self.sequence();
        let inner = self.inner();
        inner.healthy()?;
        let mut slot = inner.observation_db.lock().unwrap();
        if slot.is_none() {
            let db = reader::open(&inner.profile)?;
            db.execute_batch(include_str!("interests.sql"))?;
            *slot = Some(db);
        }
        let tx = slot.as_mut().unwrap().transaction()?;
        if include_leases {
            let leases = {
                let writer = inner.db();
                // Materialize the WAL read snapshot while no coordinator
                // write or lease change can run. The same fence covers both.
                let _: Option<i64> = tx
                    .query_row("SELECT id FROM main.requests LIMIT 1", [], |row| row.get(0))
                    .optional()?;
                let mut query = writer.prepare_cached("SELECT job,product FROM leases")?;
                query
                    .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            {
                let mut insert =
                    tx.prepare_cached("INSERT INTO leases(job,product) VALUES(?,?)")?;
                for (job, product) in leases {
                    insert.execute(params![job, product])?;
                }
            }
        }
        let data = read(&tx)?;
        // The temporary lease copy has no life beyond this snapshot.
        tx.rollback()?;
        Ok(Observation { sequence, data })
    }

    /// One bounded batch. Use a single track and the returned cursor to page
    /// older requests in a popover. Results preserve the input track order.
    pub fn observe_tracks(
        &self,
        catalog: [u8; 16],
        tracks: &[i64],
        before: Option<RequestId>,
        page_size: usize,
    ) -> Result<Observation<Vec<TrackObservation>>> {
        ensure!(
            tracks.len() <= TRACK_OBSERVATION_WINDOW,
            "Track observation window is too large"
        );
        ensure!(
            (1..=TRACK_OBSERVATION_PAGE).contains(&page_size),
            "Invalid track observation page size"
        );
        let through = match before {
            Some(id) if id.0 > 0 => id.0 - 1,
            Some(_) => anyhow::bail!("Invalid track observation cursor"),
            None => i64::MAX,
        };
        let sequence = self.sequence();
        self.inner().healthy()?;
        let db = self.inner().db();
        let data = {
            let mut query = db.prepare_cached(TRACK_QUERY)?;
            let mut activity = db.prepare_cached(&track_member_query())?;
            tracks
                .iter()
                .map(|&track| {
                    let mut requests = query
                        .query_map(
                            params![catalog, track, through, (page_size + 1) as i64],
                            request_row,
                        )?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    let next_before = next_page(&mut requests, page_size, |row| row.request);
                    for request in &mut requests {
                        request.member = activity
                            .query_row(params![request.request.0, track], member)
                            .optional()?;
                    }
                    let mut products=Vec::new();
                    let mut product_lead=db.prepare_cached("SELECT r.id,r.product,r.snapshot_millis,r.sealed,r.control,r.resolution_error
                        FROM requests r WHERE r.id=(SELECT request FROM track_requests WHERE catalog=? AND recording=? AND product=?
                        ORDER BY rank,request DESC LIMIT 1)")?;
                    for output in crate::TRACK_PRODUCTS {
                        if let Some(mut lead)=product_lead.query_row(params![catalog,track,output as i64],request_row).optional()? {
                            lead.member=activity.query_row(params![lead.request.0,track],member).optional()?;
                            products.push(lead);
                        }
                    }
                    Ok(TrackObservation {
                        key: TrackKey { catalog, track },
                        products,
                        requests,
                        next_before,
                    })
                })
                .collect::<Result<_>>()?
        };
        Ok(Observation { sequence, data })
    }

    /// One presentation read for the visible rows. Look up one activity lead
    /// independently of request age, and read artifact markers without BLOBs.
    pub fn observe_summary(
        &self,
        catalog: [u8; 16],
        tracks: &[(i64, Option<CatalogPreview>)],
    ) -> Result<Observation<Vec<TrackSummary>>> {
        ensure!(
            tracks.len() <= TRACK_OBSERVATION_WINDOW,
            "Track observation window is too large"
        );
        let sequence = self.sequence();
        self.inner().healthy()?;
        let db = self.inner().db();
        let paused = self.paused();
        let mut lead = db.prepare_cached(TRACK_LEAD)?;
        let mut activity = db.prepare_cached(&track_member_query())?;
        let mut manifests = crate::previews::CatalogManifests::new(&db)?;
        let mut data = Vec::with_capacity(tracks.len());
        for (track, revision) in tracks {
            let mut first = lead
                .query_row(params![catalog, track], request_row)
                .optional()?;
            if let Some(request) = &mut first {
                request.member = activity
                    .query_row(params![request.request.0, track], member)
                    .optional()?;
            }
            let mut retained = Vec::new();
            if let Some(key) = revision
                && let Some(spec) = manifests.resolve(key)?
            {
                for engine in ENGINES {
                    let recipe = store::recipe_key(&spec, engine.outputs[0])?;
                    let mut products = db.prepare_cached(
                        "SELECT a.product FROM jobs j JOIN artifacts a ON a.job=j.id
                        WHERE j.key=? AND j.obsolete=0 AND j.state<>'outdated' ORDER BY a.product",
                    )?;
                    for product in products.query_map([recipe], |r| output(r, 0))? {
                        retained.push(product?);
                    }
                }
            }
            data.push(TrackSummary {
                key: TrackKey {
                    catalog,
                    track: *track,
                },
                lead: first,
                retained,
                paused,
            });
        }
        Ok(Observation { sequence, data })
    }

    pub fn observe_request(
        &self,
        catalog: [u8; 16],
        id: RequestId,
        after: Option<i64>,
    ) -> Result<Observation<RequestObservation>> {
        self.aggregate_observation(false, |db| {
            let request = requests::info(db, id)?;
            ensure!(
                request.catalog == catalog,
                "The request belongs to a different catalog"
            );
            let status = store::status(db, id)?;
            let fence = if after.is_some() {
                "AND recording>?2"
            } else {
                ""
            };
            let mut query = db.prepare_cached(&format!(
                "WITH page AS MATERIALIZED (
                    SELECT request,recording FROM members WHERE request=?1 {fence}
                    ORDER BY recording LIMIT ?3
                )
                SELECT {ACTIVITY_COLUMNS},{WORK_COLUMNS}
                FROM page p CROSS JOIN member_status s ON s.request=p.request AND s.recording=p.recording
                LEFT JOIN jobs j ON j.id=s.job ORDER BY p.recording"
            ))?;
            let mut members = query
                .query_map(
                    params![id.0, after, (REQUEST_OBSERVATION_PAGE + 1) as i64],
                    member,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let next_after = next_page(&mut members, REQUEST_OBSERVATION_PAGE, |row| {
                row.activity.recording
            });
            let mut batch_unfinished = false;
            let mut batch_progress = None;
            if let Some(batch) = request.batch {
                let (done, total, pending): (i64, i64, bool) = db.query_row(
                    "SELECT count(*) FILTER(WHERE s.state='fulfilled'),count(*),
                        count(*) FILTER(WHERE s.state IN ('queued','running','resolving','paused'))>0
                    FROM request_batches b JOIN member_status s ON s.request=b.request WHERE b.batch=?",
                    [batch.0],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                batch_unfinished = pending;
                batch_progress = request.sealed.then_some((done as u64, total as u64));
            }
            Ok(RequestObservation {
                batch_progress,
                batch_unfinished,
                paused: self.paused(),
                prioritized: db.query_row("SELECT next_request IS ? FROM execution_policy", [request.batch.unwrap_or(id).0], |r| r.get(0))?,
                label: request_label(db, id)?,
                request,
                status,
                members,
                next_after,
            })
        })
    }

    /// Profile-wide totals and one page of durable requests.
    pub fn observe_global(
        &self,
        after: Option<RequestId>,
    ) -> Result<Observation<GlobalObservation>> {
        self.global_page(after, false)
    }

    pub fn observe_recent(
        &self,
        before: Option<RequestId>,
    ) -> Result<Observation<GlobalObservation>> {
        self.global_page(before, true)
    }

    fn global_page(
        &self,
        cursor: Option<RequestId>,
        newest: bool,
    ) -> Result<Observation<GlobalObservation>> {
        self.aggregate_observation(true, |db| {
            let mut requests = requests::page(db, cursor, REQUEST_OBSERVATION_PAGE + 1,newest)?;
            let next_after = next_page(&mut requests, REQUEST_OBSERVATION_PAGE, |row| row.id);
            let request_counts = db
                .prepare_cached(
                    "SELECT control,sealed,resolution_error IS NOT NULL,count(*) FROM requests
                 GROUP BY 1,2,3 ORDER BY 1,2,3",
                )?
                .query_map([], |row| {
                    Ok(RequestCount {
                        control: row.get(0)?,
                        sealed: row.get(1)?,
                        resolution_failed: row.get(2)?,
                        requests: row.get::<_, i64>(3)? as u64,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            let member_counts = db
                .prepare_cached(
                    "SELECT s.product,s.state,count(*),sum(s.available) FROM member_status s
                 GROUP BY 1,2 ORDER BY 1,2",
                )?
                .query_map([], |row| {
                    Ok(MemberCount {
                        output: output(row, 0)?,
                        state: row.get(1)?,
                        members: row.get::<_, i64>(2)? as u64,
                        committed: row.get::<_, i64>(3)? as u64,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            let work_counts = db
                .prepare_cached(
                    "WITH work AS MATERIALIZED (
                    SELECT i.job,max(i.active AND a.id IS NULL) AS needed
                    FROM interests i LEFT JOIN artifacts a ON a.job=i.job AND a.product=i.product
                    GROUP BY i.job
                )
                SELECT j.engine,j.state,count(*),sum(w.needed)
                FROM work w JOIN jobs j ON j.id=w.job GROUP BY 1,2 ORDER BY 1,2",
                )?
                .query_map([], |row| {
                    Ok(WorkCount {
                        engine: row.get(0)?,
                        state: row.get(1)?,
                        jobs: row.get::<_, i64>(2)? as u64,
                        needed_jobs: row.get::<_, i64>(3)? as u64,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            let presentation_leases = db.query_row("SELECT count(*) FROM leases", [], |row| {
                row.get::<_, i64>(0)
            })? as u64;
            let (paused, parallel, priority) = db.query_row("SELECT paused,parallel,next_request FROM execution_policy", [], |r| Ok((r.get(0)?,r.get(1)?,r.get::<_,Option<i64>>(2)?.map(RequestId))))?;
            let payload_bytes: i64 = db.query_row("SELECT coalesce((SELECT sum(length(data)) FROM artifacts),0)
                + coalesce((SELECT sum(length(data)) FROM stem_chunks),0)", [], |r| r.get(0))?;
            let request_details = requests.iter().map(|r| Ok((request_label(db, r.id)?,store::status(db,r.id)?))).collect::<Result<_>>()?;
            let reclaimable_bytes: i64 = db.query_row("SELECT coalesce(sum(length(a.data) +
                CASE WHEN a.product=3 THEN coalesce((SELECT sum(length(data)) FROM stem_chunks s WHERE s.job=a.job),0)
                ELSE 0 END),0) FROM artifacts a WHERE NOT EXISTS(SELECT 1 FROM interests i WHERE i.job=a.job AND i.product=a.product)",[],|r|r.get(0))?;
            Ok(GlobalObservation {
                foreground_busy:self.foreground_busy(), request_details, reclaimable_bytes: reclaimable_bytes as u64,
                paused, parallel, priority, lane_limit: self.inner().limits.cpu_lanes,
                payload_bytes: payload_bytes as u64, storage_budget: self.inner().limits.storage_bytes,
                request_counts,
                member_counts,
                work_counts,
                presentation_leases,
                requests,
                next_after,
            })
        })
    }
}

fn request_label(db: &Connection, id: RequestId) -> Result<Option<String>> {
    Ok(db
        .prepare_cached("SELECT label FROM request_labels WHERE request=?")?
        .query_row([id.0], |r| r.get(0))
        .optional()?)
}

fn next_page<T, K>(rows: &mut Vec<T>, size: usize, key: impl FnOnce(&T) -> K) -> Option<K> {
    if rows.len() <= size {
        return None;
    }
    rows.truncate(size);
    rows.last().map(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{Params, StatementStatus};

    #[test]
    fn aggregate_keeps_its_snapshot_while_durable_writes_continue() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let c = Coordinator::open(profile.path(), Default::default())?;
        let catalog = [1; 16];
        c.begin_scope("first", catalog, Scope::Track(7), Output::SpectralPreview)?;
        let before = c.sequence();
        let frozen = std::thread::scope(|scope| {
            c.aggregate_observation(true, |db| {
                let (done, changed) = std::sync::mpsc::channel();
                let c = &c;
                scope.spawn(move || {
                    let result =
                        c.begin_scope("second", catalog, Scope::Track(9), Output::SpectralPreview);
                    let _ = done.send(result);
                });
                changed.recv_timeout(std::time::Duration::from_secs(2))??;
                Ok(db.query_row("SELECT count(*) FROM requests", [], |row| {
                    row.get::<_, i64>(0)
                })?)
            })
        })?;
        assert_eq!(frozen.sequence, before);
        assert_eq!(frozen.data, 1);
        let after = c.observe_global(None)?;
        assert_ne!(after.sequence, frozen.sequence);
        assert_eq!(after.data.requests.len(), 2);
        Ok(())
    }

    #[test]
    fn track_page_cost_is_bounded_by_its_page_even_with_other_catalog_history() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        db.execute_batch("CREATE TABLE request_retries(request INTEGER PRIMARY KEY)")?;
        db.execute_batch(store::MEMBER_STATUS)?;
        install(&db)?;
        let catalog = [1_u8; 16];
        db.execute(
            "INSERT INTO requests(id,token,catalog,product) VALUES(1,'first',?,1)",
            [catalog],
        )?;
        db.execute(
            "INSERT INTO members(request,recording,binding_state) VALUES(1,7,'unavailable')",
            [],
        )?;

        fn steps(db: &Connection, sql: &str, params: impl Params, expected: usize) -> Result<i32> {
            let mut stmt = db.prepare(sql)?;
            let mut rows = stmt.query(params)?;
            let mut len = 0;
            while rows.next()?.is_some() {
                len += 1;
            }
            assert_eq!(len, expected);
            drop(rows);
            Ok(stmt.get_status(StatementStatus::VmStep))
        }

        let page = || steps(&db, TRACK_QUERY, params![catalog, 7, i64::MAX, 1], 1);
        let member = || steps(&db, &track_member_query(), params![1, 7], 1);
        let lead = || steps(&db, TRACK_LEAD, params![catalog, 7], 1);
        let (page_steps, member_steps, lead_steps) = (page()?, member()?, lead()?);
        db.execute(
            "WITH RECURSIVE seq(id) AS (SELECT 2 UNION ALL SELECT id+1 FROM seq WHERE id<8192)
             INSERT INTO requests(id,token,catalog,product)
             SELECT id,printf('request-%d',id),CASE WHEN id%2=0 THEN ? ELSE zeroblob(16) END,1 FROM seq",
            [catalog],
        )?;
        db.execute(
            "INSERT INTO members(request,recording,binding_state)
             SELECT id,7,'unavailable' FROM requests WHERE id>1",
            [],
        )?;
        assert!(page()? <= page_steps * 2);
        assert!(member()? <= member_steps * 2);
        assert!(lead()? <= lead_steps * 2);
        Ok(())
    }
}
