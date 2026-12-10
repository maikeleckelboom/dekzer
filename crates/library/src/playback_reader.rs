//! Open a Track's source-frame interval with the identity evidence that
//! playback, waveforms and cue points compare.
use crate::library::Track;
use anyhow::{Result, ensure};
use media_core::{IntervalReader, MediaSource, StereoFrame};
use std::{fs::File, io};

pub(crate) fn preparation_cache() -> &'static media_core::PreparationCache {
    static CACHE: std::sync::OnceLock<media_core::PreparationCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub struct PlaybackReader {
    interval: IntervalReader,
    pub stream_key: Option<u32>,
    pub stamp: Option<crate::cache::Stamp>,
    pub object: Option<crate::store::NativeFile>,
    pub playback_probe: Option<std::time::Instant>,
}
pub fn cue_tick_frame(tick: u64, rate: u32) -> usize {
    media_core::frame_at_cue_tick(tick, rate)
        .and_then(|frame| usize::try_from(frame).ok())
        .unwrap_or(usize::MAX)
}
impl PlaybackReader {
    pub(crate) fn stream_id(&self) -> u32 {
        self.interval.stream_id()
    }
    pub fn sample_rate(&self) -> u32 {
        self.interval.sample_rate()
    }
    /// The number of frames in the Track.
    pub fn frames(&self) -> usize {
        self.interval.frames()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn open(track: &Track, end: Option<u64>) -> Result<Self> {
        Self::open_while(track, end, &|| true)
    }
    pub fn open_while(track: &Track, end: Option<u64>, current: &dyn Fn() -> bool) -> Result<Self> {
        if !current() {
            return Err(io::Error::from(io::ErrorKind::Interrupted).into());
        }
        Self::from_file_while(
            track,
            end,
            File::open(&track.source)?,
            Some(preparation_cache()),
            current,
        )
    }

    pub fn from_file_while(
        track: &Track,
        end: Option<u64>,
        file: File,
        cache: Option<&media_core::PreparationCache>,
        current: &dyn Fn() -> bool,
    ) -> Result<Self> {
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
        let mut reader = source.select_with_cache(id, cache, current)?;
        let rate = reader.sample_rate();
        let total = usize::try_from(reader.require_length_while(current)?)?;
        let start = track
            .cue
            .as_ref()
            .map_or(0, |d| cue_tick_frame(d.start_tick, rate));
        let end = end.map_or(total, |tick| cue_tick_frame(tick, rate));
        ensure!(
            start < end && end <= total,
            "Track boundaries exceed the source"
        );
        Ok(Self {
            interval: IntervalReader::new_while(reader, start as u64..end as u64, current)?,
            stream_key,
            stamp,
            object,
            playback_probe: None,
        })
    }
}
impl PlaybackReader {
    pub fn seek_while(&mut self, index: usize, current: &dyn Fn() -> bool) -> io::Result<usize> {
        self.interval.seek_while(index, current)
    }
    /// Decodes the next block, converting each frame once.
    pub fn decode_while<T>(
        &mut self,
        current: &dyn Fn() -> bool,
        convert: impl FnMut(StereoFrame) -> T,
    ) -> io::Result<Vec<T>> {
        let _timer = self.playback_probe.as_mut().and_then(|last| {
            let d = diagnostics::get()?;
            let now = std::time::Instant::now();
            d.packet_gap_us.fetch_max(
                now.duration_since(*last).as_micros() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
            *last = now;
            d.packets.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            diagnostics::Timer::measure(|d| &d.decode_us)
        });
        self.interval.decode_while(current, convert)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn seek(&mut self, index: usize) -> io::Result<usize> {
        self.seek_while(index, &|| true)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn decode(&mut self) -> io::Result<Vec<StereoFrame>> {
        self.decode_while(&|| true, std::convert::identity)
    }
}
