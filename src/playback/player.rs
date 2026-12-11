use crate::platform::system::NowPlaying;
use crate::{
    analysis::{ProgramPreparer, Shape, Update},
    artwork,
    playback::playback_indicator::{Playback, PlaybackIndicator},
    ui::theme::materials,
};
use audio_core::queue::{Queue, Repeat};
use audio_core::{Command, Status, Transport};
use gpui_kit::assets::IconName;
use gpui_kit::{
    component::{
        Disableable, Icon, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        h_flex,
        menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use library_core::library::{DiscContext, clock};
use library_core::store::PlaylistOccurrence;
use library_core::timeline::{Program, SECOND, Segment};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    collections::HashSet,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
};

mod camera;
mod composition;
pub(crate) mod cursor;
mod identity;
pub(crate) mod markers;
mod master;
mod slider;
mod wave;
use crate::instruments::level_meter::LevelMeter;
use composition::Composition;
use identity::IdentityLayout;
pub(crate) use wave::WaveTrack;

gpui_kit::actions!(dekzer, [PlayPause, TogglePlaybackScope,]);

/// The player's inset from the window edges, shared by the artwork and the
/// master section so both line up with the timeline's ends.
const EDGE: f32 = 16.;
pub const OVERVIEW_MIN_HEIGHT: f32 = 36.;
const IDENTITY_ACTION: f32 = 22.;
const METADATA_LINE_GAP: f32 = 2.;
/// How the player shows where playback is. Both seek the same position,
/// length and scope, by the same gesture, and switching interrupts nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Timeline {
    /// A seek slider beneath the transport, which needs no waveform analysis.
    #[default]
    Slider,
    /// The recording's overview waveform the full width of the window.
    Waveform,
}

impl Timeline {
    pub const ALL: [Self; 2] = [Self::Slider, Self::Waveform];

    pub fn label(self) -> &'static str {
        match self {
            Self::Slider => "Seek Slider",
            Self::Waveform => "Overview Waveform",
        }
    }
}

const TRANSPORT_ROW_GAP: f32 = 2.;

/// Logical geometry shared by the shell allocation and the controls it contains.
struct PlayerGeometry {
    play: f32,
    artwork: f32,
    clock_line: f32,
    scope: f32,
    controls: f32,
    play_clearance: f32,
    bottom_inset: f32,
    /// Whether the overview waveform presents the timeline.
    wave: bool,
}
impl PlayerGeometry {
    /// The stacked transport's timeline row. It is as tall as the clocks,
    /// so the rail sits close beneath the transport; the slider's and the
    /// scope button's taller targets overflow it evenly.
    fn rail_row(&self) -> f32 {
        self.clock_line
    }

    /// What the rail row's targets add beyond it, kept below the clocks so
    /// the player stays as tall as before.
    fn rail_row_slack(&self) -> f32 {
        self.clock_line.max(slider::HIT).max(self.scope) - self.rail_row()
    }
}
impl PlayerGeometry {
    fn new(timeline: Timeline) -> Self {
        let metrics = crate::ui::theme::metrics();
        let play = metrics.control + 6.;
        let artwork = metrics.art_row + 8.;
        let bottom_inset = (metrics.section - 4.) / 2.;
        let play_clearance = (play / 3.).round();
        let clock_line = (crate::ui::theme::size::text_small() * 1.3).ceil();
        let scope = 24.;
        let deck_height = match timeline {
            Timeline::Slider => {
                play_clearance
                    + play
                    + TRANSPORT_ROW_GAP
                    + clock_line.max(slider::HIT).max(scope)
                    + bottom_inset
            }
            Timeline::Waveform => play.max(clock_line).max(scope) + 2. * play_clearance,
        };
        let title_row = (crate::ui::theme::size::title() * 1.25)
            .ceil()
            .max(IDENTITY_ACTION);
        let metadata = title_row + clock_line + 2. * METADATA_LINE_GAP;
        // Center the side sections across the whole row. Only the stacked
        // transport needs different insets above Play and below its clocks.
        let controls = deck_height.max(artwork.max(metadata) + 2. * bottom_inset);
        Self {
            wave: timeline == Timeline::Waveform,
            play,
            artwork,
            clock_line,
            scope,
            controls,
            play_clearance,
            bottom_inset,
        }
    }
}

/// The playback preferences the player owns.
pub fn preferences(player: &Entity<Player>, registry: &mut crate::ui::settings::Registry) {
    use crate::ui::settings::{Section, choice, switch};
    let (read, write) = (player.downgrade(), player.downgrade());
    let timeline = choice(
        "Show As",
        Timeline::ALL.map(|t| (t, t.label())),
        Timeline::default(),
        move |cx| read.upgrade().map_or_default(|p| p.read(cx).timeline),
        move |timeline, cx| {
            let _ = write.update(cx, |p, cx| p.set_timeline(timeline, cx));
        },
    )
    .description(
        "How the player shows where playback is. The overview waveform analyzes each recording it shows.",
    )
    .keywords(["seek", "slider", "waveform", "overview", "progress", "position"]);
    let (read, write) = (player.downgrade(), player.downgrade());
    let scope = switch(
        "Show the Full Program",
        false,
        move |cx| read.upgrade().is_some_and(|p| p.read(cx).full_program),
        move |full, cx| {
            let _ = write.update(cx, |p, cx| p.prefer_full_program(full, cx));
        },
    )
    .description(
        "For a Track that belongs to a disc or another program, the timeline spans all of it. Alt+W switches while listening.",
    )
    .keywords(["scope", "full program", "full cd", "full recording", "album", "disc", "chapter"]);
    registry
        .add(Section::Playback, "Timeline", timeline)
        .add(Section::Playback, "Timeline", scope);
}

/// Where to show a track: where it is playing from, its release, the
/// library, its folder in Files, or a playlist entry.
#[derive(Clone, Copy, PartialEq)]
pub enum Destination {
    Current(Option<library_core::store::PlaylistOccurrence>),
    Release,
    Library,
    Files,
    Playlist(library_core::store::PlaylistOccurrence),
}

