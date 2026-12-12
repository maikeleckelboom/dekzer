use crate::{
    ENGINES, Engine, Inner, Output,
    pcm::Cursor,
    store,
    target::{Spec, decode_path},
};
use anyhow::{Result, ensure};
use media_core::{AudioReader, MediaSource, VerifiedSource};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, io, rc::Rc, sync::atomic::Ordering, time::Duration};

pub(crate) struct Job {
    pub id: i64,
    attempt: i64,
    pub spec: Spec,
}
struct Batch {
    engine: &'static Engine,
    jobs: Vec<Job>,
    generation: u64,
}
#[derive(Debug)]
struct Outdated;
impl std::fmt::Display for Outdated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The source no longer matches the verified request")
    }
}
impl std::error::Error for Outdated {}

#[derive(Debug)]
struct StorageDenied {
    job: i64,
    bytes: i64,
    reason: &'static str,
}

impl std::fmt::Display for StorageDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason)
    }
}
impl std::error::Error for StorageDenied {}

pub(crate) fn storage_blocked(db: &Connection) -> Result<bool> {
    Ok(db
        .prepare_cached(
            "SELECT 1 FROM storage_denials d
        WHERE EXISTS(SELECT 1 FROM needed WHERE job=d.job) LIMIT 1",
        )?
        .exists([])?)
}

type Candidate = (i64, [u8; 32], String);

// A canceled or paused request can leave many jobs queued without active
// demand. Release the database between pages and reconsider foreground work.
fn explicit_page(db: &Connection, after: &mut i64) -> Result<Option<Candidate>> {
    let mut statement = db.prepare(
        "SELECT j.id,j.source,j.engine,EXISTS(SELECT 1 FROM runnable r WHERE r.job=j.id)
         FROM jobs j WHERE j.state='queued' AND j.id>? AND NOT EXISTS(SELECT 1 FROM jobs busy
             WHERE busy.source=j.source AND busy.engine=j.engine AND busy.state='running') ORDER BY j.id LIMIT 128",
    )?;
    let mut rows = statement.query([*after])?;
    while let Some(row) = rows.next()? {
        *after = row.get(0)?;
        if row.get::<_, bool>(3)? {
            return Ok(Some((*after, row.get(1)?, row.get(2)?)));
        }
    }
    Ok(None)
}

