//! What a playlist or collection looks like wherever it is listed.
//!
//! A subject's identity is its own artwork by default: the covers of its
//! first distinct releases, in the order the listener owns. The listener may
//! choose a symbol with an optional tint, or an image of their own, and reset
//! to the default at any time. Collections are folders on disk, so they keep
//! a folder symbol until the listener chooses otherwise.
//!
//! Only chosen identities are saved, with the workspace profile. A chosen
//! image is copied into the profile's `Artwork` folder at a bounded size, so
//! it survives the original being moved, and decodes through the same
//! thumbnail cache as every cover.
use super::{CoverFile, CoverThumbnail, TrackCover};
use crate::{
    catalog::{Catalog, CatalogEvent},
    store::{PlaylistId, RootId},
    theme::{Materials, materials},
};
use gpui_kit::{
    assets::IconName,
    component::{
        Icon, Selectable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::Arc,
};

gpui_kit::actions!(identity, [ChooseFocused]);

/// The dialog confirms on Enter. Inside the editor, Enter instead chooses the
/// focused symbol, tint or command, as Space does.
pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "enter",
        ChooseFocused,
        Some("IdentityChoice"),
    )]);
}

/// Wraps one of the editor's controls so Enter activates it.
fn on_enter(
    control: impl IntoElement,
    choose: impl Fn(&ChooseFocused, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .key_context("IdentityChoice")
        .on_action(choose)
        .child(control)
}

/// Something in the library with an identity of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Subject {
    Playlist(PlaylistId),
    Collection(RootId),
}
impl Subject {
    /// The identity a subject has until the listener chooses another.
    pub fn default_identity(self) -> Identity {
        match self {
            Self::Playlist(_) => Identity::Artwork,
            Self::Collection(_) => Identity::Symbol {
                symbol: Symbol::Folder,
                tint: None,
            },
        }
    }
    /// The symbol shown when no artwork can be found.
    fn fallback(self) -> Symbol {
        match self {
            Self::Playlist(_) => Symbol::ListMusic,
            Self::Collection(_) => Symbol::Folder,
        }
    }
    fn noun(self) -> &'static str {
        match self {
            Self::Playlist(_) => "playlist",
            Self::Collection(_) => "collection",
        }
    }
}

macro_rules! symbols {
    ($($variant:ident: $icon:ident, $label:literal;)*) => {
        /// A drawn identity. Saved by name, so the order may change freely.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum Symbol { $($variant),* }
        impl Symbol {
            pub const ALL: &[Self] = &[$(Self::$variant),*];
            pub fn icon(self) -> IconName {
                match self { $(Self::$variant => IconName::$icon),* }
            }
            pub fn label(self) -> &'static str {
                match self { $(Self::$variant => $label),* }
            }
        }
    };
}
symbols! {
    ListMusic: ListMusic, "Music List";
    Music: Music, "Notes";
    AudioLines: AudioLines, "Sound";
    Disc: Disc3, "Disc";
    Headphones: Headphones, "Headphones";
    Radio: Radio, "Radio";
    Mic: Mic, "Microphone";
    Guitar: Guitar, "Guitar";
    Piano: Piano, "Piano";
    Drum: Drum, "Drum";
    Heart: Heart, "Heart";
    Star: Star, "Star";
    Flame: Flame, "Flame";
    Zap: Zap, "Lightning";
    Sparkles: Sparkles, "Sparkles";
    Moon: Moon, "Moon";
    Sun: Sun, "Sun";
    Coffee: Coffee, "Coffee";
    Car: Car, "Car";
    Dumbbell: Dumbbell, "Workout";
    Party: PartyPopper, "Party";
    Leaf: Leaf, "Leaf";
    Snowflake: Snowflake, "Snowflake";
    Mountain: Mountain, "Mountain";
    Rocket: Rocket, "Rocket";
    Gem: Gem, "Gem";
    Skull: Skull, "Skull";
    Folder: Folder, "Folder";
}

