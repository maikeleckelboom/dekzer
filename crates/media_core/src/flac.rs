//! RFC 9639 frame coordinates for FLAC inside a lower resolution container.
use crate::invalid;
use std::io;

pub(super) struct StreamInfo {
    pub max_block: u16,
    pub length: Option<u64>,
}
impl StreamInfo {
    pub fn read(data: Option<&[u8]>) -> io::Result<Self> {
        let header = data
            .filter(|d| d.len() == 34)
            .ok_or_else(|| invalid("Missing FLAC STREAMINFO"))?;
        let max_block = u16::from_be_bytes([header[2], header[3]]);
        if max_block < 16 {
            return Err(invalid("Invalid FLAC block size"));
        }
        let frames = u64::from_be_bytes(header[10..18].try_into().unwrap()) & ((1 << 36) - 1);
        Ok(Self {
            max_block,
            length: (frames != 0).then_some(frames),
        })
    }
    pub fn first_frame(&self, packet: &[u8]) -> io::Result<i128> {
        if packet.len() < 6 || packet[0] != 0xff || packet[1] & 0xfe != 0xf8 {
            return Err(invalid("Invalid FLAC frame header"));
        }
        let first = packet[4];
        let leading = first.leading_ones() as usize;
        let mut n = match leading {
            0 => u64::from(first),
            2..=7 => u64::from(first & (0x7f >> leading)),
            _ => return Err(invalid("Invalid FLAC frame number")),
        };
        if leading > 0 {
            for &byte in packet
                .get(5..4 + leading)
                .ok_or_else(|| invalid("Truncated FLAC frame number"))?
            {
                if byte & 0xc0 != 0x80 {
                    return Err(invalid("Invalid FLAC frame number continuation"));
                }
                n = (n << 6) | u64::from(byte & 0x3f);
            }
        }
        Ok(i128::from(n)
            * if packet[1] & 1 == 0 {
                i128::from(self.max_block)
            } else {
                1
            })
    }
}
