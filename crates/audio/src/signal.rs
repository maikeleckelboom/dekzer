//! Master program observation after Kira's gain, clamp and output channel mapping.
use crate::levels::{Levels, Measurement};
use media_core::StereoFrame;
use std::sync::{
    Arc,
    atomic::{
        AtomicU64, AtomicUsize,
        Ordering::{Relaxed, SeqCst},
    },
};

#[derive(Clone, Default)]
pub struct SignalMonitor(Arc<Shared>);

#[derive(Default)]
struct Shared {
    pcm: Arc<crate::capture::Capture>,
    readers: AtomicUsize,
    epoch: AtomicU64,
    latest: Publication,
}

// One audio writer. SeqCst gives both version checks and all payload accesses
// a single order. A reader overlapping publication can skip this refresh.
#[derive(Default)]
struct Publication {
    version: AtomicU64,
    epoch: AtomicU64,
    rms: AtomicU64,
    peak: AtomicU64,
    held: AtomicU64,
}

fn pack([l, r]: [f32; 2]) -> u64 {
    u64::from(l.to_bits()) | (u64::from(r.to_bits()) << 32)
}
fn unpack(bits: u64) -> [f32; 2] {
    [
        f32::from_bits(bits as u32),
        f32::from_bits((bits >> 32) as u32),
    ]
}

impl Publication {
    fn write(&self, epoch: u64, levels: Levels) {
        let version = self.version.load(SeqCst);
        self.version.store(version.wrapping_add(1), SeqCst);
        self.rms.store(pack(levels.rms), SeqCst);
        self.peak.store(pack(levels.sample_peak), SeqCst);
        self.held.store(pack(levels.held_sample_peak), SeqCst);
        self.epoch.store(epoch, SeqCst);
        self.version.store(version.wrapping_add(2), SeqCst);
    }

    fn read(&self, epoch: u64) -> Option<Levels> {
        let version = self.version.load(SeqCst);
        if !version.is_multiple_of(2) || self.epoch.load(SeqCst) != epoch {
            return None;
        }
        let levels = Levels {
            rms: unpack(self.rms.load(SeqCst)),
            sample_peak: unpack(self.peak.load(SeqCst)),
            held_sample_peak: unpack(self.held.load(SeqCst)),
        };
        (self.version.load(SeqCst) == version).then_some(levels)
    }
}

impl SignalMonitor {
    pub fn subscribe(&self) -> LevelReader {
        if self.0.readers.fetch_add(1, SeqCst) == 0 {
            self.0.epoch.fetch_add(1, SeqCst);
        }
        LevelReader(self.0.clone())
    }

    /// Invalidate both observations when the transport replaces a voice.
    pub fn reset(&self) {
        self.0.epoch.fetch_add(1, SeqCst);
        self.0.pcm.reset();
    }

    pub fn pcm(&self) -> Arc<crate::capture::Capture> {
        self.0.pcm.clone()
    }

    /// Activate on the control thread, after the previous renderer has retired.
    /// Candidate streams can be opened silently without disturbing the current tap.
    pub(crate) fn output_tap(&self, rate: u32) -> OutputTap {
        let writer = self.0.pcm.writer();
        self.reset();
        OutputTap {
            writer,
            shared: self.0.clone(),
            rate,
            epoch: self.0.epoch.load(SeqCst),
            meter: Measurement::new(rate),
        }
    }
}

pub struct LevelReader(Arc<Shared>);
impl LevelReader {
    pub fn epoch(&self) -> u64 {
        self.0.epoch.load(SeqCst)
    }
    pub fn latest(&self) -> Option<Levels> {
        let shared = &self.0;
        shared.latest.read(shared.epoch.load(SeqCst))
    }
}
impl Drop for LevelReader {
    fn drop(&mut self) {
        self.0.readers.fetch_sub(1, SeqCst);
    }
}

pub(crate) struct OutputTap {
    writer: crate::capture::Writer,
    shared: Arc<Shared>,
    rate: u32,
    epoch: u64,
    meter: Measurement,
}

impl OutputTap {
    /// Kira supplied the final f32 program in endpoint channel order. The private
    /// qualification sink observes exactly that program, then submits digital silence.
    /// `heard` is when the buffer's first frame is heard: the callback's start,
    /// the origin the playback clock schedules the same frames from.
    pub(crate) fn finish_buffer(
        &mut self,
        rendered: &mut [f32],
        channels: u16,
        silent: bool,
        heard: std::time::Instant,
    ) {
        self.observe(rendered, usize::from(channels), heard);
        if silent {
            rendered.fill(0.);
        }
    }

    fn observe(&mut self, rendered: &[f32], channels: usize, heard: std::time::Instant) {
        let levels = self.shared.readers.load(Relaxed) != 0;
        let capture = self.shared.pcm.has_demand();
        if !levels && !capture {
            return;
        }
        let epoch = self.shared.epoch.load(SeqCst);
        if self.epoch != epoch {
            self.meter = Measurement::new(self.rate);
            self.epoch = epoch;
        }
        let mut frames = [StereoFrame::ZERO; crate::capture::BLOCK];
        let mut first = 0u64;
        for chunk in rendered.chunks(frames.len() * channels) {
            let count = chunk.len() / channels;
            let block = &mut frames[..count];
            for (frame, pair) in block.iter_mut().zip(chunk.chunks_exact(channels)) {
                // Mono endpoints have one rendered sample. Both monitor lanes show it.
                *frame = StereoFrame::new(pair[0], *pair.get(1).unwrap_or(&pair[0]));
            }
            if capture {
                let offset = first * 1_000_000_000 / u64::from(self.rate.max(1));
                let at = heard + std::time::Duration::from_nanos(offset);
                self.writer.observe(&self.shared.pcm, self.rate, at, block);
            }
            first += count as u64;
            if levels {
                self.meter
                    .observe(block, |value| self.shared.latest.write(epoch, value));
            }
        }
    }
}

#[cfg(test)]
mod tests;
