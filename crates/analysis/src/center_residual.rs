//! Windowed center/residual decomposition of a source region: a center role
//! and a residual stereo role on a half-overlapping grid, checkpointed at safe
//! window boundaries. A deterministic signal split, not a learned separator.
use crate::pcm::Cursor;
use crate::{
    Engine, EngineId, Inner, Output, Target, store,
    target::Spec,
    worker::{Execution, Job},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
    ops::Range,
    time::{Duration, Instant},
};

const COMPLETE: &[u8] = b"source-rate-center-residual-v1";
pub(crate) const ENGINE: Engine = Engine {
    id: EngineId::CenterResidual,
    name: "center-residual",
    outputs: &[Output::CenterResidual],
    progress_unit: "analysis windows",
    interruption: "window or decoder block",
    checkpointed: true,
    inputs: "source-rate stereo windows on the global overlap grid",
    dependencies: &[],
    cpu_lanes: 1,
    model_bytes: 0,
    gpu_bytes: 0,
    pcm: crate::PcmAccess::SingleInterval,
    version: || "mid-residual-overlap1-mix1-timeline2".into(),
    validate_target: |target| {
        ensure!(
            target.spec.end - target.spec.first <= MAX_REGION_FRAMES,
            "Center/residual request exceeds the region frame limit"
        );
        Ok(())
    },
    validate_payload: |_, _, bytes| {
        ensure!(
            bytes == COMPLETE,
            "Invalid center/residual completion marker"
        );
        Ok(())
    },
    run,
};

fn run(ctx: &Execution<'_>, jobs: &[Job]) -> Result<()> {
    let [job] = jobs else {
        anyhow::bail!("Expected one center/residual job")
    };
    let resume = prefix(ctx.inner, job.id, &job.spec)?;
    let first_window = (resume / HOP).saturating_sub(1) * HOP;
    let (source, mut cursor) = ctx.pcm(&job.spec, first_window)?;
    let mut clock = Instant::now();
    separate(
        &mut cursor,
        &job.spec,
        resume,
        ctx.alive,
        |done, total| {
            ctx.progress(job, done, total)?;
            if clock.elapsed() >= Duration::from_millis(150) {
                ctx.yield_shorter((total - done) * HOP)?;
                clock = Instant::now();
            }
            Ok(())
        },
        |range, data| {
            let digest: [u8; 32] = Sha256::digest(&data).into();
            ctx.checkpoint(job, &source, data.len(), |tx| {
                tx.execute(
                    "INSERT INTO center_residual_chunks VALUES(?,?,?,?,?)",
                    params![job.id, range.start as i64, range.end as i64, digest, data],
                )?;
                Ok(())
            })
        },
    )?;
    ctx.publish_from_source(
        job,
        &source,
        vec![(Output::CenterResidual, COMPLETE.to_vec())],
    )
}

// The deterministic model runs on the source-rate global grid. A middle hop
// depends on both overlapping windows. At file edges only real contributors count.
pub(crate) const HOP: u64 = 4096;
const WINDOW: u64 = HOP * 2;
pub const MAX_REGION_FRAMES: u64 = 1_048_576;

pub struct CenterResidualChunk {
    pub frames: Range<u64>,
    /// Center signal and residual stereo. Add center to each residual channel.
    pub samples: Vec<[f32; 3]>,
}

fn window(stereo: &[[f32; 2]]) -> Vec<[f32; 3]> {
    // Center/residual decomposition: one center gain per analysis window from
    // the mid energy share, so overlapping windows meet at their boundaries.
    // No learned model or instrument classification is involved. The two roles
    // add back to the original stereo frames.
    let (mut center_energy, mut total_energy) = (0f64, 0f64);
    for &[l, r] in stereo {
        center_energy += f64::from(l + r).powi(2) * 0.5;
        total_energy += f64::from(l).powi(2) + f64::from(r).powi(2);
    }
    let gain = if total_energy > 0. {
        (center_energy / total_energy).clamp(0., 1.) as f32
    } else {
        0.
    };
    stereo
        .iter()
        .copied()
        .map(|[l, r]| {
            let center = (l + r) * 0.5 * gain;
            [center, l - center, r - center]
        })
        .collect()
}