/// A symbol's color. Muted to sit on graphite next to real artwork.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tint {
    Red,
    Orange,
    Amber,
    Green,
    Teal,
    Blue,
    Violet,
    Pink,
}
impl Tint {
    pub const ALL: &[Self] = &[
        Self::Red,
        Self::Orange,
        Self::Amber,
        Self::Green,
        Self::Teal,
        Self::Blue,
        Self::Violet,
        Self::Pink,
    ];
    pub fn color(self) -> Hsla {
        rgb(match self {
            Self::Red => 0xe07a70,
            Self::Orange => 0xe0955e,
            Self::Amber => 0xd8b25a,
            Self::Green => 0x83bd8c,
            Self::Teal => 0x65b8b0,
            Self::Blue => 0x7fa8db,
            Self::Violet => 0xa894dc,
            Self::Pink => 0xd888b4,
        })
        .into()
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Orange => "Orange",
            Self::Amber => "Amber",
            Self::Green => "Green",
            Self::Teal => "Teal",
            Self::Blue => "Blue",
            Self::Violet => "Violet",
            Self::Pink => "Pink",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Identity {
    /// Covers of the subject's own releases.
    Artwork,
    Symbol {
        symbol: Symbol,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tint: Option<Tint>,
    },
    /// An image the listener chose, by its file name in the profile's
    /// `Artwork` folder.
    Image { file: String },
}

/// Identities the listener chose, as the profile keeps them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub playlists: BTreeMap<PlaylistId, Identity>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub collections: BTreeMap<RootId, Identity>,
}
impl Saved {
    fn get(&self, subject: Subject) -> Option<&Identity> {
        match subject {
            Subject::Playlist(id) => self.playlists.get(&id),
            Subject::Collection(id) => self.collections.get(&id),
        }
    }
    /// Records `identity`, or forgets the subject's choice when it is the
    /// default. Returns the identity it replaces.
    fn set(&mut self, subject: Subject, identity: Option<Identity>) -> Option<Identity> {
        let identity = identity.filter(|i| *i != subject.default_identity());
        match (subject, identity) {
            (Subject::Playlist(id), Some(i)) => self.playlists.insert(id, i),
            (Subject::Playlist(id), None) => self.playlists.remove(&id),
            (Subject::Collection(id), Some(i)) => self.collections.insert(id, i),
            (Subject::Collection(id), None) => self.collections.remove(&id),
        }
    }
    fn images(&self) -> impl Iterator<Item = &str> {
        self.playlists
            .values()
            .chain(self.collections.values())
            .filter_map(|i| match i {
                Identity::Image { file } => Some(file.as_str()),
                _ => None,
            })
    }
}

pub enum IdentityEvent {
    /// A choice changed and should be saved.
    Changed,
    Notice(String),
}

pub struct Identities {
    saved: Saved,
    catalog: Entity<Catalog>,
    /// The profile's `Artwork` folder, when the profile has a location.
    dir: Option<PathBuf>,
    /// Chosen images, checked off the interface thread. A name that is
    /// absent is still being checked; `None` is a file that is gone.
    images: HashMap<String, Option<CoverFile>>,
    _catalog: Subscription,
}
impl EventEmitter<IdentityEvent> for Identities {}

impl Identities {
    pub fn new(
        saved: Saved,
        dir: Option<PathBuf>,
        catalog: Entity<Catalog>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&catalog, |s: &mut Self, _, e, cx| {
            if let CatalogEvent::Removed(subject) = e {
                s.set(*subject, None, cx);
            }
        });
        let mut this = Self {
            saved,
            catalog,
            dir,
            images: HashMap::new(),
            _catalog: subscription,
        };
        this.check_images(cx);
        this
    }
    pub fn saved(&self) -> &Saved {
        &self.saved
    }
    pub fn identity(&self, subject: Subject) -> Identity {
        self.saved
            .get(subject)
            .cloned()
            .unwrap_or_else(|| subject.default_identity())
    }
    /// Chooses `identity` for `subject`; `None` restores its default.
    pub fn set(&mut self, subject: Subject, identity: Option<Identity>, cx: &mut Context<Self>) {
        if identity.as_ref().unwrap_or(&subject.default_identity()) == &self.identity(subject) {
            return;
        }
        if let Some(Identity::Image { file }) = self.saved.set(subject, identity) {
            self.release_image(file, cx);
        }
        cx.emit(IdentityEvent::Changed);
        cx.notify();
    }
    /// Looks up every chosen image's file on a background thread.
    fn check_images(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let names: Vec<String> = self
            .saved
            .images()
            .filter(|name| !self.images.contains_key(*name))
            .map(ToOwned::to_owned)
            .collect();
        if names.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    names
                        .into_iter()
                        .map(|name| {
                            let file = image_path(&dir, &name).and_then(CoverFile::new);
                            (name, file)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.images.extend(found);
                cx.notify();
            });
        })
        .detach();
    }
    /// Deletes the profile's copy of an image no identity uses any more.
    fn release_image(&mut self, file: String, cx: &mut Context<Self>) {
        if self.saved.images().any(|f| f == file) {
            return;
        }
        self.images.remove(&file);
        let Some(path) = self.dir.as_deref().and_then(|dir| image_path(dir, &file)) else {
            return;
        };
        cx.background_spawn(async move {
            let _ = std::fs::remove_file(path);
        })
        .detach();
    }
    /// Asks for an image file and makes a bounded copy of it the subject's
    /// identity. Nothing changes if the file cannot be read as an image.
    pub fn choose_image(&mut self, subject: Subject, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else {
            cx.emit(IdentityEvent::Notice(
                "Images need workspace storage, which is unavailable.".into(),
            ));
            return;
        };
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose Image".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let stored = cx
                .background_spawn(async move { store_image(&path, &dir) })
                .await;
            let _ = this.update(cx, |s, cx| match stored {
                Some((name, file)) => {
                    s.images.insert(name.clone(), Some(file));
                    s.set(subject, Some(Identity::Image { file: name }), cx);
                }
                None => cx.emit(IdentityEvent::Notice(
                    "That file could not be read as a PNG or JPEG image.".into(),
                )),
            });
        })
        .detach();
    }
}

