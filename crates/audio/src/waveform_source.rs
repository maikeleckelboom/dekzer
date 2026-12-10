//! Dekzer's side of Waveform Native: validated, bounded source reads through
//! the playback reader for progressive geometry and demand-driven detail.
//!
//! Waveform Native owns the measurements, their encoding and projection.
//! Dekzer owns decoding and checks the active presentation source.
use anyhow::{Result, ensure};
use library_core::cache::Stamp;
use library_core::library::Track;
use library_core::playback_reader::PlaybackReader;
use library_core::timeline::Source;
use media_core::StereoFrame;
use media_core::{AudioRevision, VerifiedSource};

use std::{ops::Range, path::PathBuf};
use waveform_core::EvidencePage as Page;
use waveform_core::analysis::Plan;
use waveform_core::{Analyzer, EvidenceRequest, FrameRange, SampleRate};

/// Preserve channel energy when a stereo recording cancels in the mono sum.
pub const CHANNEL_POWER: waveform_core::analysis::ChannelPower =
    waveform_core::analysis::ChannelPower::Stereo;

pub struct Reader {
    pin: Option<VerifiedSource>,
    path: PathBuf,
    stamp: Stamp,
    object: Option<library_core::store::NativeFile>,
    decoder: PlaybackReader,
    cursor: usize,
    buffer: Vec<StereoFrame>,
    stereo: Vec<[f32; 2]>,
    used: usize,
}
impl Reader {
    pub(crate) fn open(s: &Source, current: &dyn Fn() -> bool) -> Result<Self> {
        let decoder = PlaybackReader::open_while(&Track::file(s.path.clone()), None, current)?;
        Self::from_decoder(s, decoder)
    }

    pub(crate) fn from_decoder(s: &Source, decoder: PlaybackReader) -> Result<Self> {
        ensure!(
            decoder.stamp.as_ref() == Some(&s.stamp)
                && decoder.stream_key == s.stream_key
                && decoder.object == s.object
                && decoder.sample_rate() == s.rate
                && decoder.frames() == s.frames,
            "Media source changed"
        );
        Ok(Self {
            pin: None,
            path: s.path.clone(),
            stamp: s.stamp.clone(),
            object: s.object,
            decoder,
            cursor: 0,
            buffer: vec![],
            stereo: Vec::new(),
            used: 0,
        })
    }
    /// Bind one bounded detail-read burst to immutable bytes. The presentation
    /// keeps only the revision once its worker releases this reader.
    pub fn bind_detail(
        slot: &mut Option<Self>,
        source: &Source,
        current: &dyn Fn() -> bool,
    ) -> Result<AudioRevision> {
        if let Some(reader) = slot
            && reader.matches(source)
            && let Some(pin) = &reader.pin
        {
            return Ok(pin.audio_revision());
        }
        slot.take();
        let pin = VerifiedSource::open_while(&source.path, current)?;
        ensure!(
            pin.object() == source.object && source.unchanged(),
            "Detail source changed"
        );
        // The global playback preparation cache uses cheap locator evidence.
        // Pin-bound work must interpret the actual opened revision independently.
        let decoder = PlaybackReader::from_file_while(
            &Track::file(source.path.clone()),
            None,
            pin.reader()?,
            None,
            current,
        )?;
        ensure!(
            decoder.stream_key == source.stream_key
                && decoder.sample_rate() == source.rate
                && decoder.frames() == source.frames,
            "Detail source timeline changed"
        );
        let revision = pin.audio_revision();
        *slot = Some(Self {
            pin: Some(pin),
            path: source.path.clone(),
            stamp: source.stamp.clone(),
            object: source.object,
            decoder,
            cursor: 0,
            buffer: Vec::new(),
            stereo: Vec::new(),
            used: 0,
        });
        Ok(revision)
    }

    pub fn validate_detail(&self, current: &dyn Fn() -> bool) -> Result<()> {
        self.pin
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Detail source pin was lost"))?
            .revalidate_while(current)?;
        Ok(())
    }

    fn matches(&self, s: &Source) -> bool {
        self.path == s.path
            && self.stamp == s.stamp
            && self.object == s.object
            && self.decoder.stream_key == s.stream_key
    }

    fn position(&mut self, frame: usize, current: &dyn Fn() -> bool) -> Result<()> {
        if self.cursor != frame {
            self.decoder.seek_while(frame, current)?;
            self.cursor = frame;
            self.buffer.clear();
            self.used = 0;
        }
        Ok(())
    }

