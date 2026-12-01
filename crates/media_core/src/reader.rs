use crate::{ReadAudio, SymphoniaSource, codecs, invalid, movie, provider_error, unsupported};
use std::{
    io::{self, Seek, SeekFrom},
    ops::Range,
};
use symphonia::core::{
    audio::Channels,
    codecs::audio::{AudioDecoder, well_known::*},
    formats::{FormatReader, SeekMode, SeekTo, well_known::*},
    units::{TimeBase, Timestamp},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameLength {
    /// From a sample count or a presentation edit in the source.
    Declared(u64),
    /// A demuxer estimate, never used as an end-of-stream boundary.
    Estimated(u64),
    Unknown,
    /// Counted by reading the stream through its end.
    Measured(u64),
}
impl FrameLength {
    pub fn exact(self) -> Option<u64> {
        match self {
            Self::Declared(n) | Self::Measured(n) => Some(n),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelLayout {
    /// Channels in increasing speaker-bit order (WAVE speaker mask for bits 0..17).
    Speakers(u64),
    Discrete(u16),
}
impl ChannelLayout {
    pub(super) fn from_provider(channels: &Channels) -> Option<Self> {
        match channels {
            Channels::Positioned(mask) => Some(Self::Speakers(mask.bits())),
            Channels::Discrete(n) => Some(Self::Discrete(*n)),
            _ => None,
        }
    }
    pub fn count(self) -> usize {
        match self {
            Self::Speakers(mask) => mask.count_ones() as usize,
            Self::Discrete(n) => n.into(),
        }
    }
    /// Normalized stereo matrix for conventional floor-level speakers.
    /// Center and surrounds use -3 dB, LFE is omitted. Both rows share headroom.
    pub fn stereo_mix(self) -> io::Result<Vec<[f32; 2]>> {
        let Self::Speakers(mask) = self else {
            return Err(unsupported(
                "Discrete multichannel audio needs an explicit speaker mapping",
            ));
        };
        let side = std::f32::consts::FRAC_1_SQRT_2;
        let mut weights = Vec::with_capacity(self.count());
        let mut sum = [0f32; 2];
        for bit in (0..64).filter(|i| mask & (1 << i) != 0) {
            let pair = match bit {
                0 => [1., 0.],
                1 => [0., 1.],
                2 | 8 => [side, side],
                3 => [0., 0.],
                4 | 6 | 9 => [side, 0.],
                5 | 7 | 10 => [0., side],
                _ => return Err(unsupported("No stereo mix for this speaker layout")),
            };
            sum[0] += pair[0];
            sum[1] += pair[1];
            weights.push(pair);
        }
        let scale = sum[0].max(sum[1]).max(1.);
        for p in &mut weights {
            p[0] /= scale;
            p[1] /= scale;
        }
        Ok(weights)
    }
}
/// Playback and waveform engines use the same normalized stereo interpretation.
/// A worker can reuse this mixer across blocks and channel layout changes.
#[derive(Default)]
pub struct StereoMix {
    matrix: Option<(ChannelLayout, Vec<[f32; 2]>)>,
}
impl StereoMix {
    pub fn visit(
        &mut self,
        layout: ChannelLayout,
        samples: &[f32],
        mut push: impl FnMut([f32; 2]),
    ) -> io::Result<()> {
        let channels = layout.count();
        if channels == 0 || !samples.len().is_multiple_of(channels) {
            return Err(invalid("Incomplete audio frame"));
        }
        match layout {
            ChannelLayout::Discrete(1) | ChannelLayout::Speakers(4) => {
                for &sample in samples {
                    push([sample, sample]);
                }
            }
            ChannelLayout::Discrete(2) | ChannelLayout::Speakers(3) => {
                for &pair in samples.as_chunks::<2>().0 {
                    push(pair);
                }
            }
            _ => {
                if self
                    .matrix
                    .as_ref()
                    .is_none_or(|(prior, _)| *prior != layout)
                {
                    self.matrix = Some((layout, layout.stereo_mix()?));
                }
                let matrix = &self.matrix.as_ref().unwrap().1;
                for frame in samples.chunks_exact(channels) {
                    let mut stereo = [0.; 2];
                    for (&sample, &[left, right]) in frame.iter().zip(matrix) {
                        stereo[0] += sample * left;
                        stereo[1] += sample * right;
                    }
                    push(stereo);
                }
            }
        }
        Ok(())
    }
}
pub struct PcmBlock<'a> {
    pub first_frame: u64,
    pub layout: ChannelLayout,
    /// Interleaved, normalized floating-point PCM at the source sample rate.
    pub samples: &'a [f32],
}
impl PcmBlock<'_> {
    pub fn frames(&self) -> usize {
        self.samples.len() / self.layout.count()
    }
}
pub(super) struct SymphoniaReader {
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    stream_id: u32,
    timebase: TimeBase,
    origin: i64,
    rate: u32,
    length: FrameLength,
    cursor: u64,
    preroll: u64,
    flac: Option<crate::flac::StreamInfo>,
    packet_length: bool,
    coded_mpeg_frames: Option<u64>,
    seek_ceiling: Option<u64>,
    prepared: Option<std::sync::Arc<crate::preparation::Prepared>>,
    decoded_end: u64,
    shared_seek_end: Option<i64>,
    gain: f32,
    samples: Vec<f32>,
}
impl SymphoniaReader {
    pub(super) fn new(
        mut source: SymphoniaSource,
        id: Option<u32>,
        revision: crate::SourceRevision,
        cache: Option<&crate::PreparationCache>,
        alive: &dyn Fn() -> bool,
    ) -> io::Result<Self> {
        let id = id
            .or_else(|| source.default_stream_id())
            .ok_or_else(|| unsupported("No audio stream"))?;
        let track = source
            .reader
            .tracks()
            .iter()
            .find(|t| t.id == id)
            .cloned()
            .ok_or_else(|| invalid("Unknown stream ID"))?;
        let mut params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| unsupported("Stream has no audio properties"))?
            .clone();
        let rate = params
            .sample_rate
            .filter(|r| (8000..=384000).contains(r))
            .ok_or_else(|| unsupported("Unknown or unsupported sample rate"))?;
        let mut timebase = track
            .time_base
            .ok_or_else(|| unsupported("Missing stream timebase"))?;
        let format = source.reader.format_info().format;
        // The ISO demuxer seeks every track. An alternate stream may end
        // before the selected one. Seek within their shared extent, then walk
        // packets to the requested source coordinate.
        let shared_seek_end = (format == FORMAT_ID_ISOMP4)
            .then(|| {
                source
                    .reader
                    .tracks()
                    .iter()
                    .filter(|other| other.id != id)
                    .filter_map(|other| {
                        let tb = other.time_base?;
                        let end = tb.calc_time(other.duration?.timestamp_from(other.start_ts)?)?;
                        timebase
                            .calc_timestamp(end)
                            .map(|ts| ts.get().saturating_sub(1).max(0))
                    })
                    .min()
            })
            .flatten();
        let mut length = track
            .num_frames
            .map_or(FrameLength::Unknown, FrameLength::Declared);
        let mut origin = track.start_ts.get();
        if format == FORMAT_ID_ISOMP4 {
            // Duplicated file handles share a cursor. Restore the demuxer's
            // physical read-ahead position before it reads another packet.
            let offset = source.file.stream_position()?;
            let edit = movie::edit(&mut source.file, id, rate, alive).map_err(|e| match e
                .downcast::<io::Error>()
            {
                Ok(io) => io,
                Err(other) => invalid(other.to_string()),
            })?;
            source.file.seek(SeekFrom::Start(offset))?;
            if let Some((first, frames)) = edit {
                if timebase.numer.get() != 1 || timebase.denom.get() != rate {
                    return Err(unsupported("Unsupported MP4 edit timebase"));
                }
                origin = first;
                let available = track
                    .num_frames
                    .map(|n| {
                        n.checked_sub(first as u64)
                            .ok_or_else(|| invalid("MP4 edit starts past end"))
                    })
                    .transpose()?;
                length = FrameLength::Declared(
                    available.map_or(frames as u64, |n| n.min(frames as u64)),
                );
            }
        }
        // Past the demuxer's estimated end even a packet's trim_end can exceed
        // the size of one coded frame. Count the MPEG layer's sample geometry.
        let coded_mpeg_frames = if track.delay.is_none() && track.padding.is_none() {
            match format {
                FORMAT_ID_MP1 => Some(384),
                FORMAT_ID_MP2 => Some(1152),
                FORMAT_ID_MP3 if rate < 32000 => Some(576), // MPEG-2 or MPEG-2.5
                FORMAT_ID_MP3 => Some(1152),
                _ => None,
            }
        } else {
            None
        };
        let packet_length = format == FORMAT_ID_ADTS || coded_mpeg_frames.is_some();
        let prepared = cache
            .filter(|_| packet_length || (format == FORMAT_ID_MKV && params.codec == CODEC_ID_OPUS))
            .and_then(|cache| cache.get(&source.file, revision, id));
        let mut gain = 1.;
        if params.codec == CODEC_ID_OPUS {
            if !matches!(format, FORMAT_ID_OGG | FORMAT_ID_MKV) {
                return Err(unsupported("Unsupported Opus container timing"));
            }
            let h = params
                .extra_data
                .as_deref()
                .filter(|h| h.len() >= 19 && h.starts_with(b"OpusHead") && h[18] == 0)
                .ok_or_else(|| unsupported("Unsupported Opus channel mapping"))?;
            if h[8] > 15
                || !(1..=2).contains(&h[9])
                || params
                    .channels
                    .as_ref()
                    .is_none_or(|channels| channels.count() != usize::from(h[9]))
            {
                return Err(unsupported("Inconsistent Opus header version or channels"));
            }
            let skip = u16::from_le_bytes([h[10], h[11]]);
            if format == FORMAT_ID_MKV {
                if rate != 48000 {
                    return Err(unsupported("Matroska Opus requires 48 kHz"));
                }
                let (packets, end) = crate::webm::OpusPackets::open(
                    source.reader,
                    track.clone(),
                    skip,
                    prepared.as_deref(),
                    alive,
                )?;
                source.reader = packets;
                timebase = TimeBase::try_new(1, 48000).unwrap();
                length = FrameLength::Declared(
                    end.checked_sub(u64::from(skip))
                        .ok_or_else(|| invalid("Opus pre-skip exceeds data"))?,
                );
                origin = 0;
            }
            origin = origin
                .checked_add(i64::from(skip))
                .ok_or_else(|| invalid("Opus origin overflow"))?;
            gain = 10f32.powf(f32::from(i16::from_le_bytes([h[16], h[17]])) / 5120.);
            params.extra_data = None;
        }
        if format == FORMAT_ID_OGG && matches!(params.codec, CODEC_ID_OPUS | CODEC_ID_VORBIS) {
            if params.codec == CODEC_ID_VORBIS {
                origin = origin
                    .checked_add(i64::from(track.delay.unwrap_or(0)))
                    .ok_or_else(|| invalid("Vorbis origin overflow"))?;
            }
            if let Some(n) = track.num_frames {
                length = FrameLength::Declared(
                    n.checked_sub(
                        origin
                            .try_into()
                            .map_err(|_| invalid("Negative Ogg origin"))?,
                    )
                    .ok_or_else(|| invalid("Invalid Ogg length"))?,
                );
            }
        }
        // Without encoder trim metadata the MPEG demuxer can mistake a bitrate
        // estimate for a sample count and trim valid final packets.
        if packet_length {
            length = track
                .num_frames
                .map_or(FrameLength::Unknown, FrameLength::Estimated);
        }
        let preroll = if matches!(
            params.codec,
            CODEC_ID_AAC
                | CODEC_ID_MP1
                | CODEC_ID_MP2
                | CODEC_ID_MP3
                | CODEC_ID_OPUS
                | CODEC_ID_VORBIS
        ) {
            16384
        } else {
            0
        };
        let flac = if format == FORMAT_ID_MKV && params.codec != CODEC_ID_OPUS {
            if params.codec != CODEC_ID_FLAC {
                return Err(unsupported(
                    "Matroska audio needs a verified presentation timeline for this codec",
                ));
            }
            let info = crate::flac::StreamInfo::read(params.extra_data.as_deref())?;
            length = info
                .length
                .map_or(FrameLength::Unknown, FrameLength::Declared);
            Some(info)
        } else {
            None
        };
        // The MKV demuxer may return the next block for a timestamp between
        // undurationed blocks. Start at least one full FLAC frame earlier.
        let preroll = flac
            .as_ref()
            .map_or(preroll, |f| u64::from(f.max_block) + u64::from(rate) / 100);
        let decoder = codecs()
            .make_audio_decoder(&params, &Default::default())
            .map_err(provider_error)?;
        Ok(Self {
            reader: source.reader,
            decoder,
            stream_id: id,
            timebase,
            origin,
            rate,
            length,
            cursor: 0,
            preroll,
            flac,
            packet_length,
            prepared,
            coded_mpeg_frames,
            seek_ceiling: coded_mpeg_frames.and(track.num_frames),
            decoded_end: 0,
            shared_seek_end,
            gain,
            samples: Vec::new(),
        })
    }
}
impl ReadAudio for SymphoniaReader {
    fn start_from_origin(&mut self, frame: u64, _: &dyn Fn() -> bool) -> io::Result<()> {
        if self.length.exact().is_some_and(|n| frame > n) {
            return Err(invalid("Seek past source boundary"));
        }
        self.shared_seek_end = None;
        self.cursor = frame;
        Ok(())
    }
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn length(&self) -> FrameLength {
        self.length
    }
    fn stream_id(&self) -> u32 {
        self.stream_id
    }
    /// Resolve an initially unknown or estimated length for a fixed-size consumer.
    /// This reads through EOF and restores the original presentation cursor.
    fn require_length(&mut self, alive: &dyn Fn() -> bool) -> io::Result<u64> {
        if let Some(n) = self.length.exact() {
            return Ok(n);
        }
        let prepared = self.prepared.clone();
        let _guard = prepared.as_ref().map(|p| p.lock(alive)).transpose()?;
        if let Some(&frames) = prepared.as_ref().and_then(|p| p.length.get()) {
            self.length = FrameLength::Measured(frames);
            return Ok(frames);
        }
        let before = self.cursor;
        if self.packet_length && before == 0 {
            let mut n = 0u64;
            while let Some(packet) = self.reader.next_packet().map_err(provider_error)? {
                crate::check_active(alive)?;
                let duration = self.coded_mpeg_frames.unwrap_or(packet.dur.get());
                n = n
                    .checked_add(duration)
                    .ok_or_else(|| invalid("Frame count overflow"))?;
            }
            self.length = FrameLength::Measured(n);
            self.cursor = n;
        } else {
            while self.next_block(alive)?.is_some() {
                crate::check_active(alive)?;
            }
        }
        let frames = self.cursor;
        self.seek(before, alive)?;
        if let Some(prepared) = prepared.as_ref() {
            let _ = prepared.length.set(frames);
        }
        Ok(frames)
    }
    fn seek(&mut self, frame: u64, _alive: &dyn Fn() -> bool) -> io::Result<()> {
        if self.length.exact().is_some_and(|len| frame > len) {
            return Err(invalid("Seek past source boundary"));
        }
        if self.cursor == frame {
            return Ok(());
        }
        if self.length.exact() != Some(frame) {
            let scale = i128::from(self.timebase.numer.get()) * i128::from(self.rate);
            let ts = ((i128::from(frame) - i128::from(self.preroll))
                * i128::from(self.timebase.denom.get())
                / scale
                + i128::from(self.origin))
            .max(i128::from(self.origin.min(0)));
            let ts = self.seek_ceiling.map_or(ts, |limit| {
                ts.min(i128::from(limit.saturating_sub(self.preroll)))
            });
            let ts = self
                .shared_seek_end
                .map_or(ts, |end| ts.min(i128::from(end)));
            let target: i64 = ts.try_into().map_err(|_| invalid("Seek overflow"))?;
            self.reader
                .seek(
                    SeekMode::Accurate,
                    SeekTo::Timestamp {
                        ts: Timestamp::new(target),
                        track_id: self.stream_id,
                    },
                )
                .map_err(provider_error)?;
            self.decoder.reset();
            self.decoded_end = 0;
        }
        self.cursor = frame;
        Ok(())
    }
    /// Borrows the reader's reusable sample storage until the next mutable call.
    fn next_block(&mut self, alive: &dyn Fn() -> bool) -> io::Result<Option<PcmBlock<'_>>> {
        if self.length.exact() == Some(self.cursor) {
            return Ok(None);
        }
        let Some((layout, range)) = self.decode_packet(alive)? else {
            return Ok(None);
        };
        let first_frame = self.cursor;
        self.cursor = self
            .cursor
            .checked_add((range.len() / layout.count()) as u64)
            .ok_or_else(|| invalid("Frame cursor overflow"))?;
        Ok(Some(PcmBlock {
            first_frame,
            layout,
            samples: &self.samples[range],
        }))
    }
}
impl SymphoniaReader {
    fn decode_packet(
        &mut self,
        alive: &dyn Fn() -> bool,
    ) -> io::Result<Option<(ChannelLayout, Range<usize>)>> {
        loop {
            crate::check_active(alive)?;
            let Some(mut packet) = self.reader.next_packet().map_err(provider_error)? else {
                if self.length.exact().is_some_and(|n| self.cursor < n) {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Source ended before its declared length",
                    ));
                }
                if self.cursor > self.decoded_end {
                    return Err(invalid("Seek beyond decoded end of stream"));
                }
                self.length = FrameLength::Measured(self.cursor);
                return Ok(None);
            };
            if packet.track_id != self.stream_id {
                continue;
            }
            let first = (i128::from(packet.pts.get()) - i128::from(self.origin))
                * i128::from(self.timebase.numer.get())
                * i128::from(self.rate)
                / i128::from(self.timebase.denom.get())
                + i128::from(packet.trim_start.get());
            let first = if let Some(flac) = &self.flac {
                let exact = flac.first_frame(&packet.data)?;
                let tick = (u64::from(self.rate) * u64::from(self.timebase.numer.get()))
                    .div_ceil(u64::from(self.timebase.denom.get()));
                if (exact - first).abs() > i128::from(tick) {
                    return Err(unsupported(
                        "Matroska edit or discontinuity on FLAC timeline",
                    ));
                }
                exact
            } else {
                first
            };
            if self.shared_seek_end.is_some() && packet.dur.get() > 0 {
                let duration = i128::from(packet.dur.get())
                    * i128::from(self.timebase.numer.get())
                    * i128::from(self.rate)
                    / i128::from(self.timebase.denom.get());
                if first + duration < i128::from(self.cursor.saturating_sub(self.preroll)) {
                    continue;
                }
            }
            if let Some(frames) = self.coded_mpeg_frames {
                packet.dur = frames.into();
                packet.trim_end = Default::default();
            }
            let block = self.decoder.decode(&packet).map_err(provider_error)?;
            if block.frames() == 0 {
                continue;
            }
            let layout = ChannelLayout::from_provider(block.spec().channels())
                .ok_or_else(|| unsupported("Unsupported channel assignment"))?;
            let channels = layout.count();
            if !(1..=32).contains(&channels)
                || block.spec().rate() != self.rate
                || block.samples_interleaved() > 2_097_152
            {
                return Err(unsupported(
                    "Unsupported layout, rate change or oversized PCM block",
                ));
            }
            self.decoded_end = (first + block.frames() as i128)
                .max(0)
                .try_into()
                .map_err(|_| invalid("Frame boundary overflow"))?;
            let skip = i128::from(self.cursor) - first;
            if skip < 0 {
                return Err(invalid(format!(
                    "Discontinuous audio timestamps at frame {}",
                    self.cursor
                )));
            }
            if skip >= block.frames() as i128 {
                continue;
            }
            let skip = skip as usize;
            let count = (block.frames() - skip).min(
                self.length
                    .exact()
                    .and_then(|n| usize::try_from(n - self.cursor).ok())
                    .unwrap_or(usize::MAX),
            );
            self.samples.resize(block.samples_interleaved(), 0.);
            block.copy_to_slice_interleaved(&mut self.samples);
            let range = skip * channels..(skip + count) * channels;
            if self.gain != 1. {
                for v in &mut self.samples[range.clone()] {
                    *v *= self.gain
                }
            }
            return Ok(Some((layout, range)));
        }
    }
}