/// Edge of the copy kept in the profile, in pixels: enough for a large
/// header at 200 % without keeping the original's full resolution.
const STORED_EDGE: u32 = 512;

fn image_path(dir: &Path, name: &str) -> Option<PathBuf> {
    // Names are written by `store_image`; anything else is not ours.
    (name.len() == 20
        && name.ends_with(".png")
        && name[..16].bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| dir.join(name))
}

/// Copies an image into `dir` as a PNG no larger than [`STORED_EDGE`],
/// named by its content so the same picture is stored once.
fn store_image(path: &Path, dir: &Path) -> Option<(String, CoverFile)> {
    let image = super::decode(&super::file_bytes(path)?, STORED_EDGE)?;
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    let png = png.into_inner();
    let mut hash = std::hash::DefaultHasher::new();
    png.hash(&mut hash);
    let name = format!("{:016x}.png", hash.finish());
    let target = dir.join(&name);
    if !target.is_file() {
        std::fs::create_dir_all(dir).ok()?;
        let partial = dir.join(format!("{name}.partial"));
        std::fs::write(&partial, &png).ok()?;
        std::fs::rename(&partial, &target).ok()?;
    }
    Some((name.clone(), CoverFile::new(target)?))
}

/// The covers a composition shows, at most four.
const SHOWN: usize = 4;

/// What automatic artwork resolves to.
#[derive(Debug, PartialEq)]
pub enum Composition<T> {
    /// An earlier candidate is still loading. Showing the covers found so
    /// far would change the composition again a moment later.
    Pending,
    /// No candidate has artwork.
    Missing,
    /// One to four distinct covers, in candidate order.
    Covers(Vec<T>),
}