fn claim(inner: &Inner, shorter_than: Option<u64>, lane: usize) -> Result<Option<Batch>> {
    let _admission = crate::timing::start(crate::timing::Stage::Admission);
    let mut after = 0;
    loop {
        if inner.stop.load(Ordering::Acquire)
            || inner.disk.cooling()
            || inner.yields_lane(lane)
            || !inner.admits_lane(lane)
        {
            return Ok(None);
        }
        let mut db = inner.db();
        let tx = db.transaction()?;
        if inner.paused.load(Ordering::Acquire) == 1 {
            // Complete suspension bypasses claim-time membership checks.
            // Revoke detached view owners without visiting the library queue.
            let removed = tx.execute(
                "DELETE FROM leases WHERE catalog IS NOT NULL AND NOT analysis_registered(catalog,track)",
                [],
            )?;
            tx.commit()?;
            if removed != 0 {
                inner.update_interest(&db)?;
            }
            return Ok(None);
        }
        // A failed exact reservation parks discretionary admission until it fits,
        // its owners withdraw, or the listener changes the limit. Foreground
        // leases retain their independent path through the publication check.
        let blocked = if storage_blocked(&tx)? {
            let budget = inner.storage_bytes.load(Ordering::Acquire) as i64;
            let smallest: i64 = tx.query_row(
                "SELECT min(d.bytes) FROM storage_denials d
                WHERE EXISTS(SELECT 1 FROM needed WHERE job=d.job)",
                [],
                |r| r.get(0),
            )?;
            let headroom = inner.disk.headroom(inner, smallest as u64);
            if headroom < smallest as u64 {
                return Ok(None);
            }
            make_room(inner, &tx, smallest)?;
            let changed = tx.prepare_cached("UPDATE jobs SET state='queued',detail=NULL
                WHERE id IN (SELECT job FROM storage_denials WHERE bytes <= min(?2, ?1-(SELECT bytes FROM usage)))")?
                .execute([budget, headroom.min(i64::MAX as u64) as i64])?;
            if changed > 0 {
                tx.commit()?;
                inner.notify();
                continue;
            }
            true
        } else {
            false
        };
        let first = tx.query_row(
            "SELECT j.id,j.source,j.engine FROM visible_runnable r CROSS JOIN jobs j ON j.id=r.job
             WHERE j.state='queued'
             AND (j.engine<>'music' OR NOT EXISTS(SELECT 1 FROM jobs busy
                  WHERE busy.engine='music' AND busy.source=j.source AND busy.state='running'))
             AND (?1 IS NULL OR (CASE WHEN j.engine='music' THEN json_extract(j.spec,'$.stream.frames')
                   ELSE json_extract(j.spec,'$.end')-json_extract(j.spec,'$.first') END) < ?1)
             ORDER BY json_extract(j.spec,'$.end')-json_extract(j.spec,'$.first'),j.id LIMIT 1",
            [shorter_than.map(|n| n as i64)],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
        ).optional()?;
        let visible = first.is_some();
        if !visible && blocked {
            tx.commit()?;
            return Ok(None);
        }
        let paused = inner.paused.load(Ordering::Acquire) != 0;
        // Three preferred admissions leave a turn for the oldest ordinary work.
        let priority = if first.is_none()
            && !paused
            && after == 0
            && inner.priority_turns.load(Ordering::Relaxed) < 3
        {
            tx.query_row("SELECT j.id,j.source,j.engine FROM preferred_runnable p
                JOIN jobs j ON j.id=p.job WHERE j.state='queued'
                AND NOT EXISTS(SELECT 1 FROM jobs busy WHERE busy.source=j.source AND busy.engine=j.engine AND busy.state='running')
                ORDER BY j.id LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?
        } else {
            None
        };
        let candidate = if let Some(first) = first {
            first
        } else if let Some(priority) = priority {
            inner.priority_turns.fetch_add(1, Ordering::Relaxed);
            priority
        } else if shorter_than.is_some() || paused {
            return Ok(None);
        } else {
            let previous = after;
            match explicit_page(&tx, &mut after)? {
                Some(first) => {
                    inner.priority_turns.store(0, Ordering::Relaxed);
                    first
                }
                None if after > previous => continue,
                None => return Ok(None),
            }
        };
        // Check before starting a decoder even on a fresh profile with no denial.
        if inner.disk.headroom(inner, 1) == 0 {
            return Ok(None);
        }
        return Ok(Some(claim_batch(
            inner,
            tx,
            candidate,
            visible,
            shorter_than.is_some() || paused,
        )?));
    }
}

fn claim_batch(
    inner: &Inner,
    tx: rusqlite::Transaction<'_>,
    (id, source, engine): Candidate,
    visible: bool,
    nested: bool,
) -> Result<Batch> {
    let engine = ENGINES
        .iter()
        .find(|e| e.name == engine)
        .ok_or_else(|| anyhow::anyhow!("Unregistered engine {engine}"))?;
    let limit = if engine.pcm != crate::PcmAccess::SharedIntervals || nested {
        1
    } else {
        inner.limits.chapter_window
    };
    let mut jobs = Vec::new();
    {
        let mut stmt=tx.prepare("SELECT j.id,j.attempt,j.spec,j.producer FROM jobs j WHERE j.source=?1 AND j.engine=?2 AND j.state='queued' AND EXISTS(SELECT 1 FROM runnable n WHERE n.job=j.id)
            AND (NOT ?5 OR json_extract(j.spec,'$.first')>= (SELECT json_extract(spec,'$.first') FROM jobs WHERE id=?3))
            ORDER BY (j.id=?3) DESC,j.id LIMIT ?4")?;
        let mut rows = stmt.query(params![source, engine.name, id, limit as i64, visible])?;
        while let Some(row) = rows.next()? {
            jobs.push((
                Job {
                    id: row.get(0)?,
                    attempt: row.get::<_, i64>(1)? + 1,
                    spec: serde_json::from_str(&row.get::<_, String>(2)?)?,
                },
                row.get::<_, String>(3)?,
            ));
        }
    }
    let mut admitted = Vec::with_capacity(jobs.len());
    let current_producer = engine.producer();
    for (job, producer) in jobs {
        crate::admission::withdraw(&tx, Some(job.id))?;
        if !tx
            .prepare_cached("SELECT 1 FROM runnable WHERE job=?")?
            .exists([job.id])?
        {
            continue;
        }
        if producer != current_producer {
            tx.execute(
                "UPDATE jobs SET state='outdated',detail='Engine revision changed' WHERE id=?",
                [job.id],
            )?;
            continue;
        }
        // Freeze committed prerequisite provenance before this attempt can execute.
        if let Err(error) = store::bind_computation(&tx, job.id) {
            tx.execute(
                "UPDATE jobs SET state='failed',detail=? WHERE id=?",
                params![format!("{error:#}"), job.id],
            )?;
            continue;
        }
        tx.execute("UPDATE jobs SET state='running',attempt=?,completed=0,total=NULL,detail=NULL WHERE id=?",params![job.attempt,job.id])?;
        admitted.push(job);
    }
    tx.commit()?;
    Ok(Batch {
        engine,
        jobs: admitted,
        generation: inner.generation.load(Ordering::Acquire),
    })
}

pub(crate) fn run(inner: &Inner, lane: usize) -> Result<()> {
    crate::resources::platform::background();
    // Bridge adjacent chapter batches only while this lane is doing PCM work.
    // Media Core reopens each locator and owns the strong lease reuse policy.
    let pin = RefCell::new(None);
    loop {
        let seq = inner.sequence();
        if inner.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        if inner.pressure.load(Ordering::Acquire) {
            inner.suspend_music()?;
            pin.borrow_mut().take();
            inner.wait(seq, Duration::from_secs(60));
            continue;
        }
        inner.refresh_budget(None);
        let next = match claim(inner, None, lane) {
            Err(e) if crate::storage::disk_full(&e) => {
                inner.disk.write_failed(inner);
                None
            }
            other => other?,
        };
        let Some(batch) = next else {
            pin.borrow_mut().take();
            // At zero capacity no running attempt remains to sample memory.
            // One existing worker rechecks and wakes the others on recovery.
            let suspended = lane == 0 && !inner.admits_lane(0);
            inner.wait(seq, Duration::from_secs(if suspended { 2 } else { 60 }));
            continue;
        };
        if batch.engine.pcm == crate::PcmAccess::None {
            pin.borrow_mut().take();
        }
        drive(inner, batch, true, lane, &pin)?;
    }
}

fn drive(
    inner: &Inner,
    batch: Batch,
    may_yield: bool,
    lane: usize,
    pin: &RefCell<Option<Rc<VerifiedSource>>>,
) -> Result<()> {
    inner.notify();
    if batch.jobs.is_empty() {
        return Ok(());
    }
    let music_source = (batch.engine.id == crate::EngineId::Music)
        .then(|| batch.jobs[0].spec.source_key())
        .transpose()?;
    let observed = std::cell::Cell::new(batch.generation);
    let wanted = std::cell::Cell::new(true);
    let participating = RefCell::new(batch.jobs.iter().map(|job| job.id).collect::<Vec<_>>());
    let active_source = RefCell::new(None::<std::path::PathBuf>);
    let checked = std::cell::Cell::new(std::time::Instant::now());
    let current = || {
        let check_catalog = checked.get().elapsed() >= Duration::from_millis(250);
        if check_catalog {
            inner.refresh_budget(None);
        }
        if !inner.admits_lane(lane) {
            // A smaller budget returns unfinished work to the durable queue.
            wanted.set(false);
        }
        if !wanted.get() || inner.stop.load(Ordering::Acquire) {
            return false;
        }
        let epoch = inner.generation.load(Ordering::Acquire);
        if epoch != observed.get() || check_catalog {
            let mut db = inner.db();
            if check_catalog {
                let result = (|| -> Result<()> {
                    if let Some(path) = active_source.borrow().as_ref() {
                        ensure!(
                            inner.membership.includes_source(path)?,
                            "Analysis source was detached"
                        );
                    }
                    let tx = db.transaction()?;
                    for job in &batch.jobs {
                        crate::admission::withdraw(&tx, Some(job.id))?;
                    }
                    tx.commit()?;
                    Ok(())
                })();
                checked.set(std::time::Instant::now());
                if result.is_err() {
                    wanted.set(false);
                    return false;
                }
            }
            let mut active = participating.borrow_mut();
            active.clear();
            active.extend(
                batch
                    .jobs
                    .iter()
                    .filter(|job| permitted(&db, job).unwrap_or(false))
                    .map(|job| job.id),
            );
            // A chapter change can transfer a physical pass in flight.
            // Finish extracting only while a verified sibling is waiting.
            // The old interval still needs its own permission to publish.
            let transfer = active.is_empty()
                && music_source.is_some_and(|source| {
                    db.prepare_cached(
                        "SELECT 1 FROM visible_runnable v CROSS JOIN jobs j ON v.job=j.id
                  WHERE j.engine='music' AND j.source=? AND j.state='queued'",
                    )
                    .and_then(|mut q| q.exists([source]))
                    .unwrap_or(false)
                });
            wanted.set(!active.is_empty() || transfer);
            observed.set(epoch);
        }
        wanted.get()
    };
    let alive = || {
        while current() && inner.yields_lane(lane) {
            let seq = inner.sequence();
            if inner.yields_lane(lane) && current() {
                inner.wait(seq, Duration::from_secs(1));
            }
        }
        current()
    };
    let execution = Execution {
        pin,
        active_source: &active_source,
        participating: &participating,
        wanted: &wanted,
        inner,
        engine: batch.engine,
        alive: &alive,
        may_yield,
        lane,
    };
    let result = batch.engine.execute(&execution, &batch.jobs);
    let denied = result
        .as_ref()
        .err()
        .and_then(|e| e.downcast_ref::<StorageDenied>());
    let disk_full = result.as_ref().is_err_and(crate::storage::disk_full);
    if disk_full {
        inner.disk.write_failed(inner);
    }
    let (state, message) = if disk_full || !current() {
        ("queued", None)
    } else if let Err(e) = &result {
        let state = if e.is::<Outdated>() {
            "outdated"
        } else if e.downcast_ref::<io::Error>().is_some_and(|e| {
            matches!(
                e.kind(),
                io::ErrorKind::NotFound
                    | io::ErrorKind::PermissionDenied
                    | io::ErrorKind::WouldBlock
                    | io::ErrorKind::ResourceBusy
            )
        }) {
            "unavailable"
        } else {
            "failed"
        };
        (state, Some(format!("{e:#}")))
    } else {
        ("queued", None)
    };
    // A competing writer can consume the reserve after admission. Keep the
    // admitted attempts until their cleanup commits, including after SQLITE_FULL.
    let settle = || -> Result<()> {
        let mut db = inner.db();
        let tx = db.transaction()?;
        for job in &batch.jobs {
            let collateral = denied.is_some_and(|d| d.job != job.id);
            let state = if collateral { "queued" } else { state };
            let detail = if collateral { None } else { message.as_deref() };
            let changed = tx.execute(
            "UPDATE jobs SET state=?1, detail=?2 WHERE id=?3 AND attempt=?4 AND state='running'",
            params![state, detail, job.id, job.attempt],
        )?;
            if changed != 0
                && state == "failed"
                && let Some(d) = denied
            {
                tx.execute(
                    "INSERT OR REPLACE INTO storage_denials VALUES(?,?)",
                    [job.id, d.bytes],
                )?;
            }
        }
        for job in &batch.jobs {
            tx.execute("INSERT OR IGNORE INTO dirty VALUES(?)", [job.id])?;
        }
        store::reclaim(&tx, inner.limits.cache_bytes)?;
        crate::requests::retire_priority(&tx)?;
        tx.commit()?;
        Ok(())
    };
    loop {
        match settle() {
            Err(e) if crate::storage::disk_full(&e) => {
                inner.disk.write_failed(inner);
                inner.disk.wait_after_failure(inner);
                if inner.stop.load(Ordering::Acquire) {
                    // Store recovery requeues unfinished attempts at next open.
                    return Ok(());
                }
            }
            other => {
                other?;
                break;
            }
        }
    }
    // Also retire nested work served while another decoder was parked.
    if let Some(key) = music_source {
        inner.retire_music(&inner.db(), key)?;
    }
    inner.notify();
    Ok(())
}

fn open(
    inner: &Inner,
    spec: &Spec,
    active_source: &RefCell<Option<std::path::PathBuf>>,
    alive: &dyn Fn() -> bool,
) -> Result<(VerifiedSource, AudioReader, bool)> {
    // Visit known locations in bounded pages without keeping the database locked while opening or hashing.
    let key = spec.source_key()?;
    let mut after = Vec::new();
    let mut replaced = false;
    let mut last_error = None;
    loop {
        ensure!(alive(), "Analysis interrupted");
        let entry:Option<(Vec<u8>,[u8;32])>=inner.db().query_row("SELECT path,container FROM locations WHERE source=? AND path>? ORDER BY path LIMIT 1",params![key,after],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let Some((raw, container)) = entry else { break };
        let path = decode_path(raw.clone())?;
        after = raw;
        if !inner.membership.includes_source(&path)? {
            continue;
        }
        *active_source.borrow_mut() = Some(path.clone());
        let opened = {
            let _verification = crate::timing::start(crate::timing::Stage::Verify);
            VerifiedSource::open_while(&path, alive)
        };
        let verified = match opened {
            Ok(v) => v,
            Err(e) => {
                last_error = Some(e);
                continue;
            }
        };
        if verified.revision().as_bytes() != &container
            || verified.audio_revision().as_bytes() != &spec.stream.audio
            || verified.audio_revision().scheme() != spec.stream.scheme
        {
            replaced = true;
            continue;
        }
        let _opening = crate::timing::start(crate::timing::Stage::Open);
        let source = MediaSource::from_file_while(verified.reader()?, alive)?;
        let codec = source
            .streams()
            .find(|s| s.id == spec.stream.id)
            .and_then(|s| s.codec);
        let seek_exact = codec.is_some_and(|c| c.starts_with("pcm"))
            || (source.container() == "flac" && codec == Some("flac"));
        let mut reader = source.select_while(Some(spec.stream.id), alive)?;
        if reader.stream_id() != spec.stream.id
            || reader.sample_rate() != spec.stream.rate
            || reader.require_length_while(alive)? != spec.stream.frames
        {
            return Err(Outdated.into());
        }
        return Ok((verified, reader, seek_exact));
    }
    if replaced {
        return Err(Outdated.into());
    }
    Err(last_error
        .unwrap_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        .into())
}

fn wants(db: &Connection, job: i64, output: Output) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM needed WHERE job=? AND product=?)",
        params![job, output as i64],
        |r| r.get(0),
    )?)
}
fn permitted(db: &Connection, job: &Job) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE id=? AND attempt=? AND state='running' AND EXISTS(SELECT 1 FROM runnable WHERE job=jobs.id))",params![job.id,job.attempt],|r|r.get(0))?)
}
/// Evict only eligible results, and only if eviction could satisfy the reservation.
fn make_room(inner: &Inner, db: &rusqlite::Transaction<'_>, bytes: i64) -> Result<bool> {
    let budget = inner.storage_bytes.load(Ordering::Acquire) as i64;
    if budget == crate::UNLIMITED_STORAGE as i64 {
        return Ok(true);
    }
    let used = || db.query_row("SELECT bytes FROM usage", [], |r| r.get::<_, i64>(0));
    if bytes <= budget - used()? {
        return Ok(true);
    }
    store::reclaim(db, inner.limits.cache_bytes)?;
    let free = budget - used()?;
    if bytes <= free {
        return Ok(true);
    }
    let eligible: i64 =
        db.query_row("SELECT coalesce(sum(bytes),0) FROM reclaimable", [], |r| {
            r.get(0)
        })?;
    let deficit = bytes.saturating_sub(free);
    if deficit > eligible {
        return Ok(false);
    }
    store::reclaim(db, (eligible - deficit) as u64)?;
    Ok(bytes <= budget - used()?)
}

