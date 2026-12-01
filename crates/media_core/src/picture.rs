//! Native FLAC PICTURE observations. Read bounded descriptors first and open
//! only a selected encoded payload on the same verified container revision.
use crate::{ContainerRevision, VerifiedSource, check_active, invalid, unsupported};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
};

#[derive(Debug)]
pub struct FlacPicture {
    pub ordinal: u32,
    pub picture_type: u32,
    pub mime: String,
    pub description: String,
    pub declared_width: u32,
    pub declared_height: u32,
    encoded_length: u32,
    revision: ContainerRevision,
    offset: u64,
}

impl FlacPicture {
    pub fn encoded_length(&self) -> u32 {
        self.encoded_length
    }
}

impl VerifiedSource {
    pub fn flac_pictures(&self, alive: &dyn Fn() -> bool) -> io::Result<Vec<FlacPicture>> {
        let file = self.reader()?;
        let size = file.metadata()?.len();
        let mut reader = BufReader::new(file);
        let mut marker = [0; 4];
        reader.read_exact(&mut marker)?;
        if marker != *b"fLaC" {
            return Err(unsupported("Picture inventory requires native FLAC"));
        }
        let mut pictures = Vec::new();
        for index in 0..1024 {
            check_active(alive)?;
            let mut h = [0; 4];
            reader.read_exact(&mut h)?;
            let kind = h[0] & 127;
            let length = u64::from(u32::from_be_bytes([0, h[1], h[2], h[3]]));
            let offset = reader.stream_position()?;
            let end = offset
                .checked_add(length)
                .filter(|&v| v <= size)
                .ok_or_else(|| invalid("Truncated FLAC metadata block"))?;
            if kind == 127 || (index == 0) != (kind == 0) || (kind == 0 && length != 34) {
                return Err(invalid("Invalid FLAC metadata block"));
            }
            if kind == 6 {
                if pictures.len() >= 128 {
                    return Err(unsupported(
                        "FLAC picture count exceeds the inventory limit",
                    ));
                }
                let mut block = reader.by_ref().take(length);
                let picture_type = number(&mut block)?;
                let mime = string(&mut block, 256)?;
                let description = string(&mut block, 8192)?;
                let declared_width = number(&mut block)?;
                let declared_height = number(&mut block)?;
                let _depth = number(&mut block)?;
                let _palette = number(&mut block)?;
                let encoded_length = number(&mut block)?;
                if u64::from(encoded_length) != block.limit() {
                    return Err(invalid("FLAC picture length disagrees with its block"));
                }
                pictures.push(FlacPicture {
                    ordinal: pictures.len() as u32,
                    picture_type,
                    mime,
                    description,
                    declared_width,
                    declared_height,
                    revision: self.revision(),
                    offset: end - u64::from(encoded_length),
                    encoded_length,
                });
            }
            if h[0] & 128 != 0 {
                return Ok(pictures);
            }
            reader.seek(SeekFrom::Start(end))?;
        }
        Err(unsupported(
            "FLAC metadata block count exceeds the inventory limit",
        ))
    }
    pub fn open_flac_picture(&self, picture: &FlacPicture) -> io::Result<PictureInput> {
        if self.revision() != picture.revision {
            return Err(invalid(
                "Embedded picture belongs to another container revision",
            ));
        }
        Ok(PictureInput {
            file: self.reader()?,
            offset: picture.offset,
            length: picture.encoded_length,
        })
    }
}
fn number(input: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_be_bytes(bytes))
}
fn string(input: &mut impl Read, limit: u32) -> io::Result<String> {
    let length = number(input)?;
    if length > limit {
        return Err(unsupported(
            "FLAC picture descriptor exceeds the text limit",
        ));
    }
    let mut bytes = vec![0; length as usize];
    input.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| invalid("Invalid FLAC picture text"))
}
pub struct PictureInput {
    file: File,
    offset: u64,
    length: u32,
}
impl PictureInput {
    /// Exact encoded byte range for a bounded streaming image decoder.
    pub fn into_range(self) -> (File, u64, u64) {
        (self.file, self.offset, u64::from(self.length))
    }
    /// SHA-256 of just the exact encoded payload. Identical images in different
    /// locations retain independent descriptors.
    pub fn digest(mut self, alive: &dyn Fn() -> bool) -> io::Result<[u8; 32]> {
        self.file.seek(SeekFrom::Start(self.offset))?;
        let mut remaining = self.length as usize;
        let mut bytes = [0; 32 << 10];
        let mut hash = Sha256::new();
        while remaining > 0 {
            check_active(alive)?;
            let n = remaining.min(bytes.len());
            self.file.read_exact(&mut bytes[..n])?;
            hash.update(&bytes[..n]);
            remaining -= n;
        }
        Ok(hash.finalize().into())
    }
}
