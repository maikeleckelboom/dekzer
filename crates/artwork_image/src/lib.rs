//! Streaming JPEG/PNG renditions. The general image JPEG adapter buffers the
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

pub const ENCODED_LIMIT: u64 = 64 << 20;
/// The largest encoded image read whole into memory rather than streamed.
pub const MEMORY_LIMIT: usize = 12 << 20;
const DIMENSION: u32 = 8192;
const PIXEL_BUDGET: u64 = 96 << 20;

/// Fixed raster classes keep zoom/pan independent of decoding and cache keys.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Size {
    Thumbnail,
    Preview,
    Fullscreen,
    Original,
}

impl Size {
    fn edge(self) -> u32 {
        match self {
            Self::Thumbnail => 256,
            Self::Preview => 1600,
            Self::Fullscreen => 3840,
            Self::Original => DIMENSION,
        }
    }
}

pub struct Rendition {
    pub original_dimensions: (u32, u32),
    pub pixels: DynamicImage,
}

pub fn rendition(
    file: File,
    offset: u64,
    length: u64,
    size: Size,
    active: &dyn Fn() -> bool,
) -> Option<Rendition> {
    decode_range(file, offset, length, size.edge(), active)
}

pub fn thumbnail_path(path: &Path, edge: u32) -> Option<DynamicImage> {
    from_file(File::open(path).ok()?, edge)
}
pub fn from_file(file: File, edge: u32) -> Option<DynamicImage> {
    let length = file.metadata().ok()?.len();
    from_range(file, 0, length, edge)
}
/// Decode one verified embedded payload without materializing its audio container.
pub fn from_range(file: File, offset: u64, length: u64, edge: u32) -> Option<DynamicImage> {
    from_range_while(file, offset, length, edge, &|| true)
}

pub fn from_range_while(
    file: File,
    offset: u64,
    length: u64,
    edge: u32,
    active: &dyn Fn() -> bool,
) -> Option<DynamicImage> {
    if !(1..=512).contains(&edge) {
        return None;
    }
    decode_range(file, offset, length, edge, active).map(|result| result.pixels)
}

/// The pixel dimensions a rendition of this range reports, read from its
/// header alone, so a reader can lay an image out before decoding it.
pub fn dimensions(
    file: File,
    offset: u64,
    length: u64,
    active: &dyn Fn() -> bool,
) -> Option<(u32, u32)> {
    let metadata = file.metadata().ok()?;
    if !metadata.is_file()
        || length > ENCODED_LIMIT
        || offset.checked_add(length)? > metadata.len()
        || !active()
    {
        return None;
    }
    let mut reader = Input::new(file, offset, length, active).ok()?;
    let header = reader.fill_buf().ok()?;
    let fits =
        |(w, h): (u32, u32)| (w > 0 && h > 0 && w <= DIMENSION && h <= DIMENSION).then_some((w, h));
    if header.starts_with(b"\x89PNG\r\n\x1a\n") {
        // The signature is followed by the IHDR chunk: length, type, width, height.
        let field = |at: usize| Some(u32::from_be_bytes(header.get(at..at + 4)?.try_into().ok()?));
        return fits((field(16)?, field(20)?));
    }
    if !header.starts_with(b"\xff\xd8\xff") || !jpeg_header(&mut reader) {
        return None;
    }
    reader.rewind().ok()?;
    let opts = DecoderOptions::default()
        .set_max_width(DIMENSION as usize)
        .set_max_height(DIMENSION as usize);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(reader, opts);
    decoder.decode_headers().ok()?;
    let info = decoder.info()?;
    fits((u32::from(info.width), u32::from(info.height)))
}

