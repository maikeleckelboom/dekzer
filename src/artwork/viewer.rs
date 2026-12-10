//! The artwork reader: one release's cover, booklet, discs and other scans as a
//! sequence on a stage, the current image fitted in the middle and its
//! neighbors partly in view, with an optional filmstrip beside it. The Music
//! Browser shows it for a release, and the Artwork panel shows it beside
//! other work, following playback or keeping a chosen release.
//!
//! Every image is laid out from its source's own size, read from its header
//! while the release opens, so a thumbnail, a preview and the original all
//! fill the same place and detail arrives without moving anything. The
//! stage holds pixels only for the images in view: the current one at the
//! smallest delivered size that covers its displayed pixels, its neighbors
//! at a preview at most. Pan and zoom move the held raster.
mod arrangement;
mod input;
pub(crate) use input::bind_keys;
mod menu;
mod render;

use super::carousel::{Axis, Orientation, Track};
use crate::{
    artwork::{
        delivery::{self, ImageReceipt, ImageView},
        edition::{self, Edition, View},
        subject::{self, Opened, Request, Subject},
    },
    catalog::{Catalog, CatalogEvent},
};
use artwork_image::Size;
use gpui_kit::{component::WindowExt, prelude::*, *};
use library_core::store::Ticket;
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// Opening a release says so only when it takes noticeably long.
const OPENING_NOTICE: Duration = Duration::from_millis(300);
/// The strip waits this long for the first stage image before its
/// thumbnails ask for the decoder, so the stage is drawn first.
const STRIP_DELAY: Duration = Duration::from_millis(400);
/// A zoom gesture asks for the original only once it pauses.
const SETTLE: Duration = Duration::from_millis(180);
/// How quickly the sequence settles on an image after a step or a release
/// of the pointer, and the slower drift of a slideshow.
const TRAVEL: Duration = Duration::from_millis(340);
const SLIDE_TRAVEL: Duration = Duration::from_millis(1200);
pub(crate) const INTERVALS: [u64; 3] = [5, 10, 20];
pub(crate) const DEFAULT_INTERVAL: u64 = 10;

/// Where a reader appears.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chrome {
    /// A temporary full-window reader opened from the player.
    Player,
    /// In a Music Browser, in place of a release's tracks.
    Browser,
    /// In an Artwork panel, with its own title.
    Panel,
}

/// Where a newly opened release starts.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Start {
    #[default]
    Front,
    Disc(u32),
    Path(PathBuf),
    /// Preserve the page only if playback resolves to the same edition, or
    /// with `front`, travel from it to the edition's first image.
    Following {
        subject: Subject,
        path: PathBuf,
        front: bool,
    },
}

/// A release and image to show again, as an Artwork panel saves it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Pin {
    pub subject: Subject,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

/// How an Artwork panel's reader relates to playback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Association {
    /// Shows the playing release and moves on with playback.
    #[default]
    Following,
    /// Was following until the listener turned to an image of their own;
    /// stays with it until asked to return to the playing release.
    Exploring,
    /// Keeps a release the listener chose.
    Pinned,
}

/// How one reader presents a release, kept by the panel or browser that
/// shows it. Defaults are not written.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    #[serde(skip_serializing_if = "is_automatic")]
    pub orientation: Orientation,
    #[serde(skip_serializing_if = "is_true")]
    pub filmstrip: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub slideshow: bool,
    #[serde(skip_serializing_if = "is_default_interval")]
    pub interval: u64,
    /// A slideshow carries on from the last image to the first.
    #[serde(rename = "loop", skip_serializing_if = "is_true")]
    pub looping: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            orientation: Orientation::Automatic,
            filmstrip: true,
            slideshow: false,
            interval: DEFAULT_INTERVAL,
            looping: true,
        }
    }
}

impl Preferences {
    /// Saved values the reader offers no choice for fall back.
    fn valid(mut self) -> Self {
        if !INTERVALS.contains(&self.interval) {
            self.interval = DEFAULT_INTERVAL;
        }
        self
    }
}

fn is_true(value: &bool) -> bool {
    *value
}
fn is_automatic(value: &Orientation) -> bool {
    *value == Orientation::Automatic
}
fn is_default_interval(value: &u64) -> bool {
    *value == DEFAULT_INTERVAL
}

pub(crate) enum ViewerEvent {
    /// Escape or the close button in a Music Browser.
    Close,
    /// The image, release or a preference changed.
    Changed,
    /// Show this release in an Artwork panel.
    ShowInPanel(Pin),
    Browse(crate::catalog::Location),
    /// The listener chose how an Artwork panel relates to playback.
    Associate(Association),
    /// The listener turned to an image of their own choosing.
    Examined,
}
impl EventEmitter<ViewerEvent> for ArtworkViewer {}

enum Status {
    /// Nothing to show yet, and why.
    Idle(SharedString),
    Opening(Instant),
    Ready,
    Failed(String),
}

/// Delivered pixels of one image.
struct Raster {
    size: Size,
    image: Arc<RenderImage>,
}

/// One image's pixels on the stage: those shown and those on their way.
/// Each slot owns its request, so leaving the stage cancels it.
struct Slot {
    item: usize,
    view: ImageView,
    raster: Option<Raster>,
    /// The size asked for and not yet delivered.
    wanted: Option<Size>,
    /// A size the worker could not deliver, not asked for again.
    failed: Option<Size>,
    _task: Option<Task<()>>,
}