/// Takes covers in candidate order until four distinct ones are found. A
/// release without artwork is passed over; the same picture used by two
/// releases appears once. Candidates after the fourth cover are never asked
/// for, so they are never decoded.
pub fn compose<K: PartialEq, T>(
    candidates: impl IntoIterator<Item = Option<Option<(K, T)>>>,
) -> Composition<(K, T)> {
    let mut covers: Vec<(K, T)> = Vec::with_capacity(SHOWN);
    for candidate in candidates {
        match candidate {
            None => return Composition::Pending,
            Some(None) => {}
            Some(Some(cover)) => {
                if !covers.iter().any(|(key, _)| *key == cover.0) {
                    covers.push(cover);
                }
                if covers.len() == SHOWN {
                    break;
                }
            }
        }
    }
    if covers.is_empty() {
        Composition::Missing
    } else {
        Composition::Covers(covers)
    }
}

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

/// `subject`'s identity, `size` logical pixels square.
pub fn tile(
    identities: &Entity<Identities>,
    subject: Subject,
    size: f32,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let m = *materials(cx);
    let this = identities.read(cx);
    let identity = this.identity(subject);
    let frame = frame(size);
    match identity {
        Identity::Symbol { symbol, tint } => symbol_tile(frame, symbol, tint, size, &m),
        Identity::Image { file } => match this.images.get(&file).cloned() {
            None => frame.bg(m.control),
            Some(None) => symbol_tile(frame, subject.fallback(), None, size, &m),
            Some(Some(file)) => match CoverThumbnail::get(&file, size, window, cx) {
                None => frame.bg(m.control),
                Some(None) => symbol_tile(frame, subject.fallback(), None, size, &m),
                Some(Some(image)) => frame.child(cover(image)),
            },
        },
        Identity::Artwork => {
            let catalog = this.catalog.read(cx);
            let revision = catalog.artwork_revision;
            let sources = catalog.artwork(subject);
            // Request each cover at the tile's full size: whether it will
            // fill the tile or a cell depends on which others have artwork.
            // At sidebar sizes both share one decoded edge.
            let lookups = sources
                .iter()
                .map(|source| TrackCover::of(source, revision).lookup(size, window, cx));
            match compose(lookups) {
                Composition::Pending => frame.bg(m.control),
                Composition::Missing => symbol_tile(frame, subject.fallback(), None, size, &m),
                Composition::Covers(covers) => {
                    mosaic(frame, covers.into_iter().map(|(_, image)| image).collect())
                }
            }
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

fn symbol_tile(frame: Div, symbol: Symbol, tint: Option<Tint>, size: f32, m: &Materials) -> Div {
    let (fill, ink) = match tint {
        Some(tint) => (tint.color().opacity(0.2), tint.color()),
        None => (m.control, m.text_muted),
    };
    frame.bg(fill).flex().items_center().justify_center().child(
        Icon::new(symbol.icon())
            .size(px((size * 0.55).round().clamp(14., 40.)))
            .text_color(ink),
    )
}

/// How the editor's choices are grouped.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Artwork,
    Symbol,
    Image,
}
impl Kind {
    fn of(identity: &Identity) -> Self {
        match identity {
            Identity::Artwork => Self::Artwork,
            Identity::Symbol { .. } => Self::Symbol,
            Identity::Image { .. } => Self::Image,
        }
    }
}

/// Changes a subject's identity, applying each choice as it is made.
pub struct Editor {
    identities: Entity<Identities>,
    subject: Subject,
    name: SharedString,
    /// The group of choices on show. Image shows its button before any
    /// image is chosen.
    kind: Kind,
    _observe: Subscription,
}
impl Editor {
    /// Opens the editor for `subject`, which is called `name`.
    pub fn open(
        identities: Entity<Identities>,
        subject: Subject,
        name: SharedString,
        window: &mut Window,
        cx: &mut App,
    ) {
        let kind = Kind::of(&identities.read(cx).identity(subject));
        let editor = cx.new(|cx| Self {
            _observe: cx.observe(&identities, |_, _, cx| cx.notify()),
            identities,
            subject,
            name,
            kind,
        });
        window.open_dialog(cx, move |dialog, _, cx| {
            let m = *materials(cx);
            let reset = editor.clone();
            dialog
                .w(px(424.))
                .title("Cover")
                .child(editor.clone())
                .footer(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child({
                            let (click, enter) = (reset.clone(), reset.clone());
                            on_enter(
                                Button::new("identity-reset")
                                    .ghost()
                                    .small()
                                    .label("Reset to Default")
                                    .text_color(m.text_muted)
                                    .on_click(move |_, _, cx| {
                                        click.update(cx, |e, cx| e.reset(cx));
                                    }),
                                move |_, _, cx| enter.update(cx, |e, cx| e.reset(cx)),
                            )
                        })
                        .child(
                            Button::new("identity-done")
                                .primary()
                                .small()
                                .label("Done")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        ),
                )
        });
    }
    fn set(&mut self, identity: Identity, cx: &mut Context<Self>) {
        self.kind = Kind::of(&identity);
        let subject = self.subject;
        self.identities
            .update(cx, |i, cx| i.set(subject, Some(identity), cx));
    }
    fn reset(&mut self, cx: &mut Context<Self>) {
        let subject = self.subject;
        self.kind = Kind::of(&subject.default_identity());
        self.identities.update(cx, |i, cx| i.set(subject, None, cx));
    }
    fn choose(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let subject = self.subject;
        let current = self.identities.read(cx).identity(subject);
        self.kind = kind;
        match kind {
            Kind::Artwork => self.set(Identity::Artwork, cx),
            Kind::Symbol if Kind::of(&current) != Kind::Symbol => self.set(
                Identity::Symbol {
                    symbol: subject.fallback(),
                    tint: None,
                },
                cx,
            ),
            _ => cx.notify(),
        }
    }
    fn describe(&self, identity: &Identity, cx: &App) -> String {
        let noun = self.subject.noun();
        match identity {
            Identity::Artwork => {
                let found = self
                    .identities
                    .read(cx)
                    .catalog
                    .read(cx)
                    .artwork(self.subject)
                    .len();
                if found == 0 {
                    format!("Artwork appears once this {noun} has releases with covers.")
                } else {
                    match self.subject {
                        Subject::Playlist(_) => "Covers of the first releases, in playlist order. \
                             Reorder the playlist to change them."
                            .into(),
                        Subject::Collection(_) => {
                            "Covers of the first releases, in folder order.".into()
                        }
                    }
                }
            }
            Identity::Symbol { symbol, tint } => match tint {
                Some(tint) => format!("{} symbol in {}.", symbol.label(), tint.label()),
                None => format!("{} symbol.", symbol.label()),
            },
            Identity::Image { .. } => format!("An image chosen for this {noun}."),
        }
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let identity = self.identities.read(cx).identity(self.subject);
        let preview = tile(&self.identities, self.subject, 72., window, cx);
        let choice = |id: &'static str, label: &'static str, kind: Kind, cx: &mut Context<Self>| {
            on_enter(
                crate::panels::header::scope_choice(id, label, self.kind == kind, &m)
                    .toggled(self.kind == kind)
                    .on_click(cx.listener(move |e, _, _, cx| e.choose(kind, cx))),
                cx.listener(move |e, _, _, cx| e.choose(kind, cx)),
            )
        };
        let choices = h_flex()
            .gap(px(4.))
            .child(choice("identity-artwork", "Artwork", Kind::Artwork, cx))
            .child(choice("identity-symbol", "Symbol", Kind::Symbol, cx))
            .child(choice("identity-image", "Image", Kind::Image, cx));
        let body = match self.kind {
            Kind::Artwork => div(),
            Kind::Symbol => {
                let (current, tint) = match identity {
                    Identity::Symbol { symbol, tint } => (Some(symbol), tint),
                    _ => (None, None),
                };
                v_flex()
                    .gap(px(12.))
                    .child(self.symbols(current, tint, &m, cx))
                    .child(self.tints(current, tint, &m, cx))
            }
            Kind::Image => {
                let choose = |e: &mut Self, cx: &mut Context<Self>| {
                    let subject = e.subject;
                    e.identities.update(cx, |i, cx| i.choose_image(subject, cx));
                };
                h_flex().child(on_enter(
                    Button::new("identity-choose-image")
                        .small()
                        .label(if matches!(identity, Identity::Image { .. }) {
                            "Choose Another Image…"
                        } else {
                            "Choose Image…"
                        })
                        .on_click(cx.listener(move |e, _, _, cx| choose(e, cx))),
                    cx.listener(move |e, _, _, cx| choose(e, cx)),
                ))
            }
        };
        v_flex()
            .gap(px(16.))
            .text_size(px(crate::theme::size::TEXT))
            .child(
                h_flex().gap(px(16.)).items_center().child(preview).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(m.text)
                                .child(self.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(crate::theme::size::TEXT_SMALL))
                                .text_color(m.text_muted)
                                .child(self.describe(&identity, cx)),
                        ),
                ),
            )
            .child(choices)
            .child(body)
    }
}

