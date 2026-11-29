//! Seekable linear PCM containers outside the standard demuxer registry.
//! Packetize the original data chunk at 64-bit offsets. The shared PCM codec
//! performs sample conversion for AU, RF64, BW64 and Sony Wave64.
use crate::{invalid, unsupported};
use std::io::{self, Read, Seek, SeekFrom};
use symphonia::core::{
    audio::{Channels, Position},
    codecs::{
        CodecParameters,
        audio::{AudioCodecId, AudioCodecParameters, well_known::*},
    },
    common::FourCc,
    errors::{Error, Result as DecodeResult, SeekErrorKind},
    formats::prelude::*,
    io::{MediaSource, MediaSourceStream},
    meta::{Metadata, MetadataLog},
};
const FRAMES: u64 = 2048;
const GUID_TAIL: [u8; 12] = [
    0xf3, 0xac, 0xd3, 0x11, 0x8c, 0xd1, 0, 0xc0, 0x4f, 0x8e, 0xdb, 0x8a,
];
const fn info(tag: [u8; 4], short_name: &'static str, long_name: &'static str) -> FormatInfo {
    FormatInfo {
        format: FormatId::new(FourCc::new(tag)),
        short_name,
        long_name,
    }
}
const AU: FormatInfo = info(*b".snd", "au", "Sun/NeXT audio");
const RF64: FormatInfo = info(*b"RF64", "rf64", "RF64");
const BW64: FormatInfo = info(*b"BW64", "bw64", "BW64");
const W64: FormatInfo = info(*b"riff", "wave64", "Sony Wave64");

