use crate::pcm::Cursor;
use crate::{
    Engine, EngineId, Output,
    target::Spec,
    worker::{Execution, Job},
};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};
use waveform_core::{
    Analyzer, EvidencePage, evidence_codec,
    thumbnail::{MAX_BINS, Thumbnail},
};

pub(crate) const ENGINE: Engine = Engine {
    id: EngineId::WaveformNative,
    name: "spectral",
    outputs: &[Output::SpectralPreview, Output::WaveformOverview],
    progress_unit: "source frames",
    interruption: "decoder block",
    checkpointed: false,
    inputs: "selected source-rate stereo stream interval",
    dependencies: &[],
    cpu_lanes: 1,
    model_bytes: 0,
    gpu_bytes: 0,
    pcm: crate::PcmAccess::SharedIntervals,
    version: || {
        format!(
            "wf-native-{}-{}-{}-compact1-mix1-timeline2",
            waveform_core::ANALYSIS_REVISION,
            waveform_core::thumbnail::THUMBNAIL_REVISION,
            evidence_codec::FORMAT_VERSION
        )
    },
    validate_target: |target| Ok(target.spec.thumbnail_key()?.measurement().validate()?),
    validate_payload: |spec, product, bytes| {
        match product {
            Output::SpectralPreview => {
                preview(spec, bytes)?;
                powers(spec, bytes)?;
            }
            Output::WaveformOverview => {
                evidence_codec::decode(bytes, &spec.thumbnail_key()?.measurement())?;
            }
            _ => anyhow::bail!("Unknown spectral output"),
        }
        Ok(())
    },
    run,
};

fn run(ctx: &Execution<'_>, jobs: &[Job]) -> Result<()> {
    let mut missing = Vec::new();
    for job in jobs {
        if let Some(input) = ctx.cached(job, Output::WaveformOverview)? {
            let page =
                evidence_codec::decode(input.bytes(), &job.spec.thumbnail_key()?.measurement())?;
            let compact = encode_preview(&job.spec, &page)?;
            ctx.publish_from_artifact(job, &input, vec![(Output::SpectralPreview, compact)])?;
        } else {
            missing.push(job);
        }
    }
    let Some(first) = missing.first() else {
        return Ok(());
    };
    let entries = missing
        .iter()
        .map(|job| Measurement::new(job.spec.clone()))
        .collect::<Result<Vec<_>>>()?;
    let start = entries.iter().map(|m| m.spec.first).min().unwrap();
    let (source, mut cursor) = ctx.pcm(&first.spec, start)?;
    let mut clock = Instant::now();
    measure(
        &mut cursor,
        entries,
        ctx.alive,
        |i| ctx.participates(missing[i]),
        |pos| {
            if clock.elapsed() >= Duration::from_millis(150) {
                let mut remaining = 0;
                for job in missing.iter().filter(|job| ctx.participates(job)) {
                    let total = job.spec.end - job.spec.first;
                    let done = pos.saturating_sub(job.spec.first).min(total);
                    ctx.progress(job, done, total)?;
                    remaining = remaining.max(total - done);
                }
                ctx.yield_shorter(remaining)?;
                clock = Instant::now();
            }
            Ok(())
        },
        |i, entry| {
            let job = missing[i];
            let products = entry.finish(
                ctx.wants(job, Output::SpectralPreview)?,
                ctx.wants(job, Output::WaveformOverview)?,
            )?;
            ctx.publish_from_source(job, &source, products)?;
            let total = job.spec.end - job.spec.first;
            ctx.progress(job, total, total)
        },
    )
}

/// Compact, appearance-independent source powers in chronological bins. Eight bands
/// use Waveform Native's octave grid. Fallback rates use its three RMS bands,
/// squared before pooling. The final short bin carries only its actual duration.
pub struct PreviewPowers {
    pub bands_per_bin: usize,
    pub frames_per_bin: u64,
    pub powers: Vec<f32>,
}

pub(crate) struct Measurement {
    pub spec: Spec,
    analyzer: Analyzer,
}

impl Measurement {
    pub fn new(spec: Spec) -> Result<Self> {
        let key = spec.thumbnail_key()?;
        let analyzer = Analyzer::new(key.segment().rate(), &key.measurement())?;
        Ok(Self { spec, analyzer })
    }
    pub fn finish(self, preview: bool, overview: bool) -> Result<Vec<(Output, Vec<u8>)>> {
        let key = self.spec.thumbnail_key()?;
        let _encoding = crate::timing::start(crate::timing::Stage::Encode);
        let page = self.analyzer.finish()?;
        let mut products = Vec::new();
        if preview {
            products.push((Output::SpectralPreview, encode_preview(&self.spec, &page)?));
        }
        if overview {
            let bytes = evidence_codec::encode(&page, &key.measurement())?;
            products.push((Output::WaveformOverview, bytes));
        }
        Ok(products)
    }
}

