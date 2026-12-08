//! A source-frame interval of one audio stream, read in order as stereo
//! frames. Playback, waveform evidence and cue point verification share it.
use crate::{AudioReader, StereoMix};
use std::{io, ops::Range};

/// One frame of source audio mixed to stereo.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StereoFrame {
    pub left: f32,
    pub right: f32,
}

impl StereoFrame {
    pub const ZERO: Self = Self::new(0., 0.);

    pub const fn new(left: f32, right: f32) -> Self {
        Self { left, right }
    }
}

/// Reads the frames of one interval of a stream. Positions are relative to
/// the interval's first frame.
pub struct IntervalReader {
    reader: AudioReader,
    mix: StereoMix,
    start: u64,
    frames: usize,
    cursor: usize,
}

impl IntervalReader {
    /// Positions `reader` at the interval's first frame. The caller checks
    /// the interval against the stream's length.
    pub fn new_while(
        mut reader: AudioReader,
        interval: Range<u64>,
        alive: &dyn Fn() -> bool,
    ) -> io::Result<Self> {
        if interval.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The interval contains no frames",
            ));
        }
        let frames = usize::try_from(interval.end - interval.start)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "The interval is too long"))?;
        if interval.start != 0 {
            reader.seek_while(interval.start, alive)?;
        }
        Ok(Self {
            reader,
            mix: StereoMix::default(),
            start: interval.start,
            frames,
            cursor: 0,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.reader.sample_rate()
    }

    pub fn stream_id(&self) -> u32 {
        self.reader.stream_id()
    }

    /// The number of frames in the interval.
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// Moves to a frame of the interval, clamped to its end, and returns it.
    pub fn seek_while(&mut self, frame: usize, alive: &dyn Fn() -> bool) -> io::Result<usize> {
        let local = frame.min(self.frames);
        if local != self.cursor && local < self.frames {
            self.reader.seek_while(self.start + local as u64, alive)?;
        }
        self.cursor = local;
        Ok(local)
    }

    /// Decodes the next block, converting each frame once. Returns no frames
    /// at the end of the interval.
    pub fn decode_while<T>(
        &mut self,
        alive: &dyn Fn() -> bool,
        mut convert: impl FnMut(StereoFrame) -> T,
    ) -> io::Result<Vec<T>> {
        if self.cursor == self.frames {
            return Ok(Vec::new());
        }
        let block = self.reader.next_block_while(alive)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Source ended before track boundary",
            )
        })?;
        let count = block.frames().min(self.frames - self.cursor);
        let samples = &block.samples[..count * block.layout.count()];
        let mut frames = Vec::with_capacity(count);
        self.mix.visit(block.layout, samples, |[left, right]| {
            frames.push(convert(StereoFrame::new(left, right)));
        })?;
        self.cursor += count;
        Ok(frames)
    }
}
