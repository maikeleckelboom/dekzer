use crate::{Coordinator, Member, Output, RequestId, store};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

pub const MEMBER_PAGE: usize = 256;
pub const SELECTION_LIMIT: usize = 4096;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Track(i64),
    /// Half-open source-rate frames relative to this logical recording.
    Region {
        recording: i64,
        first: u64,
        end: u64,
    },
    Selection(Vec<i64>),
    Disc(i64),
    Release(i64),
    Playlist(i64),
    Collection(i64),
    Library,
    /// Already-bound members supplied in one transaction through Coordinator::submit.
    BoundMembers,
}
impl Scope {
    fn normalize(&mut self) -> Result<()> {
        match self {
            Scope::Selection(ids) => {
                ids.sort_unstable();
                ids.dedup();
                ensure!(
                    !ids.is_empty() && ids.len() <= SELECTION_LIMIT,
                    "Selection must contain 1 to 4096 distinct tracks"
                );
            }
            Scope::Region { first, end, .. } => ensure!(
                *first < *end && *end <= i64::MAX as u64,
                "Invalid track region"
            ),
            Scope::BoundMembers => anyhow::bail!("Direct membership uses submit"),
            _ => {}
        }
        Ok(())
    }
    fn admits(&self, recording: i64) -> bool {
        match self {
            Self::Track(id) | Self::Region { recording: id, .. } => *id == recording,
            Self::Selection(ids) => ids.binary_search(&recording).is_ok(),
            _ => true,
        }
    }
    pub(crate) fn explicit_tracks(&self) -> Option<&[i64]> {
        match self {
            Self::Track(id) | Self::Region { recording: id, .. } => Some(std::slice::from_ref(id)),
            Self::Selection(ids) => Some(ids),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Submission {
    pub id: RequestId,
    pub generation: i64,
    pub sealed: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct RequestInfo {
    pub id: RequestId,
    pub batch: Option<RequestId>,
    pub retry_pending: bool,
    pub token: String,
    pub catalog: [u8; 16],
    pub scope: Scope,
    pub output: Output,
    pub sealed: bool,
    pub generation: i64,
    pub control: String,
    pub snapshot_millis: i64,
    pub resolution_error: Option<String>,
}

pub enum ResolvedMember {
    Bound(Member),
    Unavailable { recording: i64, detail: String },
    Outdated { recording: i64, detail: String },
    Failed { recording: i64, detail: String },
}

struct Binding<'a> {
    recording: i64,
    job: Option<i64>,
    state: Option<&'static str>,
    detail: Option<&'a str>,
}
impl ResolvedMember {
    fn binding(
        &self,
        tx: &rusqlite::Transaction<'_>,
        output: Output,
        request: &RequestInfo,
        policy: &dyn crate::LibraryMembership,
    ) -> Result<Binding<'_>> {
        let (recording, state, detail) = match self {
            Self::Bound(m) => {
                if !policy.admits(
                    crate::TrackKey {
                        catalog: request.catalog,
                        track: m.recording,
                    },
                    &m.target,
                    match &request.scope {
                        Scope::Region { first, end, .. } => Some(*first..*end),
                        _ => None,
                    },
                )? {
                    return Ok(Binding {
                        recording: m.recording,
                        job: None,
                        state: Some("unavailable"),
                        detail: Some("Register this track in the Library to prepare it"),
                    });
                }
                return Ok(Binding {
                    recording: m.recording,
                    job: Some(store::job(tx, &m.target, output)?),
                    state: None,
                    detail: None,
                });
            }
            Self::Unavailable { recording, detail } => (*recording, "unavailable", detail),
            Self::Outdated { recording, detail } => (*recording, "outdated", detail),
            Self::Failed { recording, detail } => (*recording, "failed", detail),
        };
        ensure!(
            !detail.is_empty() && detail.len() <= 4096,
            "Invalid source binding diagnostic"
        );
        Ok(Binding {
            recording,
            job: None,
            state: Some(state),
            detail: Some(detail),
        })
    }
}

const COLUMNS: &str =
    "id,token,catalog,scope,product,sealed,generation,control,snapshot_millis,resolution_error,
    (SELECT batch FROM request_batches WHERE request=requests.id),
    EXISTS(SELECT 1 FROM request_retries WHERE request=requests.id)";
fn from_row(r: &Row<'_>) -> rusqlite::Result<RequestInfo> {
    let stored: String = r.get(3)?;
    let scope = serde_json::from_str(&stored).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let product = r.get(4)?;
    let output =
        Output::from_stored(product).ok_or(rusqlite::Error::IntegralValueOutOfRange(4, product))?;
    Ok(RequestInfo {
        id: RequestId(r.get(0)?),
        batch: r.get::<_, Option<i64>>(10)?.map(RequestId),
        retry_pending: r.get(11)?,
        token: r.get(1)?,
        catalog: r.get(2)?,
        scope,
        output,
        sealed: r.get(5)?,
        generation: r.get(6)?,
        control: r.get(7)?,
        snapshot_millis: r.get(8)?,
        resolution_error: r.get(9)?,
    })
}
pub(crate) fn info(db: &Connection, id: RequestId) -> Result<RequestInfo> {
    db.query_row(
        &format!("SELECT {COLUMNS} FROM requests WHERE id=?"),
        [id.0],
        from_row,
    )
    .optional()?
    .context("Unknown request")
}

fn restart(tx: &rusqlite::Transaction<'_>, r: &RequestInfo) -> Result<Submission> {
    if !r.sealed {
        ensure!(r.control != "canceled", "Request was canceled");
        for id in group(tx, r.id)? {
            tx.execute("DELETE FROM members WHERE request=?", [id.0])?;
            tx.execute("DELETE FROM binding_counts WHERE request=?", [id.0])?;
            tx.execute("DELETE FROM request_reuse WHERE request=?", [id.0])?;
            tx.execute("UPDATE requests SET generation=generation+1,resolution_error=NULL,snapshot_millis=CAST(unixepoch('subsec')*1000 AS INTEGER) WHERE id=?", [id.0])?;
        }
    }
    Ok(Submission {
        id: r.id,
        generation: r.generation + i64::from(!r.sealed),
        sealed: r.sealed,
    })
}

/// Every batch mutation uses the stored product membership, including after restart.
pub(crate) fn group(db: &Connection, id: RequestId) -> Result<Vec<RequestId>> {
    let mut statement = db.prepare_cached(
        "SELECT request FROM request_batches
        WHERE batch=(SELECT batch FROM request_batches WHERE request=?1)
        UNION SELECT ?1 ORDER BY 1",
    )?;
    Ok(statement
        .query_map([id.0], |row| Ok(RequestId(row.get(0)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

fn append_bindings<'a>(
    tx: &rusqlite::Transaction<'_>,
    submission: Submission,
    count: usize,
    mut bind: impl FnMut(usize, &RequestInfo) -> Result<Binding<'a>>,
) -> Result<()> {
    let requests = group(tx, submission.id)?;
    let leader = requests[0];
    let mut added = Vec::new();
    for id in requests {
        let r = info(tx, id)?;
        ensure!(
            !r.sealed
                && r.generation == submission.generation
                && r.control != "canceled"
                && r.resolution_error.is_none(),
            "Scope resolution was superseded"
        );
        for index in 0..count {
            let item = bind(index, &r)?;
            ensure!(
                r.scope.admits(item.recording),
                "Track falls outside the explicit selection"
            );
            if id == leader
                && item.job.is_some()
                && !tx
                    .prepare_cached("SELECT 1 FROM members WHERE request=? AND recording=?")?
                    .exists(params![id.0, item.recording])?
            {
                added.push(item.recording);
            }
            let changed=tx.prepare_cached("INSERT INTO members(request,recording,job,binding_state,binding_detail) VALUES(?,?,?,?,?)
                ON CONFLICT(request,recording) DO UPDATE SET recording=excluded.recording
                WHERE members.job IS excluded.job AND members.binding_state IS excluded.binding_state
                  AND members.binding_detail IS excluded.binding_detail")?
                .execute(params![r.id.0,item.recording,item.job,item.state,item.detail])?;
            ensure!(
                changed == 1,
                "Conflicting track observations in one snapshot"
            );
        }
    }
    // A track counts as reused when every product of the workload was
    // already committed for its binding before this request computed it.
    // Unsealed members supply no execution demand, so nothing here ran.
    let mut reused = 0_i64;
    {
        let mut complete = tx.prepare_cached(
            "SELECT NOT EXISTS(SELECT 1 FROM members m JOIN requests r ON r.id=m.request
                LEFT JOIN artifacts a ON a.job=m.job AND a.product=r.product
                WHERE m.recording=?2 AND a.id IS NULL AND m.request IN (
                    SELECT request FROM request_batches WHERE batch=?1 UNION SELECT ?1))",
        )?;
        for recording in added {
            if complete.query_row(params![leader.0, recording], |r| r.get::<_, bool>(0))? {
                reused += 1;
            }
        }
    }
    if reused > 0 {
        tx.execute(
            "INSERT INTO request_reuse VALUES(?1,?2)
                ON CONFLICT(request) DO UPDATE SET tracks=tracks+excluded.tracks",
            params![leader.0, reused],
        )?;
    }
    Ok(())
}

impl Coordinator {
    pub fn workload_requests(&self, id: RequestId) -> Result<Vec<RequestId>> {
        group(&self.inner().db(), id)
    }

    pub fn request(&self, id: RequestId) -> Result<RequestInfo> {
        info(&self.inner().db(), id)
    }
    pub fn requests(&self, after: Option<RequestId>, limit: usize) -> Result<Vec<RequestInfo>> {
        list(&self.inner().db(), after, limit)
    }
    /// One outstanding scope for the desktop resolver. Preference changes
    /// affect admission without moving or dropping any earlier request.
    pub fn pending_scope(
        &self,
        catalog: [u8; 16],
        preferred_only: bool,
        excluded: Option<RequestId>,
    ) -> Result<Option<RequestInfo>> {
        let db = self.inner().db();
        Ok(db.query_row(&format!("SELECT {COLUMNS} FROM requests WHERE catalog=?1 AND (NOT sealed OR EXISTS(SELECT 1 FROM request_retries WHERE request=requests.id))
            AND NOT EXISTS(SELECT 1 FROM request_batches WHERE request=requests.id AND batch<>request)
            AND id IS NOT ?3
            AND (NOT ?2 OR id=(SELECT next_request FROM execution_policy)) AND control='active' AND resolution_error IS NULL
            ORDER BY id IS (SELECT next_request FROM execution_policy) DESC,id LIMIT 1"),
            params![catalog,preferred_only,excluded.map(|id|id.0)], from_row).optional()?)
    }

    pub fn label_request(&self, id: RequestId, label: &str) -> Result<()> {
        let label = &label[..label.floor_char_boundary(label.len().min(1024))];
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        for member in group(&tx, id)? {
            tx.execute(
                "INSERT OR IGNORE INTO request_labels VALUES(?,?)",
                params![member.0, label],
            )?;
        }
        tx.commit()?;
        self.inner().notify();
        Ok(())
    }

    /// Start a fresh resolution generation or return the sealed request. A new
    /// resolver for the same unsealed token fences an older catalog snapshot.
    pub fn begin_scope(
        &self,
        token: &str,
        catalog: [u8; 16],
        scope: Scope,
        output: Output,
    ) -> Result<Submission> {
        self.begin_products(token, catalog, scope, &[output], false)
    }

    pub fn begin_all(&self, token: &str, catalog: [u8; 16], scope: Scope) -> Result<Submission> {
        ensure!(
            !matches!(scope, Scope::Region { .. }),
            "Analyze All requires whole tracks"
        );
        self.begin_products(token, catalog, scope, &crate::TRACK_PRODUCTS, false)
    }

    /// Repeated track activations before an observer refresh reuse pending intent.
    pub fn admit_preparation(
        &self,
        token: &str,
        catalog: [u8; 16],
        scope: Scope,
        output: Option<Output>,
    ) -> Result<Submission> {
        ensure!(
            !matches!(scope, Scope::Region { .. }),
            "Preparation requires whole tracks"
        );
        self.begin_products(
            token,
            catalog,
            scope,
            output
                .as_ref()
                .map_or(&crate::TRACK_PRODUCTS[..], std::slice::from_ref),
            true,
        )
    }

    fn begin_products(
        &self,
        token: &str,
        catalog: [u8; 16],
        mut scope: Scope,
        products: &[Output],
        coalesce: bool,
    ) -> Result<Submission> {
        ensure!(
            !token.is_empty() && token.len() <= 1024,
            "Invalid request token"
        );
        scope.normalize()?;
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let stored = serde_json::to_string(&scope)?;
        if coalesce
            && !matches!(scope, Scope::Track(_))
            && let Some(id) = unfinished_scope(&tx, catalog, &stored, products)?
        {
            let info = info(&tx, id)?;
            return Ok(Submission {
                id,
                generation: info.generation,
                sealed: info.sealed,
            });
        }
        if coalesce && let Scope::Track(track) = &scope {
            let pending = tx
                .query_row(
                    "SELECT t.request FROM track_requests t JOIN requests r ON r.id=t.request
                WHERE t.catalog=?1 AND t.recording=?2 AND t.rank<=2 AND r.scope=?5 AND (?4 OR t.product=?3)
                  AND ?4 = EXISTS(SELECT 1 FROM request_batches b WHERE b.request=t.request)
                ORDER BY t.rank,t.request DESC LIMIT 1",
                    params![catalog, track, products[0] as i64, products.len() > 1,stored],
                    |r| Ok(RequestId(r.get(0)?)),
                )
                .optional()?;
            if let Some(id) = pending {
                let info = info(&tx, id)?;
                return Ok(Submission {
                    id: info.batch.unwrap_or(id),
                    generation: info.generation,
                    sealed: info.sealed,
                });
            }
        }
        let existing = tx
            .query_row(
                "SELECT id FROM requests WHERE token=? AND catalog=?",
                params![token, catalog],
                |r| Ok(RequestId(r.get(0)?)),
            )
            .optional()?;
        let submission = if let Some(id) = existing {
            let r = info(&tx, id)?;
            ensure!(
                r.scope == scope
                    && match r.batch {
                        Some(batch) => products.len() > 1 && batch == id,
                        None => products == [r.output],
                    },
                "Request token already names a different scope or output"
            );
            restart(&tx, &r)?
        } else {
            let mut first = None;
            for &output in products {
                let id = store::next_request_id(&tx)?;
                let batch = *first.get_or_insert(id);
                let key = if batch == id {
                    token.to_owned()
                } else {
                    format!("batch-{batch}-product-{id}")
                };
                tx.execute("INSERT INTO requests(id,token,catalog,product,scope,sealed,generation) VALUES(?,?,?,?,?,0,1)",
                    params![id,key,catalog,output as i64,stored])?;
                if products.len() > 1 {
                    tx.execute("INSERT INTO request_batches VALUES(?,?)", [id, batch])?;
                }
                crate::observation::declare_tracks(&tx, catalog, RequestId(id), &scope)?;
            }
            Submission {
                id: RequestId(first.expect("Nonempty product plan")),
                generation: 1,
                sealed: false,
            }
        };
        tx.commit()?;
        self.inner().notify();
        Ok(submission)
    }

    pub fn restart_resolution(&self, info: &RequestInfo) -> Result<Submission> {
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let current = self::info(&tx, info.batch.unwrap_or(info.id))?;
        ensure!(
            current.generation == info.generation && current.control == "active",
            "Scope resolution was superseded"
        );
        let s = restart(&tx, &current)?;
        tx.commit()?;
        self.inner().notify();
        Ok(s)
    }

    /// Keep a failed scope lookup visible without sealing its partial membership.
    pub fn resolution_error(&self, submission: Submission, detail: &str) -> Result<()> {
        ensure!(
            !detail.is_empty() && detail.len() <= 4096,
            "Invalid resolver diagnostic"
        );
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        for id in group(&tx, submission.id)? {
            ensure!(
                tx.execute(
                    "UPDATE requests SET resolution_error=? WHERE id=? AND generation=? AND
                (sealed=0 OR EXISTS(SELECT 1 FROM request_retries WHERE request=requests.id))",
                    params![detail, id.0, submission.generation]
                )? == 1,
                "Scope resolution was superseded"
            );
        }
        retire_priority(&tx)?;
        tx.commit()?;
        self.inner().notify();
        Ok(())
    }

    pub fn append_page(&self, submission: Submission, members: &[ResolvedMember]) -> Result<()> {
        ensure!(
            members.len() <= MEMBER_PAGE,
            "Membership page exceeds the page limit"
        );
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        append_bindings(&tx, submission, members.len(), |index, r| {
            members[index].binding(&tx, r.output, r, self.inner().membership.as_ref())
        })?;
        tx.commit()?;
        self.inner().notify();
        Ok(())
    }

    /// Acquire retention pins for fully committed whole-track products in the
    /// same transaction that verifies them. A catalog observation cannot mint
    /// a target, add a source location or create a missing job.
    pub fn append_retained(
        &self,
        submission: Submission,
        observations: &[(i64, crate::CatalogPreview)],
        alive: &dyn Fn() -> bool,
    ) -> Result<Vec<i64>> {
        ensure!(
            observations.len() <= MEMBER_PAGE,
            "Retained page exceeds the page limit"
        );
        let mut reused = Vec::new();
        // The resolver can consult this coordinator while checking cancellation
        // or yielding to playback. Call it outside the writer lock.
        for chunk in observations.chunks(4) {
            ensure!(alive(), "Analysis resolution interrupted");
            reused.extend(self.retain_committed(submission, chunk)?);
        }
        Ok(reused)
    }

    fn retain_committed(
        &self,
        submission: Submission,
        observations: &[(i64, crate::CatalogPreview)],
    ) -> Result<Vec<i64>> {
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let request = info(&tx, submission.id)?;
        ensure!(
            !matches!(request.scope, Scope::Region { .. } | Scope::BoundMembers)
                && request.output != Output::RegionalStems,
            "Expected whole-track products"
        );
        let products = group(&tx, submission.id)?
            .into_iter()
            .map(|id| info(&tx, id).map(|r| r.output))
            .collect::<Result<Vec<_>>>()?;
        let mut manifests = crate::previews::CatalogManifests::new(&tx)?;
        let mut ready = Vec::new();
        for (recording, observation) in observations {
            if !self.inner().membership.contains(crate::TrackKey {
                catalog: request.catalog,
                track: *recording,
            })? {
                continue;
            }
            let Some(spec) = manifests.resolve(observation)? else {
                continue;
            };
            let mut jobs = Vec::new();
            for &product in &products {
                let recipe = store::recipe_key(&spec, product)?;
                let id = tx.prepare_cached("SELECT id FROM jobs WHERE key=? AND NOT obsolete AND computation IS NOT NULL")?
                    .query_row([recipe], |r|r.get(0)).optional()?;
                let Some(job) = id else { break };
                // The publisher validated the typed payload before hashing it.
                match store::payload(&tx, job, product) {
                    Ok(Some(_)) => jobs.push((product, job)),
                    Ok(None) => break,
                    Err(error) if error.is::<store::ChecksumFailure>() => break,
                    Err(error) => return Err(error),
                }
            }
            if jobs.len() == products.len() {
                ready.push((*recording, jobs));
            }
        }
        drop(manifests);
        if ready.is_empty() {
            tx.commit()?;
            return Ok(Vec::new());
        }
        append_bindings(&tx, submission, ready.len(), |index, r| {
            let output = r.output;
            let (recording, jobs) = &ready[index];
            let job = jobs
                .iter()
                .find(|(p, _)| *p == output)
                .context("Workload products changed")?
                .1;
            Ok(Binding {
                recording: *recording,
                job: Some(job),
                state: None,
                detail: None,
            })
        })?;
        tx.commit()?;
        self.inner().notify();
        Ok(ready.into_iter().map(|(recording, _)| recording).collect())
    }

    /// Report the size of a scope's catalog snapshot before its pages arrive,
    /// so observers can distinguish source binding from analysis.
    pub fn note_discovered(&self, submission: Submission, tracks: u64) -> Result<()> {
        let db = self.inner().db();
        let leader = {
            let ids = group(&db, submission.id)?;
            let r = info(&db, ids[0])?;
            ensure!(
                !r.sealed && r.generation == submission.generation,
                "Scope resolution was superseded"
            );
            ids[0]
        };
        self.inner()
            .discovered
            .lock()
            .unwrap()
            .insert(leader.0, (submission.generation, tracks));
        self.inner().notify();
        Ok(())
    }

    pub fn seal(&self, submission: Submission) -> Result<()> {
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        for id in group(&tx, submission.id)? {
            let r = info(&tx, id)?;
            ensure!(
                r.generation == submission.generation
                    && r.control != "canceled"
                    && r.resolution_error.is_none(),
                "Scope resolution was superseded"
            );
            if !r.sealed {
                if let Some(tracks) = r.scope.explicit_tracks() {
                    let count: i64 = tx.query_row(
                        "SELECT count(*) FROM members WHERE request=?",
                        [r.id.0],
                        |row| row.get(0),
                    )?;
                    ensure!(
                        count == tracks.len() as i64,
                        "Explicit selection has unresolved membership"
                    );
                }
                tx.execute("UPDATE requests SET sealed=1 WHERE id=?", [r.id.0])?;
            }
            self.inner().discovered.lock().unwrap().remove(&id.0);
        }
        retire_priority(&tx)?;
        tx.commit()?;
        self.inner().notify();
        Ok(())
    }

    /// Refresh unresolved members and replace an obsolete binding on explicit retry.
    /// The catalog adapter rechecks the recording identity and chapter binding.
    pub fn reconcile_page(
        &self,
        id: RequestId,
        catalog: [u8; 16],
        members: &[ResolvedMember],
    ) -> Result<()> {
        self.reconcile(id, catalog, members, None)
    }

    pub fn reconcile_if_current(
        &self,
        id: RequestId,
        catalog: [u8; 16],
        members: &[ResolvedMember],
        generation: i64,
    ) -> Result<()> {
        self.reconcile(id, catalog, members, Some(generation))
    }

    fn reconcile(
        &self,
        id: RequestId,
        catalog: [u8; 16],
        members: &[ResolvedMember],
        generation: Option<i64>,
    ) -> Result<()> {
        ensure!(
            members.len() <= MEMBER_PAGE,
            "Reconciliation page exceeds the page limit"
        );
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let r = info(&tx, id)?;
        ensure!(
            r.sealed && r.catalog == catalog && generation.is_none_or(|g| g == r.generation),
            "Request belongs to another catalog, is unsealed, or was superseded"
        );
        for member in members {
            // Read eligibility before registering a newly observed path. A bind
            // can requeue the very unavailable job we are trying to reconcile.
            let recording = match member {
                ResolvedMember::Bound(m) => m.recording,
                ResolvedMember::Failed { recording, .. }
                | ResolvedMember::Unavailable { recording, .. }
                | ResolvedMember::Outdated { recording, .. } => *recording,
            };
            let eligible: bool = tx.query_row(
                "SELECT needs_reconciliation FROM member_status WHERE request=? AND recording=?",
                params![id.0,recording], |row| row.get(0)
            ).optional()?.context("Track is outside sealed membership")?;
            if !eligible {
                continue;
            }
            let item = member.binding(&tx, r.output, &r, self.inner().membership.as_ref())?;
            tx.execute("UPDATE members SET job=?,binding_state=?,binding_detail=? WHERE request=? AND recording=?",
                params![item.job,item.state,item.detail,id.0,recording])?;
        }
        store::reclaim(&tx, self.inner().limits.cache_bytes)?;
        tx.commit()?;
        self.inner().update_interest(&db)
    }
}

/// Release a settled scheduling preference within the same writer transaction.
pub(crate) fn retire_priority(db: &Connection) -> Result<()> {
    db.prepare_cached(
        "UPDATE execution_policy SET next_request=NULL
        WHERE next_request IS NOT NULL AND NOT EXISTS (
            SELECT 1 FROM requests r WHERE r.id=next_request AND r.control<>'canceled'
            AND r.resolution_error IS NULL AND (NOT r.sealed
                OR EXISTS(SELECT 1 FROM request_retries t WHERE t.request=r.id)
                OR EXISTS(SELECT 1 FROM request_progress p WHERE p.request IN
                    (SELECT request FROM request_batches WHERE batch=r.id UNION SELECT r.id)
                    AND p.rank IN (0,1,2) AND p.members>0)))",
    )?
    .execute([])?;
    Ok(())
}

/// The newest unfinished workload for exactly this scope and product plan.
/// Repeating Analyze Library or Analyze CD while it is still underway
/// returns that workload instead of binding the same scope again.
fn unfinished_scope(
    tx: &rusqlite::Transaction<'_>,
    catalog: [u8; 16],
    scope: &str,
    products: &[Output],
) -> Result<Option<RequestId>> {
    let batch = products.len() > 1;
    Ok(tx
        .query_row(
            "SELECT r.id FROM requests r
            WHERE r.catalog=?1 AND r.scope=?2 AND r.control<>'canceled' AND r.resolution_error IS NULL
              AND (CASE WHEN ?3 THEN EXISTS(SELECT 1 FROM request_batches b WHERE b.request=r.id AND b.batch=r.id)
                   ELSE r.product=?4 AND NOT EXISTS(SELECT 1 FROM request_batches b WHERE b.request=r.id) END)
              AND (NOT r.sealed OR EXISTS(SELECT 1 FROM request_retries t WHERE t.request=r.id)
                   OR r.id IN (SELECT leader FROM pending_workloads))
            ORDER BY r.id DESC LIMIT 1",
            params![catalog, scope, batch, products[0] as i64],
            |r| Ok(RequestId(r.get(0)?)),
        )
        .optional()?)
}

pub(crate) fn list(
    db: &Connection,
    after: Option<RequestId>,
    limit: usize,
) -> Result<Vec<RequestInfo>> {
    ensure!(
        (1..=MEMBER_PAGE).contains(&limit),
        "Invalid request page size"
    );
    let mut stmt = db.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM requests WHERE id>? ORDER BY id LIMIT ?"
    ))?;
    Ok(stmt
        .query_map(params![after.map_or(0, |v| v.0), limit as i64], from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}