fn reserve(inner: &Inner, db: &rusqlite::Transaction<'_>, job: i64, bytes: usize) -> Result<()> {
    let bytes = i64::try_from(bytes)?;
    if bytes > 0 && inner.disk.headroom(inner, bytes as u64) < bytes as u64 {
        return Err(StorageDenied {
            job,
            bytes,
            reason: crate::DRIVE_SPACE_LOW,
        }
        .into());
    }
    if bytes > 0 && !make_room(inner, db, bytes)? {
        return Err(StorageDenied {
            job,
            bytes,
            reason: crate::STORAGE_EXHAUSTED,
        }
        .into());
    }
    Ok(())
}
/// Scoped authority for one admitted batch. The coordinator owns demand checks,
/// storage reservation, attempt fencing, source validation and atomic publication.
pub(crate) struct Execution<'a> {
    active_source: &'a RefCell<Option<std::path::PathBuf>>,
    participating: &'a RefCell<Vec<i64>>,
    wanted: &'a std::cell::Cell<bool>,
    pin: &'a RefCell<Option<Rc<VerifiedSource>>>,
    pub(crate) inner: &'a Inner,
    engine: &'a Engine,
    pub(crate) alive: &'a dyn Fn() -> bool,
    may_yield: bool,
    lane: usize,
}