fn bytes<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b)?;
    Ok(b)
}
struct Pcm {
    codec: AudioCodecId,
    rate: u32,
    channels: Channels,
    bits: u32,
    stride: u64,
}
fn layout(count: u16, mask: u32) -> io::Result<Channels> {
    if !(1..=32).contains(&count) {
        return Err(unsupported("PCM channel count"));
    }
    if mask != 0 {
        let pos = Position::from_bits(u64::from(mask))
            .filter(|m| m.bits().count_ones() == u32::from(count))
            .ok_or_else(|| invalid("Invalid speaker mask"))?;
        return Ok(Channels::Positioned(pos));
    }
    Ok(match count {
        1 => Channels::Positioned(Position::FRONT_CENTER),
        2 => Channels::Positioned(Position::FRONT_LEFT | Position::FRONT_RIGHT),
        _ => Channels::Discrete(count),
    })
}
fn au(r: &mut MediaSourceStream<'_>, len: u64) -> io::Result<(Pcm, u64, u64)> {
    let mut word = || bytes(r).map(u32::from_be_bytes);
    let offset = u64::from(word()?);
    let size = word()?;
    let (codec, bits) = match word()? {
        1 => (CODEC_ID_PCM_MULAW, 8),
        2 => (CODEC_ID_PCM_S8, 8),
        3 => (CODEC_ID_PCM_S16BE, 16),
        4 => (CODEC_ID_PCM_S24BE, 24),
        5 => (CODEC_ID_PCM_S32BE, 32),
        6 => (CODEC_ID_PCM_F32BE, 32),
        7 => (CODEC_ID_PCM_F64BE, 64),
        27 => (CODEC_ID_PCM_ALAW, 8),
        _ => return Err(unsupported("AU encoding")),
    };
    let rate = word()?;
    let count = u16::try_from(word()?).map_err(|_| invalid("AU channel count"))?;
    if !(24..=len).contains(&offset) {
        return Err(invalid("AU data offset"));
    }
    let size = if size == u32::MAX {
        len - offset
    } else {
        u64::from(size)
    };
    Ok((
        Pcm {
            codec,
            rate,
            channels: layout(count, 0)?,
            bits,
            stride: u64::from(count) * u64::from(bits / 8),
        },
        offset,
        size,
    ))
}
fn wave_format(r: &mut impl Read, size: u64) -> io::Result<Pcm> {
    if size < 16 {
        return Err(invalid("Short WAVE format chunk"));
    }
    let mut tag = u16::from_le_bytes(bytes(r)?);
    let count = u16::from_le_bytes(bytes(r)?);
    let rate = u32::from_le_bytes(bytes(r)?);
    let _byte_rate = bytes::<4>(r)?;
    let stride = u16::from_le_bytes(bytes(r)?);
    let bits = u16::from_le_bytes(bytes(r)?);
    let mut mask = 0;
    if tag == 0xfffe {
        if size < 40 || u16::from_le_bytes(bytes(r)?) < 22 {
            return Err(invalid("Short extensible WAVE format"));
        }
        let valid = u16::from_le_bytes(bytes(r)?);
        if valid != bits && valid != 0 {
            return Err(unsupported("WAVE valid bits differ from stored precision"));
        }
        mask = u32::from_le_bytes(bytes(r)?);
        let subtype = bytes::<16>(r)?;
        if subtype[2..] != [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71] {
            return Err(unsupported("WAVE subformat GUID"));
        }
        tag = u16::from_le_bytes([subtype[0], subtype[1]]);
    }
    let codec = match (tag, bits) {
        (1, 8) => CODEC_ID_PCM_U8,
        (1, 16) => CODEC_ID_PCM_S16LE,
        (1, 24) => CODEC_ID_PCM_S24LE,
        (1, 32) => CODEC_ID_PCM_S32LE,
        (3, 32) => CODEC_ID_PCM_F32LE,
        (3, 64) => CODEC_ID_PCM_F64LE,
        (6, 8) => CODEC_ID_PCM_ALAW,
        (7, 8) => CODEC_ID_PCM_MULAW,
        _ => return Err(unsupported("Extended WAVE encoding")),
    };
    if u32::from(stride) != u32::from(count) * u32::from(bits / 8) {
        return Err(invalid("Invalid WAVE frame alignment"));
    }
    Ok(Pcm {
        codec,
        rate,
        channels: layout(count, mask)?,
        bits: bits.into(),
        stride: stride.into(),
    })
}
fn wave(
    r: &mut MediaSourceStream<'_>,
    wide: bool,
    len: u64,
    alive: &dyn Fn() -> bool,
) -> io::Result<(Pcm, u64, u64)> {
    let (end, large_data) = if wide {
        if bytes::<12>(r)?
            != [
                0x2e, 0x91, 0xcf, 0x11, 0xa5, 0xd6, 0x28, 0xdb, 0x04, 0xc1, 0, 0,
            ]
        {
            return Err(invalid("Wave64 RIFF GUID"));
        }
        let size = u64::from_le_bytes(bytes(r)?);
        if bytes::<4>(r)? != *b"wave" || bytes::<12>(r)? != GUID_TAIL {
            return Err(invalid("Wave64 form GUID"));
        }
        (size, None)
    } else {
        if u32::from_le_bytes(bytes(r)?) != u32::MAX
            || bytes::<4>(r)? != *b"WAVE"
            || bytes::<4>(r)? != *b"ds64"
        {
            return Err(invalid("Missing extended WAVE size header"));
        }
        let size = u64::from(u32::from_le_bytes(bytes(r)?));
        if size < 28 {
            return Err(invalid("Short ds64 chunk"));
        }
        let end = u64::from_le_bytes(bytes(r)?)
            .checked_add(8)
            .ok_or_else(|| invalid("RF64 size overflow"))?;
        let data = u64::from_le_bytes(bytes(r)?);
        let _sample_count = bytes::<8>(r)?;
        if u32::from_le_bytes(bytes(r)?) != 0 {
            return Err(unsupported("RF64 ancillary chunk size table"));
        }
        let next = 20 + size.next_multiple_of(2);
        if next > end {
            return Err(invalid("ds64 exceeds RF64 extent"));
        }
        r.seek(SeekFrom::Start(next))?;
        (end, Some(data))
    };
    if end > len {
        return Err(invalid("Truncated extended WAVE"));
    }
    let mut format = None;
    for _ in 0..65536 {
        crate::check_active(alive)?;
        let header = r.stream_position()?;
        if header >= end {
            break;
        }
        let id = bytes::<4>(r)?;
        let (size, recognized) = if wide {
            let known = bytes::<12>(r)? == GUID_TAIL;
            (
                u64::from_le_bytes(bytes(r)?)
                    .checked_sub(24)
                    .ok_or_else(|| invalid("Wave64 chunk size"))?,
                known,
            )
        } else {
            let size = u32::from_le_bytes(bytes(r)?);
            (
                if size == u32::MAX {
                    if id != *b"data" {
                        return Err(unsupported("RF64 ancillary chunk size table"));
                    }
                    large_data.ok_or_else(|| invalid("Missing RF64 data size"))?
                } else {
                    size.into()
                },
                true,
            )
        };
        let offset = r.stream_position()?;
        if offset > end || size > end - offset {
            return Err(invalid("Chunk exceeds WAVE extent"));
        }
        if recognized && id == *b"fmt " {
            format = Some(wave_format(r, size)?);
        }
        if recognized && id == *b"data" {
            return Ok((
                format.ok_or_else(|| invalid("Missing WAVE format before data"))?,
                offset,
                size,
            ));
        }
        let next = (offset + size)
            .checked_next_multiple_of(if wide { 8 } else { 2 })
            .ok_or_else(|| invalid("WAVE alignment overflow"))?;
        r.seek(SeekFrom::Start(next))?;
    }
    Err(invalid("Missing WAVE data chunk"))
}

