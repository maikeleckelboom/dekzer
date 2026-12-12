//! A duration-weighted summary of the powers in a committed compact preview.
use crate::{
    Engine, EngineId, Output, spectral,
    worker::{Execution, Job},
};
use anyhow::{Context, Result, ensure};

/// Mean power per Waveform Native spectral band, in the preview's band order.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct SpectralSummary {
    pub mean_powers: Vec<f32>,
}

pub(crate) const ENGINE: Engine = Engine {
    id: EngineId::SpectralSummary,
    name: "spectral-summary",
    outputs: &[Output::SpectralSummary],
    progress_unit: "compact previews",
    interruption: "before publication",
    checkpointed: false,
    inputs: "duration-weighted compact spectral powers, including the final short bin",
    dependencies: &[Output::SpectralPreview],
    cpu_lanes: 1,
    model_bytes: 0,
    gpu_bytes: 0,
    pcm: crate::PcmAccess::None,
    version: || "mean-preview-band-powers-v1".into(),
    validate_target: |target| Output::SpectralPreview.validate(target),
    validate_payload: |_, _, bytes| decode(bytes).map(|_| ()),
    run,
};

fn run(ctx: &Execution<'_>, jobs: &[Job]) -> Result<()> {
    let [job] = jobs else {
        anyhow::bail!("Expected one spectral summary job")
    };
    let input = ctx.dependency(job, Output::SpectralPreview)?;
    let data = summarize(&job.spec, input.bytes())?;
    ctx.progress(job, 1, 1)?;
    ctx.publish_from_artifact(job, &input, vec![(Output::SpectralSummary, data)])
}

pub(crate) fn summarize(spec: &crate::target::Spec, bytes: &[u8]) -> Result<Vec<u8>> {
    let preview = spectral::powers(spec, bytes)?;
    let frames = spec.end - spec.first;
    let mut remaining = frames;
    let mut sums = vec![0f64; preview.bands_per_bin];
    for bin in preview.powers.chunks_exact(preview.bands_per_bin) {
        let duration = remaining.min(preview.frames_per_bin);
        for (sum, &power) in sums.iter_mut().zip(bin) {
            *sum += f64::from(power) * duration as f64;
        }
        remaining -= duration;
    }
    let mut data = vec![sums.len() as u8];
    for sum in sums {
        data.extend(((sum / frames as f64) as f32).to_le_bytes());
    }
    Ok(data)
}

pub(crate) fn decode(bytes: &[u8]) -> Result<SpectralSummary> {
    let (&count, values) = bytes.split_first().context("Missing spectral summary")?;
    ensure!(
        matches!(count, 3 | 8) && values.len() == usize::from(count) * 4,
        "Invalid spectral summary band count"
    );
    let mean_powers: Vec<_> = values
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_le_bytes)
        .collect();
    ensure!(
        mean_powers.iter().all(|v| v.is_finite() && *v >= 0.),
        "Invalid mean spectral power"
    );
    Ok(SpectralSummary { mean_powers })
}
