//! Artwork inspection, cover presentation, and bounded image delivery.
pub(crate) mod cover;
pub(crate) mod delivery;
pub(crate) mod edition;
pub(crate) mod gallery;
pub mod identity;
mod inspection;
mod inventory;
pub(crate) mod picture;
pub(crate) mod subject;
use artwork_image as rendition;
pub(crate) use inspection::{edit, inspect};

use gpui_kit::{App, Asset, Global, RenderImage, Window};
use hashlink::LinkedHashMap;
use image::{ImageFormat, ImageReader, Limits};
use std::{
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use cover::{CoverPin, CoverQuery, PictureRole};

const MAX_BYTES: usize = 12 * 1024 * 1024;
/// Every decode of an original, for thumbnails and for images the listener
/// chooses, shares this budget. Each decode is bounded by [`decode`]'s limits.
pub(crate) static DECODERS: async_lock::Semaphore = async_lock::Semaphore::new(2);
pub(crate) fn decode(data: &[u8], edge: u32) -> Option<image::DynamicImage> {
    if data.len() > MAX_BYTES {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(96 * 1024 * 1024);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    Some(rendition::reduce(image, edge))
}
fn png(image: image::DynamicImage) -> Option<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}
pub(crate) fn file_bytes(path: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// Image input for a cached UI thumbnail. Pinned owner choices use a
/// verified occurrence. Listener-supplied identity images have their own store.
#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub enum ThumbnailSource {
    File {
        path: PathBuf,
        stamp: crate::cache::Stamp,
    },
    External {
        root: PathBuf,
        location: PathBuf,
        stamp: crate::cache::Stamp,
    },
    Pinned {
        pin: Box<CoverPin>,
        revision: u64,
    },
    GalleryPicture {
        database: PathBuf,
        member: crate::store::AlbumId,
        binding: crate::store::artwork_edits::Binding,
        source: PathBuf,
        location: PathBuf,
    },
    Embedded {
        path: PathBuf,
        revision: u64,
        roles: Vec<PictureRole>,
    },
}

impl ThumbnailSource {
    pub fn new(path: PathBuf) -> Option<Self> {
        let stamp = crate::cache::Stamp::read(&path)?;
        Some(Self::File { path, stamp })
    }

    pub(crate) fn same_occurrence(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Embedded { path, roles, .. },
                Self::Embedded {
                    path: other_path,
                    roles: other_roles,
                    ..
                },
            ) => path == other_path && roles == other_roles,
            _ => self == other,
        }
    }

    #[cfg(test)]
    fn path(&self) -> &Path {
        let Self::File { path, .. } = self else {
            panic!("Expected an identity image file")
        };
        path
    }

    pub(crate) fn scoped(root: &Path, location: &Path) -> Option<Self> {
        let stamp = crate::cache::Stamp::read(&root.join(location))?;
        Some(Self::External {
            root: root.into(),
            location: location.into(),
            stamp,
        })
    }

    fn pinned(pin: CoverPin, revision: u64) -> Self {
        Self::Pinned {
            pin: Box::new(pin),
            revision,
        }
    }

    pub(crate) fn embedded(path: PathBuf, revision: u64, roles: Vec<PictureRole>) -> Self {
        Self::Embedded {
            path,
            revision,
            roles,
        }
    }

    fn render(&self, edge: u32, active: &dyn Fn() -> bool) -> Option<image::DynamicImage> {
        if !active() {
            return None;
        }
        match self {
            Self::File { path, .. } => rendition::thumbnail_path(path, edge),
            Self::External { root, location, .. } => {
                let source = inspection::open_scoped_while(root, location, active).ok()?;
                picture::VerifiedImage::external(source).thumbnail(edge)
            }
            Self::Pinned { pin, .. } => pin.thumbnail(edge, active),
            Self::GalleryPicture {
                database,
                member,
                binding,
                source,
                location,
            } => {
                let db = crate::store::Store::open_inventory_reader(database).ok()?;
                let current = || {
                    db.observed_artwork_binding(*member, binding.kind)
                        .ok()
                        .flatten()
                        .as_ref()
                        == Some(binding)
                };
                if !current() {
                    return None;
                }
                let locator = picture::PictureLocator::parse(location).ok()??;
                let image =
                    picture::VerifiedImage::observed_picture(source, &locator, active).ok()?;
                db.check_picture_source(*member, binding.kind, locator.file, image.source())
                    .ok()?;
                let thumb = image.thumbnail(edge)?;
                (active() && current()).then_some(thumb)
            }
            Self::Embedded { path, roles, .. } => {
                if let Some(result) = picture::corrected_thumbnail(roles, edge, active) {
                    return result;
                }
                decode(
                    &media_core::read_tags_while(path, true, active)
                        .ok()?
                        .embedded_picture?,
                    edge,
                )
            }
        }
    }
}