pub enum PlayerEvent {
    Locate(Arc<library_core::library::Track>, DiscContext, Destination),
    ContinueDisc(audio_core::queue::Entry),
    /// Show the playing release's artwork in an Artwork panel following
    /// playback, or in the full-window view.
    ShowArtwork {
        full_window: bool,
    },
    /// Add the playing Track to Favorites, or remove it.
    ToggleFavorite(Arc<library_core::library::Track>),
    TrackChanged,
    Notice(String),
    PlaySelection,
    QueueChanged,
    OutputChanged,
    GainChanged,
    WaveChanged,
    WaveEvidence,
    /// The current program's personal marker snapshot was invalidated or published.
    MarkersChanged,
    /// Accepted cue writes or a cold cue activation started or settled.
    CueActivity,
    CueCreated(i64),
    ShowCuePoints,
    EditCuePoint(
        Box<(
            markers::MarkerContext,
            library_core::store::markers::ProjectedMarker,
        )>,
    ),
    /// Play state, position jumps or availability of Previous and Next.
    StateChanged,
    /// The timeline switched between the slider and the overview waveform.
    TimelineChanged,
}
impl EventEmitter<PlayerEvent> for Player {}

pub(crate) fn reveal_items(
    mut menu: PopupMenu,
    player: &Entity<Player>,
    track: &Arc<library_core::library::Track>,
    context: DiscContext,
    occurrence: Option<PlaylistOccurrence>,
) -> PopupMenu {
    let destinations = occurrence
        .map(|occurrence| (Destination::Playlist(occurrence), "Show in Playlist"))
        .into_iter()
        .chain([
            (Destination::Library, "Show in Library"),
            (Destination::Files, "Show in Files"),
        ]);
    for (destination, label) in destinations {
        let (player, track) = (player.clone(), track.clone());
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
            player.update(cx, |_, cx| {
                cx.emit(PlayerEvent::Locate(track.clone(), context, destination))
            });
        }));
    }
    menu
}

/// Ways to look at the playing release's artwork.
fn artwork_items(menu: PopupMenu, player: &Entity<Player>) -> PopupMenu {
    let show = |full_window: bool| {
        let player = player.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            player.update(cx, |_, cx| {
                cx.emit(PlayerEvent::ShowArtwork { full_window })
            });
        }
    };
    menu.item(PopupMenuItem::new("Show in Artwork Panel").on_click(show(false)))
        .item(PopupMenuItem::new("Show Artwork in Full Window").on_click(show(true)))
}

