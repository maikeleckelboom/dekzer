use super::{AudioRevision, ContainerRevision};
use crate::{check_active, invalid};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read},
};

/// Read each byte once, including ignored FLAC picture and padding payloads.
/// A malformed or unrecognized block layout takes the conservative raw key.
pub(super) fn revisions(
    file: &File,
    audio_only: bool,
    alive: &dyn Fn() -> bool,
) -> io::Result<(Option<ContainerRevision>, AudioRevision)> {
    let mut remaining = file.metadata()?.len();
    #[cfg(all(test, windows))]
    let file = super::reuse_tests::CountingReader(file);
    let mut input = BufReader::with_capacity(128 << 10, file);
    let mut raw = Sha256::new();
    let mut flac = Sha256::new();
    flac.update(b"Dekzer native FLAC audio v2\0");
    let mut qualified = false;
    let mut wave = None;
    let mut mpeg = None;
    if remaining >= 4 {
        let mut marker = [0; 4];
        input.read_exact(&mut marker)?;
        remaining -= 4;
        raw.update(marker);
        if marker == *b"RIFF" {
            wave = wave_revision(&mut input, &mut remaining, &mut raw, audio_only, alive)?;
        } else if marker.starts_with(b"ID3") || super::mpeg::frame_bytes(marker).is_some() {
            mpeg = super::mpeg::revision(marker, &mut input, &mut remaining, &mut raw, alive)?;
        } else if marker == *b"fLaC" {
            for index in 0..128 {
                if remaining < 4 {
                    break;
                }
                let mut header = [0; 4];
                input.read_exact(&mut header)?;
                remaining -= 4;
                raw.update(header);
                let kind = header[0] & 127;
                let size = u64::from(u32::from_be_bytes([0, header[1], header[2], header[3]]));
                if size > remaining
                    || kind > 6
                    || (index == 0) != (kind == 0)
                    || (kind == 0 && size != 34)
                {
                    break;
                }
                // Normalize only metadata with a known presentation-neutral
                // meaning. Unknown comments can describe channel layout or
                // decoder conventions, so retain their entire block.
                if kind == 4 && size <= 256 * 1024 {
                    let mut comment = vec![0; size as usize];
                    input.read_exact(&mut comment)?;
                    raw.update(&comment);
                    if descriptive_comments(&comment) != Some(true) {
                        flac.update([kind, header[1], header[2], header[3]]);
                        flac.update(&comment);
                    }
                } else {
                    let audio = if matches!(kind, 1 | 6) {
                        None
                    } else {
                        flac.update([kind, header[1], header[2], header[3]]);
                        Some(&mut flac)
                    };
                    consume(&mut input, size, Some(&mut raw), audio, alive)?;
                }
                remaining -= size;
                if header[0] & 128 != 0 {
                    if remaining >= 2 {
                        let mut sync = [0; 2];
                        input.read_exact(&mut sync)?;
                        remaining -= 2;
                        raw.update(sync);
                        qualified = sync[0] == 255 && sync[1] & 254 == 248;
                        flac.update([255]); // end of metadata
                        flac.update(sync);
                    }
                    break;
                }
            }
        }
    }
    // Only skip a second SHA-256 after the audio scheme is certain.
    // Unknown formats and malformed headers still need every raw byte.
    let keep_container = !(audio_only && (qualified || wave.is_some()));
    consume(
        &mut input,
        remaining,
        keep_container.then_some(&mut raw),
        qualified.then_some(&mut flac),
        alive,
    )?;
    if !input.fill_buf()?.is_empty() {
        return Err(invalid("Source length changed during verification"));
    }
    let revision = keep_container.then(|| ContainerRevision(raw.finalize().into()));
    Ok((
        revision,
        if let Some(mpeg) = mpeg {
            AudioRevision::Mp3AudioV1(mpeg)
        } else if let Some(wave) = wave {
            AudioRevision::PcmWaveV1(wave)
        } else if qualified {
            AudioRevision::FlacAudioV2(flac.finalize().into())
        } else {
            AudioRevision::Container(revision.ok_or_else(|| invalid("Missing raw fallback"))?)
        },
    ))
}