/// Digest-verified database input, scoped to the job that requested it.
pub(crate) struct ArtifactInput {
    job: i64,
    bytes: Vec<u8>,
}

impl ArtifactInput {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl Execution<'_> {
    pub fn pcm(&self, spec: &Spec, first: u64) -> Result<(Rc<VerifiedSource>, Cursor)> {
        ensure!(
            self.engine.pcm != crate::PcmAccess::None,
            "Adapter did not declare PCM input"
        );
        let (source, reader, seek_exact) = open(self.inner, spec, self.active_source, self.alive)?;
        let _positioning = crate::timing::start(crate::timing::Stage::Open);
        let cursor = Cursor::new(&source, reader, seek_exact, first, self.alive)?;
        let source = Rc::new(source);
        *self.pin.borrow_mut() = Some(source.clone());
        Ok((source, cursor))
    }

    pub fn participates(&self, job: &Job) -> bool {
        self.participating.borrow().contains(&job.id)
    }

    pub fn wants(&self, job: &Job, product: Output) -> Result<bool> {
        wants(&self.inner.db(), job.id, product)
    }

    pub fn cached(&self, job: &Job, product: Output) -> Result<Option<ArtifactInput>> {
        ensure!(
            self.engine.outputs.contains(&product),
            "Unrelated cached output"
        );
        Ok(store::payload(&self.inner.db(), job.id, product)?
            .map(|bytes| ArtifactInput { job: job.id, bytes }))
    }

