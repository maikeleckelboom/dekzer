use crate::target::Spec;
use anyhow::{Context, Result, ensure};
use media_core::{AudioReader, StereoMix};
use std::ops::Range;

// The deterministic model runs on the source-rate global grid. A middle hop
// depends on both overlapping windows. At file edges only real contributors count.
pub(crate) const HOP: u64 = 4096;
const WINDOW: u64 = HOP * 2;
pub const MAX_REGIONAL_FRAMES: u64 = 1_048_576;

pub struct StemChunk {
    pub frames: Range<u64>,
    /// Center signal and residual stereo. Add center to each residual channel.
    pub samples: Vec<[f32; 3]>,
}

fn window(
    reader: &mut AudioReader,
    start: u64,
    total: u64,
    alive: &dyn Fn() -> bool,
) -> Result<Vec<[f32; 3]>> {
    reader.seek_while(start, alive)?;
    let end = (start + WINDOW).min(total);
    let mut pos = start;
    let mut stereo = Vec::with_capacity((end - start) as usize);
    let mut mix = StereoMix::default();
    while pos < end {
        let block = reader
            .next_block_while(alive)?
            .context("Unexpected stem source end")?;
        ensure!(
            block.first_frame == pos && block.frames() > 0,
            "Discontinuous stem source"
        );
        let n = block.frames().min((end - pos) as usize);
        mix.visit(
            block.layout,
            &block.samples[..n * block.layout.count()],
            |pair| stereo.push(pair),
        )?;
        pos += n as u64;
    }
    // A window-dependent center extractor exercises the same overlap boundary as
    // a regional model. The two roles add back to the original stereo frames.
    let (mut center_energy, mut total_energy) = (0f64, 0f64);
    for &[l, r] in &stereo {
        center_energy += f64::from(l + r).powi(2) * 0.5;
        total_energy += f64::from(l).powi(2) + f64::from(r).powi(2);
    }
    let gain = if total_energy > 0. {
        (center_energy / total_energy).clamp(0., 1.) as f32
    } else {
        0.
    };
    Ok(stereo
        .into_iter()
        .map(|[l, r]| {
            let center = (l + r) * 0.5 * gain;
            [center, l - center, r - center]
        })
        .collect())
}

pub(crate) fn separate(
    reader: &mut AudioReader,
    spec: &Spec,
    resume: u64,
    alive: &dyn Fn() -> bool,
    mut progress: impl FnMut(u64, u64) -> Result<()>,
    mut publish: impl FnMut(Range<u64>, Vec<u8>) -> Result<()>,
) -> Result<()> {
    ensure!(
        spec.end - spec.first <= MAX_REGIONAL_FRAMES,
        "Stem request exceeds the regional frame limit"
    );
    ensure!(
        (spec.first..=spec.end).contains(&resume),
        "Invalid regional checkpoint"
    );
    if resume == spec.end {
        return Ok(());
    }
    let first = (resume / HOP).saturating_sub(1);
    let last = (spec.end - 1) / HOP;
    let total = last - first + 1;
    let mut prior = None::<Vec<[f32; 3]>>;
    for index in first..=last {
        let start = index * HOP;
        let current = window(reader, start, spec.stream.frames, alive)?;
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
                    ensure!(v.is_finite(), "Invalid separated sample");
                    data.extend(v.to_le_bytes());
                }
            }
            publish(from..until, data)?;
        }
        prior = Some(current);
    }
    Ok(())
}

pub(crate) fn decode(first: u64, end: u64, data: Vec<u8>) -> Result<StemChunk> {
    ensure!(
        first < end && end - first <= HOP && data.len() == (end - first) as usize * 12,
        "Invalid role chunk"
    );
    let samples = data
        .as_chunks::<12>()
        .0
        .iter()
        .map(|frame| {
            std::array::from_fn(|i| f32::from_le_bytes(frame[i * 4..i * 4 + 4].try_into().unwrap()))
        })
        .collect();
    Ok(StemChunk {
        frames: first..end,
        samples,
    })
}