pub(super) struct LinearReader {
    source: MediaSourceStream<'static>,
    format: FormatInfo,
    tracks: [Track; 1],
    info: MediaInfo,
    metadata: MetadataLog,
    start: u64,
    stride: u64,
    block_frames: u64,
    frames: u64,
    cursor: u64,
}
impl LinearReader {
    /// Symphonia provides WAVE's block alignment and decoded geometry, but
    /// its RIFF seek multiplies a frame index by the *compressed block* size.
    /// Reuse its parsed track and use whole compressed blocks for disk offsets.
    pub(super) fn adpcm(mut demux: Box<dyn FormatReader>) -> io::Result<Self> {
        let track = demux.tracks()[0].clone();
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| invalid("Missing ADPCM parameters"))?;
        let block_frames = params
            .frames_per_block
            .filter(|n| *n > 0)
            .ok_or_else(|| invalid("Missing ADPCM block geometry"))?;
        let frames = track
            .num_frames
            .ok_or_else(|| invalid("Missing WAVE frame count"))?;
        let format = *demux.format_info();
        let first = demux
            .next_packet()
            .map_err(crate::provider_error)?
            .ok_or_else(|| invalid("Empty ADPCM data"))?;
        let blocks = first.dur.get() / block_frames;
        if blocks == 0 || !(first.data.len() as u64).is_multiple_of(blocks) {
            return Err(invalid("Invalid ADPCM packet geometry"));
        }
        let stride = first.data.len() as u64 / blocks;
        let mut source = demux.into_inner();
        let start = source
            .stream_position()?
            .checked_sub(first.data.len() as u64)
            .ok_or_else(|| invalid("Invalid WAVE packet offset"))?;
        let total_bytes = frames
            .div_ceil(block_frames)
            .checked_mul(stride)
            .ok_or_else(|| invalid("WAVE data size overflow"))?;
        if stride == 0
            || source
                .byte_len()
                .is_none_or(|len| len.saturating_sub(start) < total_bytes)
        {
            return Err(invalid("Truncated ADPCM data"));
        }
        source.seek(SeekFrom::Start(start))?;
        Ok(Self {
            source,
            format,
            info: MediaInfo::from_track(&track),
            tracks: [track],
            metadata: MetadataLog::default(),
            start,
            stride,
            block_frames,
            frames,
            cursor: 0,
        })
    }
    pub(super) fn open(
        mut source: MediaSourceStream<'static>,
        marker: [u8; 4],
        alive: &dyn Fn() -> bool,
    ) -> io::Result<Self> {
        let len = source
            .byte_len()
            .ok_or_else(|| unsupported("Linear PCM requires a seekable file"))?;
        source.seek(SeekFrom::Start(4))?;
        let (format, (pcm, start, size)) = match &marker {
            b".snd" => (AU, au(&mut source, len)?),
            b"RF64" => (RF64, wave(&mut source, false, len, alive)?),
            b"BW64" => (BW64, wave(&mut source, false, len, alive)?),
            b"riff" => (W64, wave(&mut source, true, len, alive)?),
            _ => return Err(unsupported("Unrecognized linear PCM container")),
        };
        if !(8000..=384000).contains(&pcm.rate) || size > len - start || size % pcm.stride != 0 {
            return Err(invalid("Invalid PCM rate or data extent"));
        }
        let frames = size / pcm.stride;
        let mut params = AudioCodecParameters::new();
        params
            .for_codec(pcm.codec)
            .with_sample_rate(pcm.rate)
            .with_channels(pcm.channels)
            .with_bits_per_sample(pcm.bits)
            .with_max_frames_per_packet(FRAMES);
        let mut track = Track::new(0);
        track
            .with_codec_params(CodecParameters::Audio(params))
            .with_num_frames(frames)
            .with_duration(Duration::from(frames));
        let info = MediaInfo::from_track(&track);
        source.seek(SeekFrom::Start(start))?;
        Ok(Self {
            source,
            format,
            tracks: [track],
            info,
            metadata: MetadataLog::default(),
            start,
            stride: pcm.stride,
            block_frames: 1,
            frames,
            cursor: 0,
        })
    }
}
impl FormatReader for LinearReader {
    fn format_info(&self) -> &FormatInfo {
        &self.format
    }
    fn media_info(&self) -> &MediaInfo {
        &self.info
    }
    fn metadata(&mut self) -> Metadata<'_> {
        self.metadata.metadata()
    }
    fn tracks(&self) -> &[Track] {
        &self.tracks
    }
    fn next_packet(&mut self) -> DecodeResult<Option<Packet>> {
        let capacity = if self.block_frames == 1 {
            FRAMES
        } else {
            self.block_frames
        };
        let count = (self.frames - self.cursor).min(capacity);
        if count == 0 {
            return Ok(None);
        }
        let blocks = count.div_ceil(self.block_frames);
        let mut bytes = vec![0; (blocks * self.stride) as usize];
        self.source.read_exact(&mut bytes)?;
        let ts = self.cursor;
        self.cursor += count;
        Ok(Some(Packet::new(
            0,
            Timestamp::new(ts as i64),
            Duration::from(blocks * self.block_frames),
            bytes.into_boxed_slice(),
        )))
    }
    fn seek(&mut self, _mode: SeekMode, to: SeekTo) -> DecodeResult<SeekedTo> {
        let ts = match to {
            SeekTo::Timestamp { ts, track_id: 0 } => ts,
            SeekTo::Time {
                time,
                track_id: None | Some(0),
            } => self.tracks[0]
                .time_base
                .and_then(|tb| tb.calc_timestamp(time))
                .ok_or(Error::SeekError(SeekErrorKind::OutOfRange))?,
            _ => return Err(Error::SeekError(SeekErrorKind::InvalidTrack)),
        };
        let cursor = u64::try_from(ts.get())
            .ok()
            .filter(|&n| n <= self.frames)
            .ok_or(Error::SeekError(SeekErrorKind::OutOfRange))?;
        let block = cursor / self.block_frames;
        self.source
            .seek(SeekFrom::Start(self.start + block * self.stride))?;
        self.cursor = block * self.block_frames;
        Ok(SeekedTo {
            track_id: 0,
            required_ts: ts,
            actual_ts: Timestamp::new(self.cursor as i64),
        })
    }
    fn into_inner<'s>(self: Box<Self>) -> MediaSourceStream<'s>
    where
        Self: 's,
    {
        self.source
    }
}
