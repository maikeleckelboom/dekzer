//! Adapt a source-frame interval to Kira and the stereo waveform pipeline.
use crate::library::Track;
use anyhow::{Result, ensure};
use kira::{Frame, sound::streaming::Decoder};
use media_core::{AudioReader, MediaSource};
use std::{fs::File, io};

pub(crate) fn preparation_cache() -> &'static media_core::PreparationCache {
    static CACHE: std::sync::OnceLock<media_core::PreparationCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub struct PlaybackReader {
    reader: AudioReader,
    pub(crate) stream_key: Option<u32>,
    mix: Option<(media_core::ChannelLayout, Vec<[f32; 2]>)>,
    start: usize,
    length: usize,
    cursor: usize,
    pub stamp: Option<crate::cache::Stamp>,
    pub(crate) object: Option<crate::store::NativeFile>,
    pub(crate) playback_probe: Option<std::time::Instant>,
}
pub fn disc_frame(tick: u64, rate: u32) -> usize {
    ((u128::from(tick) * u128::from(rate) + 37) / 75) as usize
}
impl PlaybackReader {
    #[cfg(test)]
    pub fn open(track: &Track, end: Option<u64>) -> Result<Self> {
        Self::open_while(track, end, &|| true)
    }
    pub fn open_while(track: &Track, end: Option<u64>, current: &dyn Fn() -> bool) -> Result<Self> {
        if !current() {
            return Err(io::Error::from(io::ErrorKind::Interrupted).into());
        }
        let file = File::open(&track.source)?;
        let object = crate::store::NativeFile::of(&file);
        let source = MediaSource::from_file_while(file, current)?;
        let revision = source.revision();
        let stamp = revision
            .modified
            .and_then(|modified| crate::cache::Stamp::from_parts(revision.bytes, modified));
        let id = source.default_stream_id();
        let codec = source
            .streams()
            .find(|s| Some(s.id) == id)
            .and_then(|s| s.codec);
        // Single-stream PCM, native FLAC and ALAC keep their existing evidence.
        // Every other interpretation names the selected stream and mix revision.
        let original = source.streams().count() == 1
            && match (source.container(), codec) {
                ("wave" | "aiff", Some(name)) => name.starts_with("pcm"),
                ("flac", Some("flac")) | ("isomp4", Some("alac")) => true,
                _ => false,
            };
        let stream_key = if original { None } else { id };
        let mut reader = source.select_with_cache(id, Some(preparation_cache()), current)?;
        let rate = reader.sample_rate();
        let total = usize::try_from(reader.require_length_while(current)?)?;
        let start = track.disc.as_ref().map_or(0, |d| disc_frame(d.start, rate));
        let end = end.map_or(total, |tick| disc_frame(tick, rate));
        ensure!(
            start < end && end <= total,
            "Track boundaries exceed the source"
        );
        if start != 0 {
            reader.seek_while(start as u64, current)?;
        }
        Ok(Self {
            reader,
            stream_key,
            mix: None,
            start,
            length: end - start,
            cursor: 0,
            stamp,
            object,
            playback_probe: None,
        })
    }
}
impl Decoder for PlaybackReader {
    type Error = io::Error;
    fn sample_rate(&self) -> u32 {
        self.reader.sample_rate()
    }
    fn num_frames(&self) -> usize {
        self.length
    }
    fn seek(&mut self, index: usize) -> io::Result<usize> {
        self.seek_while(index, &|| true)
    }
    fn decode(&mut self) -> io::Result<Vec<Frame>> {
        self.decode_while(&|| true)
    }
}
impl PlaybackReader {
    pub(crate) fn seek_while(
        &mut self,
        index: usize,
        current: &dyn Fn() -> bool,
    ) -> io::Result<usize> {
        let local = index.min(self.length);
        if local != self.cursor && local < self.length {
            self.reader
                .seek_while((self.start + local) as u64, current)?;
        }
        self.cursor = local;
        Ok(local)
    }
    pub(crate) fn decode_while(&mut self, current: &dyn Fn() -> bool) -> io::Result<Vec<Frame>> {
        let _timer = self.playback_probe.as_mut().and_then(|last| {
            let d = crate::diagnostics::get()?;
            let now = std::time::Instant::now();
            d.packet_gap_us.fetch_max(
                now.duration_since(*last).as_micros() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
            *last = now;
            d.packets.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            crate::diagnostics::Timer::measure(|d| &d.decode_us)
        });
        if self.cursor == self.length {
            return Ok(Vec::new());
        }
        let block = self.reader.next_block_while(current)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Source ended before track boundary",
            )
        })?;
        let count = block.frames().min(self.length - self.cursor);
        let samples = &block.samples[..count * block.layout.count()];
        let frames = match block.layout {
            media_core::ChannelLayout::Discrete(1) | media_core::ChannelLayout::Speakers(4) => {
                samples.iter().map(|&v| Frame::new(v, v)).collect()
            }
            media_core::ChannelLayout::Discrete(2) | media_core::ChannelLayout::Speakers(3) => {
                samples
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|s| Frame::new(s[0], s[1]))
                    .collect()
            }
            _ => {
                if self
                    .mix
                    .as_ref()
                    .is_none_or(|(layout, _)| *layout != block.layout)
                {
                    self.mix = Some((block.layout, block.layout.stereo_mix()?));
                }
                let mix = &self.mix.as_ref().unwrap().1;
                samples
                    .chunks_exact(mix.len())
                    .map(|s| {
                        let mut frame = Frame::ZERO;
                        for (&v, &[l, r]) in s.iter().zip(mix) {
                            frame.left += l * v;
                            frame.right += r * v;
                        }
                        frame
                    })
                    .collect()
            }
        };
        self.cursor += count;
        Ok(frames)
    }
}