    pub fn dependency(&self, job: &Job, product: Output) -> Result<ArtifactInput> {
        ensure!(
            self.engine.dependencies.contains(&product),
            "Undeclared artifact dependency"
        );
        let bytes = store::dependency_payload(&self.inner.db(), job.id, product)?;
        Ok(ArtifactInput { job: job.id, bytes })
    }

    pub fn progress(&self, job: &Job, completed: u64, total: u64) -> Result<()> {
        self.inner.db().execute(
            "UPDATE jobs SET completed=?,total=? WHERE id=? AND attempt=?",
            params![
                i64::try_from(completed)?,
                i64::try_from(total)?,
                job.id,
                job.attempt
            ],
        )?;
        self.inner.notify();
        Ok(())
    }

    pub fn yield_shorter(&self, remaining_frames: u64) -> Result<()> {
        if self.may_yield
            && let Some(short) = claim(self.inner, Some(remaining_frames), self.lane)?
        {
            // Park the decoder and accumulators. Only one nested pass uses the lane.
            drive(self.inner, short, false, self.lane, &RefCell::new(None))?;
        }
        Ok(())
    }

    fn verify_input(&self, source: &VerifiedSource) -> Result<()> {
        if !self.inner.membership.includes_source(source.path())? {
            self.wanted.set(false);
            anyhow::bail!("Analysis source was detached");
        }
        source.revalidate_while(self.alive)?;
        Ok(())
    }