fn descriptive_comments(mut body: &[u8]) -> Option<bool> {
    fn count(input: &mut &[u8]) -> Option<usize> {
        Some(u32::from_le_bytes(*input.split_off(..4)?.first_chunk()?) as usize)
    }
    let vendor = count(&mut body)?;
    body.split_off(..vendor)?;
    let fields = count(&mut body)?;
    for _ in 0..fields {
        let length = count(&mut body)?;
        let field = body.split_off(..length)?;
        let eq = field.iter().position(|&b| b == b'=')?;
        if ![
            "TITLE",
            "ARTIST",
            "ALBUM",
            "ALBUMARTIST",
            "TRACKNUMBER",
            "DISCNUMBER",
            "DATE",
            "GENRE",
            "COMMENT",
            "ENCODER",
            "COPYRIGHT",
            "COMPOSER",
            "TRACKTOTAL",
            "DISCTOTAL",
        ]
        .iter()
        .any(|key| field[..eq].eq_ignore_ascii_case(key.as_bytes()))
        {
            return Some(false);
        }
    }
    Some(body.is_empty())
}

/// Qualify ordinary PCM/IEEE-float WAVE only. Keep the entire format chunk
/// and data payload. Unknown chunks, multiple data sections, and non-INFO
/// LISTs may affect interpretation and retain the full-container key.
fn wave_revision(
    input: &mut impl BufRead,
    remaining: &mut u64,
    raw: &mut Sha256,
    audio_only: bool,
    alive: &dyn Fn() -> bool,
) -> io::Result<Option<[u8; 32]>> {
    let mut wave = Sha256::new();
    wave.update(b"Dekzer PCM WAVE audio v1\0");
    let mut header = [0; 8];
    if *remaining < 8 {
        return Ok(None);
    }
    input.read_exact(&mut header)?;
    raw.update(header);
    *remaining -= 8;
    if u64::from(u32::from_le_bytes(header[..4].try_into().unwrap())) != *remaining + 4
        || header[4..] != *b"WAVE"
    {
        return Ok(None);
    }
    let mut format = false;
    let mut samples = false;
    for index in 0..128 {
        if *remaining == 0 {
            return Ok((format && samples).then(|| wave.finalize().into()));
        }
        if *remaining < 8 {
            break;
        }
        input.read_exact(&mut header)?;
        raw.update(header);
        *remaining -= 8;
        let length = u64::from(u32::from_le_bytes(header[4..].try_into().unwrap()));
        let pad = length & 1;
        if length + pad > *remaining {
            break;
        }
        let mut size = length;
        let audio = match &header[..4] {
            b"fmt " if !format && (16..=1024).contains(&size) => {
                let mut encoding = [0; 2];
                input.read_exact(&mut encoding)?;
                raw.update(encoding);
                *remaining -= 2;
                size -= 2;
                if !matches!(u16::from_le_bytes(encoding), 1 | 3) {
                    break;
                }
                wave.update(header);
                wave.update(encoding);
                format = true;
                Some(&mut wave)
            }
            b"data" if format && !samples && size != 0 => {
                wave.update(header);
                samples = true;
                Some(&mut wave)
            }
            b"LIST" if size >= 4 => {
                let mut kind = [0; 4];
                input.read_exact(&mut kind)?;
                raw.update(kind);
                *remaining -= 4;
                size -= 4;
                if kind != *b"INFO" {
                    break;
                }
                None
            }
            b"JUNK" | b"PAD " | b"id3 " | b"ID3 " => None,
            _ => break,
        };
        // Preserve the existing 128-chunk parsing limit. Until a complete
        // recognized layout is certain, a later chunk can force raw fallback.
        let skip = audio_only && format && samples && index < 127 && *remaining == size + pad;
        consume(input, size, (!skip).then_some(&mut *raw), audio, alive)?;
        consume(input, pad, (!skip).then_some(&mut *raw), None, alive)?;
        *remaining -= size + pad;
    }
    Ok(None)
}

fn consume(
    input: &mut impl BufRead,
    mut size: u64,
    mut raw: Option<&mut Sha256>,
    mut audio: Option<&mut Sha256>,
    alive: &dyn Fn() -> bool,
) -> io::Result<()> {
    while size > 0 {
        check_active(alive)?;
        let buffer = input.fill_buf()?;
        if buffer.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let count = size.min(buffer.len() as u64) as usize;
        if let Some(hash) = raw.as_mut() {
            hash.update(&buffer[..count]);
        }
        if let Some(hash) = audio.as_mut() {
            hash.update(&buffer[..count]);
        }
        input.consume(count);
        size -= count as u64;
    }
    Ok(())
}
