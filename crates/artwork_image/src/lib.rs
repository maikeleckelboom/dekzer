//! Streaming JPEG/PNG thumbnails. The general image JPEG adapter buffers the
//! entire encoded file. Use its already-pinned zune codec directly on a file.
mod input;
use image::{DynamicImage, ImageDecoder, Limits, RgbImage, codecs::png::PngDecoder};
use input::Input;
use std::{
    fs::File,
    io::{BufRead, Read, Seek},
    path::Path,
};
use zune_core::{colorspace::ColorSpace, options::DecoderOptions};

const ENCODED_LIMIT: u64 = 64 << 20;
const DIMENSION: u32 = 8192;
const PIXEL_BUDGET: u64 = 96 << 20;

pub fn thumbnail_path(path: &Path, edge: u32) -> Option<DynamicImage> {
    from_file(File::open(path).ok()?, edge)
}
pub fn from_file(file: File, edge: u32) -> Option<DynamicImage> {
    let length = file.metadata().ok()?.len();
    from_range(file, 0, length, edge)
}
/// Decode one verified embedded payload without materializing its audio container.
pub fn from_range(file: File, offset: u64, length: u64, edge: u32) -> Option<DynamicImage> {
    let metadata = file.metadata().ok()?;
    if !metadata.is_file()
        || length > ENCODED_LIMIT
        || offset.checked_add(length)? > metadata.len()
        || !(1..=512).contains(&edge)
    {
        return None;
    }
    let mut reader = Input::new(file, offset, length).ok()?;
    let header = reader.fill_buf().ok()?;
    let image = if header.starts_with(b"\xff\xd8\xff") {
        jpeg(reader)?
    } else if header.starts_with(b"\x89PNG\r\n\x1a\n") {
        // The PNG decoder accounts for row and metadata buffers separately.
        let interlaced = *header.get(28)? != 0;
        let mut limits = Limits::default();
        limits.max_image_width = Some(DIMENSION);
        limits.max_image_height = Some(DIMENSION);
        limits.max_alloc = Some(16 << 20);
        let decoder = PngDecoder::with_limits(reader, limits).ok()?;
        let (w, h) = decoder.dimensions();
        if w > DIMENSION
            || h > DIMENSION
            || decoder
                .total_bytes()
                .checked_mul(if interlaced { 2 } else { 1 })?
                > PIXEL_BUDGET
        {
            return None;
        }
        DynamicImage::from_decoder(decoder).ok()?
    } else {
        return None;
    };
    Some(reduce(image, edge))
}
fn jpeg(mut reader: Input) -> Option<DynamicImage> {
    // Bound header payloads retained by the JPEG decoder. The file admission
    // limit independently bounds bytes after the first scan.
    if !jpeg_header(&mut reader) {
        return None;
    }
    reader.rewind().ok()?;
    let opts = DecoderOptions::default()
        .set_max_width(DIMENSION as usize)
        .set_max_height(DIMENSION as usize)
        .jpeg_set_max_scans(64)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(reader, opts);
    decoder.decode_headers().ok()?;
    let info = decoder.info()?;
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    let padded = u64::from(w.next_multiple_of(32)) * u64::from(h.next_multiple_of(32));
    let components = u64::from(info.components);
    let bytes = padded
        * (3 + if info.sof.is_progressive() {
            components * 2
        } else {
            0
        })
        + u64::from(w.next_multiple_of(32)) * 32 * components * 4;
    if w == 0 || h == 0 || w > DIMENSION || h > DIMENSION || bytes > PIXEL_BUDGET {
        return None;
    }
    let pixels = decoder.decode().ok()?;
    RgbImage::from_raw(w, h, pixels).map(DynamicImage::from)
}

fn jpeg_header(mut input: impl BufRead + Seek) -> bool {
    fn byte(input: &mut impl Read) -> Option<u8> {
        let mut b = [0];
        input.read_exact(&mut b).ok()?;
        Some(b[0])
    }
    let mut consumed = 0u64;
    let mut meta = 0u64;
    if byte(&mut input) != Some(0xff) || byte(&mut input) != Some(0xd8) {
        return false;
    }
    while consumed < 16 << 20 {
        if byte(&mut input) != Some(0xff) {
            return false;
        }
        let mut marker = byte(&mut input);
        while marker == Some(0xff) {
            consumed += 1;
            if consumed >= 16 << 20 {
                return false;
            }
            marker = byte(&mut input);
        }
        match marker {
            Some(0xda) => return true,
            Some(0xd9) | None => return false,
            Some(0x01 | 0xd0..=0xd7) => {
                consumed += 2;
                continue;
            }
            _ => {}
        }
        let mut size = [0; 2];
        if input.read_exact(&mut size).is_err() {
            return false;
        }
        let size = u64::from(u16::from_be_bytes(size));
        if size < 2 {
            return false;
        }
        if matches!(marker, Some(0xe0..=0xef | 0xfe)) {
            meta += size;
            if meta > 4 << 20 {
                return false;
            }
        }
        if input.seek_relative((size - 2) as i64).is_err() {
            return false;
        }
        consumed += size + 2;
    }
    false
}

pub fn reduce(image: image::DynamicImage, edge: u32) -> image::DynamicImage {
    if image.width() > edge || image.height() > edge {
        image.thumbnail(edge, edge)
    } else {
        image
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn large_encoded_source_keeps_dimensions_and_worker_limits() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        DynamicImage::new_rgb8(256, 128)
            .write_to(f.as_file_mut(), image::ImageFormat::Jpeg)
            .unwrap();
        f.as_file_mut().set_len(13 << 20).unwrap();
        let image = thumbnail_path(f.path(), 64).unwrap();
        assert_eq!((image.width(), image.height()), (64, 32));
        f.as_file_mut().set_len(ENCODED_LIMIT + 1).unwrap();
        assert!(thumbnail_path(f.path(), 64).is_none());
        f.as_file_mut().rewind().unwrap();
        f.write_all(b"broken").unwrap();
        f.as_file_mut().set_len(6).unwrap();
        assert!(thumbnail_path(f.path(), 64).is_none());
    }
}