    pub fn checkpoint(
        &self,
        job: &Job,
        source: &VerifiedSource,
        bytes: usize,
        write: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        self.verify_input(source)?;
        let mut db = self.inner.db();
        let tx = db.transaction()?;
        crate::admission::withdraw(&tx, Some(job.id))?;
        if !permitted(&tx, job)? {
            tx.commit()?;
            anyhow::bail!("Checkpoint demand withdrawn");
        }
        reserve(self.inner, &tx, job.id, bytes)?;
        write(&tx)?;
        tx.commit()?;
        self.inner.notify();
        Ok(())
    }

    pub fn publish_from_source(
        &self,
        job: &Job,
        source: &VerifiedSource,
        products: Vec<(Output, Vec<u8>)>,
    ) -> Result<()> {
        self.publish(job, Some(source), products)
    }

    pub fn publish_from_artifact(
        &self,
        job: &Job,
        input: &ArtifactInput,
        products: Vec<(Output, Vec<u8>)>,
    ) -> Result<()> {
        ensure!(
            input.job == job.id,
            "Artifact input belongs to a different job"
        );
        self.publish(job, None, products)
    }

    fn publish(
        &self,
        job: &Job,
        source: Option<&VerifiedSource>,
        products: Vec<(Output, Vec<u8>)>,
    ) -> Result<()> {
        let _publication = crate::timing::start(crate::timing::Stage::Publish);
        ensure!((self.alive)(), "Analysis interrupted");
        for (product, data) in &products {
            ensure!(
                self.engine.outputs.contains(product),
                "Engine produced an undeclared output"
            );
            (self.engine.validate_payload)(&job.spec, *product, data)?;
        }
        if let Some(source) = source {
            self.verify_input(source)?;
        }
        let mut db = self.inner.db();
        let tx = db.transaction()?;
        crate::admission::withdraw(&tx, Some(job.id))?;
        if !permitted(&tx, job)? {
            tx.commit()?;
            return Ok(());
        }
        let mut wanted = Vec::new();
        for (product, data) in products {
            if wants(&tx, job.id, product)? {
                wanted.push((product, data));
            }
        }
        reserve(
            self.inner,
            &tx,
            job.id,
            wanted.iter().map(|(_, data)| data.len()).sum(),
        )?;
        for (product, data) in wanted {
            let digest: [u8; 32] = Sha256::digest(&data).into();
            tx.execute(
                "INSERT INTO artifacts(job,product,digest,data) VALUES(?,?,?,?)",
                params![job.id, product as i64, digest, data],
            )?;
        }
        tx.execute(
            "UPDATE jobs SET state=CASE WHEN EXISTS(SELECT 1 FROM needed WHERE job=jobs.id)
            THEN 'queued' ELSE 'ready' END WHERE id=? AND attempt=?",
            params![job.id, job.attempt],
        )?;
        crate::requests::retire_priority(&tx)?;
        tx.commit()?;
        self.inner.notify();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Coordinator, spectral_summary};

    #[test]
    fn unsupported_resources_reject_the_attempt_before_adapter_execution() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let coordinator = Coordinator::open(dir.path(), Default::default())?;
        for (cpu_lanes, model_bytes, gpu_bytes) in [(0, 0, 0), (2, 0, 0), (1, 1, 0), (1, 0, 1)] {
            let engine = Engine {
                cpu_lanes,
                model_bytes,
                gpu_bytes,
                run: |_, _| panic!("Unadmitted adapter executed"),
                ..spectral_summary::ENGINE
            };
            let execution = Execution {
                pin: &RefCell::new(None),
                active_source: &RefCell::new(None),
                participating: &RefCell::new(Vec::new()),
                wanted: &std::cell::Cell::new(true),
                inner: coordinator.inner(),
                engine: &engine,
                alive: &|| true,
                may_yield: false,
                lane: 0,
            };
            let err = engine.execute(&execution, &[]).unwrap_err();
            assert!(
                err.to_string()
                    .contains("Unsupported resource requirements")
            );
        }
        Ok(())
    }
}
