//! Cover art: resolving a recording's artwork files and decoding them at the
//! few sizes the interface paints.
pub(crate) mod delivery;
pub(crate) mod gallery;
pub mod identity;
mod inspection;
mod inventory;
pub(crate) mod picture;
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
fn thumbnail(data: &[u8], edge: u32) -> Option<Vec<u8>> {
    png(decode(data, edge)?)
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

/// A rescan sees a new asset when the cover changes. GPUI requests thumbnails
/// for visible cells; the full-resolution original never enters a table texture.
#[derive(Clone, Debug, Hash, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CoverFile {
    path: PathBuf,
    embedded: bool,
    selected: Option<crate::store::artwork_edits::SelectedArtwork>,
    stamp: crate::cache::Stamp,
}
impl CoverFile {
    pub fn new(path: PathBuf) -> Option<Self> {
        let stamp = crate::cache::Stamp::read(&path)?;
        Some(Self {
            path,
            stamp,
            embedded: false,
            selected: None,
        })
    }
    pub(crate) fn selected(selection: crate::store::artwork_edits::SelectedArtwork) -> Self {
        let path = selection.picture_source.clone().or_else(|| {
            let path = &selection.relative;
            (matches!(picture::PictureLocator::parse(path), Ok(None))
                && !path.as_os_str().is_empty()
                && path
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_))))
            .then(|| selection.root.join(path))
        });
        let stamp = path
            .as_deref()
            .and_then(crate::cache::Stamp::read)
            .unwrap_or(crate::cache::Stamp {
                bytes: 0,
                modified: 0,
            });
        let path = path.unwrap_or_default();
        Self {
            path,
            stamp,
            embedded: false,
            selected: Some(selection),
        }
    }
    pub(crate) fn is_selected(&self) -> bool {
        self.selected.is_some()
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}
/// Resolve paths only for painted Cover cells. A fresh folder scan or library
/// listing rechecks revisions, while unchanged images retain their texture.
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TrackCover {
    pub source: PathBuf,
    pub authored_folder: Option<PathBuf>,
    pub disc_cover: Option<PathBuf>,
    pub listing: u64,
}
impl Asset for TrackCover {
    type Source = Self;
    type Output = Arc<[CoverFile]>;
    fn load(key: Self, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        key.resolve()
    }
}
impl TrackCover {
    /// The artwork of one release that a playlist or collection shows.
    pub fn of(release: &crate::store::CoverSource, listing: u64) -> Self {
        let source = release.source.clone();
        let authored_folder = release
            .sheet
            .as_deref()
            .and_then(Path::parent)
            .filter(|folder| Some(*folder) != source.parent())
            .map(ToOwned::to_owned);
        Self {
            source,
            authored_folder,
            disc_cover: release.cover.clone(),
            listing,
        }
    }
    async fn resolve(self) -> Arc<[CoverFile]> {
        let mut files = Vec::new();
        if let Some(mut audio) = CoverFile::new(self.source.clone()) {
            audio.embedded = true;
            files.push(audio);
        }
        let folder = self.source.parent();
        for path in [
            folder.and_then(crate::library::find_cover),
            self.authored_folder
                .as_deref()
                .filter(|dir| Some(*dir) != folder)
                .and_then(crate::library::find_cover),
            self.disc_cover,
            folder
                .filter(|_| crate::library::folder_disc_number(&self.source).is_some())
                .and_then(Path::parent)
                .and_then(crate::library::find_cover),
        ]
        .into_iter()
        .flatten()
        {
            if !files.iter().any(|f| f.path == path)
                && let Some(file) = CoverFile::new(path)
            {
                files.push(file);
            }
        }
        files.into()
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
/// is decoded again only when its settled size needs a larger edge.
const EDGES: [u32; 5] = [64, 96, 128, 192, 256];
/// Decoded thumbnail pixels kept across every edge, about 16 MB of BGRA.
const PIXELS: u64 = 64 * 256 * 256;
/// The edges requested for one cover, as a bit per index into [`EDGES`].
type Requested = u8;

#[derive(Default)]
struct Covers {
    locations: LinkedHashMap<TrackCover, ()>,
    images: LinkedHashMap<CoverFile, Requested>,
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
    fn request(&mut self, file: &CoverFile, edge: usize) -> Vec<(CoverFile, Requested)> {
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
impl TrackCover {
    /// Return the chosen source with its image so a section can share artwork
    /// without suppressing a different, track-specific cover.
    pub fn image(
        self,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(CoverFile, Arc<RenderImage>)> {
        self.lookup(size, window, cx)
            .flatten()
            .map(|(file, cover)| (file, cover.image))
    }
    /// Like [`Self::image`], but tells a cover that is still loading
    /// (`None`) from one the recording does not have (`Some(None)`).
    pub fn lookup(
        self,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Option<(CoverFile, Cover)>> {
        if let Some(old) = touch(&mut cx.default_global::<Covers>().locations, &self) {
            cx.remove_asset::<Self>(&old);
        }
        let sources = window.use_asset::<Self>(&self, cx)?;
        for file in sources.iter() {
            // Wait for the preferred source before requesting its fallback.
            if let Some(cover) = CoverThumbnail::cover(file, size, window, cx)? {
                return Some(Some((file.clone(), cover)));
            }
        }
        Some(None)
    }
}
/// One cover decoded to fit an edge from [`EDGES`].
#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub struct Thumbnail {
    file: CoverFile,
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
        file: &CoverFile,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Option<Arc<RenderImage>>> {
        Self::cover(file, size, window, cx).map(|cover| cover.map(|c| c.image))
    }
    /// Like [`Self::get`], with the cover's fingerprint.
    pub fn cover(
        file: &CoverFile,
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
        let image = if let Some(selected) = file.selected.as_ref() {
            selected_thumbnail(selected, edge, &|| true)?
        } else if file.embedded {
            embedded_thumbnail(&file.path, edge)?
        } else {
            rendition::thumbnail_path(&file.path, edge)?
        };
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

fn selected_thumbnail(
    selected: &crate::store::artwork_edits::SelectedArtwork,
    edge: u32,
    active: &dyn Fn() -> bool,
) -> Option<image::DynamicImage> {
    let source = match picture::PictureLocator::parse(&selected.relative).ok()? {
        Some(locator) => picture::VerifiedImage::embedded_while(
            selected.picture_source.as_ref()?,
            &locator,
            &crate::store::artwork_edits::hex(&selected.digest),
            active,
        )
        .ok()?,
        None => picture::VerifiedImage::external(
            inspection::open_scoped_while(&selected.root, &selected.relative, active).ok()?,
        ),
    };
    if source.digest() != &selected.digest || !active() {
        return None;
    }
    source.thumbnail(edge)
}

fn embedded_thumbnail(path: &Path, edge: u32) -> Option<image::DynamicImage> {
    decode(&media_core::read_tags(path, true).ok()?.cover?, edge)
}
#[derive(Default)]
pub struct MediaInfo {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub cover: Option<Vec<u8>>,
}
pub async fn for_source(
    path: &Path,
    selected: Option<&crate::store::artwork_edits::SelectedArtwork>,
    active: impl Fn() -> bool,
) -> MediaInfo {
    let _permit = DECODERS.acquire().await;
    let mut info = MediaInfo::default();
    if !active() {
        return info;
    }
    if let Ok(tags) = media_core::read_tags(path, selected.is_none()) {
        info.title = tags.title;
        info.artist = tags.artist;
        info.album = tags.album;
        info.cover = tags.cover.and_then(|data| thumbnail(&data, 288));
        if info.cover.is_some() {
            return info;
        }
    }
    if let Some(selected) = selected {
        info.cover = selected_thumbnail(selected, 288, &active).and_then(png);
        return info;
    }
    let Some(parent) = path.parent() else {
        return info;
    };
    info.cover =
        crate::library::cover_paths(parent).find_map(|p| png(rendition::thumbnail_path(&p, 288)?));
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
        assert_eq!(EDGES[edge_index(96., 4.)], 256);
        // Every size between two edges shares one decode.
        let during: std::collections::HashSet<_> =
            (25..=42).map(|s| edge_index(s as f32, 1.5)).collect();
        assert_eq!(during.len(), 1);

        let file = |n: usize| CoverFile {
            path: PathBuf::from(format!("{n}.jpg")),
            embedded: false,
            selected: None,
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
        let largest = EDGES.len() - 1;
        let mut evicted = Vec::new();
        for n in CAPACITY..CAPACITY + 60 {
            evicted.extend(covers.request(&file(n), largest));
        }
        assert!(covers.pixels <= PIXELS);
        assert_eq!(evicted.len(), CAPACITY - 64);
        assert!(evicted.iter().all(|(_, held)| *held == 1));
        // A cover keeps each edge it was asked for until it is evicted.
        let evicted = covers.request(&file(0), largest);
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
