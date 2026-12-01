use crate::{Output, target::Spec};
use anyhow::{Context, Result, ensure};
use media_core::{AudioReader, StereoMix};
use waveform_core::{
    Analyzer, EvidencePage, evidence_codec,
    thumbnail::{MAX_BINS, Thumbnail},
};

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
    pub fn finish(self, overview: bool) -> Result<Vec<(Output, Vec<u8>)>> {
        let key = self.spec.thumbnail_key()?;
        let page = self.analyzer.finish()?;
        let preview = encode_preview(&self.spec, &page)?;
        let mut products = vec![(Output::SpectralPreview, preview)];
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
    reader: &mut AudioReader,
    entries: &mut [Measurement],
    alive: &dyn Fn() -> bool,
    mut progress: impl FnMut(u64) -> Result<()>,
) -> Result<()> {
    let mut pos = entries
        .iter()
        .map(|m| m.spec.first)
        .min()
        .context("No waveform work")?;
    if pos != 0 {
        reader.seek_while(pos, alive)?;
    }
    let mut mix = StereoMix::default();
    let mut stereo = Vec::new();
    while let Some(next) = entries
        .iter()
        .filter(|m| m.spec.end > pos)
        .map(|m| m.spec.first.max(pos))
        .min()
    {
        if next > pos {
            reader.seek_while(next, alive)?;
            pos = next;
        }
        let block = reader
            .next_block_while(alive)?
            .context("Unexpected source end")?;
        ensure!(
            block.first_frame == pos && block.frames() > 0,
            "Discontinuous source frames"
        );
        let end = pos + block.frames() as u64;
        stereo.clear();
        mix.visit(block.layout, block.samples, |pair| stereo.push(pair))?;
        for m in entries.iter_mut() {
            let first = pos.max(m.spec.first);
            let last = end.min(m.spec.end);
            if first < last {
                m.analyzer
                    .push(&stereo[(first - pos) as usize..(last - pos) as usize])?;
            }
        }
        pos = end;
        progress(pos)?;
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
