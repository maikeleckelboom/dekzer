use crate::{
    ENGINES, Inner, Output, Target,
    spectral::{self, Measurement},
    stems, store,
    target::{Spec, decode_path},
};
use anyhow::{Result, ensure};
use media_core::{AudioReader, MediaSource, VerifiedSource};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
    io,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

struct Job {
    id: i64,
    attempt: i64,
    spec: Spec,
    stems: bool,
}
struct Batch {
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

fn claim(inner: &Inner, shorter_than: Option<u64>) -> Result<Option<Batch>> {
    let mut db = inner.db();
    let tx = db.transaction()?;
    // The presentation set is bounded independently of library size. Prefer
    // short visible work, and page explicit work by stable job ID.
    let mut first: Option<(i64,[u8;32],String)> = tx.query_row(
        "SELECT j.id,j.source,j.engine FROM leases l JOIN jobs j ON j.id=l.job
         WHERE j.state='queued' AND NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=l.job AND a.product=l.product)
         AND (?1 IS NULL OR (json_extract(j.spec,'$.end')-json_extract(j.spec,'$.first')) < ?1)
         ORDER BY json_extract(j.spec,'$.end')-json_extract(j.spec,'$.first'),j.id LIMIT 1",
        [shorter_than.map(|n|n as i64)],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))
    ).optional()?;
    let visible = first.is_some();
    if first.is_none() && shorter_than.is_none() {
        first = tx
            .query_row(
                "SELECT j.id,j.source,j.engine FROM jobs j WHERE j.state='queued'
            AND EXISTS(SELECT 1 FROM needed n WHERE n.job=j.id) ORDER BY j.id LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
    }
    let Some((id, source, engine)) = first else {
        return Ok(None);
    };
    let stem = engine == ENGINES[1].name;
    let limit = if stem || shorter_than.is_some() {
        1
    } else {
        inner.limits.chapter_window
    };
    let mut jobs = Vec::new();
    {
        let mut stmt=tx.prepare("SELECT j.id,j.attempt,j.spec FROM jobs j WHERE j.source=?1 AND j.engine=?2 AND j.state='queued' AND EXISTS(SELECT 1 FROM needed n WHERE n.job=j.id)
            AND (NOT ?5 OR json_extract(j.spec,'$.first')>= (SELECT json_extract(spec,'$.first') FROM jobs WHERE id=?3))
            ORDER BY (j.id=?3) DESC,j.id LIMIT ?4")?;
        let mut rows = stmt.query(params![source, engine, id, limit as i64, visible])?;
        while let Some(row) = rows.next()? {
            jobs.push(Job {
                id: row.get(0)?,
                attempt: row.get::<_, i64>(1)? + 1,
                spec: serde_json::from_str(&row.get::<_, String>(2)?)?,
                stems: stem,
            });
        }
    }
    for job in &jobs {
        tx.execute("UPDATE jobs SET state='running',attempt=?,completed=0,total=NULL,detail=NULL WHERE id=?",params![job.attempt,job.id])?;
    }
    tx.commit()?;
    Ok(Some(Batch {
        jobs,
        generation: inner.generation.load(Ordering::Acquire),
    }))
}

pub(crate) fn run(inner: &Inner) -> Result<()> {
    while !inner.stop.load(Ordering::Acquire) {
        let seq = inner.sequence();
        if inner.pressure.load(Ordering::Acquire) {
            inner.wait(seq, Duration::from_secs(60));
            continue;
        }
        let Some(batch) = claim(inner, None)? else {
            inner.wait(seq, Duration::from_secs(60));
            continue;
        };
        drive(inner, batch, true)?;
    }
    Ok(())
}

fn drive(inner: &Inner, batch: Batch, may_yield: bool) -> Result<()> {
    inner.notify();
    let observed = std::cell::Cell::new(batch.generation);
    let wanted = std::cell::Cell::new(true);
    let current = || {
        if inner.stop.load(Ordering::Acquire) {
            return false;
        }
        let epoch = inner.generation.load(Ordering::Acquire);
        if epoch != observed.get() {
            let db = inner.db();
            wanted.set(
                batch
                    .jobs
                    .iter()
                    .any(|job| permitted(&db, job).unwrap_or(false)),
            );
            observed.set(epoch);
        }
        wanted.get()
    };
    let alive = || {
        while current() && inner.pressure.load(Ordering::Acquire) {
            let seq = inner.sequence();
            if inner.pressure.load(Ordering::Acquire) && current() {
                inner.wait(seq, Duration::from_secs(1));
            }
        }
        current()
    };
    let result = execute(inner, &batch.jobs, &alive, may_yield);
    let (state, message) = if !current() {
        ("queued", None)
    } else if let Err(e) = result {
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
    let mut db = inner.db();
    let tx = db.transaction()?;
    for job in &batch.jobs {
        tx.execute(
                "UPDATE jobs SET state=CASE WHEN ?1='queued' AND NOT EXISTS(SELECT 1 FROM needed WHERE job=jobs.id) THEN 'ready' ELSE ?1 END, detail=?2 WHERE id=?3 AND attempt=?4 AND state='running'",
                params![state, message, job.id, job.attempt],
            )?;
    }
    for job in &batch.jobs {
        tx.execute("INSERT OR IGNORE INTO dirty VALUES(?)", [job.id])?;
    }
    store::reclaim(&tx, inner.limits.cache_bytes)?;
    tx.commit()?;
    drop(db);
    inner.notify();
    Ok(())
}

fn open(
    inner: &Inner,
    spec: &Spec,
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
        let verified = match VerifiedSource::open_while(&path, alive) {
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
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE id=? AND attempt=? AND state='running' AND EXISTS(SELECT 1 FROM needed WHERE job=jobs.id))",params![job.id,job.attempt],|r|r.get(0))?)
}
fn reserve(inner: &Inner, db: &rusqlite::Transaction<'_>, bytes: usize) -> Result<()> {
    let used = || db.query_row("SELECT bytes FROM usage", [], |r| r.get::<_, i64>(0));
    if u64::try_from(used()?)?.saturating_add(bytes as u64) > inner.limits.storage_bytes {
        store::reclaim(db, 0)?;
        ensure!(
            u64::try_from(used()?)?.saturating_add(bytes as u64) <= inner.limits.storage_bytes,
            "Analysis storage budget exhausted"
        );
    }
    Ok(())
}
fn install(inner: &Inner, job: &Job, products: Vec<(Output, Vec<u8>)>) -> Result<()> {
    let mut db = inner.db();
    let tx = db.transaction()?;
    if !permitted(&tx, job)? {
        return Ok(());
    }
    for (product, data) in products {
        if !wants(&tx, job.id, product)? {
            continue;
        }
        reserve(inner, &tx, data.len())?;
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
    tx.commit()?;
    inner.notify();
    Ok(())
}

fn execute(inner: &Inner, jobs: &[Job], alive: &dyn Fn() -> bool, may_yield: bool) -> Result<()> {
    let mut missing = Vec::new();
    for job in jobs {
        if !job.stems {
            let overview = store::payload(&inner.db(), job.id, Output::WaveformOverview)?;
            if let Some(data) = overview {
                let page = waveform_core::evidence_codec::decode(
                    &data,
                    &job.spec.thumbnail_key()?.measurement(),
                )?;
                let compact = spectral::encode_preview(&job.spec, &page)?;
                install(inner, job, vec![(Output::SpectralPreview, compact)])?;
                continue;
            }
        }
        missing.push(job);
    }
    let Some(first) = missing.first() else {
        return Ok(());
    };
    let (source, reader, seek_exact) = open(inner, &first.spec, alive)?;
    if first.stems {
        let resume = prefix(inner, first.id, &first.spec)?;
        let first_window = (resume / stems::HOP).saturating_sub(1) * stems::HOP;
        let mut cursor = crate::pcm::Cursor::new(&source, reader, seek_exact, first_window, alive)?;
        stems::separate(
            &mut cursor,
            &first.spec,
            resume,
            alive,
            |n, total| {
                inner.db().execute(
                    "UPDATE jobs SET completed=?,total=? WHERE id=? AND attempt=?",
                    params![n as i64, total as i64, first.id, first.attempt],
                )?;
                inner.notify();
                Ok(())
            },
            |range, data| {
                source.revalidate_while(alive)?;
                let mut db = inner.db();
                let tx = db.transaction()?;
                ensure!(permitted(&tx, first)?, "Regional demand withdrawn");
                reserve(inner, &tx, data.len())?;
                let digest: [u8; 32] = Sha256::digest(&data).into();
                tx.execute(
                    "INSERT INTO stem_chunks VALUES(?,?,?,?,?)",
                    params![first.id, range.start as i64, range.end as i64, digest, data],
                )?;
                tx.commit()?;
                inner.notify();
                Ok(())
            },
        )?;
        source.revalidate_while(alive)?;
        install(
            inner,
            first,
            vec![(
                Output::RegionalStems,
                b"source-rate-center-residual-v1".to_vec(),
            )],
        )?;
    } else {
        let entries = missing
            .iter()
            .map(|j| Measurement::new(j.spec.clone()))
            .collect::<Result<Vec<_>>>()?;
        let mut clock = Instant::now();
        let start = entries.iter().map(|m| m.spec.first).min().unwrap();
        let mut cursor = crate::pcm::Cursor::new(&source, reader, seek_exact, start, alive)?;
        spectral::measure(
            &mut cursor,
            entries,
            alive,
            |pos| {
                if clock.elapsed() >= Duration::from_millis(150) {
                    let db = inner.db();
                    for job in &missing {
                        let total = job.spec.end - job.spec.first;
                        db.execute(
                            "UPDATE jobs SET completed=?,total=? WHERE id=? AND attempt=?",
                            params![
                                pos.saturating_sub(job.spec.first).min(total) as i64,
                                total as i64,
                                job.id,
                                job.attempt
                            ],
                        )?;
                    }
                    drop(db);
                    inner.notify();
                    let remaining = missing
                        .iter()
                        .map(|j| j.spec.end.saturating_sub(pos.max(j.spec.first)))
                        .max()
                        .unwrap_or(0);
                    if may_yield && let Some(short) = claim(inner, Some(remaining))? {
                        // Park this decoder and its accumulators. One nested short job
                        // runs synchronously on the same lane, then this pass resumes.
                        drive(inner, short, false)?;
                    }
                    clock = Instant::now();
                }
                Ok(())
            },
            |i, entry| {
                let job = missing[i];
                let (preview, overview) = {
                    let db = inner.db();
                    (
                        wants(&db, job.id, Output::SpectralPreview)?,
                        wants(&db, job.id, Output::WaveformOverview)?,
                    )
                };
                let products = entry.finish(preview, overview)?;
                source.revalidate_while(alive)?;
                install(inner, job, products)?;
                let total = job.spec.end - job.spec.first;
                inner.db().execute(
                    "UPDATE jobs SET completed=?,total=? WHERE id=? AND attempt=?",
                    params![total as i64, total as i64, job.id, job.attempt],
                )?;
                Ok(())
            },
        )?;
    }
    Ok(())
}

/// Verify committed bytes and contiguous hop geometry before exposing coverage
/// or accepting a restart checkpoint. A missing suffix invalidates a full marker.
pub(crate) fn prefix(inner: &Inner, job: i64, spec: &Spec) -> Result<u64> {
    let mut db = inner.db();
    let tx = db.transaction()?;
    let mut cursor = spec.first;
    let mut damaged = false;
    {
        let mut stmt =
            tx.prepare("SELECT first,end,data,digest FROM stem_chunks WHERE job=? ORDER BY first")?;
        let mut rows = stmt.query([job])?;
        while let Some(row) = rows.next()? {
            let from = u64::try_from(row.get::<_, i64>(0)?)?;
            let end = u64::try_from(row.get::<_, i64>(1)?)?;
            let data = row.get_ref(2)?.as_blob()?;
            let expected: [u8; 32] = row.get(3)?;
            let hop_end = (cursor / stems::HOP + 1) * stems::HOP;
            if from != cursor
                || end != hop_end.min(spec.end)
                || cursor >= spec.end
                || data.len() != (end - cursor) as usize * 12
                || <[u8; 32]>::from(Sha256::digest(data)) != expected
            {
                if from < cursor {
                    cursor = spec.first;
                }
                damaged = true;
                break;
            }
            cursor = end;
        }
    }
    let full: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM artifacts WHERE job=? AND product=3)",
        [job],
        |r| r.get(0),
    )?;
    if damaged || (full && cursor != spec.end) {
        tx.execute("DELETE FROM artifacts WHERE job=? AND product=3", [job])?;
        tx.execute(
            "DELETE FROM stem_chunks WHERE job=? AND first>=?",
            params![job, cursor as i64],
        )?;
        tx.execute("UPDATE jobs SET state='queued',attempt=attempt+1,detail='Regional coverage failed validation' WHERE id=?",[job])?;
        tx.commit()?;
        inner.notify();
    }
    Ok(cursor)
}

pub(crate) fn stem_chunk(
    inner: &Inner,
    target: &Target,
    at: u64,
) -> Result<Option<stems::StemChunk>> {
    let key = target
        .spec
        .job_key(&Output::RegionalStems.engine().producer())?;
    let mut db = inner.db();
    let row=db.query_row("SELECT c.job,c.first,c.end,c.data,c.digest FROM stem_chunks c JOIN jobs j ON j.id=c.job WHERE j.key=?1 AND c.first<=?2 AND c.end>?2 ORDER BY c.first DESC LIMIT 1",params![key,i64::try_from(at)?],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,Vec<u8>>(3)?,r.get::<_,[u8;32]>(4)?))).optional()?;
    let Some((job, first, end, data, digest)) = row else {
        return Ok(None);
    };
    if <[u8; 32]>::from(Sha256::digest(&data)) != digest {
        let tx = db.transaction()?;
        tx.execute(
            "DELETE FROM artifacts WHERE job=? AND product=? ",
            params![job, Output::RegionalStems as i64],
        )?;
        tx.execute(
            "DELETE FROM stem_chunks WHERE job=? AND first>=?",
            params![job, first],
        )?;
        tx.execute("UPDATE jobs SET state='queued',attempt=attempt+1,detail='Corrupt role chunk' WHERE id=?",[job])?;
        tx.commit()?;
        inner.notify();
        anyhow::bail!("Role chunk checksum failed");
    }
    Ok(Some(stems::decode(
        first.try_into()?,
        end.try_into()?,
        data,
    )?))
}
