//! Drawing an identity at any size. Every surface that shows a playlist or
//! collection draws it here, so a change appears everywhere at once.
use super::{
    Identities,
    compose::{Composition, compose},
};
use crate::{
    artwork::{
        CoverThumbnail, ThumbnailSource,
        cover::{CoverQuery, Subject as CoverSubject, View},
    },
    ui::theme::{Materials, materials},
};
use gpui_kit::{
    assets::IconName,
    component::{Icon, h_flex, v_flex},
    prelude::*,
    *,
};
use library_core::{
    identities::{Symbol, Tint, VisualIdentity, fallback_symbol},
    store::Subject,
};
use std::sync::Arc;

/// The corner radius of an identity of `size` logical pixels: square enough
/// to read as artwork, never a pill.
pub fn radius(size: f32) -> f32 {
    (size / 7.).round().clamp(3., 8.)
}

fn frame(size: f32) -> Div {
    div()
        .size(px(size))
        .flex_shrink_0()
        .rounded(px(radius(size)))
        .overflow_hidden()
}

/// The space of an identity that is not resolved, such as one scrolled far
/// out of view. Nothing is looked up or decoded for it.
pub fn placeholder(size: f32, cx: &App) -> Div {
    frame(size).bg(materials(cx).control)
}

/// A collection whose folder cannot be reached, whatever its identity.
pub fn unavailable(size: f32, cx: &App) -> Div {
    let m = materials(cx);
    symbol_glyph(
        frame(size).bg(m.control),
        IconName::FolderX,
        size,
        m.text_muted,
    )
}

/// A library or shelf tile. Once a scan is visible it owns the tile's
/// contents, including when the tile material is translucent.
pub fn browsing_tile(
    subject: Subject,
    size: f32,
    status: Option<crate::catalog::ScanStatus>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    if let Subject::Collection(id) = subject
        && let Some(status) = status.filter(|s| *s != crate::catalog::ScanStatus::Waiting)
        && let Some(activity) = status.activity(("collection-scan", id as u64))
        && let Some(indicator) = activity.when_revealed(window, cx)
    {
        return placeholder(size, cx)
            .flex()
            .items_center()
            .justify_center()
            .child(indicator);
    }
    tile(subject, size, window, cx)
}

/// `subject`'s identity, `size` logical pixels square.
pub fn tile(subject: Subject, size: f32, window: &mut Window, cx: &mut App) -> Div {
    let m = *materials(cx);
    let frame = frame(size);
    let Some(identities) = super::authority(cx) else {
        return frame.bg(m.control);
    };
    let this = identities.read(cx);
    if this.state == super::StoreState::Loading {
        return frame.bg(m.control);
    }
    match this.identity(subject) {
        VisualIdentity::Symbol { symbol, tint } => symbol_tile(frame, symbol, tint, size, &m),
        VisualIdentity::Image { file } => match this.image(&file) {
            None if this.state == super::StoreState::Unavailable => {
                symbol_tile(frame, fallback_symbol(subject), None, size, &m)
            }
            None => frame.bg(m.control),
            Some(None) => symbol_tile(frame, fallback_symbol(subject), None, size, &m),
            Some(Some(file)) => match CoverThumbnail::get(&file, size, window, cx) {
                None => frame.bg(m.control),
                Some(None) => symbol_tile(frame, fallback_symbol(subject), None, size, &m),
                Some(Some(image)) => frame.child(cover(image)),
            },
        },
        VisualIdentity::ReleaseCovers => {
            release_covers(&identities, subject, frame, size, window, cx)
        }
    }
}

fn release_covers(
    identities: &Entity<Identities>,
    subject: Subject,
    frame: Div,
    size: f32,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let m = *materials(cx);
    let catalog = identities.read(cx).catalog.clone();
    let sources = catalog.read(cx).artwork(subject);
    // Request each cover at the tile's full size: whether it will fill the
    // tile or a cell depends on which others have artwork. At sidebar
    // sizes both share one decoded edge. Covers are told apart by what
    // they show, so the same picture in two places appears once.
    let lookups = sources.iter().map(|source| {
        let revision = catalog.read(cx).cover_revision(source.root, 0);
        let cover = if let Some(member) = source.disc {
            CoverQuery {
                subject: CoverSubject::CatalogAlbum(member),
                view: View::Release,
                revision,
            }
            .lookup(None, size, window, cx)?
            .map(|(_, cover)| cover)
        } else {
            let image = ThumbnailSource::embedded(source.source.clone(), revision, Vec::new());
            CoverThumbnail::cover(&image, size, window, cx)?
        };
        Some(cover.map(|cover| (cover.print, cover.image)))
    });
    match compose(lookups, crate::artwork::Fingerprint::matches) {
        Composition::Pending => frame.bg(m.control),
        Composition::Missing => symbol_tile(frame, fallback_symbol(subject), None, size, &m),
        Composition::Covers(covers) => {
            mosaic(frame, covers.into_iter().map(|(_, image)| image).collect())
        }
    }
}

