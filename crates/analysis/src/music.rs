//! Analyze a physical stream once, publish independently bound chapter products.
//! The coordinator hands recordings between consecutive chapter batches. Each
//! batch still opens and verifies the source before consulting this cache.
use crate::{
    Engine, EngineId, Output, PcmAccess,
    target::Spec,
    worker::{Execution, Job},
};
use anyhow::{Context, Result, ensure};
use musical_intelligence::{self as mir, Analyzer, Frame, Recording};
use std::time::{Duration, Instant};

pub(crate) const ENGINE: Engine = Engine {
    id: EngineId::Music,
    name: "music",
    outputs: &[Output::Music],
    progress_unit: "source frames",
    interruption: "decoder block, convolution block or temporal layer",
    checkpointed: false,
    inputs: "physical stereo stream, context from source zero, interval projection",
    dependencies: &[],
    cpu_lanes: 1,
    model_bytes: mir::MODEL_BYTES,
    gpu_bytes: 0,
    pcm: PcmAccess::SharedIntervals,
    version: || format!("music-{}-source1-mix1-json1", mir::REVISION),
    validate_target: |t| {
        let s = &t.spec.stream;
        ensure!(
            mir::supports(s.rate) && s.frames <= u64::from(s.rate) * 21600,
            "Unsupported music analysis rate or duration"
        );
        Ok(())
    },
    validate_payload: |spec, _, bytes| decode(spec, bytes).map(|_| ()),
    run,
};

pub(crate) struct Resident {
    key: [u8; 32],
    recording: std::sync::Arc<Recording>,
}

impl crate::Inner {
    // Playback holds release decoders and discretionary caches. Keep only
    // completed compact evidence pinned by visible owners. Memory contraction
    // still trims this same pool, down to zero at resource suspension.
    pub(super) fn suspend_music(&self) -> Result<()> {
        if self.recordings.lock().unwrap().is_empty() {
            return Ok(());
        }
        let db = self.db();
        let mut pinned = db.prepare_cached(
            "SELECT 1 FROM leases l CROSS JOIN jobs j ON j.id=l.job
             WHERE l.interactive AND j.engine='music' AND j.source=? LIMIT 1",
        )?;
        self.recordings
            .lock()
            .unwrap()
            .retain(|r| pinned.exists([r.key]).unwrap_or(false));
        Ok(())
    }

    // A visible chapter can hand the compact recording to its successor.
    // The existing lane bound, pressure release and last lease still apply.
    pub(super) fn retire_music(&self, db: &Connection, key: [u8; 32]) -> Result<()> {
        let sql = "SELECT 1 FROM jobs j WHERE source=? AND engine='music' AND
            (state='running' OR EXISTS(SELECT 1 FROM leases WHERE job=j.id)
              OR (state='queued' AND EXISTS
                (SELECT 1 FROM runnable r WHERE r.job=j.id))) LIMIT 1";
        if self.paused.load(std::sync::atomic::Ordering::Acquire) == 1
            || !db.prepare_cached(sql)?.exists([key])?
        {
            self.recordings.lock().unwrap().retain(|r| r.key != key);
        }
        Ok(())
    }
}

pub(crate) fn decode(spec: &Spec, bytes: &[u8]) -> Result<mir::Analysis> {
    let data: mir::Analysis = serde_json::from_slice(bytes)?;
    data.validate(
        spec.stream.rate,
        spec.stream.frames,
        Frame(spec.first)..Frame(spec.end),
    )?;
    Ok(data)
}

