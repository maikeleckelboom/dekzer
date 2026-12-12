//! Artwork inspection, cover presentation, and bounded image delivery.
pub(crate) mod activity;
mod carousel;
pub(crate) mod cover;
pub(crate) mod delivery;
pub(crate) mod edition;
pub(crate) mod gallery;
pub(crate) mod identity;
mod inspection;
mod inventory;
pub(crate) mod picture;
mod residency;
pub(crate) mod subject;
pub(crate) mod viewer;
use artwork_image as rendition;
pub(crate) use inspection::{edit, inspect};

use gpui_kit::{App, Asset, Global, RenderImage, Window};
use hashlink::LinkedHashMap;
use image::{ImageFormat, ImageReader, Limits};
use residency::Residency;
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};

use cover::{CoverPin, CoverQuery, PictureRole};

/// Every decode of an original, for thumbnails and for images the listener
/// chooses, shares this budget. Each decode is bounded by [`decode`]'s limits.
pub(crate) static DECODERS: async_lock::Semaphore = async_lock::Semaphore::new(2);
pub(crate) fn decode(data: &[u8], edge: u32) -> Option<image::DynamicImage> {
    if data.len() > artwork_image::MEMORY_LIMIT {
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
fn count_thumbnail_decode() {
    if let Some(d) = diagnostics::get() {
        d.cover_original_decodes
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}
fn png(image: image::DynamicImage) -> Option<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}
/// Image input for a cached UI thumbnail. Pinned owner choices use a
/// verified occurrence. Listener-supplied identity images have their own store.
#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub enum ThumbnailSource {
    File {
        path: PathBuf,
        revision: library_core::cache::Revision,
    },
    External {
        root: PathBuf,
        location: PathBuf,
        revision: library_core::cache::Revision,
    },
    Pinned {
        pin: Box<CoverPin>,
        revision: u64,
    },
    GalleryPicture {
        database: PathBuf,
        member: library_core::store::DiscId,
        binding: library_core::store::artwork_edits::Binding,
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
        let revision = library_core::cache::Revision::read(&path)?;
        Some(Self::File { path, revision })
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

    pub(crate) fn scoped(root: &Path, location: &Path) -> Option<Self> {
        Self::scoped_file(root, location).map(|(source, _)| source)
    }

    fn scoped_file(root: &Path, location: &Path) -> Option<(Self, fs::File)> {
        let path = inspection::scoped_path(root, location).ok()?;
        let file = fs::File::open(path).ok()?;
        let revision = library_core::cache::Revision::from_file(&file)?;
        Some((
            Self::External {
                root: root.into(),
                location: location.into(),
                revision,
            },
            file,
        ))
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

    fn render(
        &self,
        edge: u32,
        active: &dyn Fn() -> bool,
        cache: Option<&mut library_core::cache::Cache>,
    ) -> Option<image::DynamicImage> {
        if !active() {
            return None;
        }
        match self {
            Self::File { path, revision } => {
                let file = fs::File::open(path).ok()?;
                if library_core::cache::Revision::from_file(&file).as_ref() != Some(revision) {
                    return None;
                }
                count_thumbnail_decode();
                let image = rendition::from_range_while(
                    file,
                    0,
                    revision.stamp.bytes as u64,
                    edge,
                    active,
                )?;
                (library_core::cache::Revision::read(path).as_ref() == Some(revision))
                    .then_some(image)
            }
            Self::External {
                root,
                location,
                revision,
            } => {
                let source = inspection::open_scoped_while(root, location, active).ok()?;
                if source.object() != revision.object
                    || library_core::cache::Revision::read(&root.join(location)).as_ref()
                        != Some(revision)
                {
                    return None;
                }
                picture::thumbnail(
                    &library_core::store::VerifiedImage::external(source),
                    edge,
                    active,
                    cache,
                )
            }
            Self::Pinned { pin, .. } => pin.thumbnail(edge, active, cache),
            Self::GalleryPicture {
                database,
                member,
                binding,
                source,
                location,
            } => {
                let db = library_core::store::Store::open_inventory_reader(database).ok()?;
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
                let locator = library_core::store::PictureLocator::parse(location).ok()??;
                let image =
                    library_core::store::VerifiedImage::observed_picture(source, &locator, active)
                        .ok()?;
                db.check_picture_source(*member, binding.kind, locator.file, image.source())
                    .ok()?;
                let thumb = picture::thumbnail(&image, edge, active, cache)?;
                (active() && current()).then_some(thumb)
            }
            Self::Embedded { path, roles, .. } => {
                if let Some(result) = picture::corrected_thumbnail(roles, edge, active) {
                    return result;
                }
                let bytes = media_core::read_tags_while(path, true, active)
                    .ok()?
                    .embedded_picture?;
                count_thumbnail_decode();
                decode(&bytes, edge)
            }
        }
    }
}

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
#[derive(Default)]
struct Covers {
    locations: LinkedHashMap<CoverQuery, ()>,
    images: Residency,
}
impl Global for Covers {}
fn touch<K: Clone + std::hash::Hash + Eq>(keys: &mut LinkedHashMap<K, ()>, key: &K) -> Option<K> {
    if keys.to_back(key).is_some() {
        return None;
    }
    keys.insert(key.clone(), ());
    (keys.len() > LOCATIONS).then(|| keys.pop_front().unwrap().0)
}
/// The smallest edge that covers `size` logical pixels on this display.
fn edge_index(size: f32, scale: f32) -> usize {
    EDGES
        .iter()
        .position(|&edge| edge as f32 >= size * scale)
        .unwrap_or(EDGES.len() - 1)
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

    /// The disc's own label picture for `size` logical pixels: `None` while
    /// it loads, `Some(None)` when the disc has none.
    pub fn disc_label(
        self,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Option<Arc<RenderImage>>> {
        self.display(None, true, size, window, cx)
            .map(|hit| hit.map(|(_, cover)| cover.image))
    }

    /// The outer option distinguishes pending candidates from an absent cover.
    pub fn lookup(
        self,
        recording: Option<(&Path, u64)>,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Option<(ThumbnailSource, Cover)>> {
        self.display(recording, false, size, window, cx)
    }

    fn display(
        &self,
        recording: Option<(&Path, u64)>,
        label: bool,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Option<(ThumbnailSource, Cover)>> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let result = self.resolve_display(recording, label, size, window, cx);
        // Remember only the source actually shown in this window. A pending
        // replacement may borrow its resident pixels for another frame. A
        // definitive miss clears it and leaving the surface releases the state.
        let mut key = DefaultHasher::new();
        (
            &self.subject,
            self.view,
            recording.map(|(path, _)| path),
            label,
        )
            .hash(&mut key);
        window.with_global_id(("displayed-cover", key.finish()).into(), |id, window| {
            window.with_element_state(id, |previous: Option<Option<ThumbnailSource>>, window| {
                let shown = result.or_else(|| {
                    let source = previous.flatten()?;
                    CoverThumbnail::resident(&source, size, window, cx)
                        .map(|cover| Some((source, cover)))
                });
                let source = shown
                    .as_ref()
                    .and_then(|hit| hit.as_ref())
                    .map(|(file, _)| file.clone());
                (shown, source)
            })
        })
    }

    fn resolve_display(
        &self,
        recording: Option<(&Path, u64)>,
        label: bool,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Option<(ThumbnailSource, Cover)>> {
        if let Some(old) = touch(&mut cx.default_global::<Covers>().locations, self) {
            cx.remove_asset::<Self>(&old);
        }
        let Some(plan) = window.use_asset::<Self>(self, cx)? else {
            return Some(None);
        };
        if label {
            let Some(file) = &plan.label else {
                return Some(None);
            };
            return CoverThumbnail::cover(file, size, window, cx)
                .map(|cover| cover.map(|c| (file.clone(), c)));
        }
        let recording = recording.map(|(path, revision)| plan.embedded(path, revision));
        let representative = recording
            .is_none()
            .then(|| plan.representative.as_deref())
            .flatten()
            .map(|path| plan.embedded(path, self.revision));
        for file in plan
            .candidates(recording)
            .chain(representative)
            .chain(plan.alternate.iter().cloned())
        {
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

/// A perceptual image fingerprint: the direction of brightness changes on a
/// 9 by 8 grid, and its average color. The same artwork embedded in two audio
/// files, or saved twice at different sizes or locations, gives matching
/// prints, so a mosaic can show it once. A match means visually similar, not
/// identical bytes; nothing durable is keyed by it. It is computed from the
/// thumbnail already being decoded, never by reading an original again.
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
    /// Reuse a displayed rendition while its successor resolves. This path
    /// never starts a decode for an old source.
    fn resident(
        file: &ThumbnailSource,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Cover> {
        let wanted = edge_index(size, window.scale_factor());
        for &edge in EDGES[wanted..].iter().chain(EDGES[..wanted].iter().rev()) {
            let key = Thumbnail {
                file: file.clone(),
                edge,
            };
            if Residency::contains(&key, cx)
                && let Some(Some(cover)) = cx.fetch_asset::<Self>(&key)
            {
                Residency::present(&key, window, cx);
                return Some(cover);
            }
        }
        None
    }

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
        if let Some(d) = diagnostics::get() {
            d.cover_requests
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let wanted = edge_index(size, window.scale_factor());
        let mut key = Thumbnail {
            file: file.clone(),
            edge: EDGES[wanted],
        };
        // Reuse a ready larger edge. Pending alternatives never displace
        // direct demand, and a displayed fallback has its own frame lease.
        for &edge in &EDGES[wanted..] {
            key.edge = edge;
            if Residency::contains(&key, cx)
                && let Some(result) = cx.fetch_asset::<Self>(&key)
            {
                Residency::present(&key, window, cx);
                return Some(result);
            }
        }
        key.edge = EDGES[wanted];
        Residency::present(&key, window, cx);
        if let Some(result) = window.use_asset::<Self>(&key, cx) {
            return Some(result);
        }
        for &edge in EDGES[..wanted].iter().rev() {
            key.edge = edge;
            if Residency::contains(&key, cx)
                && let Some(Some(cover)) = cx.fetch_asset::<Self>(&key)
            {
                Residency::present(&key, window, cx);
                return Some(Some(cover));
            }
        }
        None
    }
}
impl Asset for CoverThumbnail {
    type Source = Thumbnail;
    type Output = Option<Cover>;
    fn load(cover: Thumbnail, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let active = Residency::worker(&cover, cx);
        let request = activity::begin(cx);
        async move {
            let _request = request;
            cover.render(active).await
        }
    }
}
impl Thumbnail {
    async fn render(self, demand: std::sync::Weak<()>) -> Option<Cover> {
        let _permit = DECODERS.acquire().await;
        let active = || demand.strong_count() > 0;
        if !active() {
            return None;
        }
        if let Some(d) = diagnostics::get() {
            d.cover_loads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let _timer = diagnostics::Timer::measure(|d| &d.cover_load_us);
        let Self { file, edge } = self;
        let mut cache = match file {
            ThumbnailSource::External { .. }
            | ThumbnailSource::Pinned { .. }
            | ThumbnailSource::GalleryPicture { .. } => crate::platform::profile::directory()
                .and_then(|p| library_core::cache::Cache::open(&p.join("Cache")).ok()),
            _ => None,
        };
        let image = file.render(edge, &active, cache.as_mut())?;
        if !active() {
            return None;
        }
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

pub async fn for_track(
    track: &library_core::library::Track,
    active: impl Fn() -> bool,
) -> MediaInfo {
    let _permit = DECODERS.acquire().await;
    let mut info = MediaInfo::default();
    if !active() {
        return info;
    }
    let database = crate::platform::profile::library_database();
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
        .chain(plan.alternate.iter().cloned())
        .find_map(|source| source.render(288, &active, None).and_then(png));
    info
}

/// The slot of a cover that is absent, or still on its way. A quiet tile
/// with a hairline rim and a small disc glyph: it keeps the slot's place
/// and says what belongs there, without posing as artwork or outweighing
/// the music around it.
pub(crate) fn absent_cover(edge: f32, radius: f32, cx: &App) -> gpui_kit::Div {
    use gpui_kit::{
        ParentElement, Styled, assets::IconName, component::Icon, div, prelude::FluentBuilder, px,
    };
    let m = crate::ui::theme::materials(cx);
    div()
        .size(px(edge))
        .flex_shrink_0()
        .rounded(px(radius))
        .bg(m.placeholder())
        .border_1()
        .border_color(m.hover)
        .flex()
        .items_center()
        .justify_center()
        // Below a row's thumbnail size the tile alone keeps the place.
        .when(edge >= 20., |d| {
            d.child(
                Icon::new(IconName::Disc3)
                    .size(px((edge * 0.3).clamp(12., 22.).round()))
                    .text_color(m.text_faint.opacity(0.55)),
            )
        })
}

#[cfg(test)]
mod library_tests;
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
    fn covers_decode_at_few_device_edges() {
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
    fn reobserving_an_in_place_edit_with_its_old_timestamp_changes_the_source() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let location = Path::new("cover.png");
        let path = dir.path().join(location);
        fs::write(&path, [1; 16]).unwrap();
        let previous = ThumbnailSource::scoped(dir.path(), location).unwrap();
        let modified = path.metadata().unwrap().modified().unwrap();
        // Cross a filesystem clock tick before the second write.
        std::thread::sleep(std::time::Duration::from_millis(25));
        let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.write_all(&[2; 16]).unwrap();
        file.set_modified(modified).unwrap();
        drop(file);
        assert_ne!(
            ThumbnailSource::scoped(dir.path(), location).unwrap(),
            previous
        );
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
        assert!(decode(&vec![0; artwork_image::MEMORY_LIMIT + 1], 56).is_none());
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(400, 200)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let image = decode(bytes.get_ref(), 56).unwrap();
        assert_eq!((image.width(), image.height()), (56, 28));
    }
}