/// Each intersecting chapter has its own accumulator, origin and FFT history.
/// Seek over unrequested gaps; decode overlapping or adjacent ranges only once.
pub(crate) fn measure(
    reader: &mut Cursor,
    entries: Vec<Measurement>,
    alive: &dyn Fn() -> bool,
    interested: impl Fn(usize) -> bool,
    mut progress: impl FnMut(u64) -> Result<()>,
    mut publish: impl FnMut(usize, Measurement) -> Result<()>,
) -> Result<()> {
    let mut active: Vec<_> = entries.into_iter().map(Some).collect();
    let mut pos = active
        .iter()
        .flatten()
        .map(|m| m.spec.first)
        .min()
        .context("No waveform work")?;
    while active.iter().any(Option::is_some) {
        ensure!(alive(), "Analysis interrupted");
        for (i, slot) in active.iter_mut().enumerate() {
            if !interested(i) {
                *slot = None;
            }
        }
        let Some(first) = active.iter().flatten().map(|m| m.spec.first.max(pos)).min() else {
            break;
        };
        let end = active
            .iter()
            .flatten()
            .filter(|m| m.spec.first <= first)
            .map(|m| m.spec.end)
            .max()
            .unwrap()
            // Bound the next read so a revoked chapter can leave a shared
            // pass while authorized siblings keep their decoder and analysis.
            .min(first.saturating_add(8192));
        reader.visit(first..end, alive, |origin, chunk| {
            let last = origin + chunk.len() as u64;
            for (i, slot) in active.iter_mut().enumerate() {
                let Some(m) = slot else { continue };
                let from = origin.max(m.spec.first);
                let until = last.min(m.spec.end);
                if from < until {
                    let _extraction = crate::timing::start(crate::timing::Stage::Extract);
                    m.analyzer
                        .push(&chunk[(from - origin) as usize..(until - origin) as usize])?;
                }
                if m.spec.end <= last {
                    publish(i, slot.take().unwrap())?;
                }
            }
            progress(last)
        })?;
        pos = end;
    }
    Ok(())
}

pub(crate) fn encode_preview(spec: &Spec, page: &EvidencePage) -> Result<Vec<u8>> {
    let key = spec.thumbnail_key()?;
    let thumbnail = key.derive(key.segment(), page)?.encode();
    // Geometry and default colors follow the pinned renderer exactly. Neutral band
    // powers use the same physical bins, allowing other palettes without PCM.
    let bands = if page.pooled_spectrum().is_some() {
        8
    } else {
        3
    };
    let grouping = page.columns().div_ceil(MAX_BINS);
    let stride = grouping * page.frames_per_column();
    let mut bytes = Vec::new();
    bytes.extend((thumbnail.len() as u32).to_le_bytes());
    bytes.extend(&thumbnail);
    bytes.push(bands as u8);
    bytes.extend((stride as u64).to_le_bytes());
    for first in (0..page.columns()).step_by(grouping) {
        let mut sums = [0.; 8];
        let mut count = 0;
        for column in first..(first + grouping).min(page.columns()) {
            let n = page
                .frames_per_column()
                .min(page.frame_count() - column * page.frames_per_column());
            for (band, sum) in sums[..bands].iter_mut().enumerate() {
                let power = if let Some(values) = page.pooled_spectrum() {
                    values[column * bands + band]
                } else {
                    f64::from(
                        page.fallback_energy()
                            .context("Missing fallback spectrum")?[column][band],
                    )
                    .powi(2)
                };
                *sum += power * n as f64;
            }
            count += n;
        }
        for sum in &sums[..bands] {
            let value = (sum / count as f64) as f32;
            ensure!(value.is_finite() && value >= 0., "Invalid spectral power");
            bytes.extend(value.to_le_bytes());
        }
    }
    Ok(bytes)
}

pub(crate) fn preview(spec: &Spec, bytes: &[u8]) -> Result<Thumbnail> {
    let n = usize::try_from(u32::from_le_bytes(
        bytes.get(..4).context("Truncated preview")?.try_into()?,
    ))?;
    Ok(Thumbnail::decode(
        spec.thumbnail_key()?,
        bytes.get(4..4 + n).context("Truncated thumbnail")?,
    )?)
}

pub(crate) fn powers(spec: &Spec, bytes: &[u8]) -> Result<PreviewPowers> {
    let n = u32::from_le_bytes(bytes.get(..4).context("Truncated preview")?.try_into()?) as usize;
    let tail = bytes.get(4 + n..).context("Truncated spectral powers")?;
    let bands = usize::from(*tail.first().context("Missing band count")?);
    ensure!(matches!(bands, 3 | 8), "Invalid band count");
    let stride = u64::from_le_bytes(
        tail.get(1..9)
            .context("Missing spectral bin width")?
            .try_into()?,
    );
    ensure!(stride > 0, "Invalid spectral bin width");
    let bins = (spec.end - spec.first).div_ceil(stride);
    ensure!(
        bins <= MAX_BINS as u64 && tail.len() == 9 + bins as usize * bands * 4,
        "Invalid spectral payload"
    );
    let powers: Vec<_> = tail[9..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|v| f32::from_le_bytes(*v))
        .collect();
    ensure!(
        powers.iter().all(|n| n.is_finite() && *n >= 0.),
        "Invalid spectral power"
    );
    Ok(PreviewPowers {
        bands_per_bin: bands,
        frames_per_bin: stride,
        powers,
    })
}