fn run(ctx: &Execution<'_>, jobs: &[Job]) -> Result<()> {
    let spec = &jobs.first().context("Missing music job")?.spec;
    let key = spec.source_key()?;
    let total = spec.stream.frames;
    let (source, mut cursor) = ctx.pcm(spec, 0)?;
    let cached = ctx
        .inner
        .recordings
        .lock()
        .unwrap()
        .iter()
        .find(|r| r.key == key)
        .map(|r| r.recording.clone());
    let recording = if let Some(r) = cached {
        r
    } else {
        #[cfg(feature = "qualification")]
        ctx.inner
            .music_passes
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut analyzer = Analyzer::new(spec.stream.rate)?;
        let mut clock = Instant::now();
        cursor.visit(0..total, ctx.alive, |pos, block| {
            {
                let _time = crate::timing::start(crate::timing::Stage::Extract);
                analyzer.push_stereo(block, ctx.alive)?;
            }
            if clock.elapsed() >= Duration::from_millis(150) {
                for job in jobs.iter().filter(|j| ctx.participates(j)) {
                    ctx.progress(job, pos, total)?;
                }
                ctx.yield_shorter(total.saturating_sub(pos))?;
                clock = Instant::now();
            }
            Ok(())
        })?;
        let recording = {
            let _time = crate::timing::start(crate::timing::Stage::Extract);
            std::sync::Arc::new(analyzer.finish(ctx.alive)?)
        };
        ensure!(
            recording.frames() == total,
            "Music analysis timeline mismatch"
        );
        let mut pool = ctx.inner.recordings.lock().unwrap();
        pool.push_front(Resident {
            key,
            recording: recording.clone(),
        });
        pool.truncate(
            ctx.inner
                .resources
                .lanes
                .load(std::sync::atomic::Ordering::Acquire),
        );
        recording
    };
    for job in jobs {
        if !ctx.participates(job) {
            continue;
        }
        let s = &job.spec;
        ensure!(s.source_key()? == key, "Music batch spans multiple sources");
        let bytes = {
            let _time = crate::timing::start(crate::timing::Stage::Encode);
            serde_json::to_vec(&recording.interval(Frame(s.first)..Frame(s.end))?)?
        };
        ctx.progress(job, total, total)?;
        ctx.publish_from_source(job, &source, vec![(Output::Music, bytes)])?;
    }
    Ok(())
}

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;

