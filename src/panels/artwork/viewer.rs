//! The artwork reader: one release's cover, booklet, CDs and other scans on
//! a stage, with a strip of thumbnails beneath. The Music Browser shows it
//! for a release, and the Artwork panel shows it beside other work,
//! following playback or keeping a chosen release.
//!
//! The stage holds at most the image shown and, during a transition, the
//! one leaving. Each is requested at the smallest delivered size that
//! covers its displayed pixels, so a fitted page loads a preview and only
//! zooming in to read print asks for the original. Pan and zoom move the
//! held raster. The strip reuses the cover thumbnail cache.
use crate::{
    artwork::{
        CoverThumbnail,
        delivery::{self, ImageReceipt, ImageView, Size},
        edition::{self, Edition, View, Zoom},
        subject::{self, Opened, Request, Subject},
    },
    catalog::{Catalog, CatalogEvent},
    panels::header::{self, icon_button, panel_header},
    release::artwork::Role as ArtworkRole,
    store::{
        Ticket,
        artwork_edits::{Change, EditRequest},
    },
    theme::{materials, size},
};
use anyhow::Context as _;
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable, ElementExt, Icon, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
        v_flex,
    },
    prelude::*,
    *,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// A cross-fade short enough to keep stepping through pages responsive.
const STEP: Duration = Duration::from_millis(160);
/// A slideshow lets one image settle into the next.
const SLIDE: Duration = Duration::from_millis(900);
/// Opening a release says so only when it takes noticeably long.
const OPENING_NOTICE: Duration = Duration::from_millis(300);
/// The strip waits this long for the first stage image before its
/// thumbnails ask for the decoder, so the stage is drawn first.
const STRIP_DELAY: Duration = Duration::from_millis(400);
/// A zoom gesture asks for the original only once it pauses.
const SETTLE: Duration = Duration::from_millis(180);
const STRIP: f32 = 76.;
const THUMB: f32 = 56.;
pub(crate) const INTERVALS: [u64; 3] = [5, 10, 20];
pub(crate) const DEFAULT_INTERVAL: u64 = 10;