impl Editor {
    fn symbols(
        &self,
        current: Option<Symbol>,
        tint: Option<Tint>,
        m: &Materials,
        cx: &mut Context<Self>,
    ) -> Div {
        let ink = tint.map_or(m.text_muted, Tint::color);
        let mut grid = div().flex().flex_wrap().gap(px(4.));
        for (ix, &symbol) in Symbol::ALL.iter().enumerate() {
            let selected = current == Some(symbol);
            let choose = move |e: &mut Self, cx: &mut Context<Self>| {
                e.set(Identity::Symbol { symbol, tint }, cx)
            };
            grid = grid.child(on_enter(
                Button::new(("identity-symbol", ix))
                    .ghost()
                    .size(px(40.))
                    .icon(
                        Icon::new(symbol.icon())
                            .size(px(18.))
                            .text_color(if selected { ink } else { m.text_muted }),
                    )
                    .selected(selected)
                    .toggled(selected)
                    .accessibility_label(symbol.label())
                    .tooltip(symbol.label())
                    .on_click(cx.listener(move |e, _, _, cx| choose(e, cx))),
                cx.listener(move |e, _, _, cx| choose(e, cx)),
            ));
        }
        grid
    }
    fn tints(
        &self,
        current: Option<Symbol>,
        tint: Option<Tint>,
        m: &Materials,
        cx: &mut Context<Self>,
    ) -> Div {
        let symbol = current.unwrap_or(self.subject.fallback());
        let swatch = |id: (&'static str, usize), color: Option<Tint>, cx: &mut Context<Self>| {
            let selected = tint == color;
            let label = color.map_or("Neutral", Tint::label);
            let choose = move |e: &mut Self, cx: &mut Context<Self>| {
                e.set(
                    Identity::Symbol {
                        symbol,
                        tint: color,
                    },
                    cx,
                )
            };
            let button = Button::new(id)
                .ghost()
                .size(px(32.))
                .p_0()
                .selected(selected)
                .toggled(selected)
                .accessibility_label(label)
                .tooltip(label)
                .child(
                    div()
                        .size(px(16.))
                        .flex_shrink_0()
                        .rounded(px(4.))
                        .bg(color.map_or(m.text_faint, Tint::color)),
                )
                .on_click(cx.listener(move |e, _, _, cx| choose(e, cx)));
            on_enter(button, cx.listener(move |e, _, _, cx| choose(e, cx)))
        };
        let mut row = h_flex()
            .gap(px(2.))
            .child(swatch(("identity-tint", 0), None, cx));
        for (ix, &color) in Tint::ALL.iter().enumerate() {
            row = row.child(swatch(("identity-tint", ix + 1), Some(color), cx));
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Composition, Identity, STORED_EDGE, Saved, Subject, Symbol, Tint, compose, image_path,
        store_image,
    };

    fn ready(key: u8) -> Option<Option<(u8, ())>> {
        Some(Some((key, ())))
    }
    fn keys(c: Composition<(u8, ())>) -> Vec<u8> {
        match c {
            Composition::Covers(c) => c.into_iter().map(|(k, _)| k).collect(),
            other => panic!("expected covers, got {other:?}"),
        }
    }

    #[test]
    fn compositions_skip_missing_and_repeated_covers_and_stop_at_four() {
        assert_eq!(compose::<u8, ()>([]), Composition::Missing);
        assert_eq!(
            compose([Some(None), Some(None)]),
            Composition::<(u8, ())>::Missing
        );
        assert_eq!(keys(compose([ready(1)])), [1]);
        // Many tracks of one release, or two releases sharing one picture,
        // never fill a mosaic with the same cover.
        assert_eq!(keys(compose([ready(1), ready(1), ready(1)])), [1]);
        assert_eq!(keys(compose([ready(1), Some(None), ready(2)])), [1, 2]);
        assert_eq!(
            keys(compose([ready(3), ready(1), ready(3), ready(2)])),
            [3, 1, 2]
        );
        // Candidates after the fourth cover are not even asked for.
        let asked = std::cell::Cell::new(0);
        let candidates = [1, 2, 2, 3, 4, 5, 6].map(|k| {
            let asked = &asked;
            move || {
                asked.set(asked.get() + 1);
                ready(k)
            }
        });
        let c = compose(candidates.iter().map(|f| f()));
        assert_eq!(keys(c), [1, 2, 3, 4]);
        assert_eq!(asked.get(), 5);
    }

    #[test]
    fn a_loading_candidate_holds_the_composition_until_it_resolves() {
        assert_eq!(compose([ready(1), None, ready(2)]), Composition::Pending);
        // A loading candidate after the fourth cover does not matter.
        assert_eq!(
            keys(compose([ready(1), ready(2), ready(3), ready(4), None])),
            [1, 2, 3, 4]
        );
    }

    #[test]
    fn only_chosen_identities_are_saved_and_defaults_are_forgotten() {
        let mut saved = Saved::default();
        let red_star = Identity::Symbol {
            symbol: Symbol::Star,
            tint: Some(Tint::Red),
        };
        assert!(
            saved
                .set(Subject::Playlist(4), Some(red_star.clone()))
                .is_none()
        );
        // Choosing the default removes the entry.
        saved.set(Subject::Playlist(5), Some(Identity::Artwork));
        saved.set(
            Subject::Collection(2),
            Some(Identity::Symbol {
                symbol: Symbol::Folder,
                tint: None,
            }),
        );
        saved.set(
            Subject::Collection(3),
            Some(Identity::Image {
                file: "0123456789abcdef.png".into(),
            }),
        );
        let json = serde_json::to_value(&saved).unwrap();
        let expected: serde_json::Value = serde_json::from_str(
            r#"{
                "playlists": {"4": {"kind": "symbol", "symbol": "star", "tint": "red"}},
                "collections": {"3": {"kind": "image", "file": "0123456789abcdef.png"}}
            }"#,
        )
        .unwrap();
        assert_eq!(json, expected);
        let restored: Saved = serde_json::from_value(json).unwrap();
        assert_eq!(restored, saved);
        assert_eq!(
            serde_json::to_value(Saved::default()).unwrap(),
            serde_json::json!({})
        );
        assert_eq!(
            saved.set(Subject::Playlist(4), None),
            Some(red_star),
            "reset returns the replaced choice"
        );
    }

    #[test]
    fn stored_images_are_bounded_named_by_content_and_never_outside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("photo.png");
        image::DynamicImage::new_rgb8(1600, 900)
            .save(&source)
            .unwrap();
        let store = dir.path().join("Artwork");
        let (name, file) = store_image(&source, &store).unwrap();
        let (again, _) = store_image(&source, &store).unwrap();
        assert_eq!(name, again);
        assert_eq!(std::fs::read_dir(&store).unwrap().count(), 1);
        let copy = image::open(file.path()).unwrap();
        assert_eq!((copy.width(), copy.height()), (STORED_EDGE, 288));
        assert_eq!(image_path(&store, &name), Some(file.path().to_owned()));
        assert!(image_path(&store, "..\\..\\evil.png").is_none());
        assert!(store_image(&dir.path().join("missing.png"), &store).is_none());
        std::fs::write(dir.path().join("text.png"), b"not an image").unwrap();
        assert!(store_image(&dir.path().join("text.png"), &store).is_none());
    }
}
