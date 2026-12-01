//! Qualify a complete MPEG Layer III frame chain. Preserve time, level and
//! unknown ID3 evidence. Descriptive tags and pictures can be edited in place.
use crate::check_active;
use sha2::{Digest, Sha256};
use std::io::{self, BufRead};

pub(super) fn frame_bytes(header: [u8; 4]) -> Option<u64> {
    let [sync, format, encoding, mode] = header;
    let version = (format >> 3) & 3;
    let bitrate = encoding >> 4;
    let rate = (encoding >> 2) & 3;
    if sync != 255
        || format & 0xe6 != 0xe2
        || version == 1
        || !(1..15).contains(&bitrate)
        || rate == 3
        || mode & 3 == 2
    {
        return None;
    }
    let rates = [44100, 48000, 32000];
    let (kbps, scale) = match version {
        3 => (
            [
                0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ],
            144000,
        ),
        2 => (
            [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
            144000,
        ),
        _ => (
            [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
            288000,
        ),
    };
    Some(kbps[bitrate as usize] * scale / rates[rate as usize] + u64::from((encoding >> 1) & 1))
}

fn synchsafe(size: [u8; 4]) -> Option<u64> {
    size.into_iter().try_fold(0, |n, byte| {
        (byte < 128).then_some((n << 7) + u64::from(byte))
    })
}

struct Input<'a, R> {
    bytes: &'a mut R,
    left: &'a mut u64,
    raw: &'a mut Sha256,
    alive: &'a dyn Fn() -> bool,
}

impl<R: BufRead> Input<'_, R> {
    fn header<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut bytes = [0; N];
        self.bytes.read_exact(&mut bytes)?;
        self.raw.update(bytes);
        *self.left -= N as u64;
        Ok(bytes)
    }

    fn consume(
        &mut self,
        mut count: u64,
        mut audio: Option<&mut Sha256>,
        zero_padding: bool,
    ) -> io::Result<bool> {
        while count != 0 {
            check_active(self.alive)?;
            let bytes = self.bytes.fill_buf()?;
            if bytes.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let n = count.min(bytes.len() as u64) as usize;
            let part = &bytes[..n];
            if zero_padding && part.iter().any(|b| *b != 0) {
                return Ok(false);
            }
            self.raw.update(part);
            if let Some(hash) = audio.as_mut() {
                hash.update(part);
            }
            self.bytes.consume(n);
            count -= n as u64;
            *self.left -= n as u64;
        }
        Ok(true)
    }

    fn tag(&mut self, version: u8, hash: &mut Sha256) -> io::Result<bool> {
        if !matches!(version, 3 | 4) || *self.left < 6 {
            return Ok(false);
        }
        let header = self.header::<6>()?;
        let Some(mut left) = synchsafe(header[2..].try_into().unwrap()) else {
            return Ok(false);
        };
        if header[..2] != [0, 0] || left > *self.left {
            return Ok(false);
        }
        for _ in 0..4096 {
            if left < 10 {
                return self.consume(left, None, true);
            }
            let frame = self.header::<10>()?;
            left -= 10;
            if frame == [0; 10] {
                return self.consume(left, None, true);
            }
            if !frame[..4]
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                || frame[8..] != [0, 0]
            {
                return Ok(false);
            }
            let size = frame[4..8].try_into().unwrap();
            let count = if version == 3 {
                u32::from_be_bytes(size).into()
            } else if let Some(n) = synchsafe(size) {
                n
            } else {
                return Ok(false);
            };
            if count == 0 || count > left {
                return Ok(false);
            }
            let descriptive = matches!(
                &frame[..4],
                b"APIC"
                    | b"TIT2"
                    | b"TPE1"
                    | b"TPE2"
                    | b"TALB"
                    | b"TRCK"
                    | b"TPOS"
                    | b"TCON"
                    | b"TYER"
                    | b"TDRC"
                    | b"TCOM"
                    | b"TCOP"
            );
            let retained = if descriptive {
                None
            } else {
                hash.update([version]);
                hash.update(frame);
                Some(&mut *hash)
            };
            self.consume(count, retained, false)?;
            left -= count;
        }
        Ok(false)
    }
}

pub(super) fn revision(
    marker: [u8; 4],
    bytes: &mut impl BufRead,
    left: &mut u64,
    raw: &mut Sha256,
    alive: &dyn Fn() -> bool,
) -> io::Result<Option<[u8; 32]>> {
    let mut src = Input {
        bytes,
        left,
        raw,
        alive,
    };
    let mut audio = Sha256::new();
    audio.update(b"Dekzer MPEG Layer III audio v1\0");
    let mut header = marker;
    if marker.starts_with(b"ID3") {
        if !src.tag(marker[3], &mut audio)? || *src.left < 4 {
            return Ok(None);
        }
        header = src.header()?;
    }
    audio.update([255]); // end of retained metadata
    loop {
        let Some(size) = frame_bytes(header) else {
            return Ok(None);
        };
        if size - 4 > *src.left {
            return Ok(None);
        }
        audio.update(header);
        src.consume(size - 4, Some(&mut audio), false)?;
        if *src.left == 0 {
            break;
        }
        if *src.left < 4 {
            return Ok(None);
        }
        header = src.header()?;
        if *src.left == 124 && header.starts_with(b"TAG") {
            // Only recognize ID3v1 at a checked frame boundary and end of file.
            src.consume(124, None, false)?;
            break;
        }
    }
    Ok(Some(audio.finalize().into()))
}