// GPUI's asset cache is explicitly owned. Evict both the loader and the
// atlas image. Negative results and pending requests count against the cap.
const CAPACITY: usize = 256;
/// Resolved cover locations kept: a few paths each, so many more than
/// decoded covers. Every visible playlist or collection may look through up
/// to eight releases for four covers, and the sidebar, lists, headers and
/// tables together must not push each other's locations out while they
/// stay in view, or they would resolve again on every frame.
const LOCATIONS: usize = 1024;
/// Thumbnails are decoded at a few fixed edges, in device pixels, so a cover
/// is decoded again only when its settled size needs a larger edge. The
/// largest serve a release page's identity, up to 320 logical pixels wide
/// at 150 %.
const EDGES: [u32; 7] = [64, 96, 128, 192, 256, 384, 512];
/// Decoded thumbnail pixels kept across every edge, about 16 MB of BGRA.
const PIXELS: u64 = 64 * 256 * 256;
/// The edges requested for one cover, as a bit per index into [`EDGES`].
type Requested = u8;

#[derive(Default)]
struct Covers {
    locations: LinkedHashMap<CoverQuery, ()>,
    images: LinkedHashMap<ThumbnailSource, Requested>,
    pixels: u64,
}
impl Global for Covers {}
fn touch<K: Clone + std::hash::Hash + Eq>(keys: &mut LinkedHashMap<K, ()>, key: &K) -> Option<K> {
    if keys.to_back(key).is_some() {
        return None;
    }
    keys.insert(key.clone(), ());
    (keys.len() > LOCATIONS).then(|| keys.pop_front().unwrap().0)
}
fn edges(requested: Requested) -> impl DoubleEndedIterator<Item = usize> {
    (0..EDGES.len()).filter(move |i| requested & 1 << i != 0)
}
fn area(requested: Requested) -> u64 {
    edges(requested).map(|i| u64::from(EDGES[i]).pow(2)).sum()
}
/// The smallest edge that covers `size` logical pixels on this display.
fn edge_index(size: f32, scale: f32) -> usize {
    EDGES
        .iter()
        .position(|&edge| edge as f32 >= size * scale)
        .unwrap_or(EDGES.len() - 1)
}
impl Covers {
    /// Records a newly requested edge and returns the least recently used
    /// covers that no longer fit, with every edge they hold.
    fn request(
        &mut self,
        file: &ThumbnailSource,
        edge: usize,
    ) -> Vec<(ThumbnailSource, Requested)> {
        let bit = 1 << edge;
        match self.images.to_back(file) {
            Some(requested) if *requested & bit != 0 => return Vec::new(),
            Some(requested) => *requested |= bit,
            None => {
                self.images.insert(file.clone(), bit);
            }
        }
        self.pixels += u64::from(EDGES[edge]).pow(2);
        let mut evicted = Vec::new();
        while self.images.len() > 1 && (self.images.len() > CAPACITY || self.pixels > PIXELS) {
            let (old, requested) = self.images.pop_front().unwrap();
            self.pixels -= area(requested);
            evicted.push((old, requested));
        }
        evicted
    }
}
impl CoverQuery {
    pub fn image(
        self,
        recording: Option<(&Path, u64)>,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(ThumbnailSource, Arc<RenderImage>)> {
        self.lookup(recording, size, window, cx)
            .flatten()
            .map(|(file, cover)| (file, cover.image))
    }

    /// The outer option distinguishes pending candidates from an absent cover.
    pub fn lookup(
        self,
        recording: Option<(&Path, u64)>,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Option<(ThumbnailSource, Cover)>> {
        if let Some(old) = touch(&mut cx.default_global::<Covers>().locations, &self) {
            cx.remove_asset::<Self>(&old);
        }
        let Some(plan) = window.use_asset::<Self>(&self, cx)? else {
            return Some(None);
        };
        let recording = recording.map(|(path, revision)| plan.embedded(path, revision));
        let representative = recording
            .is_none()
            .then(|| plan.representative.as_deref())
            .flatten()
            .map(|path| plan.embedded(path, self.revision));
        for file in plan.candidates(recording).chain(representative) {
            // Wait for the preferred candidate before requesting its fallback.
            if let Some(cover) = CoverThumbnail::cover(&file, size, window, cx)? {
                return Some(Some((file, cover)));
            }
        }
        Some(None)
    }
}

/// One cover decoded to fit an edge from [`EDGES`].
#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub struct Thumbnail {
    file: ThumbnailSource,
    edge: u32,
}

/// What a picture looks like, in a few bytes: the direction of brightness
/// changes on a 9 by 8 grid, and its average color. The same artwork
/// embedded in two recordings, or saved twice at different sizes or
/// locations, gives matching prints, so a mosaic can show it once. It is
/// computed from the thumbnail already being decoded, never by reading an
/// original again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fingerprint {
    /// One bit per neighboring pair of cells: whether brightness falls
    /// clearly from left to right. Nearly equal cells read as level, so
    /// resampling noise in flat areas does not flip bits.
    shape: u64,
    /// Average red, green and blue, each in 32 steps.
    tone: [u8; 3],
}
impl Fingerprint {
    pub fn of(image: &image::DynamicImage) -> Self {
        let grid = image
            .resize_exact(9, 8, image::imageops::FilterType::Triangle)
            .into_rgb8();
        let luma = |x: u32, y: u32| {
            let [r, g, b] = grid.get_pixel(x, y).0.map(i32::from);
            (r * 299 + g * 587 + b * 114) / 1000
        };
        let mut shape = 0u64;
        for y in 0..8 {
            for x in 0..8 {
                shape = shape << 1 | u64::from(luma(x, y) - luma(x + 1, y) > 3);
            }
        }
        let mut sum = [0u32; 3];
        for pixel in grid.pixels() {
            for (total, channel) in sum.iter_mut().zip(pixel.0) {
                *total += u32::from(channel);
            }
        }
        Self {
            shape,
            tone: sum.map(|total| (total / 72 / 8) as u8),
        }
    }
    /// Whether two prints show the same picture: a few cells may differ
    /// after resampling, and the average color hardly at all.
    pub fn matches(&self, other: &Self) -> bool {
        (self.shape ^ other.shape).count_ones() <= 4
            && self
                .tone
                .iter()
                .zip(other.tone)
                .all(|(a, b)| a.abs_diff(b) <= 1)
    }
}

