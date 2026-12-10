//! A release's artwork in the order a reader meets the physical edition:
//! its cover, its booklet from front to back, each disc, then anything else the
//! folders hold. The order and captions come from the gallery's effective
//! roles, so corrections and booklet order apply wherever artwork is shown.
use super::{
    ThumbnailSource,
    gallery::{Asset, DeliveryKind, Gallery},
};
use crate::release::artwork::{Owner, Role};
use artwork_image::Size;
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub(crate) enum Section {
    Cover,
    Booklet,
    Disc(u32),
    Other,
}

impl Section {
    pub fn label(self) -> String {
        match self {
            Self::Cover => "Cover".into(),
            Self::Booklet => "Booklet".into(),
            Self::Disc(n) => format!("Disc {n}"),
            Self::Other => "Other".into(),
        }
    }
}

pub(crate) struct Item {
    /// The occurrence: a release-relative path or an embedded picture locator.
    pub path: PathBuf,
    pub section: Section,
    pub caption: String,
    /// A JPEG or PNG the delivery can render.
    pub image: bool,
    /// A revision-bound source for the shared thumbnail cache.
    pub thumbnail: Option<ThumbnailSource>,
    /// The source's own pixels, read from its header before anything is
    /// decoded, so the reader lays the image out once. `None` for an
    /// attachment or a source whose header could not be read.
    pub dims: Option<(u32, u32)>,
}

/// The reader and gallery order of one release's artwork. It is a
/// presentation of the physical edition, not a catalog identity.
pub(crate) struct Edition {
    pub gallery: Arc<Gallery>,
    pub items: Vec<Item>,
    /// The first item of each section, in order.
    pub sections: Vec<(Section, usize)>,
}

