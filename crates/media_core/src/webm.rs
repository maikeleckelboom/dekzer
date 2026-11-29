//! Exact 48 kHz Opus coordinates in finite Matroska clusters. Symphonia's
//! container timestamps have tick precision and omit DiscardPadding. Index
//! selected packet extents and TOCs, skipping video and encoded audio bodies.
use crate::{invalid, unsupported};
use std::{
    io::{self, Read, Seek},
    sync::Arc,
};
use symphonia::core::{
    errors::{Error, Result as DecodeResult, SeekErrorKind},
    formats::prelude::*,
    io::{MediaSource, MediaSourceStream},
    meta::{Metadata, MetadataLog},
};

const SEGMENT: u64 = 0x18538067;
const CLUSTER: u64 = 0x1f43b675;
const MAX_PACKETS: usize = 1_000_000;
#[derive(Clone, Copy)]
struct Element {
    id: u64,
    data: u64,
    end: u64,
}
fn vint(r: &mut impl Read, keep_marker: bool) -> io::Result<(u64, bool)> {
    let mut b = [0];
    r.read_exact(&mut b)?;
    let width = b[0].leading_zeros() + 1;
    if width > 8 || (keep_marker && width > 4) {
        return Err(invalid("Invalid EBML integer width"));
    }
    let mut value = u64::from(if keep_marker {
        b[0]
    } else {
        b[0] & (0xffu8.checked_shr(width).unwrap_or(0))
    });
    for _ in 1..width {
        r.read_exact(&mut b)?;
        value = (value << 8) | u64::from(b[0])
    }
    Ok((value, !keep_marker && value == (1u64 << (7 * width)) - 1))
}
fn element(r: &mut MediaSourceStream<'_>, pos: u64, end: u64) -> io::Result<Element> {
    crate::seek_file(r, pos)?;
    let (id, _) = vint(r, true)?;
    let (size, unknown) = vint(r, false)?;
    let data = r.stream_position()?;
    if data > end || (!unknown && size > end - data) {
        return Err(invalid("EBML element exceeds parent"));
    }
    if unknown && id != SEGMENT {
        return Err(unsupported("Unknown-sized Matroska child element"));
    }
    Ok(Element {
        id,
        data,
        end: if unknown { end } else { data + size },
    })
}
fn children(
    r: &mut MediaSourceStream<'_>,
    parent: Element,
    alive: &dyn Fn() -> bool,
    mut visit: impl FnMut(&mut MediaSourceStream<'_>, Element) -> io::Result<()>,
) -> io::Result<()> {
    let mut pos = parent.data;
    while pos < parent.end {
        crate::check_active(alive)?;
        let e = element(r, pos, parent.end)?;
        visit(r, e)?;
        pos = e.end;
    }
    Ok(())
}
fn integer(r: &mut MediaSourceStream<'_>, e: Element) -> io::Result<u64> {
    let size = e.end - e.data;
    if size > 8 {
        return Err(invalid("Oversized EBML integer"));
    }
    let mut buf = [0u8; 8];
    r.read_exact(&mut buf[8 - size as usize..])?;
    Ok(u64::from_be_bytes(buf))
}
fn opus_frames(toc: u8, second: u8) -> io::Result<u32> {
    let frame = match toc >> 3 {
        i @ 0..=11 => [480, 960, 1920, 2880][usize::from(i % 4)],
        i @ 12..=15 => [480, 960][usize::from(i % 2)],
        i => [120, 240, 480, 960][usize::from(i % 4)],
    };
    let count = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => u32::from(second & 63),
    };
    let frames = frame * count;
    if !(120..=5760).contains(&frames) {
        return Err(invalid("Invalid Opus packet duration"));
    }
    Ok(frames)
}
struct Span {
    offset: u64,
    first: u64,
    size: u32,
    frames: u32,
}
struct Index {
    id: u32,
    scale: u64,
    delay: u16,
    track_checked: bool,
    clock_origin: Option<i128>,
    spans: Vec<Span>,
    frames: u64,
    padding: u32,
}
impl Index {
    fn tracks(
        &mut self,
        r: &mut MediaSourceStream<'_>,
        e: Element,
        alive: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        children(r, e, alive, |r, entry| {
            if entry.id != 0xae {
                return Ok(());
            }
            let (mut number, mut delay, mut altered) = (0, 0, false);
            children(r, entry, alive, |r, field| {
                match field.id {
                    0xd7 => number = integer(r, field)?,
                    0x56aa => delay = integer(r, field)?,
                    0x6d80 | 0x23314f | 0x537f => altered = true,
                    _ => {}
                }
                Ok(())
            })?;
            if number == u64::from(self.id) {
                if self.track_checked {
                    return Err(invalid("Duplicate Matroska track number"));
                }
                let frames = (u128::from(delay) * 48000 + 500_000_000) / 1_000_000_000;
                if altered || frames != u128::from(self.delay) {
                    return Err(unsupported(
                        "Unsupported Opus track encoding, scale or delay",
                    ));
                }
                self.track_checked = true;
            }
            Ok(())
        })
    }
    fn cluster(
        &mut self,
        r: &mut MediaSourceStream<'_>,
        e: Element,
        alive: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        let mut timestamp = None;
        children(r, e, alive, |r, child| {
            match child.id {
                0xe7 => timestamp = Some(integer(r, child)?),
                0xa3 => self.block(r, child, timestamp, 0)?,
                0xa0 => {
                    let (mut data, mut padding, mut state) = (None, 0, false);
                    children(r, child, alive, |r, field| {
                        match field.id {
                            0xa1 => {
                                if data.replace(field).is_some() {
                                    return Err(invalid("Duplicate Matroska block"));
                                }
                            }
                            0x75a2 => {
                                let size = field.end - field.data;
                                let value = integer(r, field)?;
                                if size > 0 && value & (1 << (8 * size - 1)) != 0 {
                                    padding = -1
                                } else {
                                    padding = i64::try_from(value)
                                        .map_err(|_| invalid("Invalid discard padding"))?
                                }
                            }
                            0xa4 => state = true,
                            _ => {}
                        }
                        Ok(())
                    })?;
                    if let Some(block) = data {
                        self.block(r, block, timestamp, if state { -1 } else { padding })?
                    }
                }
                _ => {}
            }
            Ok(())
        })
    }
    fn block(
        &mut self,
        r: &mut MediaSourceStream<'_>,
        e: Element,
        cluster: Option<u64>,
        padding: i64,
    ) -> io::Result<()> {
        crate::seek_file(r, e.data)?;
        let extent = e.end - e.data;
        let track = vint(&mut (&mut *r).take(extent), false)?.0;
        if e.end.saturating_sub(r.stream_position()?) < 3 {
            return Err(invalid("Short Matroska block header"));
        }
        if track != u64::from(self.id) {
            return Ok(());
        }
        if self.spans.len() >= MAX_PACKETS {
            return Err(unsupported("Opus packet index exceeds one million packets"));
        }
        if padding < 0 || self.padding != 0 {
            return Err(unsupported(
                "Nonterminal Opus discard or codec state change",
            ));
        }
        let mut head = [0; 3];
        r.read_exact(&mut head)?;
        if head[2] & 6 != 0 {
            return Err(unsupported("Laced Matroska Opus blocks"));
        }
        let ts = i128::from(cluster.ok_or_else(|| invalid("Missing cluster timestamp"))?)
            + i128::from(i16::from_be_bytes([head[0], head[1]]));
        let ns = ts * i128::from(self.scale);
        let origin = *self.clock_origin.get_or_insert(ns);
        if ((ns - origin) * 48000 - i128::from(self.frames) * 1_000_000_000).abs()
            > i128::from(self.scale) * 48000
        {
            return Err(unsupported("Discontinuous Matroska Opus timestamps"));
        }
        let offset = r.stream_position()?;
        let size = e
            .end
            .checked_sub(offset)
            .ok_or_else(|| invalid("Short Opus block"))?;
        if !(1..=65536).contains(&size) {
            return Err(invalid("Invalid Opus block size"));
        }
        let mut toc = [0; 2];
        r.read_exact(&mut toc[..size.min(2) as usize])?;
        let frames = opus_frames(toc[0], toc[1])?;
        self.padding = u32::try_from((i128::from(padding) * 48000 + 500_000_000) / 1_000_000_000)
            .map_err(|_| invalid("Invalid Opus padding"))?;
        if self.padding > frames {
            return Err(unsupported("Discard exceeds Opus packet"));
        }
        self.spans.push(Span {
            offset,
            first: self.frames,
            size: size as u32,
            frames,
        });
        self.frames += u64::from(frames);
        Ok(())
    }
}
#[derive(Clone)]
pub(super) struct PacketIndex {
    spans: Arc<[Span]>,
    end: u64,
}
pub(super) struct OpusPackets {
    stream: MediaSourceStream<'static>,
    packets: Arc<[Span]>,
    next: usize,
    track: [Track; 1],
    info: MediaInfo,
    format: FormatInfo,
    meta: MetadataLog,
}
impl OpusPackets {
    pub(super) fn open(
        reader: Box<dyn FormatReader>,
        mut track: Track,
        delay: u16,
        prepared: Option<&crate::preparation::Prepared>,
        alive: &dyn Fn() -> bool,
    ) -> io::Result<(Box<dyn FormatReader>, u64)> {
        let format = *reader.format_info();
        let mut stream = reader.into_inner();
        let _guard = prepared.map(|p| p.lock(alive)).transpose()?;
        let index = if let Some(index) = prepared.and_then(|p| p.packets.get()) {
            index.clone()
        } else {
            let index = Self::index(&mut stream, track.id, delay, alive)?;
            if let Some(prepared) = prepared {
                let _ = prepared.packets.set(index.clone());
            }
            index
        };
        let end = index.end;
        track.time_base = TimeBase::try_new(1, 48000);
        track.num_frames = Some(end);
        let info = MediaInfo::from_track(&track);
        Ok((
            Box::new(Self {
                stream,
                packets: index.spans,
                next: 0,
                track: [track],
                info,
                format,
                meta: Default::default(),
            }),
            end,
        ))
    }
    fn index(
        stream: &mut MediaSourceStream<'_>,
        id: u32,
        delay: u16,
        alive: &dyn Fn() -> bool,
    ) -> io::Result<PacketIndex> {
        let len = stream
            .byte_len()
            .ok_or_else(|| unsupported("Opus packet indexing requires a file"))?;
        let mut index = Index {
            id,
            scale: 1_000_000,
            delay,
            track_checked: false,
            clock_origin: None,
            spans: Vec::new(),
            frames: 0,
            padding: 0,
        };
        let mut segment = false;
        children(
            stream,
            Element {
                id: 0,
                data: 0,
                end: len,
            },
            alive,
            |r, e| {
                if e.id != SEGMENT {
                    return Ok(());
                }
                if segment {
                    return Err(unsupported("Multiple Matroska segments"));
                }
                segment = true;
                children(r, e, alive, |r, child| {
                    match child.id {
                        0x1549a966 => children(r, child, alive, |r, field| {
                            if field.id == 0x2ad7b1 {
                                if !index.spans.is_empty() {
                                    return Err(unsupported("Timestamp scale follows audio"));
                                }
                                index.scale = integer(r, field)?;
                                if index.scale == 0 || index.scale > 1_000_000 {
                                    return Err(unsupported(
                                        "Unsupported Opus timestamp precision",
                                    ));
                                }
                            }
                            Ok(())
                        })?,
                        0x1654ae6b => index.tracks(r, child, alive)?,
                        CLUSTER => index.cluster(r, child, alive)?,
                        _ => {}
                    }
                    Ok(())
                })
            },
        )?;
        if !index.track_checked || index.spans.is_empty() {
            return Err(invalid("Missing Opus track or packets"));
        }
        let end = index.frames - u64::from(index.padding);
        Ok(PacketIndex {
            spans: index.spans.into(),
            end,
        })
    }
}
impl FormatReader for OpusPackets {
    fn format_info(&self) -> &FormatInfo {
        &self.format
    }
    fn media_info(&self) -> &MediaInfo {
        &self.info
    }
    fn tracks(&self) -> &[Track] {
        &self.track
    }
    fn metadata(&mut self) -> Metadata<'_> {
        self.meta.metadata()
    }
    fn seek(&mut self, _: SeekMode, to: SeekTo) -> DecodeResult<SeekedTo> {
        let SeekTo::Timestamp { ts, track_id } = to else {
            return Err(Error::SeekError(SeekErrorKind::Unseekable));
        };
        if track_id != self.track[0].id {
            return Err(Error::SeekError(SeekErrorKind::InvalidTrack));
        }
        let frame =
            u64::try_from(ts.get()).map_err(|_| Error::SeekError(SeekErrorKind::OutOfRange))?;
        self.next = self
            .packets
            .partition_point(|p| p.first + u64::from(p.frames) <= frame);
        let p = self
            .packets
            .get(self.next)
            .ok_or(Error::SeekError(SeekErrorKind::OutOfRange))?;
        Ok(SeekedTo {
            required_ts: ts,
            actual_ts: Timestamp::new(p.first as i64),
            track_id,
        })
    }
    fn next_packet(&mut self) -> DecodeResult<Option<Packet>> {
        let Some(p) = self.packets.get(self.next) else {
            return Ok(None);
        };
        crate::seek_file(&mut self.stream, p.offset)?;
        let mut bytes = vec![0; p.size as usize];
        self.stream.read_exact(&mut bytes)?;
        self.next += 1;
        Ok(Some(Packet::new(
            self.track[0].id,
            Timestamp::new(p.first as i64),
            Duration::from(p.frames),
            bytes,
        )))
    }
    fn into_inner<'s>(self: Box<Self>) -> MediaSourceStream<'s>
    where
        Self: 's,
    {
        self.stream
    }
}