pub(crate) fn separate(
    reader: &mut Cursor,
    spec: &Spec,
    resume: u64,
    alive: &dyn Fn() -> bool,
    mut progress: impl FnMut(u64, u64) -> Result<()>,
    mut publish: impl FnMut(Range<u64>, Vec<u8>) -> Result<()>,
) -> Result<()> {
    ensure!(
        spec.end - spec.first <= MAX_REGION_FRAMES,
        "Center/residual request exceeds the region frame limit"
    );
    ensure!(
        (spec.first..=spec.end).contains(&resume),
        "Invalid center/residual checkpoint"
    );
    if resume == spec.end {
        return Ok(());
    }
    let first = (resume / HOP).saturating_sub(1);
    let last = (spec.end - 1) / HOP;
    let total = last - first + 1;
    let mut prior = None::<Vec<[f32; 3]>>;
    let mut raw = Vec::with_capacity(WINDOW as usize);
    for index in first..=last {
        let start = index * HOP;
        if index > first {
            raw.drain(..HOP as usize);
        }
        let from = start + raw.len() as u64;
        reader.visit(
            from..(start + WINDOW).min(spec.stream.frames),
            alive,
            |_, block| {
                raw.extend_from_slice(block);
                Ok(())
            },
        )?;
        let current = window(&raw);
        progress(index - first + 1, total)?;
        let from = start.max(resume);
        let until = (start + HOP).min(spec.end);
        if from < until {
            let mut data = Vec::with_capacity((until - from) as usize * 12);
            for frame in from..until {
                let offset = (frame - start) as usize;
                let sample = if index == 0 {
                    current[offset]
                } else {
                    let before =
                        prior.as_ref().context("Missing overlap window")?[HOP as usize + offset];
                    let weight = (offset as f32 + 0.5) / HOP as f32;
                    std::array::from_fn(|i| before[i] * (1. - weight) + current[offset][i] * weight)
                };
                for v in sample {
                    ensure!(v.is_finite(), "Invalid center/residual sample");
                    data.extend(v.to_le_bytes());
                }
            }
            publish(from..until, data)?;
        }
        prior = Some(current);
    }
    Ok(())
}

pub(crate) fn decode(first: u64, end: u64, data: Vec<u8>) -> Result<CenterResidualChunk> {
    ensure!(
        first < end && end - first <= HOP && data.len() == (end - first) as usize * 12,
        "Invalid center/residual chunk"
    );
    let samples = data
        .as_chunks::<12>()
        .0
        .iter()
        .map(|frame| {
            std::array::from_fn(|i| f32::from_le_bytes(frame[i * 4..i * 4 + 4].try_into().unwrap()))
        })
        .collect();
    Ok(CenterResidualChunk {
        frames: first..end,
        samples,
    })
}

/// Verify committed bytes and contiguous hop geometry before exposing coverage
/// or accepting a restart checkpoint. A missing suffix invalidates a full marker.
pub(crate) fn prefix(inner: &Inner, job: i64, spec: &Spec) -> Result<u64> {
    let mut db = inner.db();
    let tx = db.transaction()?;
    let mut cursor = spec.first;
    let mut damaged = false;
    {
        let mut stmt = tx.prepare(
            "SELECT first,end,data,digest FROM center_residual_chunks WHERE job=? ORDER BY first",
        )?;
        let mut rows = stmt.query([job])?;
        while let Some(row) = rows.next()? {
            let from = u64::try_from(row.get::<_, i64>(0)?)?;
            let end = u64::try_from(row.get::<_, i64>(1)?)?;
            let data = row.get_ref(2)?.as_blob()?;
            let expected: [u8; 32] = row.get(3)?;
            let hop_end = (cursor / HOP + 1) * HOP;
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
            "DELETE FROM center_residual_chunks WHERE job=? AND first>=?",
            params![job, cursor as i64],
        )?;
        tx.execute("UPDATE jobs SET state='queued',attempt=attempt+1,detail='Center/residual coverage failed validation' WHERE id=?",[job])?;
        tx.commit()?;
        inner.notify();
    }
    Ok(cursor)
}

pub(crate) fn center_residual_chunk(
    inner: &Inner,
    target: &Target,
    at: u64,
) -> Result<Option<CenterResidualChunk>> {
    let key = store::recipe_key(&target.spec, Output::CenterResidual)?;
    let mut db = inner.db();
    let row=db.query_row("SELECT c.job,c.first,c.end,c.data,c.digest FROM center_residual_chunks c JOIN jobs j ON j.id=c.job WHERE j.key=?1 AND c.first<=?2 AND c.end>?2 ORDER BY c.first DESC LIMIT 1",params![key,i64::try_from(at)?],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,Vec<u8>>(3)?,r.get::<_,[u8;32]>(4)?))).optional()?;
    let Some((job, first, end, data, digest)) = row else {
        return Ok(None);
    };
    if <[u8; 32]>::from(Sha256::digest(&data)) != digest {
        let tx = db.transaction()?;
        tx.execute(
            "DELETE FROM artifacts WHERE job=? AND product=? ",
            params![job, Output::CenterResidual as i64],
        )?;
        tx.execute(
            "DELETE FROM center_residual_chunks WHERE job=? AND first>=?",
            params![job, first],
        )?;
        tx.execute("UPDATE jobs SET state='queued',attempt=attempt+1,detail='Corrupt center/residual chunk' WHERE id=?",[job])?;
        tx.commit()?;
        inner.notify();
        anyhow::bail!("center/residual chunk checksum failed");
    }
    Ok(Some(decode(first.try_into()?, end.try_into()?, data)?))
}