fn cover(image: Arc<RenderImage>) -> Img {
    img(image).size_full().object_fit(ObjectFit::Cover)
}

/// One cover fills the tile; two share it side by side; three give the
/// first cover the left half; four make a two-by-two grid. Each cover is
/// cropped to its cell from the center, never stretched.
fn mosaic(frame: Div, covers: Vec<Arc<RenderImage>>) -> Div {
    let cell = |image: Arc<RenderImage>| div().flex_1().min_w_0().min_h_0().child(cover(image));
    let mut covers = covers.into_iter();
    let mut next = || covers.next().map(cell);
    let first = next();
    let second = next();
    let third = next();
    let fourth = next();
    match (first, second, third, fourth) {
        (Some(a), None, ..) => frame.flex().child(a),
        (Some(a), Some(b), None, _) => frame.flex().child(a).child(b),
        (Some(a), Some(b), Some(c), None) => frame
            .flex()
            .child(a)
            .child(v_flex().flex_1().min_w_0().child(b).child(c)),
        (Some(a), Some(b), Some(c), Some(d)) => frame
            .flex()
            .flex_col()
            .child(h_flex().flex_1().min_h_0().child(a).child(b))
            .child(h_flex().flex_1().min_h_0().child(c).child(d)),
        _ => frame,
    }
}

pub(super) fn symbol_tile(
    frame: Div,
    symbol: Symbol,
    tint: Option<Tint>,
    size: f32,
    m: &Materials,
) -> Div {
    let (fill, ink) = match tint {
        Some(tint) => (tint_color(tint).opacity(0.2), tint_color(tint)),
        None => (m.control, m.text_muted),
    };
    symbol_glyph(frame.bg(fill), symbol_icon(symbol), size, ink)
}

fn symbol_glyph(frame: Div, icon: IconName, size: f32, ink: Hsla) -> Div {
    // A glyph grows with its tile, but stops short of a poster.
    let glyph = (size * 0.55).round().clamp(14., 56.);
    frame
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(icon).size(px(glyph)).text_color(ink))
}

/// The glyph that draws `symbol`.
pub fn symbol_icon(symbol: Symbol) -> IconName {
    match symbol {
        Symbol::ListMusic => IconName::ListMusic,
        Symbol::Music => IconName::Music,
        Symbol::AudioLines => IconName::AudioLines,
        Symbol::Disc => IconName::Disc3,
        Symbol::Headphones => IconName::Headphones,
        Symbol::Radio => IconName::Radio,
        Symbol::Mic => IconName::Mic,
        Symbol::Guitar => IconName::Guitar,
        Symbol::Piano => IconName::Piano,
        Symbol::Drum => IconName::Drum,
        Symbol::Heart => IconName::Heart,
        Symbol::Star => IconName::Star,
        Symbol::Flame => IconName::Flame,
        Symbol::Zap => IconName::Zap,
        Symbol::Sparkles => IconName::Sparkles,
        Symbol::Moon => IconName::Moon,
        Symbol::Sun => IconName::Sun,
        Symbol::Coffee => IconName::Coffee,
        Symbol::Car => IconName::Car,
        Symbol::Dumbbell => IconName::Dumbbell,
        Symbol::Party => IconName::PartyPopper,
        Symbol::Leaf => IconName::Leaf,
        Symbol::Snowflake => IconName::Snowflake,
        Symbol::Mountain => IconName::Mountain,
        Symbol::Rocket => IconName::Rocket,
        Symbol::Gem => IconName::Gem,
        Symbol::Skull => IconName::Skull,
        Symbol::Folder => IconName::Folder,
    }
}

/// A tint's color. Muted to sit on graphite next to real artwork.
pub fn tint_color(tint: Tint) -> Hsla {
    rgb(match tint {
        Tint::Red => 0xe07a70,
        Tint::Orange => 0xe0955e,
        Tint::Amber => 0xd8b25a,
        Tint::Green => 0x83bd8c,
        Tint::Teal => 0x65b8b0,
        Tint::Blue => 0x7fa8db,
        Tint::Violet => 0xa894dc,
        Tint::Pink => 0xd888b4,
    })
    .into()
}