pub struct Player {
    queue_submission: u64,
    pub spectra: crate::instruments::spectrum_worker::Hub,
    pub can_start: bool,
    pub play_request: library_core::store::Ticket,
    transport: Rc<Transport>,
    /// The master output meter in the player's master section.
    output_meter: Entity<LevelMeter>,
    wave_strip: Entity<wave::WaveStrip>,
    pub(crate) markers: markers::Markers,
    pub status: Status,
    queue: Arc<Queue>,
    master: Entity<master::MasterFader>,
    camera: camera::Camera,
    scrub: Option<wave::StripSeek>,
    pending_seek: Option<wave::PendingSeek>,
    seek_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The pointer's place on the seek slider, as a fraction of it.
    seek_hover: Option<f32>,
    catalog: WeakEntity<crate::catalog::Catalog>,
    source_info: artwork::MediaInfo,
    cover_ticket: library_core::store::Ticket,
    cover_job: Option<Task<()>>,
    cover: Option<Arc<Image>>,
    cover_bytes: Option<Arc<Vec<u8>>>,
    pub full_program: bool,
    timeline: Timeline,
    /// The Waveform panels on screen, which draw the overview evidence too.
    waveform_panels: HashSet<EntityId>,
    preparer: ProgramPreparer,
    generation: u64,
    view_trace: Rc<diagnostics::ViewTrace>,
    pub(crate) program: Option<Arc<Program>>,
    segment: Option<usize>,
    shapes: Vec<Shape>,
    pub(crate) unavailable: Option<String>,
    waveform_scrub: Option<Arc<audio_core::scrub::Gesture>>,
    visible: bool,
    drawn_position: f64,
    /// Whether the player waveform moves its playhead by itself.
    cursor_retained: Rc<Cell<bool>>,
    /// The room the player was last given, which its composition follows.
    room: Rc<Cell<Size<Pixels>>>,
    /// Whether a Player panel in the workspace presents the player, rather
    /// than the window's foot.
    docked: bool,
    /// The reachable frames of the shown chapter, by what they depend on.
    #[expect(
        clippy::type_complexity,
        reason = "a cache keyed by every input the navigable range depends on"
    )]
    navigable: std::cell::RefCell<
        Option<(
            (usize, usize, bool, u64, Option<usize>),
            std::ops::Range<usize>,
        )>,
    >,
    /// Whether the playing Track is a Favorite. The workspace keeps it
    /// current from the catalog.
    pub favorite: bool,
    /// The playing or paused glyph every surface that owns playback draws.
    indicator: Entity<PlaybackIndicator>,
}
impl Player {
    pub fn new(
        volume: f32,
        full_program: bool,
        timeline: Timeline,
        transport: Rc<Transport>,
        motion: crate::waveform::motion::Motion,
        catalog: &Entity<crate::catalog::Catalog>,
        cx: &mut Context<Self>,
    ) -> Self {
        let host = cx
            .try_global::<crate::analysis::host::AnalysisHost>()
            .cloned();
        let output_meter = cx.new(|_| LevelMeter::new(transport.signal.clone()));
        let player = cx.entity();
        let master = cx.new(|cx| {
            master::MasterFader::new(player.downgrade(), output_meter.clone(), volume, cx)
        });
        let cursor_retained = Rc::new(Cell::new(false));
        let retained = cursor_retained.clone();
        let indicator = cx.new(|_| PlaybackIndicator::new(motion.clone()));
        let wave_strip = cx.new(|cx| wave::WaveStrip::new(player, motion, retained, cx));
        let events = transport.changed.clone();
        cx.spawn(async move |this, cx| {
            while events.recv().await.is_ok() {
                if this
                    .update(cx, |p, cx| {
                        p.sync(cx);
                        #[cfg(windows)]
                        if p.visible && p.playback() == Some(Playback::Playing) {
                            PlaybackIndicator::pulse(&p.indicator, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let (preparer, updates) = ProgramPreparer::new(host);
        let markers = markers::Markers::new(catalog, cx);
        cx.spawn(async move |this, cx| {
            while let Ok((generation, event)) = updates.recv().await {
                if this
                    .update(cx, |p, cx| p.wave_update(generation, event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            can_start: false,
            spectra: crate::instruments::spectrum_worker::Hub::new(transport.signal.pcm()),
            play_request: transport.sender().play_request,
            transport,
            output_meter,
            wave_strip,
            markers,
            status: Status::default(),
            queue: Arc::default(),
            master,
            camera: Default::default(),
            scrub: None,
            pending_seek: None,
            seek_bounds: Default::default(),
            seek_hover: None,
            catalog: catalog.downgrade(),
            source_info: Default::default(),
            cover_ticket: Default::default(),
            cover_job: None,
            cover: None,
            cover_bytes: None,
            full_program,
            timeline,
            waveform_panels: HashSet::new(),
            preparer,
            generation: 0,
            view_trace: Default::default(),
            program: None,
            queue_submission: 0,
            segment: None,
            shapes: vec![],
            unavailable: None,
            waveform_scrub: None,
            visible: true,
            drawn_position: 0.,
            cursor_retained,
            room: Default::default(),
            docked: false,
            navigable: Default::default(),
            favorite: false,
            indicator,
        }
    }
    /// Whether a Player panel presents the player. The window's foot shows
    /// it otherwise.
    pub(crate) fn docked(&self) -> bool {
        self.docked
    }

    /// The material the player sits on: the transport at the window's foot,
    /// the panel canvas when docked.
    pub(crate) fn surface(&self, m: &crate::ui::theme::Materials) -> Hsla {
        if self.docked { m.canvas } else { m.transport }
    }

    /// Moves the player's presentation between the window's foot and a
    /// Player panel. Playback, the queue and the output are untouched.
    pub(crate) fn set_docked(&mut self, docked: bool, cx: &mut Context<Self>) {
        if self.docked != docked {
            self.docked = docked;
            cx.notify();
        }
    }

    pub fn command(&mut self, c: Command, cx: &mut Context<Self>) {
        if matches!(c, Command::Toggle | Command::SetPlaying(true))
            && self.status.track.is_none()
            && self.queue.upcoming().is_empty()
        {
            cx.emit(PlayerEvent::PlaySelection);
        } else if let Some(label) = c.queue_edit_label() {
            let intent = crate::editing::begin(cx);
            if let Err(error) = self.submit_queue_edit(c, label, intent, None, cx) {
                cx.emit(PlayerEvent::Notice(error.to_string()));
            }
        } else if let Err(e) = self.transport.send(c, self.status.entry) {
            self.status.error = Some(e.to_string());
            cx.notify();
        }
    }
    pub(crate) fn resolved_command(
        &mut self,
        c: Command,
        intent: crate::editing::Intent,
        generation: Option<u64>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<bool> {
        if let Some(label) = c.queue_edit_label() {
            self.submit_queue_edit(c, label, intent, generation, cx)
        } else if let Some(generation) = generation {
            self.sender().play_if_current(c, generation)
        } else {
            self.sender().send(c)?;
            Ok(true)
        }
    }
    fn submit_queue_edit(
        &mut self,
        c: Command,
        label: &'static str,
        mut intent: crate::editing::Intent,
        generation: Option<u64>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<bool> {
        intent.submitted_after(&mut self.queue_submission);
        let (tx, rx) = async_channel::bounded(1);
        let sender = self.sender();
        let command = Command::EditQueue(Box::new(c), tx);
        if let Some(generation) = generation {
            if !sender.play_if_current(command, generation)? {
                return Ok(false);
            }
        } else {
            sender.send(command)?;
        }
        cx.spawn(async move |player, cx| {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("The queue writer stopped.")));
            intent.observe(&result);
            match result {
                Ok(Some(change)) => {
                    let change = Arc::new(change);
                    intent.commit(label, change.bytes, move |dir, window, cx, replay| {
                        let (tx, rx) = async_channel::bounded(1);
                        if let Err(e) = sender.send(Command::ReplayQueue(change.clone(), dir, tx)) {
                            crate::editing::notify(window, e.to_string(), cx);
                            return;
                        }
                        window
                            .spawn(cx, async move |cx| {
                                let result =
                                    rx.recv().await.map_err(anyhow::Error::from).and_then(|r| r);
                                let _ = cx.update(|w, cx| match result {
                                    Ok(()) => replay.complete(),
                                    Err(e) => crate::editing::notify(w, e.to_string(), cx),
                                });
                            })
                            .detach();
                    });
                }
                Ok(None) => {}
                Err(e) => {
                    let _ = player.update(cx, |_, cx| cx.emit(PlayerEvent::Notice(e.to_string())));
                }
            }
        })
        .detach();
        Ok(true)
    }
    /// The volume to remember: muting is temporary.
    pub fn saved_volume(&self, cx: &App) -> f32 {
        self.master.read(cx).saved_volume()
    }
    pub fn queue(&self) -> &Arc<Queue> {
        &self.queue
    }
    /// What a surface that owns playback shows, if the transport owns one.
    pub fn playback(&self) -> Option<Playback> {
        Playback::of(&self.status)
    }
    pub fn playback_glyph(&self) -> Div {
        PlaybackIndicator::glyph(&self.indicator, crate::playback::playback_indicator::SLOT)
    }
    pub(crate) fn playback_icon(&self) -> Div {
        PlaybackIndicator::glyph(
            &self.indicator,
            crate::playback::playback_indicator::ICON_SLOT,
        )
    }
    pub fn playing_entry(&self) -> Option<&audio_core::queue::Entry> {
        self.queue
            .current_entry()
            .filter(|e| Some(e.id) == self.status.entry)
    }
    /// A sender for control paths outside the window, such as media keys.
    pub fn sender(&self) -> audio_core::Commands {
        self.transport.sender()
    }
    /// Hidden windows suppress position-only redraws while playback continues.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        self.sync_evidence_demand();
        if !visible {
            self.scrub = None;
            self.pending_seek = None;
            self.wave_strip.update(cx, |strip, _| strip.clear());
            #[cfg(windows)]
            self.indicator.update(cx, |indicator, _| indicator.hide());
        }
        self.transport.set_quiet(!visible);
        self.sync_meter(cx);
        if visible {
            self.sync(cx);
            if self.program.is_none() {
                self.request_wave();
            }
            cx.notify();
        }
    }
    pub fn set_favorite(&mut self, favorite: bool, cx: &mut Context<Self>) {
        if self.favorite != favorite {
            self.favorite = favorite;
            cx.notify();
        }
    }
    pub fn timeline(&self) -> Timeline {
        self.timeline
    }
    /// Whether the timeline spans a recording's whole program when it has
    /// one. Applies now where it can, and to later recordings otherwise.
    pub fn prefer_full_program(&mut self, full: bool, cx: &mut Context<Self>) {
        if self.full_program == full {
            return;
        }
        let player = cx.weak_entity();
        crate::editing::record(cx, "Change Timeline Scope", move |dir, _, cx| {
            player.update(cx, |p, cx| {
                p.apply_full_program(*dir.values(&!full, &full).1, cx)
            })?;
            Ok(())
        });
        self.apply_full_program(full, cx);
    }
    fn apply_full_program(&mut self, full: bool, cx: &mut Context<Self>) {
        self.apply_perspective(full, cx);
        if self.full_program != full {
            self.full_program = full;
            cx.notify();
        }
        cx.emit(PlayerEvent::StateChanged);
    }
    pub(crate) fn overview_unprepared(&self) -> bool {
        self.segment
            .and_then(|i| self.shapes.get(i))
            .is_some_and(|shape| shape.unprepared)
    }

    pub(crate) fn presented_timeline(&self) -> Timeline {
        if self.overview_unprepared() {
            Timeline::Slider
        } else {
            self.timeline
        }
    }

    /// The player's height with its overview waveform `overview` tall. The
    /// controls follow the interface's density; the waveform does not.
    pub fn allocated_height(&self, overview: f32) -> f32 {
        let timeline = self.presented_timeline();
        let controls_and_divider = 1. + PlayerGeometry::new(timeline).controls;
        match timeline {
            Timeline::Slider => controls_and_divider,
            Timeline::Waveform => controls_and_divider + overview.max(OVERVIEW_MIN_HEIGHT),
        }
    }

    /// Shows the slider or the overview waveform. Playback, scope and any
    /// pending seek are unaffected; a drag in progress is let go.
    pub fn set_timeline(&mut self, timeline: Timeline, cx: &mut Context<Self>) {
        if self.timeline == timeline {
            return;
        }
        let before = self.timeline;
        let player = cx.weak_entity();
        crate::editing::record(cx, "Change Player Timeline", move |dir, _, cx| {
            let (_, to) = dir.values(&before, &timeline);
            player.update(cx, |p, cx| p.apply_timeline(*to, cx))?;
            Ok(())
        });
        self.apply_timeline(timeline, cx);
    }
    fn apply_timeline(&mut self, timeline: Timeline, cx: &mut Context<Self>) {
        self.timeline = timeline;
        self.scrub = None;
        if timeline == Timeline::Slider {
            self.wave_strip.update(cx, |strip, _| strip.clear());
            self.cursor_retained.set(false);
        }
        self.sync_evidence_demand();
        cx.emit(PlayerEvent::TimelineChanged);
        cx.notify();
    }
    /// Whether anything on screen draws the overview evidence: the player's
    /// own waveform or a Waveform panel. Until then only the program is
    /// resolved, for the scope, cue points and seeking.
    fn wants_evidence(&self) -> bool {
        self.visible && (self.timeline == Timeline::Waveform || !self.waveform_panels.is_empty())
    }
    fn sync_evidence_demand(&self) {
        self.preparer.set_evidence_wanted(self.wants_evidence());
    }

    /// A Waveform panel came on screen or left it.
    pub(crate) fn set_waveform_presented(&mut self, panel: EntityId, presented: bool) {
        if presented {
            self.waveform_panels.insert(panel);
        } else {
            self.waveform_panels.remove(&panel);
        }
        self.sync_evidence_demand();
    }

    /// The meter samples on the transport's visible updates; a hidden
    /// window or paused playback releases its subscription.
    fn sync_meter(&self, cx: &mut Context<Self>) {
        let active = self.visible && self.status.output_advancing;
        self.output_meter.update(cx, |m, cx| m.sample(active, cx));
    }
    pub fn now_playing(&self) -> Option<NowPlaying> {
        let t = self.status.track.as_deref()?;
        let info = (t.cue.is_none()).then_some(&self.source_info);
        Some(NowPlaying {
            title: info
                .and_then(|i| i.title.clone())
                .unwrap_or_else(|| t.title.clone()),
            artist: info
                .and_then(|i| i.artist.clone())
                .unwrap_or_else(|| t.artist.clone()),
            album: info
                .and_then(|i| i.album.clone())
                .unwrap_or_else(|| t.album.clone()),
            cover: self.cover_bytes.clone(),
        })
    }

    pub(crate) fn refresh_cover(&mut self, cx: &mut Context<Self>) {
        self.load_cover(self.status.track.clone(), cx);
    }

    fn load_cover(
        &mut self,
        track: Option<Arc<library_core::library::Track>>,
        cx: &mut Context<Self>,
    ) {
        let generation = self.cover_ticket.next();
        self.cover_job = None;
        self.cover = None;
        self.cover_bytes = None;
        let Some(track) = track else {
            return;
        };
        let ticket = self.cover_ticket.clone();
        self.cover_job = Some(cx.spawn(async move |this, cx| {
            let mut info = cx
                .background_spawn(async move {
                    artwork::for_track(&track, || ticket.is_current(generation)).await
                })
                .await;
            let _ = this.update(cx, |p, cx| {
                if p.cover_ticket.is_current(generation) {
                    let bytes = info.cover.take().map(Arc::new);
                    p.cover = bytes
                        .as_ref()
                        .map(|b| Arc::new(Image::from_bytes(ImageFormat::Png, b.to_vec())));
                    p.cover_bytes = bytes;
                    p.source_info = info;
                    cx.emit(PlayerEvent::TrackChanged);
                    cx.notify();
                }
            });
        }));
    }
    fn sync(&mut self, cx: &mut Context<Self>) {
        let (status, queue) = self.transport.state();
        let settled_seek = self
            .pending_seek
            .is_some_and(|seek| status.settled_preparation >= seek.ticket);
        if settled_seek {
            self.pending_seek = None;
        }
        let closed_scrub = self
            .waveform_scrub
            .as_ref()
            .is_some_and(|scrub| scrub.closed());
        if closed_scrub {
            self.waveform_scrub = None;
        }
        if status == self.status {
            if closed_scrub {
                cx.emit(PlayerEvent::WaveChanged);
            }
            return;
        }
        if status.scrub_error != self.status.scrub_error
            && let Some((_, message)) = &status.scrub_error
        {
            cx.emit(PlayerEvent::Notice(message.clone()));
        }
        if status.skipped != self.status.skipped
            && let Some((_, text)) = &status.skipped
        {
            cx.emit(PlayerEvent::Notice(text.clone()));
        }
        let old_context = self.playing_entry().map(|e| e.disc_context);
        let new_context = queue.current_entry().map(|e| e.disc_context);
        let context_changed = old_context != new_context
            && status.track.as_ref().is_some_and(|t| !t.has_disc_context());
        let queue_changed = status.queue_revision != self.status.queue_revision;
        let same_order = Arc::ptr_eq(&queue.entries, &self.queue.entries)
            && queue.shuffle == self.queue.shuffle
            && queue.repeat == self.queue.repeat;
        if queue_changed {
            self.queue = queue;
            cx.emit(PlayerEvent::QueueChanged);
        }
        let path = status.track.as_ref().map(|t| &t.source);
        fn sheet(track: &library_core::library::Track) -> Option<&std::path::Path> {
            track.cue.as_ref().map(|d| d.sheet.as_path())
        }
        let owner_changed = path != self.status.track.as_ref().map(|t| &t.source)
            || self.status.track.as_deref().and_then(sheet)
                != status.track.as_deref().and_then(sheet);
        if owner_changed
            || self.status.source_object != status.source_object
            || self.status.source_revision != status.source_revision
        {
            self.source_info = Default::default();
            self.load_cover(status.track.clone(), cx);
        }
        let track_changed = context_changed
            || self.status.track.as_deref() != status.track.as_deref()
            || self.status.entry != status.entry
            || self.status.source_revision != status.source_revision
            || self.status.source_object != status.source_object;
        let state_changed = self.status.playback_state() != status.playback_state()
            || self.status.output_advancing != status.output_advancing
            || self.status.next != status.next
            || self.status.previous != status.previous
            || (self.status.position - status.position).abs() > 1.5;
        let position_only = !track_changed && {
            let mut a = self.status.clone();
            a.position = status.position;
            if a.output.phase == status.output.phase {
                a.output = status.output.clone();
            }
            if a.scrub.map(|position| position.id) == status.scrub.map(|position| position.id) {
                a.scrub = status.scrub;
            }
            a == status
        };
        let _transition = track_changed.then(|| diagnostics::Timer::measure(|d| &d.transition_us));
        let identity_changed = self.status.playback_identity() != status.playback_identity();
        let wave_changed = closed_scrub
            || track_changed
            || queue_changed
            || identity_changed
            || self.status.scrub.map(|position| position.id)
                != status.scrub.map(|position| position.id)
            || self.status.playing != status.playing
            || self.status.output_advancing != status.output_advancing
            || (!status.playing && self.status.position != status.position);
        let shown = Playback::of(&status);
        let output_changed = self.status.output != status.output;
        let shown_changed = shown != self.playback();
        let previous_segment = self.segment;
        self.status = status;
        if output_changed {
            cx.emit(PlayerEvent::OutputChanged);
        }
        if shown_changed {
            self.indicator
                .update(cx, |indicator, cx| indicator.set(shown, cx));
        }
        if self.visible {
            self.sync_meter(cx);
        }
        if track_changed {
            self.segment = self
                .program
                .as_ref()
                .zip(self.status.track.as_ref())
                .and_then(|(p, t)| {
                    p.index(t).filter(|&i| {
                        !context_changed
                            && self
                                .status
                                .source_revision
                                .as_ref()
                                .is_none_or(|r| r == &p.segments[i].source.stamp)
                            && self
                                .status
                                .source_object
                                .is_none_or(|file| Some(file) == p.segments[i].source.object)
                    })
                });
            if let Some(i) = self.segment {
                // Metadata and queue binding can change on a verified seek. Only
                // a different displayed chapter changes Track camera coordinates.
                if !self.disc_view() && previous_segment != Some(i) {
                    self.rebase_camera();
                }
                self.preparer.focus(i);
                if let Some((program, track)) =
                    self.program.as_mut().zip(self.status.track.as_deref())
                    && library_core::timeline::Program::bind_queue_track(program, i, track)
                {
                    self.refresh_markers(cx);
                }
            } else {
                self.request_wave();
            }
            cx.emit(PlayerEvent::TrackChanged);
        }
        if identity_changed || track_changed || self.status.scrub.is_some() {
            self.reconcile_strip_seek(previous_segment, same_order, settled_seek);
        }
        if state_changed {
            cx.emit(PlayerEvent::StateChanged);
        }
        if wave_changed {
            cx.emit(PlayerEvent::WaveChanged);
        }
        // Redraw for position alone only when the clock turns over. The
        // player waveform moves its own playhead at the display's rate; only
        // where it cannot does position redraw whenever the playhead moves on
        // screen.
        let (shown_position, shown_duration) = self.wave_time();
        let redraw = !position_only || shown_position.floor() != self.drawn_position.floor() || {
            let width = f64::from(f32::from(self.seek_bounds.get().size.width)).max(1.);
            let moved = (shown_position - self.drawn_position).abs();
            !self.cursor_retained.get() && moved * width / shown_duration.max(1.) >= 0.75
        };
        if redraw && (self.visible || !position_only) {
            self.drawn_position = shown_position;
            cx.notify();
        }
    }
    fn key(
        &self,
        id: &'static str,
        glyph: &'static str,
        label: &'static str,
        enabled: bool,
        cmd: fn() -> Command,
        cx: &mut Context<Self>,
    ) -> Button {
        let m = materials(cx);
        let size = crate::ui::theme::metrics().icon_button;
        Button::new(id)
            .key_context("PanelIconButton")
            .ghost()
            .w(px(size))
            .h(px(size))
            .rounded_full()
            .icon(Icon::default().path(glyph).size(px(18.)).text_color(m.text))
            .accessibility_label(label)
            .tooltip(label)
            .disabled(!enabled)
            .on_click(cx.listener(move |p, _, _, cx| p.command(cmd(), cx)))
    }
    fn mode(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        on: bool,
        cmd: Command,
        cx: &mut Context<Self>,
    ) -> Button {
        let m = materials(cx);
        let cmd = Rc::new(Cell::new(Some(cmd)));
        let size = crate::ui::theme::metrics().icon_button - 2.;
        Button::new(id)
            .key_context("PanelIconButton")
            .ghost()
            .w(px(size))
            .h(px(size))
            .rounded_full()
            .icon(Icon::new(icon).size(px(15.)).text_color(if on {
                m.accent
            } else {
                m.text_faint
            }))
            .accessibility_label(label)
            .toggled(on)
            .tooltip(label)
            .on_click(cx.listener(move |p, _, _, cx| {
                if let Some(c) = cmd.take() {
                    p.command(c, cx)
                }
            }))
    }
}

/// What the stacked player arranges in its column.
struct StackParts<'a> {
    art: Option<f32>,
    column: f32,
    identity: Div,
    shuffle: Option<Button>,
    repeat: Option<Button>,
    play: Button,
    lane: AnyElement,
    elapsed: Stateful<Div>,
    duration: Stateful<Div>,
    scope: Button,
    surface: Hsla,
    geometry: &'a PlayerGeometry,
}

impl Player {
    /// The player in one column: the artwork, the Track, the timeline with
    /// the transport it belongs to, and the master output. Every row shares
    /// the column's edges; the groups are parted more widely than their
    /// members.
    fn stack(&self, parts: StackParts, cx: &mut Context<Self>) -> Stateful<Div> {
        let StackParts {
            art,
            column,
            identity,
            shuffle,
            repeat,
            play,
            lane,
            elapsed,
            duration,
            scope,
            surface,
            geometry,
        } = parts;
        let s = &self.status;
        // The rail, then the clocks at its ends with the scope between.
        // The rail's target reaches past the drawn rail into the gaps around
        // it, so the gaps read from what is drawn.
        let slack = if geometry.wave {
            0.
        } else {
            composition::RAIL_SLACK
        };
        let timeline = v_flex()
            .w_full()
            .child(
                h_flex()
                    .w_full()
                    .h(px(if geometry.wave {
                        composition::STACK_WAVE
                    } else {
                        slider::HIT
                    }))
                    .my(px(-slack))
                    .items_center()
                    .child(lane),
            )
            .child(
                h_flex()
                    .w_full()
                    .h(px(geometry.clock_line))
                    .items_center()
                    .justify_between()
                    .child(elapsed.text_left())
                    .child(scope)
                    .child(duration),
            );
        // Shuffle and repeat keep to the column's edges; the keys gather
        // around Play.
        let transport = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(shuffle.map_or_else(|| div().into_any_element(), IntoElement::into_any_element))
            .child(
                h_flex()
                    .gap(px(12.))
                    .items_center()
                    .child(self.key(
                        "previous",
                        crate::ui::assets::SKIP_BACK_FILL,
                        "Previous",
                        s.previous,
                        || Command::Step(-1),
                        cx,
                    ))
                    .child(play)
                    .child(self.key(
                        "next",
                        crate::ui::assets::SKIP_FORWARD_FILL,
                        "Next",
                        s.next,
                        || Command::Step(1),
                        cx,
                    )),
            )
            .child(repeat.map_or_else(|| div().into_any_element(), IntoElement::into_any_element));
        let body = v_flex()
            .w(px(column))
            .flex_shrink_0()
            .items_center()
            .when_some(art, |body, size| {
                body.child(self.artwork(size, cx))
                    .child(div().h(px(composition::STACK_ART_GAP)))
            })
            .child(
                div()
                    .w_full()
                    .when(art.is_some(), |d| {
                        d.h(px(Composition::lead_text_height(geometry)))
                    })
                    .child(identity),
            )
            .child(div().h(px(composition::STACK_GROUP_GAP)))
            .child(timeline)
            .child(div().h(px(composition::STACK_CLOSE_GAP)))
            .child(transport)
            .child(div().h(px(composition::STACK_GROUP_GAP)))
            .child(
                div()
                    .w_full()
                    .h(px(composition::MASTER_ROW))
                    .child(self.master.clone()),
            );
        v_flex()
            .id("player")
            .relative()
            .size_full()
            .bg(surface)
            .p(px(EDGE))
            .items_center()
            .justify_center()
            .child(body)
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = diagnostics::Timer::measure(|d| &d.ui_us);
        diagnostics::stage(diagnostics::begin_stage(), "player_render", 0, 0);
        let m = *materials(cx);
        let slider = self.presented_timeline() == Timeline::Slider;
        if slider {
            // No strip draws a playhead of its own, so position redraws the
            // slider.
            self.cursor_retained.set(false);
        }
        let geometry = PlayerGeometry::new(self.presented_timeline());
        // The room measured in the last frame; before that, a bar as wide as
        // the window.
        let room = self.room.get();
        let cover = self.cover.is_some();
        let composition = if room.width > px(0.) {
            Composition::for_room(
                f32::from(room.width),
                f32::from(room.height),
                &geometry,
                cover,
            )
        } else {
            Composition::for_room(
                f32::from(window.viewport_size().width),
                geometry.controls,
                &geometry,
                cover,
            )
        };
        let compact = composition.compact();
        let modes = composition.modes();
        let stack = match composition {
            Composition::Stack { art, column } => Some((art, column)),
            Composition::Bar { .. } => None,
        };
        let (balanced, bar_art) = match composition {
            Composition::Bar { balanced, art, .. } => (balanced, art),
            Composition::Stack { .. } => (true, geometry.artwork),
        };
        let surface = self.surface(&m);
        let measure = {
            let room = self.room.clone();
            let player = cx.entity_id();
            canvas(
                move |bounds, _, cx| {
                    if room.get() != bounds.size {
                        room.set(bounds.size);
                        cx.defer(move |cx| cx.notify(player));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        };
        let s = &self.status;
        let active = s.track.is_some();
        let (position, duration) = self.wave_time();
        // While the timeline is held or a seek settles, the clock and the
        // slider show where playback is going.
        let shown = match self.scrub_fraction() {
            Some(fraction) => fraction,
            None if duration > 0. => (position / duration).clamp(0., 1.),
            None => 0.,
        };
        let elapsed = if self.scrub_fraction().is_some() {
            shown * duration
        } else {
            position
        };

        let identity = self.identity(
            &geometry,
            match stack {
                None => IdentityLayout::Bar {
                    compact,
                    tall: bar_art >= 2. * geometry.artwork - 12.,
                },
                Some((Some(_), _)) => IdentityLayout::Lead,
                Some((None, _)) => IdentityLayout::Inline,
            },
            bar_art,
            window,
            cx,
        );
        let play_will_pause = s.scrub.map_or(s.playing, |scrub| scrub.was_playing);
        let enabled = active || self.can_start;
        // One light disc with a dark glyph: the transport's only filled
        // control, monochrome like the rest of the window.
        let play_size = geometry.play;
        let play = Button::new("play-pause")
            .custom(
                ButtonCustomVariant::new(cx)
                    .color(m.text)
                    .foreground(self.surface(&m))
                    .hover(m.text.opacity(0.88))
                    .active(m.text.opacity(0.72)),
            )
            .key_context("PanelIconButton")
            .size(px(play_size))
            .p_0()
            .rounded_full()
            .bg(m.text)
            .icon(
                Icon::default()
                    .path(if play_will_pause {
                        crate::ui::assets::PLAYBACK_PAUSE
                    } else {
                        crate::ui::assets::PLAY_FILL
                    })
                    .size(px((play_size * 0.42).round()))
                    .text_color(self.surface(&m))
                    .when(!play_will_pause, |icon| icon.ml(px(2.))),
            )
            .accessibility_label(if play_will_pause { "Pause" } else { "Play" })
            .tooltip_with_action(
                if play_will_pause { "Pause" } else { "Play" },
                &PlayPause,
                Some("Dekzer"),
            )
            .tooltip_placement(gpui_kit::base::Placement::Top)
            .disabled(!enabled)
            .when(!enabled, |b| b.opacity(0.4))
            .on_click(cx.listener(|p, _, _, cx| p.command(Command::Toggle, cx)));

        // Shuffle and repeat stand a little apart at either end. A narrow
        // bar leaves them to the menus and keys.
        let shuffle = modes.then(|| {
            self.mode(
                "shuffle",
                IconName::Shuffle,
                if s.shuffle {
                    "Shuffle on"
                } else {
                    "Shuffle off"
                },
                s.shuffle,
                Command::Shuffle(!s.shuffle),
                cx,
            )
        });
        let repeat = modes.then(|| {
            self.mode(
                "repeat",
                if s.repeat == Repeat::One {
                    IconName::Repeat1
                } else {
                    IconName::Repeat
                },
                match s.repeat {
                    Repeat::Off => "Repeat off",
                    Repeat::All => "Repeat all",
                    Repeat::One => "Repeat one",
                },
                s.repeat != Repeat::Off,
                Command::Repeat(s.repeat.cycle()),
                cx,
            )
        });
        // Measure the longest clock in this scope with the same tabular face as
        // the labels. Both clocks retain that width as seconds roll over.
        let clock_size = px(crate::ui::theme::size::text_small());
        let mut style = window.text_style();
        style.font_features = crate::ui::theme::tabular_figures();
        let sample = clock(duration.max(elapsed).max(600.));
        let run = style.to_run(sample.len());
        let clock_width = window
            .text_system()
            .layout_line(sample, clock_size, &[run], None)
            .width
            .ceil()
            + px(2.);
        let time = |t: f64, id: &'static str, label: &'static str| {
            let time = clock(t);
            div()
                .id(id)
                .role(Role::Label)
                .aria_label(label)
                .aria_value(format!("{label} {time}"))
                .flex_shrink_0()
                .w(clock_width)
                .whitespace_nowrap()
                .when(!active, |d| d.invisible())
                .text_size(clock_size)
                .line_height(px(geometry.clock_line))
                .font_features(crate::ui::theme::tabular_figures())
                .text_color(m.text_faint)
                .child(time)
        };

        // Balanced, the sides share the room equally and the deck is
        // centered; otherwise the master output keeps its own width and the
        // Track takes the rest.
        let master = h_flex()
            .map(|row| {
                if balanced {
                    row.flex_1().flex_basis(px(0.))
                } else {
                    row.flex_none().w(px(156.))
                }
            })
            .min_w_0()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .when(
                !slider && !compact && self.camera.view.span < 1. && !self.camera.following,
                |row| {
                    row.child(
                        Button::new("follow-overview")
                            .ghost()
                            .xsmall()
                            .icon(IconName::LocateFixed)
                            .key_context("PanelIconButton")
                            .accessibility_label("Follow playback in overview")
                            .tooltip("Recenter the overview on playback")
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.camera.following = true;
                                cx.notify();
                            })),
                    )
                },
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .max_w(px(if compact { 156. } else { 216. }))
                    .child(self.master.clone()),
            );
        let scope = self.scope_toggle(geometry.scope, &m, cx);
        if let Some((art, column)) = stack {
            return self
                .stack(
                    StackParts {
                        art,
                        column,
                        identity,
                        shuffle,
                        repeat,
                        play,
                        lane: if slider {
                            self.seek_slider(shown, &geometry, window, cx)
                                .into_any_element()
                        } else {
                            div()
                                .w_full()
                                .h(px(composition::STACK_WAVE))
                                .flex()
                                .child(self.wave_strip.clone())
                                .into_any_element()
                        },
                        elapsed: time(elapsed, "elapsed-time", "Elapsed").text_color(m.text_muted),
                        duration: time(duration, "total-time", "Duration").text_right(),
                        scope,
                        surface,
                        geometry: &geometry,
                    },
                    cx,
                )
                .child(measure)
                .into_any_element();
        }
        let spacer = px(if compact { 2. } else { 8. });
        // One control group: the inner keys sit close to the play button.
        let transport = h_flex()
            .flex_shrink_0()
            .gap(px(2.))
            .items_center()
            .when_some(shuffle, |t, shuffle| {
                t.child(shuffle).child(div().w(spacer))
            })
            .child(self.key(
                "previous",
                crate::ui::assets::SKIP_BACK_FILL,
                "Previous",
                s.previous,
                || Command::Step(-1),
                cx,
            ))
            .child(div().px(spacer).child(play))
            .child(self.key(
                "next",
                crate::ui::assets::SKIP_FORWARD_FILL,
                "Next",
                s.next,
                || Command::Step(1),
                cx,
            ))
            .when_some(repeat, |t, repeat| t.child(div().w(spacer)).child(repeat));

        // The deck: the transport, with the timeline beneath it as a slider
        // or, when the overview waveform runs beneath the whole player,
        // framed by the elapsed time and the length.
        let deck = if slider {
            v_flex()
                .pt(px(geometry.play_clearance))
                .pb(px(geometry.bottom_inset + geometry.rail_row_slack()))
                .flex_shrink_0()
                // Unbalanced, the deck yields width to the Track's title.
                .w(relative(if balanced { 0.4 } else { 0.32 }))
                .min_w(px(composition.deck_floor()))
                .max_w(px(600.))
                .gap(px(TRANSPORT_ROW_GAP))
                .items_center()
                .child(transport)
                .child(
                    // The scope's room is mirrored ahead of the elapsed time,
                    // so the rail is centered beneath Play.
                    h_flex()
                        .w_full()
                        .h(px(geometry.rail_row()))
                        .gap(px(8.))
                        .items_center()
                        .child(div().w(px(geometry.scope)).flex_shrink_0())
                        .child(
                            time(elapsed, "elapsed-time", "Elapsed")
                                .text_right()
                                .text_color(m.text_muted),
                        )
                        .child(self.seek_slider(shown, &geometry, window, cx))
                        .child(time(duration, "total-time", "Duration"))
                        .child(scope),
                )
                .into_any_element()
        } else {
            h_flex()
                .flex_shrink_0()
                .gap(px(if compact { 4. } else { 8. }))
                .items_center()
                .child(div().w(px(geometry.scope)))
                .child(
                    time(elapsed, "elapsed-time", "Elapsed")
                        .text_right()
                        .text_color(m.text_muted),
                )
                .child(transport)
                .child(time(duration, "total-time", "Duration"))
                .child(scope)
                .into_any_element()
        };
        let controls = h_flex()
            .w_full()
            .h(px(geometry
                .controls
                .max(bar_art + 2. * geometry.bottom_inset)))
            .flex_shrink_0()
            .px(px(EDGE))
            .gap(px(if compact { 6. } else { 16. }))
            .items_center()
            .child(identity)
            .child(deck)
            .child(master);
        if slider {
            return v_flex()
                .id("player")
                .relative()
                .size_full()
                .bg(surface)
                .justify_center()
                .child(controls)
                .child(measure)
                .into_any_element();
        }
        let strip = self.wave_strip.clone();
        let seek = div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(if window.is_a11y_active() {
                strip.into_any_element()
            } else {
                strip
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element()
            });
        // The waveform runs the full client width and takes the height the
        // player is given, anchoring the window's lower edge.
        let lane = div()
            .id("timeline-lane")
            .w_full()
            .flex_1()
            .min_h(px(OVERVIEW_MIN_HEIGHT))
            .flex()
            .bg(surface)
            .child(seek);
        v_flex()
            .id("player")
            .relative()
            .size_full()
            .bg(surface)
            .child(controls)
            .child(lane)
            .child(measure)
            .into_any_element()
    }
}