fn identity(spec: &Spec) -> Result<[u8; 32]> {
    // Stable across analysis producer changes, path moves and metadata-only edits.
    Ok(Sha256::digest(serde_json::to_vec(&(
        spec.source_key()?,
        spec.first,
        spec.end,
    ))?)
    .into())
}
impl crate::Target {
    pub fn music_identity(&self) -> Result<[u8; 32]> {
        identity(&self.spec)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MusicSummary {
    pub binding: [u8; 32],
    pub rate: u32,
    pub range: std::ops::Range<Frame>,
    pub bpm: Option<f64>,
    pub alternate_bpm: Option<f64>,
    pub automatic_coverage: f64,
    pub harmony: mir::Harmony,
    pub authored_key: Option<mir::Key>,
    pub authored_timing: bool,
}

impl MusicSummary {
    pub(crate) fn empty(spec: &Spec) -> Result<Self> {
        Ok(Self {
            binding: identity(spec)?,
            rate: spec.stream.rate,
            range: Frame(spec.first)..Frame(spec.end),
            bpm: None,
            alternate_bpm: None,
            automatic_coverage: 0.,
            harmony: mir::Harmony::Unknown,
            authored_key: None,
            authored_timing: false,
        })
    }
}

/// Payload verification and projection happen on a worker, once per resident
/// digest. Check availability first, even on a hit, so eviction remains visible.
#[derive(Default)]
pub(crate) struct Summaries(VecDeque<([u8; 32], [u8; 32], MusicSummary)>);
impl Summaries {
    pub fn get(&mut self, db: &Connection, spec: &Spec) -> Result<Option<MusicSummary>> {
        let key = crate::store::recipe_key(spec, Output::Music)?;
        let row: Option<(i64, [u8; 32])> = db
            .prepare_cached(
                "SELECT j.id,a.digest FROM jobs j JOIN artifacts a ON a.job=j.id
             WHERE j.key=? AND a.product=? AND j.obsolete=0",
            )?
            .query_row(params![key, Output::Music as i64], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let Some((id, digest)) = row else {
            return Ok(None);
        };
        if let Some((_, _, m)) = self.0.iter().find(|(k, d, _)| *k == key && *d == digest) {
            return Ok(Some(m.clone()));
        }
        let Some(bytes) = crate::store::payload(db, id, Output::Music)? else {
            return Ok(None);
        };
        let x = decode(spec, &bytes)?;
        let pulse = x.pulse_rates();
        let summary = MusicSummary {
            bpm: pulse.map(|p| p.bpm),
            alternate_bpm: pulse.and_then(|p| p.alternative),
            automatic_coverage: x.coverage(),
            harmony: x.harmony,
            ..MusicSummary::empty(spec)?
        };
        if self.0.len() >= 256 {
            self.0.pop_front();
        }
        self.0.push_back((key, digest, summary.clone()));
        Ok(Some(summary))
    }
}

/// Transient panel ownership is separate from durable workload membership.
/// A single row describes all panels looking at the same Track and recipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicWork {
    pub key: crate::TrackKey,
    pub phase: MusicPhase,
    pub physical_pass: bool,
    token: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MusicPhase {
    Queued,
    Paused,
    Waiting,
    Running(Option<u8>),
    Failed(String),
    Canceled,
    Ready,
}

impl crate::Coordinator {
    pub(super) fn music_work(&self, db: &Connection, lease: Option<i64>) -> Result<Vec<MusicWork>> {
        let mut query = db.prepare_cached(
            "SELECT min(l.id),l.catalog,l.track,j.state,j.detail,j.completed,j.total,
                    json_extract(j.spec,'$.first')<>0 OR
                    json_extract(j.spec,'$.end')<>json_extract(j.spec,'$.stream.frames')
             FROM leases l CROSS JOIN jobs j ON j.id=l.job
             WHERE l.product=?1 AND l.interactive AND (?2 IS NULL OR l.id=?2)
               AND NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=j.id AND a.product=l.product)
             GROUP BY l.job,l.catalog,l.track ORDER BY min(l.id)",
        )?;
        let rows = query.query_map(params![Output::Music as i64, lease], |r| {
            let state: String = r.get(3)?;
            let phase = match state.as_str() {
                "failed" | "outdated" | "unavailable" => {
                    MusicPhase::Failed(r.get::<_, Option<String>>(4)?.unwrap_or(state))
                }
                _ if self.all_paused() => MusicPhase::Paused,
                _ if self.foreground_busy()
                    || self.worker_budget() == 0
                    || self.inner().disk.held()
                    || self.inner().waveform_owns_last_lane() =>
                {
                    MusicPhase::Waiting
                }
                "running" => {
                    let done: i64 = r.get(5)?;
                    let total: Option<i64> = r.get(6)?;
                    MusicPhase::Running(
                        total
                            .filter(|&n| n > 0)
                            .map(|n| (done.saturating_mul(100) / n).min(99) as u8),
                    )
                }
                _ => MusicPhase::Queued,
            };
            Ok(MusicWork {
                token: r.get(0)?,
                key: crate::TrackKey {
                    catalog: r.get(1)?,
                    track: r.get(2)?,
                },
                phase,
                physical_pass: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The observed lease must still exist. A stale click cannot stop a
    /// second occurrence, or remove a durable owner of the same job.
    pub fn cancel_music(&self, work: &MusicWork) -> Result<()> {
        let inner = self.inner();
        let db = inner.db();
        db.execute(
            "DELETE FROM leases WHERE product=?1 AND interactive AND catalog=?2 AND track=?3
             AND job=(SELECT job FROM leases WHERE id=?4 AND product=?1 AND catalog=?2 AND track=?3)",
            params![Output::Music as i64,work.key.catalog,work.key.track,work.token])?;
        inner.update_interest(&db)
    }
}

impl crate::Lease {
    pub fn music_phase(&self) -> Result<MusicPhase> {
        ensure!(self.output == Output::Music, "Expected a music lease");
        let inner = self.owner.inner();
        inner.healthy()?;
        let db = inner.db();
        if !db
            .prepare_cached("SELECT 1 FROM leases WHERE id=?")?
            .exists([self.id])?
        {
            return Ok(MusicPhase::Canceled);
        }
        Ok(self
            .owner
            .music_work(&db, Some(self.id))?
            .pop()
            .map_or(MusicPhase::Ready, |work| work.phase))
    }

    pub fn retry_music(&self) -> Result<()> {
        ensure!(self.output == Output::Music, "Expected a music lease");
        self.output.validate(&self.target)?;
        let inner = self.owner.inner();
        let db = inner.db();
        db.execute("UPDATE jobs SET state='queued',detail=NULL WHERE id=(
                SELECT job FROM leases WHERE id=?) AND state IN ('failed','unavailable','outdated')",
            [self.id])?;
        inner.update_interest(&db)
    }
}
