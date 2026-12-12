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
    // Drop promptly after the last chapter, also on suspension. Hold the
    // journal before the cache as in the other observation paths.
    pub(super) fn retire_music(&self, key: [u8; 32]) -> Result<()> {
        let db = self.db();
        let sql = "SELECT 1 FROM jobs j WHERE source=? AND engine='music' AND
            (state='running' OR (state='queued' AND EXISTS
                (SELECT 1 FROM runnable r WHERE r.job=j.id))) LIMIT 1";
        if self.paused.load(std::sync::atomic::Ordering::Acquire)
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
