//! Independent, bounded WavPack blocks. Keep a sparse index of visited
//! headers. Seeking over an unseen region never decodes intervening blocks.
use crate::{AudioStream, ChannelLayout, FrameLength, PcmBlock, ReadAudio, invalid, unsupported};
use oxideav_wavpack::{WavPackBlockHeader, parse_block, parse_block_header};
use std::io::{self, Read};
use symphonia::core::io::MediaSourceStream;

struct Header {
    raw: [u8; 32],
    parsed: WavPackBlockHeader,
}
impl Header {
    fn read(source: &mut MediaSourceStream<'_>) -> io::Result<Self> {
        let mut raw = [0; 32];
        source.read_exact(&mut raw)?;
        let (parsed, _) = parse_block_header(&raw).map_err(|e| invalid(e.to_string()))?;
        if parsed.ck_size < 24 {
            return Err(invalid("Short WavPack header"));
        }
        if parsed.ck_size > 8 * 1024 * 1024 || parsed.block_samples > 524288 {
            return Err(unsupported("Oversized WavPack block"));
        }
        if !parsed.flags.is_standalone_block()
            || parsed.flags.hybrid
            || parsed.flags.raw & (1 << 31) != 0
            || parsed.track_number != 0
            || parsed.track_sub_index != 0
        {
            return Err(unsupported(
                "WavPack requires standalone lossless PCM blocks with 32-bit frame offsets",
            ));
        }
        Ok(Self { raw, parsed })
    }
    fn bytes(&self) -> u64 {
        u64::from(self.parsed.ck_size) + 8
    }
    fn end(&self) -> u64 {
        u64::from(self.parsed.block_index) + u64::from(self.parsed.block_samples)
    }
}
pub(super) struct WavPackReader {
    source: MediaSourceStream<'static>,
    rate: u32,
    bits: u32,
    layout: ChannelLayout,
    float: bool,
    precision: u32,
    length: u64,
    cursor: u64,
    offset: u64,
    block_start: u64,
    checkpoints: Vec<(u64, u64)>,
    encoded: Vec<u8>,
    samples: Vec<f32>,
}
impl WavPackReader {
    pub(super) fn open(mut source: MediaSourceStream<'static>) -> io::Result<Self> {
        let first = Header::read(&mut source)?;
        let h = &first.parsed;
        if h.block_index != 0 || h.block_samples == 0 {
            return Err(unsupported("Expected initial WavPack audio block"));
        }
        let rate = h
            .flags
            .standard_sample_rate()
            .ok_or_else(|| unsupported("Custom WavPack sample rate"))?;
        let length = h
            .total_samples_in_file()
            .ok_or_else(|| unsupported("WavPack has no declared frame count"))?
            .into();
        let bits = u32::from(h.flags.bytes_per_sample()) * 8;
        let precision = bits
            .checked_sub(u32::from(h.flags.left_shift))
            .filter(|&n| n > 0)
            .ok_or_else(|| invalid("Invalid WavPack precision"))?;
        if first.end() > length {
            return Err(invalid("WavPack block exceeds declared length"));
        }
        Ok(Self {
            source,
            rate,
            bits,
            precision,
            layout: ChannelLayout::Speakers(if h.flags.mono { 4 } else { 3 }),
            float: h.flags.float_data,
            length,
            cursor: 0,
            offset: 0,
            block_start: 0,
            checkpoints: vec![(0, 0)],
            encoded: Vec::new(),
            samples: Vec::new(),
        })
    }
    pub(super) fn properties(&self) -> AudioStream {
        AudioStream {
            id: 0,
            codec: Some("wavpack"),
            decoder: Some("oxideav-wavpack"),
            profile: Some(if self.float {
                "lossless-float"
            } else {
                "lossless-integer"
            }),
            sample_rate: Some(self.rate),
            bits_per_sample: Some(self.precision),
            channel_layout: Some(self.layout),
            bits_per_coded_sample: Some(self.precision),
            profile_code: None,
            language: None,
            time_base: Some((1, self.rate)),
            start_timestamp: Some(0),
            estimated_seconds: Some(self.length as f64 / f64::from(self.rate)),
        }
    }
    fn header_at(&mut self, offset: u64) -> io::Result<Header> {
        crate::seek_file(&mut self.source, offset)?;
        let h = Header::read(&mut self.source)?;
        let f = &h.parsed.flags;
        if h.parsed.block_samples == 0
            || h.end() > self.length
            || f.standard_sample_rate() != Some(self.rate)
            || usize::from(f.channels_in_block()) != self.layout.count()
            || u32::from(f.left_shift) != self.bits - self.precision
            || f.float_data != self.float
            || u32::from(f.bytes_per_sample()) * 8 != self.bits
        {
            return Err(invalid("WavPack stream geometry changed"));
        }
        Ok(h)
    }
    fn remember(&mut self, frame: u64, offset: u64) {
        if self.checkpoints.len() < 8192
            && frame.saturating_sub(self.checkpoints.last().unwrap().0) >= u64::from(self.rate) * 10
        {
            self.checkpoints.push((frame, offset));
        }
    }
}
impl ReadAudio for WavPackReader {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn length(&self) -> FrameLength {
        FrameLength::Declared(self.length)
    }
    fn require_length(&mut self, _: &dyn Fn() -> bool) -> io::Result<u64> {
        Ok(self.length)
    }
    fn stream_id(&self) -> u32 {
        0
    }
    fn seek(&mut self, frame: u64, alive: &dyn Fn() -> bool) -> io::Result<()> {
        if frame > self.length {
            return Err(invalid("Seek past WavPack end"));
        }
        if frame != self.length && frame != self.cursor {
            let i = self
                .checkpoints
                .partition_point(|&(first, _)| first <= frame)
                - 1;
            let (mut first, mut offset) = self.checkpoints[i];
            loop {
                crate::check_active(alive)?;
                let h = self.header_at(offset)?;
                if u64::from(h.parsed.block_index) != first {
                    return Err(invalid("Discontinuous WavPack block index"));
                }
                self.remember(first, offset);
                if frame < h.end() {
                    self.offset = offset;
                    self.block_start = first;
                    break;
                }
                first = h.end();
                offset = offset
                    .checked_add(h.bytes())
                    .ok_or_else(|| invalid("WavPack offset overflow"))?;
            }
        }
        self.cursor = frame;
        Ok(())
    }
    fn next_block(&mut self, _: &dyn Fn() -> bool) -> io::Result<Option<PcmBlock<'_>>> {
        if self.cursor == self.length {
            return Ok(None);
        }
        let h = self.header_at(self.offset)?;
        let start = u64::from(h.parsed.block_index);
        if start != self.block_start || !(start..h.end()).contains(&self.cursor) {
            return Err(invalid("Discontinuous WavPack data"));
        }
        self.remember(start, self.offset);
        self.encoded.resize(h.bytes() as usize, 0);
        self.encoded[..32].copy_from_slice(&h.raw);
        self.source.read_exact(&mut self.encoded[32..])?;
        let (block, _) = parse_block(&self.encoded).map_err(|e| invalid(e.to_string()))?;
        let (values, crc_ok) = block
            .decode_samples_muted()
            .map_err(|e| invalid(e.to_string()))?;
        if !crc_ok {
            return Err(invalid("WavPack block checksum mismatch"));
        }
        let channels = self.layout.count();
        if values.len() != h.parsed.block_samples as usize * channels {
            return Err(invalid("Incomplete WavPack block"));
        }
        self.samples.clear();
        if self.float {
            self.samples
                .extend(values.into_iter().map(|v| f32::from_bits(v as u32)))
        } else {
            let scale = 2f32.powi(1 - self.bits as i32);
            self.samples
                .extend(values.into_iter().map(|v| v as f32 * scale))
        }
        let first_frame = self.cursor;
        self.cursor = h.end();
        self.block_start = self.cursor;
        self.offset = self
            .offset
            .checked_add(h.bytes())
            .ok_or_else(|| invalid("WavPack offset overflow"))?;
        Ok(Some(PcmBlock {
            first_frame,
            layout: self.layout,
            samples: &self.samples[(first_frame - start) as usize * channels..],
        }))
    }
}