/// Where a reader appears.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chrome {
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
    /// Preserve the page only if playback resolves to the same edition.
    Following {
        subject: Subject,
        path: PathBuf,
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

pub(crate) enum ViewerEvent {
    /// Escape or the close button in a Music Browser.
    Close,
    /// The image, slideshow or release changed.
    Changed,
    /// Show this release in an Artwork panel.
    ShowInPanel(Pin),
    /// The panel's Follow Playback choice.
    Follow(bool),
}
impl EventEmitter<ViewerEvent> for ArtworkViewer {}

enum Status {
    /// Nothing to show yet, and why.
    Idle(SharedString),
    Opening(Instant),
    Ready,
    Failed(String),
}

#[derive(Clone)]
struct Raster {
    item: usize,
    size: Size,
    image: Arc<RenderImage>,
    /// The source's own pixels, which every rendition shares the shape of.
    dims: (f32, f32),
}

type ScaledBounds = (Bounds<Pixels>, f32);

#[derive(Default)]
struct Stage {
    slot: ImageView,
    prefetch: ImageView,
    shown: Option<Raster>,
    leaving: Option<(Raster, u64)>,
    wanted: Option<(usize, Size)>,
    loading: Option<Task<()>>,
    prefetching: Option<Task<()>>,
    settling: Option<Task<()>>,
    view: View,
    /// The stage's last laid-out bounds and display scale.
    bounds: Rc<Cell<Option<ScaledBounds>>>,
    drag: Option<Point<Pixels>>,
    zoomed_at: Option<Instant>,
    error: Option<(usize, String)>,
    /// Counts transitions, so each fades once.
    transition: u64,
    fade: Duration,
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
    generation: Ticket,
    current: usize,
    start: Start,
    stage: Stage,
    strip: ScrollHandle,
    strip_ready: bool,
    strip_timer: Option<Task<()>>,
    slideshow: bool,
    slide_timer: Option<Task<()>>,
    pub(crate) interval: u64,
    presented: bool,
    /// The Artwork panel's Follow Playback choice, shown in its header.
    follow: Option<bool>,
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
            generation: Ticket::default(),
            current: 0,
            start: Start::Front,
            stage: Stage {
                fade: STEP,
                ..Stage::default()
            },
            strip: ScrollHandle::new(),
            strip_ready: false,
            strip_timer: None,
            slideshow: false,
            slide_timer: None,
            interval: DEFAULT_INTERVAL,
            presented: false,
            follow: None,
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

    /// The release and image shown, to show again.
    pub fn pin(&self) -> Option<Pin> {
        Some(Pin {
            subject: self.subject.clone()?,
            title: self.title.to_string(),
            path: self.current_path(),
        })
    }

    pub fn current_path(&self) -> Option<PathBuf> {
        Some(self.edition.as_ref()?.items.get(self.current)?.path.clone())
    }

    pub fn follow_track(&mut self, track: Arc<crate::library::Track>, cx: &mut Context<Self>) {
        if let Some(Request::Track {
            track: previous, ..
        }) = &self.request
            && crate::collection::DiscId::of(previous).contains(&track)
        {
            return;
        }
        let start = match (self.subject.clone(), self.current_path()) {
            (Some(subject), Some(path)) => Start::Following { subject, path },
            _ => self.start.clone(),
        };
        self.open(Request::Track { track, scope: None }, "", start, cx);
    }

    pub fn set_follow(&mut self, follow: Option<bool>, cx: &mut Context<Self>) {
        if self.follow != follow {
            self.follow = follow;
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
            // A hidden reader holds no pixels on the stage.
            self.release_stage(cx);
        }
        cx.notify();
    }

    pub fn slideshow(&self) -> bool {
        self.slideshow
    }

    /// Show a release, or nothing with a reason.
    pub fn open(
        &mut self,
        request: Request,
        title: impl Into<SharedString>,
        start: Start,
        cx: &mut Context<Self>,
    ) {
        self.title = title.into();
        self.request = Some(request.clone());
        self.start = start;
        self.load(request, cx);
    }

    pub fn clear(&mut self, reason: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.generation.next();
        self.opening = None;
        self.request = None;
        self.subject = None;
        self.title = SharedString::default();
        self.release_stage(cx);
        self.slide_timer = None;
        self.edition = None;
        self.status = Status::Idle(reason.into());
        cx.emit(ViewerEvent::Changed);
        cx.notify();
    }

    fn load(&mut self, request: Request, cx: &mut Context<Self>) {
        let ticket = self.generation.clone();
        let generation = ticket.next();
        self.subject = None;
        self.status = Status::Opening(Instant::now());
        self.release_stage(cx);
        self.slide_timer = None;
        self.edition = None;
        self.strip_ready = false;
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
            let _ = this.update(cx, |v, cx| v.opened(generation, opened, cx));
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
                let start = match std::mem::take(&mut self.start) {
                    Start::Front => edition.start(None),
                    Start::Disc(n) => edition.start(Some(n)),
                    Start::Following {
                        subject: previous,
                        path,
                    } => {
                        let same = previous == subject
                            || matches!(previous, Subject::Catalog(member)
                            if edition.gallery.discs.iter().any(|d| d.member == member));
                        if same {
                            edition.position(&path).unwrap_or(0)
                        } else {
                            edition.start(None)
                        }
                    }
                    Start::Path(path) => edition
                        .position(&path)
                        .unwrap_or_else(|| edition.start(None)),
                };
                self.subject = Some(subject);
                self.status = Status::Ready;
                self.install_edition(Arc::new(edition), start, cx);
            }
            Err(error) => self.status = Status::Failed(format!("{error:#}")),
        }
        cx.emit(ViewerEvent::Changed);
        cx.notify();
    }

    fn install_edition(&mut self, edition: Arc<Edition>, start: usize, cx: &mut Context<Self>) {
        self.edition = Some(edition);
        self.stage.wanted = None;
        self.stage.error = None;
        self.current = start;
        self.stage.view = View::default();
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

    /// Saved edits or a rescan changed what the open release shows.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(edition) = self.edition.clone() else {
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
                    match gallery.observe()? {
                        Observation::Current => Ok(None),
                        Observation::EditsChanged => {
                            let gallery = (*gallery)
                                .clone()
                                .refresh_edits(&|| ticket.is_current(generation))?;
                            Ok(Some(Edition::new(Arc::new(gallery))))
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
                        cx.notify();
                    }
                    Err(_) => {
                        if let Some(request) = request {
                            v.start = path.map_or(Start::Front, Start::Path);
                            v.load(request, cx);
                        }
                    }
                }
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
                    anyhow::ensure!(active(), "Artwork request canceled");
                    Ok::<_, anyhow::Error>(Edition::new(Arc::new(gallery)))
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
            });
        }));
    }

    // Navigation.

    fn count(&self) -> usize {
        self.edition.as_ref().map_or(0, |e| e.items.len())
    }

    pub fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.go(index, STEP, cx);
        if self.slideshow {
            // The image chosen gets a full interval.
            self.sync_slideshow(cx);
        }
    }

    fn go(&mut self, index: usize, fade: Duration, cx: &mut Context<Self>) {
        if index >= self.count() || index == self.current {
            return;
        }
        self.current = index;
        self.stage.view = View::default();
        self.stage.error = None;
        self.stage.wanted = None;
        self.stage.prefetch.cancel();
        self.stage.prefetching = None;
        self.stage.transition += 1;
        self.stage.fade = fade;
        if let Some(shown) = self.stage.shown.take() {
            self.leave(shown, cx);
        }
        self.strip.scroll_to_item(index);
        cx.emit(ViewerEvent::Changed);
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.count();
        if count > 0 {
            let index = self.current.saturating_add_signed(delta).min(count - 1);
            self.select(index, cx);
        }
    }

    fn leave(&mut self, raster: Raster, cx: &mut Context<Self>) {
        if let Some((old, _)) = self.stage.leaving.take() {
            cx.drop_image(old.image, None);
        }
        if cx.reduce_motion() || !self.presented {
            cx.drop_image(raster.image, None);
            return;
        }
        let id = self.stage.transition;
        self.stage.leaving = Some((raster, id));
        let fade = self.stage.fade;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(fade + STEP).await;
            let _ = this.update(cx, |v, cx| {
                if v.stage.leaving.as_ref().is_some_and(|(_, t)| *t == id) {
                    let (raster, _) = v.stage.leaving.take().expect("checked");
                    cx.drop_image(raster.image, None);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn release_stage(&mut self, cx: &mut App) {
        self.stage.slot.cancel();
        self.stage.prefetch.cancel();
        self.stage.settling = None;
        self.stage.drag = None;
        self.stage.loading = None;
        self.stage.prefetching = None;
        self.stage.wanted = None;
        for raster in [
            self.stage.shown.take(),
            self.stage.leaving.take().map(|(r, _)| r),
        ]
        .into_iter()
        .flatten()
        {
            cx.drop_image(raster.image, None);
        }
    }

    // Slideshow.

    pub fn set_slideshow(&mut self, on: bool, cx: &mut Context<Self>) {
        if on {
            self.stage.view = View::default();
        }
        self.slideshow = on;
        self.sync_slideshow(cx);
        cx.emit(ViewerEvent::Changed);
        cx.notify();
    }

    pub fn set_interval(&mut self, seconds: u64, cx: &mut Context<Self>) {
        self.interval = seconds;
        if self.slideshow {
            self.sync_slideshow(cx);
        }
        cx.emit(ViewerEvent::Changed);
    }

    fn sync_slideshow(&mut self, cx: &mut Context<Self>) {
        self.slide_timer = None;
        if !self.slideshow || !self.presented || self.count() < 2 {
            return;
        }
        let interval = Duration::from_secs(self.interval.max(1));
        self.slide_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                if this.update(cx, |v, cx| v.advance(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    /// The next image a slideshow shows, after the last the first.
    fn advance(&mut self, cx: &mut Context<Self>) {
        if !self.presented || !self.stage.view.is_fit() {
            return;
        }
        if let Some(next) = self.next_image(self.current, true) {
            self.go(next, SLIDE, cx);
        }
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

    // The stage's pixels.

    fn stage_size(&self) -> Option<((f32, f32), f32)> {
        let (bounds, scale) = self.stage.bounds.get()?;
        Some((
            (f32::from(bounds.size.width), f32::from(bounds.size.height)),
            scale,
        ))
    }

    fn shown_dims(&self) -> Option<(f32, f32)> {
        self.stage
            .shown
            .as_ref()
            .filter(|r| r.item == self.current)
            .map(|r| r.dims)
    }

    /// Ask for the current image at the resolution it is shown at.
    fn sync_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edition) = self.edition.clone() else {
            return;
        };
        let Some(item) = edition.items.get(self.current) else {
            return;
        };
        let Some((stage, scale)) = self.stage_size() else {
            return;
        };
        if !item.image || !self.presented || self.stage.error.is_some() {
            return;
        }
        let need = match self.shown_dims() {
            Some(dims) => edition::rendition_for(
                self.stage.view.device_edge(dims, stage, scale),
                Some(dims.0.max(dims.1) as u32),
            ),
            None => edition::rendition_for(stage.0.max(stage.1) * scale, None),
        };
        if let Some(shown) = self.stage.shown.as_ref().filter(|r| r.item == self.current) {
            let detailed = edition::rank(shown.size) >= edition::rank(need);
            // Returning to fit gives back an original's memory.
            let oversized = shown.size == Size::Original && need != Size::Original;
            if detailed && !(oversized && self.stage.view.is_fit()) {
                return;
            }
        }
        if self.stage.wanted == Some((self.current, need)) {
            return;
        }
        if need == Size::Original
            && let Some(at) = self.stage.zoomed_at
            && at.elapsed() < SETTLE
        {
            let wait = SETTLE - at.elapsed();
            let view = cx.entity().downgrade();
            self.stage.settling = Some(window.spawn(cx, async move |cx| {
                cx.background_executor().timer(wait).await;
                let _ = view.update(cx, |_, cx| cx.notify());
            }));
            return;
        }
        self.request(self.current, need, cx);
    }

    fn request(&mut self, item: usize, size: Size, cx: &mut Context<Self>) {
        let Some(edition) = self.edition.clone() else {
            return;
        };
        let path = edition.items[item].path.clone();
        self.stage.wanted = Some((item, size));
        // The worker belongs to the image being shown.
        self.stage.prefetch.cancel();
        self.stage.prefetching = None;
        let ticket = delivery::shared(cx).and_then(|service| {
            service.request(&self.stage.slot, edition.gallery.clone(), path, size)
        });
        let ticket = match ticket {
            Ok(ticket) => ticket,
            Err(error) => {
                self.stage.error = Some((item, format!("{error:#}")));
                return;
            }
        };
        self.stage.loading = Some(cx.spawn(async move |this, cx| {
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
        if self.stage.wanted != Some((item, size)) || item != self.current {
            return;
        }
        self.stage.loading = None;
        let published = prepared.and_then(|(receipt, image)| Ok((receipt.publish()?, image)));
        match published {
            Ok((rendition, image)) => {
                let (w, h) = rendition.original_dimensions;
                let raster = Raster {
                    item,
                    size,
                    image,
                    dims: (w as f32, h as f32),
                };
                if let Some(previous) = self.stage.shown.replace(raster) {
                    cx.drop_image(previous.image, None);
                }
                self.strip_ready = true;
                self.prefetch_next(size, cx);
            }
            Err(error) => self.stage.error = Some((item, format!("{error:#}"))),
        }
        cx.notify();
    }

    /// Warm the delivery cache with the next image at the size shown, so
    /// paging forward and a slideshow find it ready.
    fn prefetch_next(&mut self, size: Size, cx: &mut Context<Self>) {
        let Some(edition) = self.edition.clone() else {
            return;
        };
        let Some(next) = self.next_image(self.current, self.slideshow) else {
            return;
        };
        let size = if size == Size::Original {
            Size::Fullscreen
        } else {
            size
        };
        let path = edition.items[next].path.clone();
        if let Ok(ticket) = delivery::shared(cx).and_then(|service| {
            service.request(&self.stage.prefetch, edition.gallery.clone(), path, size)
        }) {
            self.stage.prefetching = Some(cx.background_spawn(ticket.settle()));
        }
    }

    // Zoom and pan.

    fn zoom(
        &mut self,
        factor: Option<f32>,
        pointer: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let (Some(dims), Some((stage, scale))) = (self.shown_dims(), self.stage_size()) else {
            return;
        };
        let at = match (pointer, self.stage.bounds.get()) {
            (Some(p), Some((bounds, _))) => (
                f32::from(p.x - bounds.origin.x),
                f32::from(p.y - bounds.origin.y),
            ),
            _ => (stage.0 / 2., stage.1 / 2.),
        };
        match factor {
            Some(factor) => self.stage.view.zoom_at(factor, at, dims, stage, scale),
            None => self
                .stage
                .view
                .set_zoom(Zoom::Actual, at, dims, stage, scale),
        }
        self.stage.zoomed_at = Some(Instant::now());
        cx.notify();
    }

    /// Fit, or show the source's own pixels: what a double-click and the
    /// zoom label toggle between.
    fn toggle_zoom(&mut self, pointer: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if !self.stage.view.is_fit() {
            self.stage.view = View::default();
            cx.notify();
        } else {
            self.zoom(None, pointer, cx);
        }
    }

    fn wheel(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let (Some(dims), Some((stage, scale))) = (self.shown_dims(), self.stage_size()) else {
            return;
        };
        match e.delta {
            // A wheel notch zooms at the pointer.
            ScrollDelta::Lines(lines) => {
                self.zoom(Some(1.25f32.powf(lines.y)), Some(e.position), cx);
            }
            ScrollDelta::Pixels(delta) if e.modifiers.control => {
                self.zoom(
                    Some((f32::from(delta.y) / 200.).exp()),
                    Some(e.position),
                    cx,
                );
            }
            // A touchpad pans a zoomed image.
            ScrollDelta::Pixels(delta) => {
                if self.stage.view.is_fit() {
                    return;
                }
                self.stage.view.pan_by(
                    (f32::from(delta.x), f32::from(delta.y)),
                    dims,
                    stage,
                    scale,
                );
                cx.notify();
            }
        }
        cx.stop_propagation();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = e.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        match e.keystroke.key.as_str() {
            "left" | "pageup" => self.step(-1, cx),
            "right" | "pagedown" => self.step(1, cx),
            "home" => self.select(0, cx),
            "end" => self.select(self.count().saturating_sub(1), cx),
            "+" | "=" => self.zoom(Some(1.25), None, cx),
            "-" => self.zoom(Some(0.8), None, cx),
            "0" => {
                self.stage.view = View::default();
                cx.notify();
            }
            "1" => self.zoom(None, None, cx),
            "escape" if !self.stage.view.is_fit() => {
                self.stage.view = View::default();
                cx.notify();
            }
            "escape" if self.chrome == Chrome::Browser => cx.emit(ViewerEvent::Close),
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    // Edits.

    fn commit(
        &mut self,
        edition: Arc<Edition>,
        change: impl FnOnce(&Edition) -> anyhow::Result<Change> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .edition
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, &edition))
        {
            window.push_notification("The artwork changed. Open the menu again.", cx);
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let binding = edition
                        .gallery
                        .binding
                        .clone()
                        .context("No catalog owner")?;
                    edition.gallery.commit(
                        &EditRequest {
                            binding,
                            change: change(&edition)?,
                        },
                        &|| true,
                    )
                })
                .await;
            let _ = this.update_in(cx, |v, window, cx| match result {
                Ok(()) => v.refresh(cx),
                Err(error) => window.push_notification(format!("{error:#}"), cx),
            });
        })
        .detach();
    }
}

fn render_image(pixels: &image::DynamicImage) -> Arc<RenderImage> {
    let mut bgra = pixels.to_rgba8();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new([image::Frame::new(bgra)]))
}

/// The pages a scan most likely shows, for the Booklet role.
fn inferred_pages(edition: &Edition, index: usize) -> (u32, u32) {
    if let Some(ArtworkRole::BookletPage { first, last }) =
        edition.asset(index).map(|a| a.role().clone())
    {
        return (first, last);
    }
    let stem = edition.items[index]
        .path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let numbers: Vec<u32> = stem
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|s| s.parse().ok())
        .filter(|n| *n > 0)
        .collect();
    match numbers.as_slice() {
        [first, last, ..] if last >= first => (*first, *last),
        [page, ..] => (*page, *page),
        [] => {
            let after = edition
                .gallery
                .booklet
                .iter()
                .filter_map(|&i| match edition.gallery.assets[i].role() {
                    ArtworkRole::BookletPage { last, .. } => Some(*last),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            let spread = edition.items[index].aspect > 1.5;
            (after + 1, after + 1 + u32::from(spread))
        }
    }
}

fn occurrence_action(
    label: &str,
    viewer: &WeakEntity<ArtworkViewer>,
    edition: &Arc<Edition>,
    path: &std::path::Path,
    change: impl Fn(PathBuf, String) -> Change + Clone + Send + 'static,
) -> PopupMenuItem {
    let viewer = viewer.clone();
    let edition = edition.clone();
    let path = path.to_owned();
    PopupMenuItem::new(label.to_owned()).on_click(move |_, window, cx| {
        let path = path.clone();
        let change = change.clone();
        let _ = viewer.update(cx, |v, cx| {
            v.commit(
                edition.clone(),
                move |target| {
                    let digest = target.gallery.edit_digest(&path, &|| true)?;
                    Ok(change(path, digest))
                },
                window,
                cx,
            )
        });
    })
}

/// Actions on one image: its file, its cover choice and its role.
fn image_actions(
    viewer: &Entity<ArtworkViewer>,
    edition: Option<Arc<Edition>>,
    index: usize,
    mut menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(edition) = edition else {
        return menu;
    };
    let Some(item) = edition.items.get(index) else {
        return menu;
    };
    let Some(asset) = edition.asset(index) else {
        return menu;
    };
    if asset.picture.is_none() {
        let file = edition.gallery.folder.join(&item.path);
        if !item.image {
            let open = file.clone();
            menu = menu.item(
                PopupMenuItem::new("Open with Default App")
                    .on_click(move |_, _, cx| cx.open_with_system(&open)),
            );
        }
        menu = menu.item(
            PopupMenuItem::new("Show in File Explorer")
                .on_click(move |_, _, cx| cx.reveal_path(&file)),
        );
    }
    if !edition.gallery.editable() {
        return menu
            .separator()
            .item(PopupMenuItem::new("Covers and Roles Need a Library Release").disabled(true));
    }
    let is_cover = asset.edit.as_ref().is_some_and(|e| e.is_cover);
    let has_cover = edition
        .gallery
        .assets
        .iter()
        .any(|a| a.edit.as_ref().is_some_and(|e| e.is_cover));
    let edited_role = asset.edit.as_ref().is_some_and(|e| e.role.is_some());
    let role = asset.role().clone();
    let (first, last) = inferred_pages(&edition, index);
    let path = item.path.clone();
    let action = {
        let target = edition.clone();
        let viewer = viewer.downgrade();
        move |label: &str, change: fn(PathBuf, String) -> Change| {
            occurrence_action(label, &viewer, &target, &path, change)
        }
    };
    let reset_target = edition.clone();
    let reset_viewer = viewer.downgrade();
    menu = menu
        .separator()
        .item(
            action("Set as Cover", |path, digest| Change::SetCover {
                path,
                digest,
            })
            .disabled(!item.image || is_cover),
        )
        .item(
            PopupMenuItem::new("Reset Cover")
                .disabled(!has_cover)
                .on_click(move |_, window, cx| {
                    let _ = reset_viewer.update(cx, |v, cx| {
                        v.commit(reset_target.clone(), |_| Ok(Change::ResetCover), window, cx)
                    });
                }),
        );
    if item.section == edition::Section::Booklet {
        let position = edition
            .gallery
            .booklet
            .iter()
            .filter_map(|&i| edition.gallery.assets[i].edit.as_ref()?.booklet_order)
            .max()
            .unwrap_or(0)
            .checked_add(1);
        let ordered = asset
            .edit
            .as_ref()
            .is_some_and(|edit| edit.booklet_order.is_some());
        if let Some(position) = position {
            menu = menu.item(occurrence_action(
                "Append to Ordered Pages",
                &viewer.downgrade(),
                &edition,
                &item.path,
                move |path, digest| Change::SetBookletOrder {
                    path,
                    digest,
                    position,
                },
            ));
        }
        menu = menu.item(
            action("Restore Printed Order", |path, digest| {
                Change::ClearBookletOrder { path, digest }
            })
            .disabled(!ordered),
        );
    }
    let roles = viewer.downgrade();
    let path = item.path.clone();
    menu.submenu("Artwork Role", window, cx, move |mut menu, _, _| {
        let pages = if first == last {
            format!("Booklet Page {first}")
        } else {
            format!("Booklet Pages {first}\u{2013}{last}")
        };
        let choices = [
            ("Front Cover".to_owned(), ArtworkRole::FrontCover),
            ("Back Cover".to_owned(), ArtworkRole::Back),
            ("Inlay".to_owned(), ArtworkRole::Inlay),
            ("Booklet Front".to_owned(), ArtworkRole::BookletFront),
            (pages, ArtworkRole::BookletPage { first, last }),
            ("Booklet Back".to_owned(), ArtworkRole::BookletBack),
            ("Disc Label".to_owned(), ArtworkRole::DiscLabel),
            ("Disc Reverse".to_owned(), ArtworkRole::DiscReverse),
            ("Proof".to_owned(), ArtworkRole::Proof),
        ];
        for (label, choice) in choices {
            let checked = role == choice;
            menu = menu.item(
                occurrence_action(&label, &roles, &edition, &path, move |path, digest| {
                    Change::SetRole {
                        path,
                        digest,
                        role: choice.clone(),
                    }
                })
                .checked(checked),
            );
        }
        menu.separator().item(
            occurrence_action("Reset Role", &roles, &edition, &path, |path, digest| {
                Change::ClearRole { path, digest }
            })
            .disabled(!edited_role),
        )
    })
}

/// The reader's own menu: the image's actions, the slideshow and where else
/// the release can be shown.
fn reader_menu(
    viewer: &Entity<ArtworkViewer>,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let v = viewer.read(cx);
    let (current, chrome, interval, follow, pin) =
        (v.current, v.chrome, v.interval, v.follow, v.pin());
    let playing = v.slideshow();
    let target = v.edition.clone();
    let mut menu = image_actions(viewer, target.clone(), current, menu, window, cx).separator();
    if let Some(edition) = target.filter(|e| e.gallery.picture_files().next().is_some()) {
        let viewer = viewer.downgrade();
        menu = menu.submenu("Embedded Artwork", window, cx, move |menu, _, _| {
            let mut menu = menu.scrollable(true);
            for source in edition.gallery.picture_files() {
                let Some(file) = source.id else { continue };
                let loaded = edition.gallery.enumerated_files.contains(&file);
                let label = source
                    .path
                    .strip_prefix(&edition.gallery.folder)
                    .unwrap_or(&source.path);
                let viewer = viewer.clone();
                let edition = edition.clone();
                menu = menu.item(
                    PopupMenuItem::new(label.display().to_string())
                        .checked(loaded)
                        .disabled(loaded)
                        .on_click(move |_, window, cx| {
                            let _ =
                                viewer.update(cx, |v, cx| v.discover(&edition, file, window, cx));
                        }),
                );
            }
            menu
        });
    }
    let toggle = viewer.clone();
    let intervals = viewer.clone();
    let menu = menu
        .item(
            PopupMenuItem::new(if playing {
                "Stop Slideshow"
            } else {
                "Start Slideshow"
            })
            .on_click(move |_, _, cx| toggle.update(cx, |v, cx| v.set_slideshow(!playing, cx))),
        )
        .submenu("Slideshow Interval", window, cx, move |mut menu, _, _| {
            for seconds in INTERVALS {
                let viewer = intervals.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("Every {seconds} Seconds"))
                        .checked(interval == seconds)
                        .on_click(move |_, _, cx| {
                            viewer.update(cx, |v, cx| v.set_interval(seconds, cx))
                        }),
                );
            }
            menu
        });
    match chrome {
        Chrome::Browser => {
            let viewer = viewer.clone();
            menu.separator().item(
                PopupMenuItem::new("Show in Artwork Panel")
                    .disabled(pin.is_none())
                    .on_click(move |_, _, cx| {
                        if let Some(pin) = pin.clone() {
                            viewer.update(cx, |_, cx| cx.emit(ViewerEvent::ShowInPanel(pin)));
                        }
                    }),
            )
        }
        Chrome::Panel => {
            let viewer = viewer.clone();
            let following = follow == Some(true);
            menu.separator().item(
                PopupMenuItem::new("Follow Playback")
                    .checked(following)
                    .disabled(following && pin.is_none())
                    .on_click(move |_, _, cx| {
                        viewer.update(cx, |_, cx| cx.emit(ViewerEvent::Follow(!following)))
                    }),
            )
        }
    }
}

impl ArtworkViewer {
    fn header(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let m = *materials(cx);
        let viewer = cx.entity();
        let edition = self.edition.clone();
        let item = edition.as_ref().and_then(|e| e.items.get(self.current));
        let count = self.count();
        let mut row = panel_header().border_b_1().border_color(m.line);
        if self.chrome == Chrome::Panel {
            let title = self.title.clone();
            row = row.gap(px(3.)).child(
                header::summary(self.title.clone(), &m)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .id("artwork-panel-title")
                    .tooltip(move |w, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(title.clone()).build(w, cx)
                    }),
            );
        }
        let sections = edition
            .as_ref()
            .filter(|e| self.chrome == Chrome::Browser && e.sections.len() > 1 && width >= 560.)
            .map(|e| {
                let current = item.map(|i| i.section);
                h_flex()
                    .id("artwork-sections")
                    .flex_shrink_0()
                    .ml(px(-header::SCOPE_PADDING))
                    .role(Role::Group)
                    .aria_label("Artwork sections")
                    .children(e.sections.iter().enumerate().map(|(i, (section, first))| {
                        let first = *first;
                        let viewer = viewer.clone();
                        header::scope_choice(
                            ("artwork-section", i),
                            section.label(),
                            current == Some(*section),
                            &m,
                        )
                        .tab_stop(true)
                        .on_click(move |_, _, cx| viewer.update(cx, |v, cx| v.select(first, cx)))
                    }))
            });
        row = row.children(sections);
        let detail = item.map(|item| {
            if count > 1 {
                format!("{}  \u{b7}  {} of {count}", item.caption, self.current + 1)
            } else {
                item.caption.clone()
            }
        });
        if self.chrome == Chrome::Browser || width >= 520. {
            row = row.child(
                header::detail(detail.unwrap_or_default(), &m)
                    .font_features(crate::theme::tabular()),
            );
        }
        if let Some(following) = self.follow {
            let viewer = viewer.downgrade();
            let action = if following {
                "Pin this release"
            } else {
                "Follow playback"
            };
            row = row.child(
                header::scope_choice(
                    "artwork-follow",
                    if following { "Following" } else { "Pinned" },
                    !following,
                    &m,
                )
                .accessibility_label(action)
                .tooltip(action)
                .disabled(following && self.subject.is_none())
                .tab_stop(true)
                .on_click(move |_, _, cx| {
                    let _ = viewer.update(cx, |_, cx| cx.emit(ViewerEvent::Follow(!following)));
                }),
            );
        }
        let zoomable = self.shown_dims().is_some();
        if zoomable && width >= 360. {
            let percent = match (self.shown_dims(), self.stage_size()) {
                (Some(dims), Some((stage, scale))) if !self.stage.view.is_fit() => Some(
                    (self.stage.view.device_edge(dims, stage, scale) / dims.0.max(dims.1) * 100.)
                        .round(),
                ),
                _ => None,
            };
            let label = percent.map_or_else(|| "Fit".to_owned(), |p| format!("{p}%"));
            let viewer = viewer.clone();
            row = row.child(
                header::scope_choice("artwork-zoom", label, false, &m)
                    .font_features(crate::theme::tabular())
                    .tooltip(if percent.is_some() {
                        "Fit to View (0)"
                    } else {
                        "Actual Size (1)"
                    })
                    .on_click(move |_, _, cx| viewer.update(cx, |v, cx| v.toggle_zoom(None, cx))),
            );
        }
        if count > 1 {
            let playing = self.slideshow();
            let viewer = viewer.clone();
            let label = if playing {
                "Stop Slideshow"
            } else {
                "Start Slideshow"
            };
            row = row.child(
                icon_button("artwork-slideshow")
                    .icon(
                        Icon::new(if playing {
                            IconName::Pause
                        } else {
                            IconName::Play
                        })
                        .size(px(size::ICON_SMALL))
                        .text_color(if playing {
                            m.text
                        } else {
                            m.text_muted
                        }),
                    )
                    .accessibility_label(label)
                    .tooltip(label)
                    .tab_stop(true)
                    .on_click(move |_, _, cx| {
                        viewer.update(cx, |v, cx| v.set_slideshow(!playing, cx))
                    }),
            );
        }
        let menu = viewer.clone();
        row = row.child(
            icon_button("artwork-menu")
                .icon(
                    Icon::new(IconName::Ellipsis)
                        .size(px(size::ICON))
                        .text_color(m.text_muted),
                )
                .accessibility_label("Artwork menu")
                .tooltip("Artwork menu")
                .tab_stop(true)
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu_, w, cx| {
                    reader_menu(&menu, menu_, w, cx)
                }),
        );
        if self.chrome == Chrome::Browser {
            row = row.child(
                icon_button("artwork-close")
                    .icon(
                        Icon::new(IconName::X)
                            .size(px(size::ICON))
                            .text_color(m.text_muted),
                    )
                    .accessibility_label("Close Artwork")
                    .tooltip("Close Artwork (Esc)")
                    .tab_stop(true)
                    .on_click(move |_, _, cx| {
                        viewer.update(cx, |_, cx| cx.emit(ViewerEvent::Close))
                    }),
            );
        }
        row
    }

    fn message(&self, cx: &App) -> Option<SharedString> {
        match &self.status {
            Status::Idle(reason) => Some(reason.clone()),
            Status::Opening(at) => {
                (at.elapsed() >= OPENING_NOTICE).then(|| "Opening artwork\u{2026}".into())
            }
            Status::Failed(error) => Some(error.clone().into()),
            Status::Ready => {
                let edition = self.edition.as_ref()?;
                if edition.items.is_empty() {
                    let _ = cx;
                    return Some(
                        "No artwork beside this release. Dekzer looks for images next to the \
                         music and in Artwork, Covers, Scans and Booklet folders."
                            .into(),
                    );
                }
                let item = edition.items.get(self.current)?;
                if let Some((index, error)) = &self.stage.error
                    && *index == self.current
                {
                    return Some(error.clone().into());
                }
                (!item.image).then(|| {
                    format!(
                        "{} opens in another app. Use the menu to open it.",
                        item.caption
                    )
                    .into()
                })
            }
        }
    }

    fn stage_element(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let m = *materials(cx);
        let viewer = cx.entity();
        let cell = self.stage.bounds.clone();
        let weak = viewer.downgrade();
        let measured = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            let scale = window.scale_factor();
            let previous = cell.replace(Some((bounds, scale)));
            if previous.map(|(b, s)| (b.size, s)) != Some((bounds.size, scale)) {
                let weak = weak.clone();
                window.on_next_frame(move |_, cx| {
                    let _ = weak.update(cx, |_, cx| cx.notify());
                });
            }
        };
        let mut layers: Vec<AnyElement> = Vec::new();
        if let Some((stage, scale)) = self.stage_size() {
            let place = |dims: (f32, f32), view: &View, image: Arc<RenderImage>| {
                let p = view.place(dims, stage, scale);
                div()
                    .absolute()
                    .left(px(p.origin.0))
                    .top(px(p.origin.1))
                    .w(px(p.size.0))
                    .h(px(p.size.1))
                    .child(img(image).size_full().object_fit(ObjectFit::Fill))
            };
            if let Some((raster, id)) = &self.stage.leaving {
                let fade = self.stage.fade;
                layers.push(
                    place(raster.dims, &View::default(), raster.image.clone())
                        .with_animation(("artwork-leave", *id), Animation::new(fade), |el, t| {
                            el.opacity(1. - t)
                        })
                        .into_any_element(),
                );
            }
            let edition = self.edition.clone();
            let item = edition.as_ref().and_then(|e| e.items.get(self.current));
            let current = match &self.stage.shown {
                Some(raster) if raster.item == self.current => {
                    Some(place(raster.dims, &self.stage.view, raster.image.clone()))
                }
                // The strip's thumbnail stands in until the pixels arrive.
                _ => item
                    .and_then(|item| item.thumbnail.as_ref())
                    .and_then(|source| CoverThumbnail::get(source, THUMB * 2., window, cx))
                    .flatten()
                    .map(|thumb| {
                        let s = thumb.size(0);
                        let dims = (s.width.0 as f32, s.height.0 as f32);
                        place(dims, &View::default(), thumb)
                    }),
            };
            if let Some(current) = current {
                let fade = self.stage.fade;
                layers.push(
                    current
                        .with_animation(
                            ("artwork-enter", self.stage.transition),
                            Animation::new(fade),
                            |el, t| el.opacity(t),
                        )
                        .into_any_element(),
                );
            }
        }
        let zoomed = !self.stage.view.is_fit();
        let dragging = self.stage.drag.is_some();
        let several = self.count() > 1;
        let chevron = |id: &'static str, icon: IconName, label: &'static str, delta: isize| {
            let viewer = viewer.clone();
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .when(delta < 0, |d| d.left(px(size::GAP)))
                .when(delta > 0, |d| d.right(px(size::GAP)))
                .flex()
                .items_center()
                .opacity(0.)
                .group_hover("artwork-stage", |s| s.opacity(1.))
                .child(
                    Button::new(id)
                        .ghost()
                        .size(px(36.))
                        .rounded(px(18.))
                        .bg(m.overlay.opacity(0.72))
                        .icon(Icon::new(icon).size(px(size::ICON)).text_color(m.text))
                        .accessibility_label(label)
                        .tooltip(label)
                        .tab_stop(false)
                        .on_click(move |_, _, cx| viewer.update(cx, |v, cx| v.step(delta, cx))),
                )
        };
        let menu = viewer.clone();
        let current = self.current;
        let target = self.edition.clone();
        div()
            .id("artwork-stage")
            .group("artwork-stage")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .when(zoomed && !dragging, |d| d.cursor_grab())
            .when(dragging, |d| d.cursor_grabbing())
            .on_prepaint(measured)
            .children(layers)
            .when_some(self.message(cx), |d, message| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(size::SECTION))
                        .child(
                            div()
                                .max_w(px(420.))
                                .text_center()
                                .text_size(px(size::TEXT_SMALL))
                                .text_color(m.text_muted)
                                .child(message),
                        ),
                )
            })
            .when(several, |d| {
                d.child(chevron(
                    "artwork-previous",
                    IconName::ChevronLeft,
                    "Previous Image",
                    -1,
                ))
                .child(chevron(
                    "artwork-next",
                    IconName::ChevronRight,
                    "Next Image",
                    1,
                ))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, window, cx| {
                    v.focus.focus(window, cx);
                    if e.click_count == 2 {
                        v.toggle_zoom(Some(e.position), cx);
                    } else if !v.stage.view.is_fit() {
                        v.stage.drag = Some(e.position);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                let Some(from) = v.stage.drag else { return };
                if e.pressed_button != Some(MouseButton::Left) {
                    v.stage.drag = None;
                    cx.notify();
                    return;
                }
                let (Some(dims), Some((stage, scale))) = (v.shown_dims(), v.stage_size()) else {
                    return;
                };
                let delta = e.position - from;
                v.stage.drag = Some(e.position);
                v.stage
                    .view
                    .pan_by((f32::from(delta.x), f32::from(delta.y)), dims, stage, scale);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _: &MouseUpEvent, _, cx| {
                    v.stage.drag = None;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|v, _: &MouseUpEvent, _, cx| {
                    v.stage.drag = None;
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| v.wheel(e, cx)))
            .context_menu(move |m, w, cx| image_actions(&menu, target.clone(), current, m, w, cx))
            .into_any_element()
    }

    fn strip_element(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let edition = self.edition.clone()?;
        if edition.items.len() < 2 {
            return None;
        }
        let m = *materials(cx);
        let viewer = cx.entity();
        let offset = self.strip.offset().x;
        let viewport = self.frame.get().map_or(0., |b| f32::from(b.size.width));
        let mut x = f32::from(offset) + size::INSET;
        let cells: Vec<_> = edition
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let opens_section = i > 0 && edition.items[i - 1].section != item.section;
                let gap = if i == 0 {
                    0.
                } else if opens_section {
                    16.
                } else {
                    6.
                };
                x += gap;
                // Only visible FLAC cells and their immediate neighbors need payloads.
                let visible = x >= -THUMB * 3. && x <= viewport + THUMB;
                let embedded = matches!(
                    item.thumbnail,
                    Some(crate::artwork::ThumbnailSource::GalleryPicture { .. })
                );
                let thumb = (self.strip_ready && (!embedded || visible))
                    .then_some(item.thumbnail.as_ref())
                    .flatten()
                    .and_then(|source| CoverThumbnail::get(source, THUMB * 2., window, cx))
                    .flatten();
                let aspect = thumb.as_ref().map_or(item.aspect, |t| {
                    let s = t.size(0);
                    s.width.0 as f32 / (s.height.0 as f32).max(1.)
                });
                let width = (THUMB * aspect).clamp(THUMB * 0.6, THUMB * 2.2).round();
                x += width;
                let selected = i == self.current;
                let select = viewer.clone();
                let menu = viewer.clone();
                let target = edition.clone();
                div()
                    .id(("artwork-thumb", i))
                    .flex_shrink_0()
                    .ml(px(gap))
                    .w(px(width))
                    .h(px(THUMB))
                    .rounded(px(3.))
                    .overflow_hidden()
                    .bg(m.control)
                    .border_2()
                    .border_color(if selected {
                        m.text
                    } else {
                        transparent_black()
                    })
                    .when(!selected, |d| d.opacity(0.7).hover(|d| d.opacity(1.)))
                    .cursor_pointer()
                    .role(Role::Button)
                    .aria_label(format!("{}, {}", item.section.label(), item.caption))
                    .aria_selected(selected)
                    .tooltip({
                        let caption = SharedString::from(item.caption.clone());
                        move |w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(caption.clone()).build(w, cx)
                        }
                    })
                    .map(|d| match thumb {
                        Some(image) => d.child(img(image).size_full().object_fit(ObjectFit::Cover)),
                        None => d.flex().items_center().justify_center().child(
                            Icon::new(if item.image {
                                IconName::Image
                            } else {
                                IconName::File
                            })
                            .size(px(size::ICON))
                            .text_color(m.text_faint),
                        ),
                    })
                    .on_click(move |_, window, cx| {
                        select.update(cx, |v, cx| {
                            v.focus.focus(window, cx);
                            v.select(i, cx);
                        })
                    })
                    .context_menu(move |m, w, cx| {
                        image_actions(&menu, Some(target.clone()), i, m, w, cx)
                    })
            })
            .collect();
        let strip = self.strip.clone();
        let measured = strip.clone();
        let reader = viewer.downgrade();
        Some(
            div()
                .id("artwork-strip")
                .flex_shrink_0()
                .h(px(STRIP))
                .w_full()
                .border_t_1()
                .border_color(m.line)
                .child(
                    div()
                        .id("artwork-strip-cells")
                        .size_full()
                        .px(px(size::INSET))
                        .flex()
                        .items_center()
                        .overflow_x_scroll()
                        .track_scroll(&self.strip)
                        .on_prepaint(move |_, w, _| {
                            if offset != measured.offset().x {
                                w.on_next_frame(move |_, cx| {
                                    let _ = reader.update(cx, |_, cx| cx.notify());
                                });
                            }
                        })
                        .on_scroll(move |e: &ScrollEvent, _, cx| {
                            // A wheel turns the strip sideways.
                            if let ScrollDelta::Lines(lines) = e.delta
                                && lines.x == 0.
                            {
                                let offset = strip.offset();
                                let limit = strip.max_offset();
                                let x = (offset.x + px(lines.y * 48.)).clamp(-limit.x, px(0.));
                                strip.set_offset(point(x, offset.y));
                                cx.stop_propagation();
                            }
                        })
                        .children(cells),
                )
                .into_any_element(),
        )
    }
}

impl Render for ArtworkViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        self.sync_stage(window, cx);
        let (width, height) = self.frame.get().map_or((800., 600.), |b| {
            (f32::from(b.size.width), f32::from(b.size.height))
        });
        let strip = match self.chrome {
            Chrome::Browser => height >= 260.,
            Chrome::Panel => height >= 320. && width >= 240.,
        };
        let frame = self.frame.clone();
        let weak = cx.entity().downgrade();
        v_flex()
            .id("artwork-reader")
            .size_full()
            .bg(m.canvas)
            .track_focus(&self.focus)
            .key_context("ArtworkViewer")
            .role(Role::Group)
            .aria_label("Artwork")
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, w, cx| v.key(e, w, cx)))
            .on_prepaint(move |bounds, window, _| {
                if frame.replace(Some(bounds)).map(|b| b.size) != Some(bounds.size) {
                    window.on_next_frame(move |_, cx| {
                        let _ = weak.update(cx, |_, cx| cx.notify());
                    });
                }
            })
            .child(self.header(width, cx))
            .when(self.presented, |d| d.child(self.stage_element(window, cx)))
            .when(self.presented && strip, |d| {
                d.children(self.strip_element(window, cx))
            })
    }
}

impl Focusable for ArtworkViewer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