fn decode_range(
    file: File,
    offset: u64,
    length: u64,
    edge: u32,
    active: &dyn Fn() -> bool,
) -> Option<Rendition> {
    let metadata = file.metadata().ok()?;
    if !metadata.is_file()
        || length > ENCODED_LIMIT
        || offset.checked_add(length)? > metadata.len()
        || !active()
    {
        return None;
    }
    let mut reader = Input::new(file, offset, length, active).ok()?;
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
    if !active() {
        return None;
    }
    let original_dimensions = (image.width(), image.height());
    let pixels = reduce(image, edge);
    active().then_some(Rendition {
        original_dimensions,
        pixels,
    })
}
fn jpeg(mut reader: Input<'_>) -> Option<DynamicImage> {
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

/// Reads `path` into memory, stopping one byte past [`MEMORY_LIMIT`] so an
/// oversized file is recognizable without reading all of it.
pub fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take((MEMORY_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn full_size_png_preserves_color_depth_and_detail_while_smaller_sizes_fit() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        let original = image::ImageBuffer::from_fn(1701, 200, |x, y| {
            image::Rgba([x as u16, y as u16, 30000, 65535])
        });
        DynamicImage::ImageRgba16(original.clone())
            .write_to(f.as_file_mut(), image::ImageFormat::Png)
            .unwrap();
        let length = f.as_file().metadata().unwrap().len();
        let load = |size| rendition(f.reopen().unwrap(), 0, length, size, &|| true).unwrap();
        assert_eq!(load(Size::Original).pixels.as_rgba16().unwrap(), &original);
        let preview = load(Size::Preview);
        assert_eq!(preview.original_dimensions, (1701, 200));
        assert_eq!(preview.pixels.width(), 1600);
        assert_eq!(load(Size::Thumbnail).pixels.width(), 256);
        assert!(rendition(f.reopen().unwrap(), 0, length, Size::Original, &|| false).is_none());
    }

    #[test]
    fn a_header_alone_gives_the_dimensions_a_rendition_reports() {
        for format in [image::ImageFormat::Png, image::ImageFormat::Jpeg] {
            let mut f = tempfile::NamedTempFile::new().unwrap();
            // Bytes before the image stand for an embedded picture's offset.
            f.as_file_mut().write_all(&[0; 37]).unwrap();
            DynamicImage::new_rgb8(1203, 517)
                .write_to(f.as_file_mut(), format)
                .unwrap();
            let length = f.as_file().metadata().unwrap().len() - 37;
            let probed = dimensions(f.reopen().unwrap(), 37, length, &|| true);
            let decoded = rendition(f.reopen().unwrap(), 37, length, Size::Preview, &|| true)
                .unwrap()
                .original_dimensions;
            assert_eq!(probed, Some(decoded), "{format:?}");
            assert_eq!(probed, Some((1203, 517)));
            assert!(dimensions(f.reopen().unwrap(), 37, length, &|| false).is_none());
            assert!(dimensions(f.reopen().unwrap(), 0, length, &|| true).is_none());
        }
    }

    #[test]
    fn superseding_a_scan_stops_reading_its_encoded_payload() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        let mut state = 1u32;
        let rgb = image::RgbImage::from_fn(900, 600, |_, _| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let [r, g, b, _] = state.to_ne_bytes();
            image::Rgb([r, g, b])
        });
        DynamicImage::ImageRgb8(rgb)
            .write_to(f.as_file_mut(), image::ImageFormat::Png)
            .unwrap();
        let length = f.as_file().metadata().unwrap().len();
        assert!(length > 256 << 10);
        let checkpoints = std::cell::Cell::new(0);
        let active = || {
            checkpoints.set(checkpoints.get() + 1);
            checkpoints.get() < 4
        };
        let mut cursor = f.reopen().unwrap();
        assert!(
            rendition(
                cursor.try_clone().unwrap(),
                0,
                length,
                Size::Original,
                &active
            )
            .is_none()
        );
        assert!((1..length / 2).contains(&cursor.stream_position().unwrap()));
    }

    #[test]
    #[ignore = "requires a read-only DEKZER_ARTWORK_SCAN"]
    fn measure_release_scan() {
        let path = std::env::var_os("DEKZER_ARTWORK_SCAN").unwrap();
        for size in [
            Size::Thumbnail,
            Size::Preview,
            Size::Fullscreen,
            Size::Original,
        ] {
            let file = File::open(&path).unwrap();
            let length = file.metadata().unwrap().len();
            let start = std::time::Instant::now();
            let result = rendition(file, 0, length, size, &|| true).unwrap();
            println!(
                "{size:?} {:?} -> {}x{}; {} raster bytes, {:.3} s",
                result.original_dimensions,
                result.pixels.width(),
                result.pixels.height(),
                result.pixels.as_bytes().len(),
                start.elapsed().as_secs_f64()
            );
        }
    }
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