impl Edition {
    /// Observes thumbnail stamps and reads image headers, so build it on a
    /// worker. Stop before probing further files when the owner cancels.
    pub fn new(gallery: Arc<Gallery>, active: &dyn Fn() -> bool) -> anyhow::Result<Self> {
        let order = order(&gallery.assets, &gallery.booklet);
        let items = order
            .into_iter()
            .map(|(i, section)| {
                anyhow::ensure!(active(), "Artwork request canceled");
                let asset = &gallery.assets[i];
                let image = matches!(asset.delivery, DeliveryKind::Image);
                let (thumbnail, dims) = if !image {
                    (None, None)
                } else if let Some(picture) = &asset.picture {
                    (gallery.picture_thumbnail(asset), picture.dimensions)
                } else if let Some((source, file)) =
                    ThumbnailSource::scoped_file(&gallery.folder, &asset.path)
                {
                    let dims = file
                        .metadata()
                        .ok()
                        .and_then(|m| artwork_image::dimensions(file, 0, m.len(), active));
                    (Some(source), dims)
                } else {
                    (None, None)
                };
                Ok(Item {
                    path: asset.path.clone(),
                    section,
                    caption: caption(asset),
                    image,
                    thumbnail,
                    dims,
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut sections: Vec<(Section, usize)> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            if sections.last().is_none_or(|(s, _)| *s != item.section) {
                sections.push((item.section, index));
            }
        }
        Ok(Self {
            gallery,
            items,
            sections,
        })
    }

    pub fn position(&self, path: &std::path::Path) -> Option<usize> {
        self.items.iter().position(|item| item.path == path)
    }

    pub fn first_of(&self, section: Section) -> Option<usize> {
        self.sections
            .iter()
            .find(|(s, _)| *s == section)
            .map(|(_, i)| *i)
    }

    pub fn asset(&self, item: usize) -> Option<&Asset> {
        let path = &self.items.get(item)?.path;
        self.gallery.assets.iter().find(|a| &a.path == path)
    }

    /// Where the reader starts: the release front, or a disc's first image
    /// when one disc is being shown.
    pub fn start(&self, disc: Option<u32>) -> usize {
        disc.and_then(|n| self.first_of(Section::Disc(n)))
            .unwrap_or(0)
    }
}

/// The assets of one edition in reading order, each with its section.
fn order(assets: &[Asset], booklet: &[usize]) -> Vec<(usize, Section)> {
    let mut taken = vec![false; assets.len()];
    let mut out = Vec::with_capacity(assets.len());
    let mut take = |i: usize, section, out: &mut Vec<_>| {
        if !std::mem::replace(&mut taken[i], true) {
            out.push((i, section));
        }
    };
    let packaging = [Role::FrontCover, Role::Back, Role::Inlay];
    for role in &packaging {
        for (i, a) in assets.iter().enumerate() {
            if a.inferred_owner == Owner::Release && a.role() == role {
                take(i, Section::Cover, &mut out);
            }
        }
    }
    for &i in booklet {
        take(i, Section::Booklet, &mut out);
    }
    let mut discs: Vec<u32> = assets
        .iter()
        .filter_map(|a| match a.inferred_owner {
            Owner::Disc(n) => Some(n),
            _ => None,
        })
        .collect();
    discs.sort_unstable();
    discs.dedup();
    let rank = |role: &Role| match role {
        Role::DiscLabel => 0,
        Role::DiscReverse => 1,
        Role::FrontCover => 2,
        Role::Back => 3,
        Role::Inlay => 4,
        _ => 5,
    };
    for disc in discs {
        let mut owned: Vec<_> = (0..assets.len())
            .filter(|&i| assets[i].inferred_owner == Owner::Disc(disc))
            .collect();
        owned.sort_by_key(|&i| rank(assets[i].role()));
        for i in owned {
            take(i, Section::Disc(disc), &mut out);
        }
    }
    // Renderable leftovers before attachments, each in inventory order.
    for image in [true, false] {
        for (i, a) in assets.iter().enumerate() {
            if matches!(a.delivery, DeliveryKind::Image) == image {
                take(i, Section::Other, &mut out);
            }
        }
    }
    out
}

/// What one image shows, in the reader's words.
pub(crate) fn caption(asset: &Asset) -> String {
    let disc = match asset.inferred_owner {
        Owner::Disc(n) => Some(n),
        _ => None,
    };
    let of_disc = |what: &str, otherwise: &str| match disc {
        Some(n) => format!("Disc {n} {what}"),
        None => otherwise.to_owned(),
    };
    match asset.role() {
        Role::FrontCover => of_disc("cover", "Front cover"),
        Role::Back => of_disc("back cover", "Back cover"),
        Role::DiscLabel => of_disc("label", "Disc label"),
        Role::DiscReverse => of_disc("reverse", "Disc reverse"),
        Role::Inlay => "Inlay".into(),
        Role::BookletFront => "Booklet front".into(),
        Role::BookletBack => "Booklet back".into(),
        Role::BookletPage { first, last } if first == last => format!("Booklet page {first}"),
        Role::BookletPage { first, last } => format!("Booklet pages {first}\u{2013}{last}"),
        Role::BookletDocument => "Booklet document".into(),
        Role::Proof => "Proof".into(),
        Role::Unclassified => match &asset.picture {
            Some(picture) => format!("Embedded picture {}", picture.ordinal + 1),
            None => asset
                .path
                .file_stem()
                .map_or_else(String::new, |s| s.to_string_lossy().into_owned()),
        },
    }
}

/// The smallest delivered size whose longest edge covers `edge` device
/// pixels. A slight enlargement reads the same, and an original no larger
/// than a size class is complete in that class.
pub(crate) fn rendition_for(edge: f32, original: Option<u32>) -> Size {
    const PREVIEW: f32 = 1600.;
    const FULLSCREEN: f32 = 3840.;
    // At native size the rendition must contain every source pixel.
    let need = original.map_or(edge / 1.08, |o| {
        if edge + 0.01 >= o as f32 {
            o as f32
        } else {
            edge / 1.08
        }
    });
    let by_need = if need <= PREVIEW {
        Size::Preview
    } else if need <= FULLSCREEN {
        Size::Fullscreen
    } else {
        Size::Original
    };
    match original.map(|o| o as f32) {
        Some(o) if o <= PREVIEW => Size::Preview,
        Some(o) if o <= FULLSCREEN && by_need == Size::Original => Size::Fullscreen,
        _ => by_need,
    }
}

pub(crate) fn rank(size: Size) -> u8 {
    match size {
        Size::Thumbnail => 0,
        Size::Preview => 1,
        Size::Fullscreen => 2,
        Size::Original => 3,
    }
}

/// Device pixels per source pixel a fitted image may be enlarged to, so a
/// small scan fills the stage without turning to mush.
const ENLARGE: f32 = 2.;
/// The closest a reader can look: four device pixels per source pixel.
const MAGNIFY: f32 = 4.;
/// Space kept around a fitted image, in logical pixels.
pub(crate) const MARGIN: f32 = 16.;

/// How an image sits in the stage: a zoom relative to the fitted size and
/// the image point, in fractions of its width and height, at the stage's
/// center.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Zoom {
    Fit,
    Actual,
    Relative(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct View {
    zoom: Zoom,
    pub center: (f32, f32),
}

impl Default for View {
    fn default() -> Self {
        Self {
            zoom: Zoom::Fit,
            center: (0.5, 0.5),
        }
    }
}

/// An image placed in the stage, in logical pixels from the stage's origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placement {
    pub origin: (f32, f32),
    pub size: (f32, f32),
}

/// Where images are shown: the stage, the box a fitted image fills within
/// it, and the display's device pixels per logical pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    pub stage: (f32, f32),
    pub room: (f32, f32),
    pub device: f32,
}

impl Frame {
    /// A stage that shows one image, keeping the margin on every side.
    #[cfg(test)]
    pub fn whole(stage: (f32, f32), device: f32) -> Self {
        Self {
            stage,
            room: (
                (stage.0 - 2. * MARGIN).max(1.),
                (stage.1 - 2. * MARGIN).max(1.),
            ),
            device,
        }
    }

    /// Logical pixels per source pixel for a fitted image: it fills the room
    /// unless that would enlarge a small source past [`ENLARGE`].
    pub fn fit_scale(&self, image: (f32, f32)) -> f32 {
        (self.room.0 / image.0.max(1.))
            .min(self.room.1 / image.1.max(1.))
            .min(ENLARGE / self.device)
    }

    /// A fitted image's size, which every placement starts from.
    pub fn fitted(&self, image: (f32, f32)) -> (f32, f32) {
        let scale = self.fit_scale(image);
        (image.0 * scale, image.1 * scale)
    }

    pub fn max_zoom(&self, image: (f32, f32)) -> f32 {
        (MAGNIFY / self.device / self.fit_scale(image)).max(2.)
    }

    /// The zoom that shows one source pixel on one device pixel.
    pub fn actual(&self, image: (f32, f32)) -> f32 {
        1. / self.device / self.fit_scale(image)
    }
}

impl View {
    pub fn is_fit(&self) -> bool {
        self.zoom == Zoom::Fit
    }

    fn scale(&self, image: (f32, f32), frame: &Frame) -> f32 {
        match self.zoom {
            Zoom::Fit => frame.fit_scale(image),
            Zoom::Actual => 1. / frame.device,
            Zoom::Relative(factor) => frame.fit_scale(image) * factor,
        }
    }

    pub fn place(&self, image: (f32, f32), frame: &Frame) -> Placement {
        let scale = self.scale(image, frame);
        let size = (image.0 * scale, image.1 * scale);
        let stage = frame.stage;
        let center = clamp_center(self.center, size, stage);
        Placement {
            origin: (
                (stage.0 / 2. - center.0 * size.0).round(),
                (stage.1 / 2. - center.1 * size.1).round(),
            ),
            size,
        }
    }

    /// Zoom by `factor` keeping the image point under `pointer` in place.
    pub fn zoom_at(&mut self, factor: f32, pointer: (f32, f32), image: (f32, f32), frame: &Frame) {
        let fit = frame.fit_scale(image);
        let relative = (self.scale(image, frame) / fit * factor)
            .clamp(frame.actual(image).min(1.), frame.max_zoom(image));
        let zoom = if (relative - 1.).abs() < 0.0001 {
            Zoom::Fit
        } else {
            Zoom::Relative(relative)
        };
        self.set_zoom(zoom, pointer, image, frame);
    }

    pub fn set_zoom(&mut self, zoom: Zoom, pointer: (f32, f32), image: (f32, f32), frame: &Frame) {
        let before = self.place(image, frame);
        let under = (
            (pointer.0 - before.origin.0) / before.size.0,
            (pointer.1 - before.origin.1) / before.size.1,
        );
        self.zoom = zoom;
        let scale = self.scale(image, frame);
        let size = (image.0 * scale, image.1 * scale);
        let stage = frame.stage;
        self.center = clamp_center(
            (
                under.0 - (pointer.0 - stage.0 / 2.) / size.0,
                under.1 - (pointer.1 - stage.1 / 2.) / size.1,
            ),
            size,
            stage,
        );
    }

    /// Move the image with the pointer by `delta` logical pixels.
    pub fn pan_by(&mut self, delta: (f32, f32), image: (f32, f32), frame: &Frame) {
        let size = self.place(image, frame).size;
        self.center = clamp_center(
            (
                self.center.0 - delta.0 / size.0,
                self.center.1 - delta.1 / size.1,
            ),
            size,
            frame.stage,
        );
    }

    /// The device pixels the longest edge of the placed image covers.
    pub fn device_edge(&self, image: (f32, f32), frame: &Frame) -> f32 {
        let size = self.place(image, frame).size;
        size.0.max(size.1) * frame.device
    }
}

/// An image smaller than the stage stays centered; a larger one never shows
/// the canvas past its edges.
fn clamp_center(center: (f32, f32), size: (f32, f32), stage: (f32, f32)) -> (f32, f32) {
    let axis = |c: f32, size: f32, stage: f32| {
        let half = stage / (2. * size.max(1.));
        if half >= 0.5 {
            0.5
        } else {
            c.clamp(half, 1. - half)
        }
    };
    (
        axis(center.0, size.0, stage.0),
        axis(center.1, size.1, stage.1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artwork::gallery::DeliveryKind;

    fn asset(path: &str, owner: Owner, role: Role) -> Asset {
        Asset {
            path: path.into(),
            inferred_owner: owner,
            inferred_role: role,
            mime: "image/jpeg".into(),
            delivery: if path.ends_with(".pdf") {
                DeliveryKind::Attachment
            } else {
                DeliveryKind::Image
            },
            encoded_length: None,
            picture: None,
            edit: None,
        }
    }

    #[test]
    fn an_edition_reads_cover_booklet_cds_then_the_rest() {
        let page = |first, last| Role::BookletPage { first, last };
        let assets = vec![
            asset("Covers/cd2.jpg", Owner::Disc(2), Role::DiscLabel),
            asset("Covers/Booklet back.jpg", Owner::Release, Role::BookletBack),
            asset("Covers/Booklet page 3-4.jpg", Owner::Release, page(3, 4)),
            asset("Covers/notes.pdf", Owner::Release, Role::Unclassified),
            asset("Covers/Back.jpg", Owner::Release, Role::Back),
            asset("CD1/Folder.jpg", Owner::Disc(1), Role::FrontCover),
            asset("Covers/cd1 back.jpg", Owner::Disc(1), Role::DiscReverse),
            asset("Covers/cd1.jpg", Owner::Disc(1), Role::DiscLabel),
            asset("Covers/Front.jpg", Owner::Release, Role::FrontCover),
            asset(
                "Covers/Booklet front.jpg",
                Owner::Release,
                Role::BookletFront,
            ),
            asset("Covers/inside.jpg", Owner::Release, Role::Unclassified),
        ];
        let booklet = vec![9, 2, 1];
        let paths: Vec<_> = order(&assets, &booklet)
            .into_iter()
            .map(|(i, s)| (assets[i].path.to_str().unwrap().to_owned(), s))
            .collect();
        let expected = [
            ("Covers/Front.jpg", Section::Cover),
            ("Covers/Back.jpg", Section::Cover),
            ("Covers/Booklet front.jpg", Section::Booklet),
            ("Covers/Booklet page 3-4.jpg", Section::Booklet),
            ("Covers/Booklet back.jpg", Section::Booklet),
            ("Covers/cd1.jpg", Section::Disc(1)),
            ("Covers/cd1 back.jpg", Section::Disc(1)),
            ("CD1/Folder.jpg", Section::Disc(1)),
            ("Covers/cd2.jpg", Section::Disc(2)),
            ("Covers/inside.jpg", Section::Other),
            ("Covers/notes.pdf", Section::Other),
        ]
        .map(|(p, s)| (p.to_owned(), s));
        assert_eq!(paths, expected);
        assert_eq!(caption(&assets[2]), "Booklet pages 3\u{2013}4");
        assert_eq!(caption(&assets[6]), "Disc 1 reverse");
        assert_eq!(caption(&assets[5]), "Disc 1 cover");
        assert_eq!(caption(&assets[8]), "Front cover");
        assert_eq!(caption(&assets[10]), "inside");
    }

    #[test]
    fn the_reader_requests_only_the_resolution_it_shows() {
        // A spread fitted across a 1,400-pixel stage at 150 % needs more
        // than a preview, and reading its print needs the original.
        assert_eq!(rendition_for(1200., None), Size::Preview);
        assert_eq!(rendition_for(1700., None), Size::Preview);
        assert_eq!(rendition_for(2100., Some(5700)), Size::Fullscreen);
        assert_eq!(rendition_for(6000., Some(5700)), Size::Original);
        // A small original is complete in the smallest class that holds it.
        assert_eq!(rendition_for(1650., Some(1650)), Size::Fullscreen);
        assert_eq!(rendition_for(3900., Some(3900)), Size::Original);
        assert_eq!(rendition_for(6000., Some(1400)), Size::Preview);
        assert_eq!(rendition_for(6000., Some(3000)), Size::Fullscreen);
        assert!(rank(Size::Original) > rank(Size::Fullscreen));
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer_and_never_shows_past_an_edge() {
        let image = (5700., 2800.);
        let frame = Frame::whole((1000., 600.), 1.5);
        let mut view = View::default();
        let fit = view.place(image, &frame);
        // Fitted and centered, inside the margin.
        assert!((fit.size.0 - (1000. - 2. * MARGIN)).abs() < 0.5);
        assert!((fit.origin.1 + fit.size.1 / 2. - 300.).abs() < 1.);
        let pointer = (700., 250.);
        let under = |p: Placement| {
            (
                (pointer.0 - p.origin.0) / p.size.0,
                (pointer.1 - p.origin.1) / p.size.1,
            )
        };
        let before = under(fit);
        view.zoom_at(3., pointer, image, &frame);
        let after = under(view.place(image, &frame));
        assert!((before.0 - after.0).abs() < 0.002 && (before.1 - after.1).abs() < 0.002);
        // Panning far past the image stops at its edge.
        view.pan_by((-100_000., -100_000.), image, &frame);
        let placed = view.place(image, &frame);
        assert!((placed.origin.0 + placed.size.0 - 1000.).abs() < 1.);
        assert!((placed.origin.1 + placed.size.1 - 600.).abs() < 1.);
        // Zoom is bounded on both ends.
        view.zoom_at(1e6, pointer, image, &frame);
        assert_eq!(view.zoom, Zoom::Relative(frame.max_zoom(image)));
        view.zoom_at(1e-6, pointer, image, &frame);
        assert!(view.is_fit());
        assert_eq!(view.place(image, &frame), fit);
        // Actual pixels shows one source pixel per device pixel.
        let actual = View {
            zoom: Zoom::Actual,
            ..View::default()
        };
        assert!((actual.device_edge(image, &frame) - 5700.).abs() < 1.);
        // A small scan is enlarged at most twofold in device pixels.
        let wide = Frame::whole((1400., 900.), 1.);
        assert_eq!(
            View::default().place((500., 500.), &wide).size,
            (868., 868.)
        );
        assert_eq!(
            View::default().place((300., 300.), &wide).size,
            (600., 600.)
        );
        for device in [1., 1.25, 1.5, 2.] {
            let frame = Frame::whole((1400., 900.), device);
            assert_eq!(actual.device_edge((300., 200.), &frame), 300.);
        }
    }

    /// A carousel narrows the room; the fitted image fills it, centered in
    /// the stage, and zooming starts from exactly that placement.
    #[test]
    fn a_narrower_room_fits_the_image_and_zoom_continues_from_it() {
        let frame = Frame {
            stage: (1200., 800.),
            room: (700., 760.),
            device: 1.5,
        };
        let image = (3000., 2000.);
        let fit = View::default().place(image, &frame);
        assert_eq!(fit.size, frame.fitted(image));
        assert!((fit.size.0 - 700.).abs() < 0.01);
        assert_eq!(fit.origin, (250., 167.));
        let mut view = View::default();
        view.zoom_at(1.0001, (600., 400.), image, &frame);
        let zoomed = view.place(image, &frame);
        assert!((zoomed.size.0 - fit.size.0).abs() < 0.2);
        assert!((zoomed.origin.0 - fit.origin.0).abs() <= 1.);
    }
}