/// How the sequence moves to an image.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Motion {
    /// At the pace of a step or a release of the pointer.
    Travel,
    /// The slower drift of a slideshow.
    Slide,
    /// At once: a new release or a restored page.
    Jump,
}

/// Where the sequence is and where it is going.
#[derive(Default)]
struct Travel {
    /// The sequence index traveled to. Outside the release only while a
    /// looping slideshow crosses from its last image to its first.
    index: isize,
    /// A position the pointer or a touchpad holds the sequence at.
    held: Option<f32>,
    /// The position drawn last.
    drawn: f32,
    /// Restarts the spring, so it adopts the target at once.
    epoch: u64,
    gentle: bool,
}

impl Travel {
    fn target(&self) -> f32 {
        self.held.unwrap_or(self.index as f32)
    }

    fn settled(&self) -> bool {
        self.held.is_none() && self.drawn == self.index as f32
    }
}

/// A press on the stage, until its button is released.
struct Gesture {
    down: Point<Pixels>,
    last: Point<Pixels>,
    kind: Pressing,
    #[cfg(windows)]
    _capture: Option<crate::ui::pointer_capture::PointerCapture>,
}

enum Pressing {
    /// Not yet moved past the threshold: a click on the image under the
    /// press, or on the backdrop of the full-window view.
    Pressed { hit: Option<isize>, backdrop: bool },
    /// Moving the sequence with the pointer from `start`.
    Travel {
        start: f32,
        samples: Vec<(Instant, f32)>,
    },
    /// Moving a zoomed image.
    Pan,
}

type ScaledBounds = (Bounds<Pixels>, f32);

#[derive(Default)]
struct Stage {
    slots: Vec<Slot>,
    /// Warms the delivery cache with the image a step or slideshow shows next.
    ahead: ImageView,
    ahead_item: Option<(usize, Size)>,
    _ahead_task: Option<Task<()>>,
    settling: Option<Task<()>>,
    view: View,
    /// The stage's last laid-out bounds and display scale.
    bounds: Rc<Cell<Option<ScaledBounds>>>,
    /// The sequence as last laid out, for input between frames.
    track: Option<Rc<Track>>,
    /// The axis last chosen, which an automatic orientation keeps near square.
    axis: Option<Axis>,
    travel: Travel,
    gesture: Option<Gesture>,
    /// A touchpad scroll settles on the nearest image once it pauses.
    scroll_settle: Option<Task<()>>,
    /// Scrolling counts as a touchpad until then, so a whole-notch event in
    /// the middle of a swipe continues moving the sequence.
    touchpad_until: Option<Instant>,
    zoomed_at: Option<Instant>,
    error: Option<(usize, String)>,
    /// Source sizes measured from delivered pixels where the header gave none
    /// or disagreed.
    measured: HashMap<usize, (f32, f32)>,
}

/// The full-window view, and what had focus before it opened.
struct Immersive {
    restore: Option<FocusHandle>,
}

pub(crate) struct ArtworkViewer {
    chrome: Chrome,
    focus: FocusHandle,
    title: SharedString,
    request: Option<Request>,
    subject: Option<Subject>,
    edition: Option<Arc<Edition>>,
    status: Status,
    opening: Option<Task<()>>,
    refresh_pending: bool,
    generation: Ticket,
    current: usize,
    start: Start,
    stage: Stage,
    strip: ScrollHandle,
    strip_ready: bool,
    strip_timer: Option<Task<()>>,
    preferences: Preferences,
    slide_timer: Option<Task<()>>,
    presented: bool,
    /// An Artwork panel's relation to playback, shown in its header.
    association: Option<Association>,
    immersive: Option<Immersive>,
    arrangement: Option<arrangement::Arrangement>,
    /// The reader's whole size, which decides what its header and strip show.
    frame: Rc<Cell<Option<Bounds<Pixels>>>>,
    _catalog: Subscription,
}

