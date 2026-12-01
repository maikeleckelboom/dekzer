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
    alive: &dyn Fn() -> bool,
) -> io::Result<(ContainerRevision, AudioRevision)> {
    let mut remaining = file.metadata()?.len();
    let mut input = BufReader::with_capacity(128 << 10, file);
    let mut raw = Sha256::new();
    let mut flac = Sha256::new();
    flac.update(b"Dekzer native FLAC audio v1\0");
    let mut qualified = false;
    if remaining >= 4 {
        let mut marker = [0; 4];
        input.read_exact(&mut marker)?;
        remaining -= 4;
        raw.update(marker);
        if marker == *b"fLaC" {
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
                // Preserve all interpretation-bearing blocks verbatim. Ignore
                // only PADDING and PICTURE. Normalize the final-block bit.
                let audio = if matches!(kind, 1 | 6) {
                    None
                } else {
                    flac.update([kind, header[1], header[2], header[3]]);
                    Some(&mut flac)
                };
                consume(&mut input, size, &mut raw, audio, alive)?;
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
    consume(
        &mut input,
        remaining,
        &mut raw,
        qualified.then_some(&mut flac),
        alive,
    )?;
    if !input.fill_buf()?.is_empty() {
        return Err(invalid("Source length changed during verification"));
    }
    let revision = ContainerRevision(raw.finalize().into());
    Ok((
        revision,
        if qualified {
            AudioRevision::FlacAudioV1(flac.finalize().into())
        } else {
            AudioRevision::Container(revision)
        },
    ))
}

fn consume(
    input: &mut impl BufRead,
    mut size: u64,
    raw: &mut Sha256,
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
        raw.update(&buffer[..count]);
        if let Some(hash) = audio.as_mut() {
            hash.update(&buffer[..count]);
        }
        input.consume(count);
        size -= count as u64;
    }
    Ok(())
}