/// A decoded thumbnail and its fingerprint.
#[derive(Clone)]
pub struct Cover {
    pub image: Arc<RenderImage>,
    pub print: Fingerprint,
}

pub struct CoverThumbnail;
impl CoverThumbnail {
    /// The thumbnail of `file` for `size` logical pixels: `None` while it
    /// loads, `Some(None)` when the file has no usable image. A loaded larger
    /// edge is reused, and a loaded smaller one stands in while it decodes.
    pub fn get(
        file: &ThumbnailSource,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Option<Arc<RenderImage>>> {
        Self::cover(file, size, window, cx).map(|cover| cover.map(|c| c.image))
    }
    /// Like [`Self::get`], with the cover's fingerprint.
    pub fn cover(
        file: &ThumbnailSource,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Option<Cover>> {
        if let Some(d) = crate::diagnostics::get() {
            d.cover_requests
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let wanted = edge_index(size, window.scale_factor());
        let cache = cx.default_global::<Covers>();
        let requested = cache.images.to_back(file).map_or(0, |r| *r);
        let key = |edge: usize| Thumbnail {
            file: file.clone(),
            edge: EDGES[edge],
        };
        for edge in edges(requested).filter(|&e| e >= wanted) {
            if let Some(result) = cx.fetch_asset::<Self>(&key(edge)) {
                return Some(result);
            }
        }
        if requested & 1 << wanted == 0 {
            for (old, held) in cx.default_global::<Covers>().request(file, wanted) {
                for edge in edges(held) {
                    let old = Thumbnail {
                        file: old.clone(),
                        edge: EDGES[edge],
                    };
                    if let Some(Some(cover)) = cx.fetch_asset::<Self>(&old) {
                        cx.drop_image(cover.image, Some(window));
                    }
                    cx.remove_asset::<Self>(&old);
                }
            }
        }
        if let Some(result) = window.use_asset::<Self>(&key(wanted), cx) {
            return Some(result);
        }
        edges(requested)
            .rev()
            .filter(|&e| e < wanted)
            .find_map(|edge| cx.fetch_asset::<Self>(&key(edge)).flatten())
            .map(Some)
    }
}
impl Asset for CoverThumbnail {
    type Source = Thumbnail;
    type Output = Option<Cover>;
    fn load(cover: Thumbnail, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        cover.render()
    }
}
impl Thumbnail {
    async fn render(self) -> Option<Cover> {
        let _permit = DECODERS.acquire().await;
        if let Some(d) = crate::diagnostics::get() {
            d.cover_loads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let _timer = crate::diagnostics::Timer::measure(|d| &d.cover_load_us);
        let Self { file, edge } = self;
        let image = file.render(edge, &|| true)?;
        let print = Fingerprint::of(&image);
        let mut bgra = image.into_rgba8();
        for pixel in bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Some(Cover {
            image: Arc::new(RenderImage::new([image::Frame::new(bgra)])),
            print,
        })
    }
}

#[derive(Default)]
pub struct MediaInfo {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub cover: Option<Vec<u8>>,
}

pub async fn for_track(track: &crate::library::Track, active: impl Fn() -> bool) -> MediaInfo {
    let _permit = DECODERS.acquire().await;
    let mut info = MediaInfo::default();
    if !active() {
        return info;
    }
    let database = crate::store::Store::location();
    let Some((plan, source)) = cover::playing_plan(track, database.as_deref(), &active) else {
        return info;
    };
    if let Ok(tags) = media_core::read_tags_while(&source, false, &active) {
        info.title = tags.title;
        info.artist = tags.artist;
        info.album = tags.album;
    }
    info.cover = plan
        .candidates(Some(plan.embedded(&source, 0)))
        .find_map(|source| source.render(288, &active).and_then(png));
    info
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_retains_a_shared_source_and_evicts_the_oldest_other_source() {
        let mut keys = LinkedHashMap::new();
        for k in 0..LOCATIONS {
            assert!(touch(&mut keys, &k).is_none());
        }
        for _ in 0..13 {
            assert!(touch(&mut keys, &0).is_none());
        }
        assert_eq!(touch(&mut keys, &LOCATIONS), Some(1));
        assert_eq!(keys.len(), LOCATIONS);
    }
    #[test]
    fn covers_decode_at_few_edges_and_evict_by_pixels() {
        // 24 logical pixels at 150% and 200%, then 96 at 100% and 150%.
        assert_eq!(EDGES[edge_index(24., 1.5)], 64);
        assert_eq!(EDGES[edge_index(24., 2.)], 64);
        assert_eq!(EDGES[edge_index(96., 1.)], 96);
        assert_eq!(EDGES[edge_index(96., 1.5)], 192);
        assert_eq!(EDGES[edge_index(96., 4.)], 384);
        // A release page's identity: 240 and 320 logical pixels at 150%.
        assert_eq!(EDGES[edge_index(240., 1.5)], 384);
        assert_eq!(EDGES[edge_index(320., 1.5)], 512);
        assert_eq!(EDGES[edge_index(800., 2.)], 512);
        // Every size between two edges shares one decode.
        let during: std::collections::HashSet<_> =
            (25..=42).map(|s| edge_index(s as f32, 1.5)).collect();
        assert_eq!(during.len(), 1);

        let file = |n: usize| ThumbnailSource::File {
            path: PathBuf::from(format!("{n}.jpg")),
            stamp: crate::cache::Stamp {
                bytes: 1,
                modified: 1,
            },
        };
        let mut covers = Covers::default();
        for n in 0..CAPACITY {
            assert!(covers.request(&file(n), 0).is_empty());
        }
        assert!(covers.request(&file(0), 0).is_empty());
        assert_eq!(covers.pixels, CAPACITY as u64 * 64 * 64);
        // Large covers fill the pixel budget long before the entry cap, and
        // the least recently used covers go first.
        let large = EDGES.iter().position(|&edge| edge == 256).unwrap();
        let mut evicted = Vec::new();
        for n in CAPACITY..CAPACITY + 60 {
            evicted.extend(covers.request(&file(n), large));
        }
        assert!(covers.pixels <= PIXELS);
        assert_eq!(evicted.len(), CAPACITY - 64);
        assert!(evicted.iter().all(|(_, held)| *held == 1));
        // A cover keeps each edge it was asked for until it is evicted.
        let evicted = covers.request(&file(0), large);
        assert_eq!(evicted.len(), 16);
        assert_eq!(covers.images.back().map(|(_, r)| *r), Some(0b10001));
        assert_eq!(covers.pixels, PIXELS);
    }
    #[test]
    fn the_same_picture_has_one_fingerprint_at_any_size_or_location() {
        let art = |w: u32, h: u32, flip: bool| {
            image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| {
                let (x, y) = (x * 64 / w, y * 64 / h);
                let v = if flip { 63 - x } else { x };
                image::Rgb([(v * 4) as u8, (y * 3) as u8, ((x ^ y) * 4) as u8])
            }))
        };
        let original = art(600, 600, false);
        let embedded = art(300, 300, false);
        assert_eq!(Fingerprint::of(&original), Fingerprint::of(&embedded));
        // A cover decoded at two thumbnail edges agrees with itself.
        assert_eq!(
            Fingerprint::of(&original.thumbnail(64, 64)),
            Fingerprint::of(&original.thumbnail(192, 192))
        );
        assert_ne!(
            Fingerprint::of(&original),
            Fingerprint::of(&art(600, 600, true))
        );
        // Flat pictures differ by tone.
        let flat = |v: u8| {
            image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(32, 32, image::Rgb([v; 3])))
        };
        assert_ne!(Fingerprint::of(&flat(0)), Fingerprint::of(&flat(255)));
        assert_eq!(Fingerprint::of(&flat(30)), Fingerprint::of(&flat(30)));
    }
    #[test]
    fn small_originals_are_not_enlarged() {
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(80, 80)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let image = decode(bytes.get_ref(), 256).unwrap();
        assert_eq!((image.width(), image.height()), (80, 80));
    }
    #[test]
    fn compact_decode_rejects_corrupt_or_oversized_input() {
        assert!(decode(b"not an image", 56).is_none());
        assert!(decode(&vec![0; MAX_BYTES + 1], 56).is_none());
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(400, 200)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let image = decode(bytes.get_ref(), 56).unwrap();
        assert_eq!((image.width(), image.height()), (56, 28));
    }
}