impl ArtworkViewer {
    pub fn new(chrome: Chrome, catalog: &Entity<Catalog>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(catalog, |v: &mut Self, _, e, cx| {
            if matches!(e, CatalogEvent::ArtworkChanged | CatalogEvent::Structure(_)) {
                v.refresh(cx);
            }
        });
        cx.on_release(|v: &mut Self, cx| {
            v.generation.next();
            v.release_stage(cx);
        })
        .detach();
        Self {
            chrome,
            focus: cx.focus_handle(),
            title: SharedString::default(),
            request: None,
            subject: None,
            edition: None,
            status: Status::Idle("".into()),
            opening: None,
            refresh_pending: false,
            generation: Ticket::default(),
            current: 0,
            start: Start::Front,
            stage: Stage::default(),
            strip: ScrollHandle::new(),
            strip_ready: false,
            strip_timer: None,
            preferences: Preferences::default(),
            slide_timer: None,
            presented: false,
            association: None,
            immersive: None,
            arrangement: None,
            frame: Rc::default(),
            _catalog: subscription,
        }
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub fn is_idle(&self) -> bool {
        matches!(&self.status, Status::Idle(reason) if !reason.is_empty())
    }

    pub fn has_release(&self) -> bool {
        self.request.is_some()
    }

    pub fn subject(&self) -> Option<&Subject> {
        self.subject.as_ref()
    }

    pub fn shows_track(
        &self,
        track: &library_core::library::Track,
        member: Option<library_core::store::DiscId>,
    ) -> bool {
        if let Some(member) = member {
            return self.subject() == Some(&Subject::Catalog(member))
                || self
                    .edition
                    .as_ref()
                    .is_some_and(|e| e.gallery.discs.iter().any(|d| d.member == member));
        }
        matches!(&self.request, Some(Request::Track { track: previous, .. })
            if library_core::library::DiscRef::of(previous).contains(track))
    }

    /// The release and image shown, to show again.
    pub fn pin(&self) -> Option<Pin> {
        Some(Pin {
            subject: self.subject.clone()?,
            title: self.title.to_string(),
            path: self.current_path(),
        })
    }

    /// Keep a requested release through a save or an undo while its inventory loads.
    pub(crate) fn kept_pin(&self) -> Option<Pin> {
        self.pin().or_else(|| {
            let Request::Subject(subject) = self.request.as_ref()? else {
                return None;
            };
            Some(Pin {
                subject: subject.clone(),
                title: self.title.to_string(),
                path: match &self.start {
                    Start::Path(path) => Some(path.clone()),
                    _ => None,
                },
            })
        })
    }

    pub fn current_path(&self) -> Option<PathBuf> {
        Some(self.edition.as_ref()?.items.get(self.current)?.path.clone())
    }

    /// Show the release of a playing recording. Another recording of the
    /// release shown keeps the image and every pixel on the stage.
    pub fn follow_track(
        &mut self,
        track: Arc<library_core::library::Track>,
        cx: &mut Context<Self>,
    ) {
        if let Some(Request::Track {
            track: previous, ..
        }) = &self.request
            && library_core::library::DiscRef::of(previous).contains(&track)
        {
            return;
        }
        let start = match (self.subject.clone(), self.current_path()) {
            (Some(subject), Some(path)) => Start::Following {
                subject,
                path,
                front: false,
            },
            _ => self.start.clone(),
        };
        self.open(Request::Track { track, scope: None }, "", start, cx);
    }

    /// Show the playing release from its first image, as following it
    /// began. The release shown travels back there with its pixels kept;
    /// another one is replaced by the playing release.
    pub fn return_to_playing(
        &mut self,
        track: Arc<library_core::library::Track>,
        cx: &mut Context<Self>,
    ) {
        if let Some(Request::Track {
            track: previous, ..
        }) = &self.request
            && library_core::library::DiscRef::of(previous).contains(&track)
            && self.edition.is_some()
        {
            self.travel_to_front(cx);
            return;
        }
        let start = match (self.subject.clone(), self.current_path()) {
            (Some(subject), Some(path)) => Start::Following {
                subject,
                path,
                front: true,
            },
            _ => Start::Front,
        };
        self.open(Request::Track { track, scope: None }, "", start, cx);
    }

    fn travel_to_front(&mut self, cx: &mut Context<Self>) {
        let Some(edition) = self.edition.clone() else {
            return;
        };
        let item = edition.start(None);
        let index = match &self.stage.track {
            Some(track) if track.looping => track.nearest_index(item, self.stage.travel.target()),
            _ => item as isize,
        };
        self.go_index(index, Motion::Travel, cx);
        if self.preferences.slideshow {
            self.sync_slideshow(cx);
        }
    }

    pub fn set_association(&mut self, association: Option<Association>, cx: &mut Context<Self>) {
        if self.association != association {
            // A cross-disc lookup can still be resolving while the previous
            // edition is visible. An explicit choice keeps the visible edition.
            if self.association == Some(Association::Following)
                && matches!(
                    association,
                    Some(Association::Exploring | Association::Pinned)
                )
                && matches!(self.start, Start::Following { .. })
                && let Some(subject) = self.subject.clone()
            {
                self.generation.next();
                self.opening = None;
                self.request = Some(Request::Subject(subject));
                self.start = Start::Front;
                self.refresh_if_pending(cx);
            }
            self.association = association;
            cx.notify();
        }
    }

    pub fn set_presented(&mut self, presented: bool, cx: &mut Context<Self>) {
        if self.presented == presented {
            return;
        }
        self.presented = presented;
        self.sync_slideshow(cx);
        if !presented {
            // A hidden reader holds no pixels and no full-window view.
            self.immersive = None;
            self.release_stage(cx);
        }
        cx.notify();
    }

    pub fn preferences(&self) -> Preferences {
        self.preferences
    }

    pub fn set_preferences(&mut self, preferences: Preferences, cx: &mut Context<Self>) {
        let preferences = preferences.valid();
        if self.preferences == preferences {
            return;
        }
        let restart = self.preferences.slideshow != preferences.slideshow
            || self.preferences.interval != preferences.interval;
        if preferences.slideshow && !self.preferences.slideshow {
            self.stage.view = View::default();
        }
        self.preferences = preferences;
        if restart {
            self.sync_slideshow(cx);
        }
        cx.emit(ViewerEvent::Changed);
        cx.notify();
    }

    fn update_preferences(
        &mut self,
        change: impl FnOnce(&mut Preferences),
        cx: &mut Context<Self>,
    ) {
        let mut preferences = self.preferences;
        change(&mut preferences);
        let before = self.preferences;
        self.set_preferences(preferences, cx);
        let after = self.preferences;
        if before == after {
            return;
        }
        let viewer = cx.weak_entity();
        crate::editing::record(cx, "Change Artwork View", move |dir, _, cx| {
            let (expected, to) = dir.values(&before, &after);
            viewer.update(cx, |v, cx| {
                anyhow::ensure!(
                    v.preferences == *expected,
                    "The artwork view settings have changed."
                );
                v.set_preferences(*to, cx);
                Ok(())
            })?
        });
    }

    pub fn slideshow(&self) -> bool {
        self.preferences.slideshow
    }

    /// Show a release, or nothing with a reason.
    pub fn open(
        &mut self,
        request: Request,
        title: impl Into<SharedString>,
        start: Start,
        cx: &mut Context<Self>,
    ) {
        let title = title.into();
        // Following keeps the release in view until playback is known to
        // have moved to another one.
        let keep = matches!(start, Start::Following { .. }) && self.edition.is_some();
        if !keep || !title.is_empty() {
            self.title = title;
        }
        self.request = Some(request.clone());
        self.start = start;
        self.load(request, keep, cx);
    }

    pub fn clear(&mut self, reason: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.generation.next();
        self.opening = None;
        self.refresh_pending = false;
        self.request = None;
        self.arrangement = None;
        self.subject = None;
        self.title = SharedString::default();
        self.release_stage(cx);
        self.slide_timer = None;
        self.edition = None;
        self.immersive = None;
        self.status = Status::Idle(reason.into());
        cx.emit(ViewerEvent::Changed);
        cx.notify();
    }

    fn load(&mut self, request: Request, keep: bool, cx: &mut Context<Self>) {
        self.refresh_pending = false;
        let ticket = self.generation.clone();
        let generation = ticket.next();
        if !keep {
            self.arrangement = None;
            self.subject = None;
            self.status = Status::Opening(Instant::now());
            self.release_stage(cx);
            self.slide_timer = None;
            self.edition = None;
            self.strip_ready = false;
        }
        let selected = match &self.start {
            Start::Path(path) | Start::Following { path, .. } => Some(path.clone()),
            _ => None,
        };
        self.opening = Some(cx.spawn(async move |this, cx| {
            let alive = this.clone();
            let notice = cx.background_executor().timer(OPENING_NOTICE);
            let open = cx.background_spawn(async move {
                subject::open(request, selected.as_deref(), &|| {
                    ticket.is_current(generation)
                })
            });
            notice.await;
            let _ = alive.update(cx, |_, cx| cx.notify());
            let opened = open.await;
            let _ = this.update(cx, |v, cx| {
                v.opened(generation, opened, cx);
                v.refresh_if_pending(cx);
            });
        }));
        cx.notify();
    }

    fn opened(&mut self, generation: u64, opened: anyhow::Result<Opened>, cx: &mut Context<Self>) {
        if !self.generation.is_current(generation) {
            return;
        }
        self.opening = None;
        match opened {
            Ok(Opened {
                subject,
                edition,
                title,
            }) => {
                if let Some(title) = title {
                    self.title = title.into();
                }
                let same_release = |previous: &Subject| {
                    *previous == subject
                        || matches!(previous, Subject::Catalog(member)
                            if edition.gallery.discs.iter().any(|d| d.member == *member))
                };
                let start = match std::mem::take(&mut self.start) {
                    Start::Front => edition.start(None),
                    Start::Disc(n) => edition.start(Some(n)),
                    Start::Following {
                        subject: previous,
                        path,
                        front,
                    } if same_release(&previous) => {
                        if self.same_items(&edition) {
                            // Keep the camera and page. A changed binding needs new
                            // delivery slots, including retries of failed renditions.
                            if self
                                .edition
                                .as_ref()
                                .and_then(|e| e.gallery.binding.as_ref())
                                != edition.gallery.binding.as_ref()
                            {
                                self.release_stage(cx);
                                self.stage.error = None;
                            }
                            self.subject = Some(subject);
                            self.status = Status::Ready;
                            self.edition = Some(Arc::new(edition));
                            if front {
                                self.travel_to_front(cx);
                            }
                            cx.emit(ViewerEvent::Changed);
                            cx.notify();
                            return;
                        }
                        if front {
                            edition.start(None)
                        } else {
                            edition.position(&path).unwrap_or(0)
                        }
                    }
                    Start::Following { .. } => edition.start(None),
                    Start::Path(path) => edition
                        .position(&path)
                        .unwrap_or_else(|| edition.start(None)),
                };
                self.subject = Some(subject);
                self.status = Status::Ready;
                self.release_stage(cx);
                self.install_edition(Arc::new(edition), start, cx);
                if self.immersive.is_some() {
                    self.examined(cx);
                }
            }
            Err(error) => {
                self.release_stage(cx);
                self.edition = None;
                self.subject = None;
                self.status = Status::Failed(format!("{error:#}"));
            }
        }
        cx.emit(ViewerEvent::Changed);
        cx.notify();
    }

    fn same_items(&self, edition: &Edition) -> bool {
        self.edition.as_ref().is_some_and(|shown| {
            shown.items.len() == edition.items.len()
                && shown.items.iter().zip(&edition.items).all(|(a, b)| {
                    a.path == b.path && a.dims == b.dims && a.thumbnail == b.thumbnail
                })
        })
    }

    fn install_edition(&mut self, edition: Arc<Edition>, start: usize, cx: &mut Context<Self>) {
        self.edition = Some(edition);
        self.stage.error = None;
        self.stage.measured.clear();
        self.stage.view = View::default();
        self.current = start;
        self.go_index(start as isize, Motion::Jump, cx);
        if !self.strip_ready {
            self.strip_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(STRIP_DELAY).await;
                let _ = this.update(cx, |v, cx| {
                    v.strip_ready = true;
                    cx.notify();
                });
            }));
        }
        self.strip.scroll_to_item(start);
        self.sync_slideshow(cx);
    }

    fn refresh_if_pending(&mut self, cx: &mut Context<Self>) {
        if self.refresh_pending && self.opening.is_none() {
            self.refresh(cx);
        }
    }

    /// Saved edits or a rescan changed what the open release shows. A
    /// release that could not open, such as one whose collection was still
    /// being scanned, is tried again.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        // A catalog notification can arrive while a different release is
        // opening. Observe the installed result once the current read settles.
        if self.opening.is_some() {
            self.refresh_pending = true;
            return;
        }
        self.refresh_pending = false;
        let Some(edition) = self.edition.clone() else {
            if let (Status::Failed(_), Some(request)) = (&self.status, self.request.clone()) {
                self.load(request, false, cx);
            }
            return;
        };
        if !edition.gallery.editable() {
            return;
        }
        let ticket = self.generation.clone();
        let generation = ticket.next();
        let request = self.request.clone();
        self.opening = Some(cx.spawn(async move |this, cx| {
            let gallery = edition.gallery.clone();
            let refreshed = cx
                .background_spawn(async move {
                    use crate::artwork::gallery::Observation;
                    let active = || ticket.is_current(generation);
                    match gallery.observe()? {
                        Observation::Current => Ok(None),
                        Observation::EditsChanged => {
                            let gallery = (*gallery).clone().refresh_edits(&active)?;
                            Edition::new(Arc::new(gallery), &active).map(Some)
                        }
                        Observation::MembershipChanged | Observation::Unavailable => {
                            anyhow::bail!("membership")
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                if !v.generation.is_current(generation) {
                    return;
                }
                v.opening = None;
                let path = v.current_path();
                match refreshed {
                    Ok(None) => {}
                    Ok(Some(edition)) => {
                        let start = path
                            .as_deref()
                            .and_then(|p| edition.position(p))
                            .unwrap_or(0);
                        v.release_stage(cx);
                        v.install_edition(Arc::new(edition), start, cx);
                        cx.emit(ViewerEvent::Changed);
                        cx.notify();
                    }
                    Err(_) => {
                        if let Some(request) = request {
                            v.start = path.map_or(Start::Front, Start::Path);
                            v.load(request, false, cx);
                        }
                    }
                }
                v.refresh_if_pending(cx);
            });
        }));
    }

    /// Open only the selected backing file. A replaced edition invalidates both
    /// the menu and the worker's publication.
    fn discover(
        &mut self,
        edition: &Arc<Edition>,
        file: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .edition
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, edition))
        {
            window.push_notification("The artwork changed. Open the menu again.", cx);
            return;
        }
        let ticket = self.generation.clone();
        let generation = ticket.next();
        let gallery = edition.gallery.clone();
        self.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let active = || ticket.is_current(generation);
                    let gallery = (*gallery).clone().with_pictures(file, &active)?;
                    Edition::new(Arc::new(gallery), &active)
                })
                .await;
            let _ = this.update_in(cx, |v, window, cx| {
                if !v.generation.is_current(generation) {
                    return;
                }
                v.opening = None;
                match result {
                    Ok(edition) => {
                        let first = edition
                            .gallery
                            .assets
                            .iter()
                            .find(|a| a.picture.as_ref().is_some_and(|p| p.file == Some(file)))
                            .and_then(|a| edition.position(&a.path));
                        let start = first.unwrap_or_else(|| {
                            v.current_path()
                                .and_then(|p| edition.position(&p))
                                .unwrap_or(0)
                        });
                        if first.is_none() {
                            window.push_notification("This file contains no embedded artwork.", cx);
                        }
                        v.release_stage(cx);
                        v.install_edition(Arc::new(edition), start, cx);
                        cx.emit(ViewerEvent::Changed);
                        cx.notify();
                    }
                    Err(error) => window.push_notification(format!("{error:#}"), cx),
                }
                v.refresh_if_pending(cx);
            });
        }));
    }

    // Navigation.

    fn count(&self) -> usize {
        self.edition.as_ref().map_or(0, |e| e.items.len())
    }

    /// Whether the sequence repeats: while a looping slideshow runs, and
    /// until a crossing from the last image to the first has arrived.
    fn looping(&self) -> bool {
        let n = self.count() as isize;
        n > 1
            && ((self.preferences.looping && self.preferences.slideshow)
                || !(0..n).contains(&self.stage.travel.index))
    }

    /// Show an image the listener chose.
    pub fn select(&mut self, item: usize, cx: &mut Context<Self>) {
        if item >= self.count() {
            return;
        }
        let index = match &self.stage.track {
            Some(track) if track.looping => track.nearest_index(item, self.stage.travel.target()),
            _ => item as isize,
        };
        self.choose(index, cx);
    }

    /// Turn to an image of the release shown, if it has one at `path`.
    pub fn reveal_path(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        if let Some(item) = self.edition.as_ref().and_then(|e| e.position(path)) {
            self.select(item, cx);
        }
    }

    /// Travel to a sequence index the listener chose. The image chosen gets
    /// a full slideshow interval.
    fn choose(&mut self, index: isize, cx: &mut Context<Self>) {
        self.go_index(index, Motion::Travel, cx);
        self.examined(cx);
        if self.preferences.slideshow {
            self.sync_slideshow(cx);
        }
    }

    /// Move `delta` images from where the sequence is going, so repeated
    /// steps add up and a reversed one turns the travel around.
    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.count() as isize;
        if n == 0 {
            return;
        }
        let from = self.stage.travel.target().round() as isize;
        let mut index = from + delta;
        if !self.looping() {
            index = index.clamp(0, n - 1);
        }
        self.choose(index, cx);
    }

    fn go_index(&mut self, index: isize, motion: Motion, cx: &mut Context<Self>) {
        let n = self.count() as isize;
        if n == 0 {
            return;
        }
        let travel = &mut self.stage.travel;
        travel.held = None;
        travel.index = index;
        travel.gentle = motion == Motion::Slide;
        if motion == Motion::Jump {
            travel.epoch += 1;
            travel.drawn = index as f32;
        }
        self.stage.scroll_settle = None;
        let item = index.rem_euclid(n) as usize;
        if item != self.current || motion == Motion::Jump {
            self.current = item;
            self.stage.view = View::default();
            self.stage.error = None;
            self.strip.scroll_to_item(item);
            cx.emit(ViewerEvent::Changed);
        }
        cx.notify();
    }

    /// Settle a held or traveling sequence on the image it is nearest.
    fn release_travel(&mut self, index: f32, cx: &mut Context<Self>) {
        let n = self.count() as isize;
        let mut index = index.round() as isize;
        if !self.looping() {
            index = index.clamp(0, (n - 1).max(0));
        }
        self.choose(index, cx);
    }

    /// Following turns to Exploring once the listener looks for themselves.
    fn examined(&mut self, cx: &mut Context<Self>) {
        if self.association == Some(Association::Following) {
            cx.emit(ViewerEvent::Examined);
        }
    }

    fn release_stage(&mut self, cx: &mut App) {
        self.stage.track = None;
        self.stage.ahead.cancel();
        self.stage.ahead_item = None;
        self.stage._ahead_task = None;
        self.stage.settling = None;
        self.stage.gesture = None;
        self.stage.scroll_settle = None;
        self.stage.travel.held = None;
        for slot in self.stage.slots.drain(..) {
            if let Some(raster) = slot.raster {
                // During a pane event its window can still be borrowed by GPUI.
                cx.defer(move |cx| cx.drop_image(raster.image, None));
            }
        }
    }

    // Slideshow.

    pub fn set_slideshow(&mut self, on: bool, cx: &mut Context<Self>) {
        self.update_preferences(|p| p.slideshow = on, cx);
    }

    fn sync_slideshow(&mut self, cx: &mut Context<Self>) {
        self.slide_timer = None;
        if !self.preferences.slideshow
            || !self.presented
            || self.arrangement.is_some()
            || self.count() < 2
        {
            return;
        }
        let interval = Duration::from_secs(self.preferences.interval.max(1));
        self.slide_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                if this.update(cx, |v, cx| v.advance(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    /// The next image a slideshow shows. It waits while the listener holds,
    /// drags or zooms the stage, and travels forward across the end of a
    /// looping release.
    fn advance(&mut self, cx: &mut Context<Self>) {
        if !self.presented
            || !self.stage.view.is_fit()
            || self.stage.gesture.is_some()
            || self.stage.travel.held.is_some()
        {
            return;
        }
        let looping = self.preferences.looping;
        let Some(next) = self.next_image(self.current, looping) else {
            self.set_slideshow(false, cx);
            return;
        };
        let n = self.count() as isize;
        let steps = (next as isize - self.current as isize).rem_euclid(n);
        self.go_index(self.stage.travel.index + steps, Motion::Slide, cx);
    }

    fn next_image(&self, from: usize, wrap: bool) -> Option<usize> {
        let items = &self.edition.as_ref()?.items;
        let count = items.len();
        (1..count)
            .map(|step| from + step)
            .filter(|&i| wrap || i < count)
            .map(|i| i % count)
            .find(|&i| items[i].image)
    }

    // Full window.

    fn toggle_immersive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.immersive.is_some() {
            self.exit_immersive(window, cx);
        } else if self.presented && self.edition.is_some() {
            self.enter_immersive(window, cx);
        }
    }

    /// Show the reader in the full-window view. Asked for before the
    /// release has opened, the view shows its progress until it has.
    pub fn enter_immersive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.immersive.is_some() {
            return;
        }
        let restore = window.focused(cx).filter(|f| *f != self.focus);
        self.immersive = Some(Immersive { restore });
        self.examined(cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn exit_immersive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(immersive) = self.immersive.take() else {
            return;
        };
        self.stage.gesture = None;
        match immersive.restore {
            Some(handle) => handle.focus(window, cx),
            None => self.focus.focus(window, cx),
        }
        if self.chrome == Chrome::Player {
            cx.emit(ViewerEvent::Close);
        }
        cx.notify();
    }

    // The stage's pixels.

    fn stage_size(&self) -> Option<((f32, f32), f32)> {
        let (bounds, scale) = self.stage.bounds.get()?;
        Some((
            (f32::from(bounds.size.width), f32::from(bounds.size.height)),
            scale,
        ))
    }

    /// An image's source pixels: measured once delivered, otherwise from its
    /// header. `None` lays the item out as a card.
    fn dims_of(&self, item: usize) -> Option<(f32, f32)> {
        let entry = self.edition.as_ref()?.items.get(item)?;
        if !entry.image {
            return None;
        }
        self.stage
            .measured
            .get(&item)
            .copied()
            .or(entry.dims.map(|(w, h)| (w as f32, h as f32)))
    }

    fn current_dims(&self) -> Option<(f32, f32)> {
        self.dims_of(self.current)
    }

    /// Choose the sequence's direction from the area the reader has, so the
    /// filmstrip and the stage are arranged before either is laid out.
    fn orient(&mut self, area: (f32, f32)) -> Axis {
        let previous = self.stage.axis.unwrap_or(Axis::Horizontal);
        let axis = self.preferences.orientation.axis(area, previous);
        self.stage.axis = Some(axis);
        axis
    }

    /// Lay the sequence out for the stage as it is now.
    fn layout_track(&mut self, stage: (f32, f32), device: f32) -> Rc<Track> {
        let axis = self.stage.axis.unwrap_or(Axis::Horizontal);
        if let Some(track) = &self.stage.track
            && track.frame.stage == stage
            && track.frame.device == device
            && track.axis == axis
            && track.looping == self.looping()
        {
            return track.clone();
        }
        let dims: Vec<_> = (0..self.count()).map(|i| self.dims_of(i)).collect();
        let track = Rc::new(Track::new(axis, stage, device, &dims, self.looping()));
        self.stage.track = Some(track.clone());
        track
    }

    /// Ask for the pixels the stage shows: the current image at the
    /// resolution it is drawn at, the others in view or beside it at a
    /// preview, and give back the rest.
    fn sync_stage(
        &mut self,
        track: &Track,
        position: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edition) = self.edition.clone() else {
            return;
        };
        let n = edition.items.len();
        if n == 0 || !self.presented {
            return;
        }
        let device = track.frame.device;
        let mut wants: Vec<(usize, Size)> = Vec::new();
        let current = self.current;
        if edition.items[current].image {
            let need = match self.current_dims() {
                Some(dims) => edition::rendition_for(
                    self.stage.view.device_edge(dims, &track.frame),
                    Some(dims.0.max(dims.1) as u32),
                ),
                None => edition::rendition_for(
                    track.frame.room.0.max(track.frame.room.1) * device,
                    None,
                ),
            };
            let settling = need == Size::Original
                && self.stage.zoomed_at.is_some_and(|at| at.elapsed() < SETTLE);
            if settling {
                // Keep what is shown until the zoom gesture pauses.
                let wait =
                    SETTLE.saturating_sub(self.stage.zoomed_at.map_or(SETTLE, |a| a.elapsed()));
                let view = cx.entity().downgrade();
                self.stage.settling = Some(window.spawn(cx, async move |cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = view.update(cx, |_, cx| cx.notify());
                }));
                let held = self
                    .slot(current)
                    .and_then(|s| s.raster.as_ref().map(|r| r.size).or(s.wanted));
                wants.push((current, held.unwrap_or(Size::Fullscreen)));
            } else {
                wants.push((current, need));
            }
        }
        let settled = self.stage.travel.settled();
        if self.stage.view.is_fit() {
            let in_view = track.placed(position).into_iter().map(|p| p.item(n));
            let beside = [-1isize, 1].into_iter().filter_map(|d| {
                let index = current as isize + d;
                if track.looping {
                    Some(index.rem_euclid(n as isize) as usize)
                } else {
                    usize::try_from(index).ok().filter(|i| *i < n)
                }
            });
            let candidates: Vec<usize> = in_view.chain(beside).collect();
            for item in candidates {
                if item == current
                    || !edition.items[item].image
                    || wants.iter().any(|(i, _)| *i == item)
                {
                    continue;
                }
                // A former current image keeps its detail while travel
                // leaves it, then gives it back for a preview.
                let held = self
                    .slot(item)
                    .and_then(|s| s.raster.as_ref())
                    .map(|r| r.size);
                let size = match held {
                    Some(size) if !settled && edition::rank(size) > 1 => size,
                    _ => Size::Preview,
                };
                wants.push((item, size));
            }
        }
        // Give back what the stage no longer shows.
        let mut kept = Vec::with_capacity(self.stage.slots.len());
        for slot in self.stage.slots.drain(..) {
            if wants.iter().any(|(item, _)| *item == slot.item) {
                kept.push(slot);
            } else if let Some(raster) = slot.raster {
                cx.drop_image(raster.image, Some(window));
            }
        }
        self.stage.slots = kept;
        for (item, need) in wants {
            let fit = self.stage.view.is_fit();
            let slot = match self.stage.slots.iter().position(|s| s.item == item) {
                Some(slot) => slot,
                None => {
                    self.stage.slots.push(Slot {
                        item,
                        view: ImageView::default(),
                        raster: None,
                        wanted: None,
                        failed: None,
                        _task: None,
                    });
                    self.stage.slots.len() - 1
                }
            };
            let entry = &self.stage.slots[slot];
            if let Some(raster) = &entry.raster {
                let detailed = edition::rank(raster.size) >= edition::rank(need);
                // Returning to fit, or leaving the middle, gives back an
                // original's memory.
                let oversized = edition::rank(raster.size) > edition::rank(need)
                    && (raster.size == Size::Original && fit || item != current);
                if detailed && !oversized {
                    continue;
                }
            }
            if entry.wanted == Some(need) || entry.failed == Some(need) {
                continue;
            }
            self.request(slot, need, cx);
        }
        self.prepare_ahead(cx);
    }

    fn slot(&self, item: usize) -> Option<&Slot> {
        self.stage.slots.iter().find(|s| s.item == item)
    }

    fn request(&mut self, slot: usize, size: Size, cx: &mut Context<Self>) {
        let Some(edition) = self.edition.clone() else {
            return;
        };
        let item = self.stage.slots[slot].item;
        let path = edition.items[item].path.clone();
        let ticket = delivery::shared(cx).and_then(|service| {
            service.request(
                &self.stage.slots[slot].view,
                edition.gallery.clone(),
                path,
                size,
            )
        });
        let entry = &mut self.stage.slots[slot];
        let ticket = match ticket {
            Ok(ticket) => ticket,
            Err(error) => {
                entry.failed = Some(size);
                if item == self.current {
                    self.stage.error = Some((item, format!("{error:#}")));
                }
                return;
            }
        };
        entry.wanted = Some(size);
        entry.failed = None;
        entry._task = Some(cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move {
                    let receipt = ticket.receive_on_worker().await?;
                    let image = render_image(&receipt.rendition().pixels);
                    anyhow::Ok((receipt, image))
                })
                .await;
            let _ = this.update(cx, |v, cx| v.install(item, size, prepared, cx));
        }));
    }

    fn install(
        &mut self,
        item: usize,
        size: Size,
        prepared: anyhow::Result<(ImageReceipt, Arc<RenderImage>)>,
        cx: &mut Context<Self>,
    ) {
        let current = self.current;
        let Some(slot) = self.stage.slots.iter_mut().find(|s| s.item == item) else {
            return;
        };
        if slot.wanted != Some(size) {
            return;
        }
        slot.wanted = None;
        let published = prepared.and_then(|(receipt, image)| Ok((receipt.publish()?, image)));
        match published {
            Ok((rendition, image)) => {
                if let Some(previous) = slot.raster.replace(Raster { size, image }) {
                    cx.drop_image(previous.image, None);
                }
                let (w, h) = rendition.original_dimensions;
                let measured = (w as f32, h as f32);
                let declared = self
                    .edition
                    .as_ref()
                    .and_then(|e| e.items.get(item))
                    .and_then(|i| i.dims);
                if declared != Some((w, h))
                    && w > 0
                    && h > 0
                    && self.stage.measured.insert(item, measured) != Some(measured)
                {
                    self.stage.track = None;
                }
                if item == current {
                    self.stage.error = None;
                    self.strip_ready = true;
                }
            }
            Err(error) => {
                slot.failed = Some(size);
                if item == current {
                    self.stage.error = Some((item, format!("{error:#}")));
                }
            }
        }
        cx.notify();
    }

    /// Warm the delivery cache with the image a step forward or the
    /// slideshow shows next, at the size the current one is shown at, once
    /// the stage has what it needs.
    fn prepare_ahead(&mut self, cx: &mut Context<Self>) {
        if self.stage.slots.iter().any(|s| s.wanted.is_some()) {
            return;
        }
        let Some(size) = self
            .slot(self.current)
            .and_then(|s| s.raster.as_ref())
            .map(|r| r.size)
        else {
            return;
        };
        let size = if size == Size::Original {
            Size::Fullscreen
        } else {
            size
        };
        let wrap = self.preferences.slideshow && self.preferences.looping;
        let Some(next) = self.next_image(self.current, wrap) else {
            return;
        };
        if self.stage.ahead_item == Some((next, size)) {
            return;
        }
        let Some(edition) = self.edition.clone() else {
            return;
        };
        self.stage.ahead_item = Some((next, size));
        let path = edition.items[next].path.clone();
        if let Ok(ticket) = delivery::shared(cx).and_then(|service| {
            service.request(&self.stage.ahead, edition.gallery.clone(), path, size)
        }) {
            self.stage._ahead_task = Some(cx.background_spawn(ticket.settle()));
        }
    }

    /// Draw the sequence at the position its spring has reached, folding a
    /// finished lap of a looping slideshow back into the release.
    fn travel_position(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) -> f32 {
        let travel = &self.stage.travel;
        let policy = gpui_kit::base::Spring::new(if travel.gentle { SLIDE_TRAVEL } else { TRAVEL })
            .with_epsilon(0.0005)
            .with_travel(travel.held.is_none());
        let id = (
            ElementId::NamedInteger("artwork-travel".into(), cx.entity_id().as_u64()),
            SharedString::from(travel.epoch.to_string()),
        );
        let drawn = gpui_kit::base::spring(id, travel.target(), policy, window, cx);
        let travel = &mut self.stage.travel;
        travel.drawn = drawn;
        let n = n as isize;
        if travel.settled() && n > 0 && !(0..n).contains(&travel.index) {
            travel.index = travel.index.rem_euclid(n);
            travel.drawn = travel.index as f32;
            travel.epoch += 1;
            window.request_animation_frame();
        }
        drawn
    }
}

fn render_image(pixels: &image::DynamicImage) -> Arc<RenderImage> {
    let mut bgra = pixels.to_rgba8();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new([image::Frame::new(bgra)]))
}

impl Focusable for ArtworkViewer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{Orientation, Preferences};

    #[test]
    fn preferences_write_only_what_differs_and_read_damaged_values_back_to_defaults() {
        assert_eq!(
            serde_json::to_string(&Preferences::default()).unwrap(),
            "{}"
        );
        let chosen = Preferences {
            orientation: Orientation::Vertical,
            filmstrip: false,
            slideshow: true,
            interval: 20,
            looping: false,
        };
        let text = serde_json::to_string(&chosen).unwrap();
        assert_eq!(
            text,
            r#"{"orientation":"vertical","filmstrip":false,"slideshow":true,"interval":20,"loop":false}"#
        );
        assert_eq!(serde_json::from_str::<Preferences>(&text).unwrap(), chosen);
        let odd: Preferences = serde_json::from_str(r#"{"interval": 7}"#).unwrap();
        assert_eq!(odd.valid(), Preferences::default());
    }
}