    /// Fills `output` from `start`, converting each decoded frame once.
    pub(crate) fn read_into<T>(
        &mut self,
        start: usize,
        output: &mut [T],
        convert: impl Fn(StereoFrame) -> T,
        current: &impl Fn() -> bool,
    ) -> Result<()> {
        self.position(start, current)?;
        self.visit(start + output.len(), current, |first, chunk| {
            let index = first - start;
            for (slot, &frame) in output[index..index + chunk.len()].iter_mut().zip(chunk) {
                *slot = convert(frame);
            }
        })
    }

    fn visit(
        &mut self,
        end: usize,
        current: &impl Fn() -> bool,
        mut visit: impl FnMut(usize, &[StereoFrame]),
    ) -> Result<()> {
        while self.cursor < end {
            if self.used == self.buffer.len() {
                ensure!(current(), "Analysis canceled");
                self.buffer = self.decoder.decode_while(current, std::convert::identity)?;
                self.used = 0;
                ensure!(!self.buffer.is_empty(), "Unexpected source end");
            }
            let count = (end - self.cursor).min(self.buffer.len() - self.used);
            visit(self.cursor, &self.buffer[self.used..self.used + count]);
            self.cursor += count;
            self.used += count;
        }
        Ok(())
    }
}

/// Reads a bounded sample interval using the same validated source and decoder
/// as the measurement pages. The caller owns the interval size and residency.
pub fn samples(
    s: &Source,
    range: Range<usize>,
    reader: &mut Option<Reader>,
    current: &impl Fn() -> bool,
) -> Result<Vec<StereoFrame>> {
    ensure!(current(), "Analysis canceled");
    ensure!(
        range.start < range.end && range.end <= s.frames && source_unchanged(s),
        "Sample range unavailable"
    );
    let reader = reader_for(s, reader, current)?;
    reader.position(range.start, current)?;
    let mut frames = Vec::with_capacity(range.len());
    reader.visit(range.end, current, |_, chunk| {
        frames.extend_from_slice(chunk)
    })?;
    ensure!(source_unchanged(s), "Media source changed during analysis");
    Ok(frames)
}

fn source_unchanged(s: &Source) -> bool {
    s.available && s.unchanged()
}

fn reader_for<'a>(
    s: &Source,
    reader: &'a mut Option<Reader>,
    current: &dyn Fn() -> bool,
) -> Result<&'a mut Reader> {
    if reader.as_ref().is_none_or(|r| !r.matches(s)) {
        *reader = Some(Reader::open(s, current)?);
    }
    Ok(reader.as_mut().unwrap())
}

/// One measurement plan over a playable interval of a physical source.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Evidence {
    pub playable: Range<usize>,
    pub plan: Plan,
}

impl Evidence {
    /// The engine request for this plan.
    pub fn request(&self) -> Result<EvidenceRequest> {
        Ok(EvidenceRequest::new(
            FrameRange::new(self.playable.start as u64, self.playable.end as u64)?,
            self.plan,
        )?)
    }

    pub fn begin(&self, rate: u32) -> Result<Analyzer> {
        Ok(Analyzer::new(SampleRate::new(rate)?, &self.request()?)?)
    }
}

pub fn feed(
    source: &Source,
    range: Range<usize>,
    analyzer: &mut Analyzer,
    reader: &mut Option<Reader>,
    current: &impl Fn() -> bool,
) -> Result<()> {
    ensure!(current(), "Analysis canceled");
    ensure!(
        range.end <= source.frames && source_unchanged(source),
        "Media source changed"
    );
    let reader = reader_for(source, reader, current)?;
    reader.position(range.start, current)?;
    let mut result = Ok(());
    let mut samples = std::mem::take(&mut reader.stereo);
    let read = reader.visit(range.end, current, |_, frames| {
        if result.is_ok() {
            samples.clear();
            samples.extend(frames.iter().map(|f| [f.left, f.right]));
            result = analyzer.push(&samples);
        }
    });
    reader.stereo = samples;
    read?;
    result?;
    ensure!(
        source_unchanged(source),
        "Media source changed during analysis"
    );
    Ok(())
}

pub fn load(
    source: &Source,
    request: &Evidence,
    reader: &mut Option<Reader>,
    current: &impl Fn() -> bool,
) -> Result<Page> {
    ensure!(current(), "Analysis canceled");

    let mut analyzer = request.begin(source.rate)?;
    let range = analyzer.decode_range();
    feed(
        source,
        request.playable.start + range.start..request.playable.start + range.end,
        &mut analyzer,
        reader,
        current,
    )?;
    let page = analyzer.finish()?;
    ensure!(current(), "Analysis canceled");
    if let Some(trace) = diagnostics::get() {
        trace
            .page_misses
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    Ok(page)
}

#[cfg(test)]
mod tests;
