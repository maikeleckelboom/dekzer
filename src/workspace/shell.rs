//! The window owns the dock, the panel picker and the persistent player.
//! The shell addresses the browser most recently activated in the dock.
//!
//! Every view in the dock is a [`Panel`]: an instance of a
//! [`PanelKind`]. The workspace creates, places, closes, reopens, saves and
//! restores instances through their kind's specification, and coordinates the
//! one thing that spans them, the active Music Browser.
//! The window keeps one player bar below the workspace. Rearranging
//! panels leaves the player and its playback session in place.
mod background;
mod chrome;
mod docks;
#[cfg(all(test, windows))]
mod media_tests;
mod output;
mod recovery;
mod search;
mod settings;
mod skin;

use crate::{
    artwork::identity::{Identities, IdentityEvent},
    browse::browser::{Browser, Reveal},
    browse::location::FocusLocation,
    browse::router::{Destination, Router, RouterEvent, Template},
    browse::table::Layouts,
    browse::table::{
        ActivateTrackLike, AddMusicFolder, ClearRating, OpenTrackArtist, RateFive, RateFour,
        RateOne, RateThree, RateTwo, RemoveFromPlaylist, ToggleLike,
    },
    catalog::{Catalog, CatalogEvent, Targets},
    platform::system::{System, SystemEvent},
    playback::player::{PlayPause, TogglePlaybackScope},
    playback::player::{Player, PlayerEvent},
    ui::theme::materials,
    workspace::panels::{
        self, Content, InstanceId, Instances, Panel, PanelKind, PanelRecord, PanelRequest,
        Services,
        browser::{BrowserPane, BrowserState},
        files::{Files, FilesChanged},
    },
    workspace::snapshot::{self, ClosedPanel, WindowPrefs, WorkspaceSnapshot, WorkspaceState},
};
use audio_core::{Command, OutputPolicy, Transport};
use gpui_kit::assets::IconName;
use gpui_kit::{
    component::{
        button::*,
        dock::*,
        menu::{DropdownMenu, PopupMenu, PopupMenuItem},
        scroll::{Scrollbar, ScrollbarMode},
        *,
    },
    prelude::*,
    *,
};
use library_core::store::Scope;
use skin::{Skin, SkinState, panel_of};
use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

gpui_kit::actions!(
    dekzer,
    [
        UndoEdit,
        RedoEdit,
        OpenFolder,
        FindTrack,
        SearchLibrary,
        ToggleLeftDock,
        ToggleRightDock,
        PlaySelected,
        OpenDirectory,
        GoBack,
        GoForward,
        GoUp,
        PreviousDestination,
        NextDestination,
        PreviousRelease,
        NextRelease,
        Refresh,
        NextTrack,
        PreviousTrack,
        ShowQueue,
        HideToTray,
        Quit,
        ExtendUp,
        ExtendDown,
        MovePlaylistUp,
        MovePlaylistDown,
        NewPlaylist,
        NewBrowserTab,
        CloseTab,
        SplitRight,
        SplitDown,
        OpenSettings
    ]
);

pub fn bind_keys(cx: &mut App) {
    crate::workspace::panels::cue_points::bind_keys(cx);
    output::bind_keys(cx);
    settings::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new("ctrl-z", UndoEdit, Some("Dekzer && !Input")),
        KeyBinding::new("ctrl-shift-z", RedoEdit, Some("Dekzer && !Input")),
        KeyBinding::new("ctrl-y", RedoEdit, Some("Dekzer && !Input")),
        KeyBinding::new("ctrl-,", OpenSettings, Some("Dekzer")),
        KeyBinding::new("alt-w", TogglePlaybackScope, Some("Dekzer && !Input")),
        KeyBinding::new("ctrl-o", OpenFolder, Some("Dekzer")),
        KeyBinding::new("ctrl-alt-left", ToggleLeftDock, Some("Dekzer")),
        KeyBinding::new("ctrl-alt-right", ToggleRightDock, Some("Dekzer")),
        KeyBinding::new("alt-q", ShowQueue, Some("Dekzer")),
        KeyBinding::new("ctrl-k", SearchLibrary, Some("Dekzer")),
        KeyBinding::new("ctrl-f", FindTrack, Some("Dekzer")),
        KeyBinding::new("ctrl-l", FocusLocation, Some("Dekzer")),
        KeyBinding::new("alt-d", FocusLocation, Some("Dekzer")),
        KeyBinding::new("f4", FocusLocation, Some("Dekzer")),
        KeyBinding::new("ctrl-t", NewBrowserTab, Some("Dekzer")),
        KeyBinding::new("ctrl-w", CloseTab, Some("Dekzer")),
        // Splitting is a drag toward a panel's edge; these keep it reachable
        // from the keyboard for the panel that has focus.
        KeyBinding::new("ctrl-\\", SplitRight, Some("Dekzer")),
        KeyBinding::new("ctrl-shift-\\", SplitDown, Some("Dekzer")),
        KeyBinding::new(
            "space",
            PlayPause,
            Some("Dekzer && !Input && !NavigationRow && !TransportControl && !PanelIconButton && !CuePointControl && !SettingsDestination"),
        ),
        KeyBinding::new("enter", PlaySelected, Some("DataTable && !PanelIconButton")),
        KeyBinding::new("enter", OpenTrackArtist, Some("TrackArtist")),
        KeyBinding::new("space", OpenTrackArtist, Some("TrackArtist")),
        KeyBinding::new("enter", ActivateTrackLike, Some("TrackLike")),
        KeyBinding::new("space", ActivateTrackLike, Some("TrackLike")),
        KeyBinding::new("enter", OpenDirectory, Some("Tree")),
        // The last binding of an action is the one menus show.
        KeyBinding::new("backspace", GoBack, Some("Dekzer && !Input && !SettingsDestination")),
        KeyBinding::new("alt-left", GoBack, Some("Dekzer")),
        KeyBinding::new("alt-right", GoForward, Some("Dekzer")),
        KeyBinding::new("alt-up", GoUp, Some("Dekzer && !Queue")),
        KeyBinding::new(
            "alt-pageup",
            PreviousDestination,
            Some("Dekzer && !Input && !Queue"),
        ),
        KeyBinding::new(
            "alt-pagedown",
            NextDestination,
            Some("Dekzer && !Input && !Queue"),
        ),
        KeyBinding::new(
            "alt-shift-pageup",
            PreviousRelease,
            Some("Dekzer && !Input && !Queue"),
        ),
        KeyBinding::new(
            "alt-shift-pagedown",
            NextRelease,
            Some("Dekzer && !Input && !Queue"),
        ),
        KeyBinding::new("f5", Refresh, Some("Dekzer")),
        KeyBinding::new("ctrl-right", NextTrack, Some("Dekzer && !Input")),
        KeyBinding::new("ctrl-left", PreviousTrack, Some("Dekzer && !Input")),
        KeyBinding::new("ctrl-q", Quit, Some("Dekzer")),
        KeyBinding::new("alt-l", ToggleLike, Some("Dekzer && !Input")),
        KeyBinding::new("alt-1", RateOne, Some("Dekzer && !Input")),
        KeyBinding::new("alt-2", RateTwo, Some("Dekzer && !Input")),
        KeyBinding::new("alt-3", RateThree, Some("Dekzer && !Input")),
        KeyBinding::new("alt-4", RateFour, Some("Dekzer && !Input")),
        KeyBinding::new("alt-5", RateFive, Some("Dekzer && !Input")),
        KeyBinding::new("alt-0", ClearRating, Some("Dekzer && !Input")),
        KeyBinding::new(
            "delete",
            RemoveFromPlaylist,
            Some("MusicTracks > DataTable"),
        ),
        KeyBinding::new("shift-up", ExtendUp, Some("MusicTracks > DataTable")),
        KeyBinding::new("shift-down", ExtendDown, Some("MusicTracks > DataTable")),
        KeyBinding::new(
            "ctrl-shift-up",
            MovePlaylistUp,
            Some("MusicTracks > DataTable"),
        ),
        KeyBinding::new(
            "ctrl-shift-down",
            MovePlaylistDown,
            Some("MusicTracks > DataTable"),
        ),
        KeyBinding::new("ctrl-n", NewPlaylist, Some("Dekzer")),
    ]);
}

/// Layouts written with another version are replaced by the default layout;
/// the rest of the workspace snapshot is kept.
const LAYOUT_VERSION: usize = 4;
/// The height of the player's overview waveform, which the listener can
/// change. The player adds its controls; with the seek slider it is as tall
/// as its controls alone.
const OVERVIEW_HEIGHT: f32 = 76.;
const OVERVIEW_MIN: f32 = crate::playback::player::OVERVIEW_MIN_HEIGHT;
const OVERVIEW_MAX: f32 = 176.;
const LEADING_WIDTH: f32 = 232.;
const TRAILING_WIDTH: f32 = 300.;

/// A live panel instance and the subscription that carries its requests here.
struct Tracked {
    panel: Entity<Panel>,
    _events: Subscription,
}

/// Where a new panel instance goes.
enum Place {
    Pane(NodeId, Option<usize>),
    Beside(NodeId, gpui_kit::base::Placement, Option<Pixels>),
    /// The first tab group of a region, creating one if needed.
    Region(DockPlacement),
}

type Preferences = std::collections::BTreeMap<String, serde_json::Value>;

/// A new instance without settings of its own starts from what the listener
/// last chose for its type. Restored and reopened instances keep their own.
fn seed(record: &mut PanelRecord, preference: Option<&serde_json::Value>) {
    if record.state.is_null()
        && let Some(preference) = preference
    {
        record.state = preference.clone();
    }
}

/// A saved layout this build lays out, or `None` for one written with another
/// version, which the default layout replaces.
fn current_layout(layout: Option<DockAreaState>) -> Option<DockAreaState> {
    layout.filter(|layout| layout.version == Some(LAYOUT_VERSION))
}

/// The player's top edge being dragged.
#[derive(Clone)]
struct PlayerResize;
impl Render for PlayerResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub struct Shell {
    transport: Rc<Transport>,
    output_policy: OutputPolicy,
    services: Services,
    dock: Entity<DockArea>,
    dock_scroll: ScrollHandle,
    skin: Rc<SkinState>,
    panels: HashMap<PanelId, Tracked>,
    closed_live: HashMap<InstanceId, WeakEntity<Panel>>,
    /// The player's edge under the pointer: where it was pressed, and the
    /// overview's height then.
    player_resize: Option<(Pixels, f32)>,
    drag_checkpoint: Option<(PanelId, NodeId, usize, recovery::Checkpoint)>,
    /// Recent closed instances, with their former group companions.
    closed: Arc<Vec<ClosedPanel>>,
    /// What new instances of each type start with, by type key. Shared with
    /// the layout's panel builders.
    preferences: Rc<RefCell<Preferences>>,
    search: Entity<search::LibrarySearch>,
    /// Work the application does on its own, for the corner indicator.
    background: Entity<background::Background>,
    /// The Activity panel is on screen, so the corner leaves work to it.
    activity_shown: std::cell::Cell<bool>,
    /// The Library search field is open over the top row.
    search_open: bool,
    search_visible: bool,
    /// Which docks held panels at the last layout change, so a dock closes
    /// when its last panel leaves but stays open when shown empty.
    docks_populated: [bool; 2],
    dock_covered: bool,
    /// Settings, while it is the destination in the workspace's place.
    settings: Option<Entity<settings::SettingsView>>,
    /// Where focus was when Settings opened, to return it there.
    settings_return: Option<FocusHandle>,
    overview_height: f32,
    playing_artwork: Option<(Entity<crate::artwork::viewer::ArtworkViewer>, Subscription)>,
    workspace_file: Option<Arc<snapshot::WorkspaceFile>>,
    save_revision: u64,
    quitting: bool,
    show_save_status: bool,
    listening: Option<library_core::listening::Writer>,
    save_dirty: bool,
    window: AnyWindowHandle,
    prefs: WindowPrefs,
    system: Option<System>,
    hwnd: isize,
    window_visible: bool,
    hidden_to_tray: bool,
    save_pending: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

fn native_handle(window: &Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// The Music Browser a pane shows, if it is one.
fn browser_of(panel: &Entity<Panel>, cx: &App) -> Option<Entity<Browser>> {
    match panel.read(cx).content.as_ref() {
        Content::Browser(panel) => Some(panel.browser.clone()),
        _ => None,
    }
}

impl Shell {
    pub fn new(arg: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (file, mut saved, workspace_notice) = match snapshot::location() {
            Some(path) => {
                let (file, saved, notice) = snapshot::WorkspaceFile::open(path);
                (Some(Arc::new(file)), saved, notice)
            }
            None => (
                None,
                WorkspaceSnapshot::default(),
                Some("Workspace storage is unavailable.".into()),
            ),
        };
        crate::ui::theme::apply_requested(saved.appearance, cx);
        crate::ui::theme::sync_window(window, cx);
        cx.observe_window_appearance(window, |_, _, cx| {
            crate::ui::theme::apply_requested(crate::ui::theme::requested(cx), cx);
        })
        .detach();
        let volume = saved.volume.clamp(0., 1.);
        let catalog = cx.new(Catalog::new);
        let listening = crate::platform::profile::library_database().map(|path| {
            let (writer, updates) = library_core::listening::Writer::spawn(path);
            catalog.update(cx, |c, cx| c.watch_listening(updates, cx));
            writer
        });
        let wave_motion = crate::waveform::motion::Motion::default();
        let transport = Rc::new(Transport::with_output(
            volume,
            listening.clone(),
            cx.try_global::<crate::analysis::host::AnalysisHost>()
                .map(crate::analysis::host::AnalysisHost::pressure),
            saved.output.clone(),
        ));
        let player = cx.new(|cx| {
            Player::new(
                volume,
                saved.show_full_program,
                saved.timeline,
                transport.clone(),
                wave_motion.clone(),
                &catalog,
                cx,
            )
        });
        let layouts = saved
            .table_layouts
            .take()
            .map(Layouts::validate)
            .unwrap_or_default();
        let router = cx.new(|_| {
            Router::new(Template {
                layouts,
                prefs: saved.collection.clone(),
            })
        });
        let files =
            cx.new(|cx| Files::new(saved.places.take(), std::mem::take(&mut saved.expanded), cx));
        let identities = Identities::install(catalog.clone(), cx);
        let services = Services {
            player: player.clone(),
            wave_motion,
            catalog: catalog.clone(),
            files: files.clone(),
            router: router.clone(),
        };
        let preferences = Rc::new(RefCell::new(std::mem::take(
            &mut saved.workspace.preferences,
        )));
        // Every kind can be rebuilt from a saved layout by its key.
        for kind in PanelKind::ALL {
            let services = services.clone();
            let preferences = preferences.clone();
            register_panel(cx, kind.key(), move |context, window, cx| {
                let mut record = PanelRecord::read(context.info());
                seed(&mut record, preferences.borrow().get(kind.key()));
                let id = record.id.unwrap_or_else(|| InstanceId::fresh(|_| false));
                let panel = cx.new(|cx| Panel::new(kind, id, &record, &services, window, cx));
                Arc::new(panel)
            });
        }
        let skin = SkinState::new(cx.weak_entity());
        let dock = {
            let skin = skin.clone();
            cx.new(|cx| {
                let inner = DockSkin::new(cx);
                DockArea::new("listening", Some(LAYOUT_VERSION), window, cx)
                    .with_renderer(Rc::new(Skin::new(inner, skin)))
            })
        };
        let (events_tx, events_rx) = async_channel::unbounded();
        let system = if audio_core::silent_qualification() {
            // The private measurement window must not register for the owner's media keys.
            None
        } else {
            System::new(events_tx, transport.sender())
        };
        let subscriptions = vec![
            cx.subscribe_in(&dock, window, |s: &mut Self, _, e, w, cx| match e {
                DockEvent::LayoutChanged => s.layout_changed(w, cx),
                // A sidebar folded away or returned with the window's width.
                DockEvent::Presented { focus_hidden } => {
                    s.sync_panel_display(cx);
                    // Keyboard focus follows the listener's work out of a
                    // sidebar folding away, as it does when one is hidden.
                    if *focus_hidden && let Some(b) = s.browser(cx) {
                        b.read(cx).list_focus(cx).focus(w, cx);
                    }
                }
                _ => {}
            }),
            cx.subscribe(
                &dock,
                |s: &mut Self, _, e: &gpui_kit::base::dock::DockResize, cx| s.record_resize(e, cx),
            ),
            cx.subscribe(&files, |s: &mut Self, _, _: &FilesChanged, cx| {
                s.schedule_save(cx)
            }),
            cx.subscribe_in(&identities, window, |_: &mut Self, _, e, w, cx| match e {
                IdentityEvent::Notice(text) => crate::editing::notify(w, text.clone(), cx),
            }),
            cx.observe(&router, |s: &mut Self, _, cx| {
                s.schedule_save(cx);
                cx.notify();
            }),
            cx.subscribe_in(&router, window, |s: &mut Self, _, e, w, cx| match e {
                RouterEvent::Open(destination) => {
                    s.open_browser(Some(destination.clone()), None, None, w, cx);
                }
                RouterEvent::Beside(destination) => {
                    let place = s
                        .active_browser_panel(cx)
                        .and_then(|p| s.node_of(&p, cx))
                        .map(|node| {
                            if s.skin.can_open_beside(node) {
                                Place::Beside(node, gpui_kit::base::Placement::Right, None)
                            } else {
                                Place::Pane(node, None)
                            }
                        });
                    s.open_browser(Some(destination.clone()), None, place, w, cx);
                }
                RouterEvent::Reveal(target) => {
                    if s.browser(cx).is_some_and(|b| b.entity_id() == *target) {
                        s.reveal_active_browser(w, cx);
                    }
                }
                RouterEvent::Search(visit) => s.restore_search(visit, w, cx),
                RouterEvent::ShowArtwork(pin) => s.show_artwork(pin.clone(), w, cx),
                RouterEvent::Analysis(request) => {
                    let panel = s.open_panel(PanelKind::Preparation, None, w, cx);
                    panels::preparation::show(&panel, *request, cx);
                }
            }),
            // Favorites can change anywhere; the player shows the playing
            // recording's.
            cx.observe(&catalog, |s: &mut Self, _, cx| s.sync_favorite(cx)),
            cx.subscribe_in(&catalog, window, |s: &mut Self, catalog, e, window, cx| {
                if matches!(e, CatalogEvent::Marks(changes) if changes.likes_changed()) {
                    s.sync_favorite(cx);
                }
                if matches!(e, CatalogEvent::Structure(_)) {
                    let track = s.services.player.read(cx).status.track.clone();
                    catalog.update(cx, |c, cx| c.index_playing(track, true, cx));
                }
                if matches!(
                    e,
                    CatalogEvent::ArtworkChanged | CatalogEvent::PlayingDisc { refresh: true }
                ) {
                    s.services.player.update(cx, |p, cx| p.refresh_cover(cx));
                }
                if matches!(e, CatalogEvent::PlayingDisc { .. }) {
                    App::notify(cx, s.services.player.entity_id());
                }
                if let CatalogEvent::Notice(text) = e {
                    crate::editing::notify(window, text.clone(), cx);
                }
            }),
            cx.subscribe_in(&player, window, |s: &mut Self, _, e, w, cx| match e {
                PlayerEvent::Locate(track, context, dest) => {
                    let browser = s.ensure_browser(w, cx);
                    s.reveal_active_browser(w, cx);
                    browser.update(cx, |b, cx| b.locate(track.clone(), *context, *dest, w, cx));
                }
                PlayerEvent::ShowArtwork { full_window: true } => s.view_playing_artwork(w, cx),
                PlayerEvent::ShowArtwork { full_window: false } => {
                    s.show_playing_artwork_panel(w, cx)
                }
                PlayerEvent::ContinueDisc(entry) => match s.browser(cx) {
                    Some(b) => b.update(cx, |b, cx| b.continue_disc(entry.clone(), cx)),
                    None => crate::browse::browser::continue_disc(
                        &s.services.catalog,
                        &s.services.player,
                        entry.clone(),
                        cx,
                    ),
                },
                PlayerEvent::ToggleFavorite(track) => {
                    let targets = match track.library_id {
                        Some(id) => {
                            Targets::Keys(library_core::store::Scope::Library(None), vec![id.get()])
                        }
                        None => Targets::Tracks(vec![track.clone()]),
                    };
                    s.services
                        .catalog
                        .update(cx, |c, cx| c.toggle_like(targets, cx));
                }
                PlayerEvent::QueueChanged
                | PlayerEvent::TrackChanged
                | PlayerEvent::StateChanged => {
                    if matches!(e, PlayerEvent::TrackChanged) {
                        let track = s.services.player.read(cx).status.track.clone();
                        s.services
                            .catalog
                            .update(cx, |c, cx| c.index_playing(track, false, cx));
                        s.sync_favorite(cx);
                    }
                    s.update_system(cx);
                    s.schedule_save(cx);
                }
                PlayerEvent::GainChanged => s.schedule_save(cx),
                PlayerEvent::EditCuePoint(edit) => {
                    let (at, row) = edit.as_ref();
                    let panel = s.open_panel(PanelKind::CuePoints, None, w, cx);
                    crate::workspace::panels::cue_points::edit_in_panel(
                        &panel,
                        at.clone(),
                        row.clone(),
                        w,
                        cx,
                    );
                }
                PlayerEvent::ShowCuePoints => {
                    s.open_panel(PanelKind::CuePoints, None, w, cx);
                }
                PlayerEvent::Notice(text) => {
                    crate::editing::notify(w, text.clone(), cx);
                }
                PlayerEvent::TimelineChanged => {
                    s.schedule_save(cx);
                    cx.notify();
                }
                PlayerEvent::PlaySelection
                | PlayerEvent::OutputChanged
                | PlayerEvent::WaveChanged
                | PlayerEvent::MarkersChanged
                | PlayerEvent::CueCreated(_)
                | PlayerEvent::CueActivity
                | PlayerEvent::WaveEvidence => {}
            }),
            cx.observe_window_visibility(window, |s: &mut Self, visibility, _, cx| {
                let visible = visibility == WindowVisibility::Visible;
                s.window_visible = visible;
                s.sync_panel_display(cx);
                s.services
                    .player
                    .update(cx, |p, cx| p.set_visible(visible, cx));
                if visible {
                    s.hidden_to_tray = false;
                }
            }),
        ];
        let workspace = std::mem::take(&mut saved.workspace);
        let owner = cx.weak_entity();
        let search = cx.new(|cx| {
            search::LibrarySearch::new(owner, catalog.clone(), player.clone(), window, cx)
        });
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let background = cx.new(|cx| background::Background::new(catalog.clone(), cx));
        cx.observe(&background, |_, _, cx| cx.notify()).detach();
        let mut app = Self {
            transport,
            output_policy: saved.output,
            services,
            dock,
            dock_scroll: ScrollHandle::default(),
            skin,
            panels: HashMap::new(),
            closed_live: Default::default(),
            player_resize: None,
            drag_checkpoint: None,
            search,
            background,
            activity_shown: Default::default(),
            search_open: false,
            search_visible: false,
            docks_populated: [false; 2],
            dock_covered: false,
            settings: None,
            settings_return: None,
            closed: Arc::new(workspace.closed),
            preferences,
            playing_artwork: None,
            overview_height: workspace
                .overview_height
                .unwrap_or(OVERVIEW_HEIGHT)
                .clamp(OVERVIEW_MIN, OVERVIEW_MAX),
            workspace_file: file,
            save_revision: 0,
            quitting: false,
            show_save_status: false,
            listening,
            save_dirty: false,
            window: window.window_handle(),
            prefs: saved.window,
            system,
            hwnd: native_handle(window),
            window_visible: window.visibility() == WindowVisibility::Visible,
            hidden_to_tray: false,
            save_pending: false,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        let loaded = current_layout(saved.layout.take()).is_some_and(|layout| {
            app.dock
                .update(cx, |d, cx| d.load(layout, window, cx))
                .is_ok()
        });
        if loaded {
            app.sync_panels(window, cx);
            let active = workspace
                .active
                .and_then(|id| app.panel_with(id, cx))
                .and_then(|p| browser_of(&p, cx));
            if let Some(browser) = active {
                app.services
                    .router
                    .update(cx, |r, cx| r.set_active(Some(&browser), cx));
            }
        } else {
            app.reset(Some(BrowserState::default()), window, cx);
        }
        app.sync_active_browser(cx);
        if let Some(saved) = saved.queue.take()
            && !saved.queue.entries.is_empty()
        {
            app.services.player.update(cx, |p, cx| {
                p.command(Command::Restore(Box::new(saved.queue), saved.position), cx)
            });
        }
        if let Some(target) = arg {
            app.open_argument(target, window, cx);
        }
        if let Some(browser) = app.browser(cx) {
            browser.read(cx).list_focus(cx).focus(window, cx);
        }
        if let Some(notice) = workspace_notice {
            // The component notification layer is installed after the workspace constructor.
            window.on_next_frame(move |window, cx| window.push_notification(notice, cx));
        }
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events_rx.recv().await {
                if this
                    .update_in(cx, |s, w, cx| s.system_event(event, w, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |s, cx| {
                if s.quitting {
                    false
                } else if s.prefs.close_to_tray && s.tray_available() {
                    s.hide_to_tray(window, cx);
                    false
                } else {
                    s.quit(window, cx);
                    false
                }
            })
            .unwrap_or(true)
        });
        app
    }

    /// A file or folder passed on the command line opens in the active
    /// browser, playing the file.
    fn open_argument(&mut self, target: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let browser = self.ensure_browser(window, cx);
        let navigation = browser.update(cx, Browser::begin_navigation);
        let player = self.services.player.clone();
        let generation = player.read(cx).play_request.next();
        cx.spawn_in(window, async move |_, cx| {
            let (target, is_dir) = cx
                .background_spawn(async move {
                    let is_dir = target.is_dir();
                    (target, is_dir)
                })
                .await;
            let _ = browser.update_in(cx, |b, window, cx| {
                if !b.navigation_is_current(navigation) {
                    return;
                }
                if is_dir {
                    b.open(target, window, cx);
                } else if let Some(parent) = target.parent().map(std::path::Path::to_owned) {
                    b.open_revealing(parent, Some(Reveal::Play(target, generation)), window, cx);
                }
            });
        })
        .detach();
    }

    // ----- Panes ---------------------------------------------------------

    /// Every panel in the layout: the leading sidebar, the main area, then
    /// the trailing sidebar.
    fn panel_ids(&self, cx: &App) -> Vec<PanelId> {
        let dock = self.dock.read(cx);
        docks::REGIONS
            .into_iter()
            .filter_map(|r| dock.layout(r))
            .flat_map(|t| t.panels().collect::<Vec<_>>())
            .collect()
    }
    /// The panes in the dock, in layout order.
    fn ordered(&self, cx: &App) -> Vec<Entity<Panel>> {
        self.panel_ids(cx)
            .into_iter()
            .filter_map(|id| self.panels.get(&id).map(|t| t.panel.clone()))
            .collect()
    }
    /// The tab group holding `panel`, in whichever region.
    fn find_panel_node(&self, panel: PanelId, cx: &App) -> Option<NodeId> {
        let dock = self.dock.read(cx);
        docks::REGIONS
            .into_iter()
            .filter_map(|r| dock.layout(r))
            .find_map(|t| t.find_panel_node(panel))
    }
    /// A group's panels and the index of the one it shows.
    fn pane_tabs(&self, node: NodeId, cx: &App) -> Option<(Vec<PanelId>, usize)> {
        let dock = self.dock.read(cx);
        docks::REGIONS
            .into_iter()
            .filter_map(|r| dock.layout(r))
            .find_map(|t| match t.find_node(node)?.kind() {
                PaneRef::Tabs { panels, active_ix } => Some((panels.to_vec(), active_ix)),
                PaneRef::Split { .. } => None,
            })
    }
    fn panel_with(&self, id: InstanceId, cx: &App) -> Option<Entity<Panel>> {
        self.panels
            .values()
            .find(|t| t.panel.read(cx).id == id)
            .map(|t| t.panel.clone())
    }
    /// Keep a release in an Artwork panel: one already showing it, else one
    /// following playback, else a new one. A panel keeping or examining
    /// another release is left as it is.
    fn show_artwork(
        &mut self,
        pin: crate::artwork::viewer::Pin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::artwork::viewer::Association;
        let candidates = self.artwork_panels(cx);
        let showing = candidates
            .iter()
            .find(|(panel, _)| panel.read(cx).shows(&pin.subject, cx));
        let following = candidates
            .iter()
            .find(|(panel, _)| panel.read(cx).association() == Association::Following);
        let shown = showing.or(following).cloned();
        let reused = shown.is_some();
        if let Some(panel) = self.reveal_artwork(shown, window, cx) {
            panel.update(cx, |p, cx| p.pin(pin, reused, cx));
        }
    }
    /// Borrow the window for the shared artwork reader. Closing releases the
    /// reader and its workers without adding a panel or changing browser history.
    fn view_playing_artwork(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        use crate::artwork::viewer::{ArtworkViewer, Chrome, ViewerEvent};
        let Some(track) = self.services.player.read(cx).status.track.clone() else {
            return;
        };
        let viewer = cx.new(|cx| ArtworkViewer::new(Chrome::Player, &self.services.catalog, cx));
        let subscription = cx.subscribe_in(&viewer, w, |s, _, e, w, cx| {
            match e {
                ViewerEvent::Close => {}
                ViewerEvent::ShowInPanel(pin) => s.show_artwork(pin.clone(), w, cx),
                ViewerEvent::Browse(location) => Router::open(
                    &s.services.router,
                    Destination::View(location.clone()),
                    false,
                    w,
                    cx,
                ),
                _ => return,
            }
            s.playing_artwork = None;
            cx.notify();
        });
        viewer.update(cx, |v, cx| {
            v.set_presented(true, cx);
            v.follow_track(track, cx);
            v.enter_immersive(w, cx);
        });
        self.playing_artwork = Some((viewer, subscription));
        cx.notify();
    }

    /// Reopen the current release where the listener is reading it, preserving
    /// its page and association. Otherwise use a following panel or open one.
    fn show_playing_artwork_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::artwork::viewer::Association;
        let Some(track) = self.services.player.read(cx).status.track.as_deref() else {
            return;
        };
        let member = self
            .services
            .catalog
            .read(cx)
            .playing_disc(track)
            .map(|d| d.disc);
        let candidates = self.artwork_panels(cx);
        let showing = candidates
            .iter()
            .filter(|(panel, _)| panel.read(cx).viewer.read(cx).shows_track(track, member))
            .min_by_key(|(_, pane)| !self.is_displayed(pane, cx));
        let target = showing.or_else(|| {
            candidates
                .iter()
                .find(|(panel, _)| panel.read(cx).association() == Association::Following)
        });
        if let Some(panel) = self.reveal_artwork(target.cloned(), window, cx) {
            let viewer = panel.read(cx).viewer.clone();
            viewer.read(cx).focus_handle().focus(window, cx);
        }
    }
    /// The Artwork panels, in workspace order, with their panes.
    fn artwork_panels(
        &self,
        cx: &App,
    ) -> Vec<(Entity<panels::artwork::ArtworkPanel>, Entity<Panel>)> {
        self.ordered(cx)
            .into_iter()
            .filter_map(|panel| Some((Self::artwork_panel_of(&panel, cx)?, panel)))
            .collect()
    }
    fn artwork_panel_of(
        pane: &Entity<Panel>,
        cx: &App,
    ) -> Option<Entity<panels::artwork::ArtworkPanel>> {
        match pane.read(cx).content.as_ref() {
            Content::Artwork(panel) => Some(panel.clone()),
            _ => None,
        }
    }
    /// Bring a chosen Artwork panel forward, or open a new one.
    fn reveal_artwork(
        &mut self,
        chosen: Option<(Entity<panels::artwork::ArtworkPanel>, Entity<Panel>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<panels::artwork::ArtworkPanel>> {
        let panel = match chosen {
            Some((_, panel)) => {
                self.reveal(&panel, window, cx);
                panel
            }
            None => self.open_panel(PanelKind::Artwork, None, window, cx),
        };
        Self::artwork_panel_of(&panel, cx)
    }
    fn panel_of_kind(&self, kind: PanelKind, cx: &App) -> Option<Entity<Panel>> {
        self.ordered(cx)
            .into_iter()
            .find(|p| p.read(cx).kind == kind)
    }
    fn is_open(&self, kind: PanelKind, cx: &App) -> bool {
        self.panels.values().any(|t| t.panel.read(cx).kind == kind)
    }
    fn panel_id(panel: &Entity<Panel>) -> PanelId {
        PanelId::from(panel.entity_id())
    }
    /// The tab group holding a pane.
    fn node_of(&self, panel: &Entity<Panel>, cx: &App) -> Option<NodeId> {
        self.find_panel_node(Self::panel_id(panel), cx)
    }
    /// The panes sharing a group, in tab order.
    fn pane_members(&self, node: NodeId, cx: &App) -> Vec<Entity<Panel>> {
        self.pane_tabs(node, cx)
            .map(|(panels, _)| {
                panels
                    .iter()
                    .filter_map(|id| self.panels.get(id).map(|t| t.panel.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }
    /// Whether a pane is the tab its group shows.
    fn is_displayed(&self, panel: &Entity<Panel>, cx: &App) -> bool {
        let id = Self::panel_id(panel);
        self.node_of(panel, cx)
            .and_then(|node| self.pane_tabs(node, cx))
            .is_some_and(|(panels, active_ix)| panels.get(active_ix) == Some(&id))
    }

    /// Follows the dock after any edit: tracks new panes, forgets closed
    /// ones, and keeps navigation directed at an open browser.
    fn layout_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_empty_docks(window, cx);
        self.finish_panel_drag(cx);
        self.skin.retain_groups(&self.panel_nodes(cx));
        self.sync_panels(window, cx);
        self.sync_active_browser(cx);
        self.schedule_save(cx);
        cx.notify();
    }
    /// Every layout node in every region.
    fn panel_nodes(&self, cx: &App) -> Vec<NodeId> {
        let dock = self.dock.read(cx);
        docks::REGIONS
            .into_iter()
            .filter_map(|r| dock.layout(r))
            .flat_map(|t| t.node_ids())
            .collect()
    }
    fn sync_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.panel_ids(cx);
        for id in &ids {
            if self.panels.contains_key(id) {
                continue;
            }
            let Some(panel) = self.dock.read(cx).panel(*id).and_then(panel_of) else {
                continue;
            };
            let events = cx.subscribe_in(&panel, window, |s: &mut Self, panel, e, w, cx| {
                s.panel_event(panel.clone(), e, w, cx)
            });
            self.panels.insert(
                *id,
                Tracked {
                    panel,
                    _events: events,
                },
            );
        }
        self.panels.retain(|id, tracked| {
            let present = ids.contains(id);
            if !present {
                tracked
                    .panel
                    .update(cx, |panel, cx| panel.set_presented(false, cx));
            }
            present
        });
        self.sync_panel_display(cx);
        // An identity appears once, even in a layout edited by hand.
        let mut seen = Vec::new();
        for panel in self.ordered(cx) {
            let id = panel.read(cx).id;
            if seen.contains(&id) {
                let fresh = InstanceId::fresh(|id| seen.contains(&id));
                panel.update(cx, |p, _| p.id = fresh);
                seen.push(fresh);
            } else {
                seen.push(id);
            }
        }
    }
    fn panel_event(
        &mut self,
        panel: Entity<Panel>,
        e: &PanelRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            PanelRequest::Changed => {
                if let Some(browser) = browser_of(&panel, cx) {
                    self.remember_browser(&browser, cx);
                }
                let p = panel.read(cx);
                if let Some(preference) = p.content.preference(cx) {
                    self.preferences
                        .borrow_mut()
                        .insert(p.kind.key().to_owned(), preference);
                }
                self.schedule_save(cx);
                cx.notify();
            }
            PanelRequest::Close => {
                self.close_instance(&panel, window, cx);
            }
            PanelRequest::Duplicate => self.duplicate(&panel, window, cx),
            PanelRequest::Activated => {
                let panes: Vec<_> = self.panels.values().map(|t| t.panel.clone()).collect();
                for other in panes {
                    let active = other == panel;
                    other.update(cx, |p, cx| p.set_active(active, cx));
                }
            }
        }
    }
    /// Seed future browsers from the most recently used browser.
    fn remember_browser(&mut self, browser: &Entity<Browser>, cx: &mut Context<Self>) {
        let b = browser.read(cx);
        let layouts = b.table.read(cx).delegate().layouts.clone();
        let prefs = b.prefs.clone();
        self.services.router.update(cx, |r, _| {
            r.template.layouts = layouts;
            r.template.prefs = prefs;
        });
    }

    fn new_panel(
        &mut self,
        kind: PanelKind,
        mut record: PanelRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Panel> {
        let taken: Vec<InstanceId> = self.panels.values().map(|t| t.panel.read(cx).id).collect();
        let id = record
            .id
            .filter(|id| !taken.contains(id))
            .unwrap_or_else(|| InstanceId::fresh(|id| taken.contains(&id)));
        record.id = Some(id);
        seed(&mut record, self.preferences.borrow().get(kind.key()));
        let services = self.services.clone();
        cx.new(|cx| Panel::new(kind, id, &record, &services, window, cx))
    }
    fn central_group(&self, panel: &Entity<Panel>, cx: &App) -> Option<NodeId> {
        self.dock
            .read(cx)
            .layout(DockPlacement::Center)?
            .find_panel_node(Self::panel_id(panel))
    }

    /// New panels join the active browser's central group when available.
    /// Only a placement command or a saved location can target a sidebar.
    fn default_place(&self, cx: &App) -> Place {
        self.active_browser_panel(cx)
            .and_then(|panel| self.central_group(&panel, cx))
            .map_or(Place::Region(DockPlacement::Center), |node| {
                Place::Pane(node, None)
            })
    }

    fn place(
        &mut self,
        panel: &Entity<Panel>,
        place: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_settings(window, cx);
        let id = Self::panel_id(panel);
        let place = place.unwrap_or_else(|| self.default_place(cx));
        let region = match &place {
            Place::Pane(node, _) | Place::Beside(node, ..) => self
                .region_of_node(*node, cx)
                .unwrap_or(DockPlacement::Center),
            Place::Region(region) => *region,
        };
        // GPUI adds a panel to its region's first tab group. When the new
        // panel moves elsewhere, restore the tab that group originally showed.
        let first_group = self
            .tree(region, cx)
            .and_then(|tree| tree.panels().next().and_then(|p| tree.find_panel_node(p)));
        let previous = first_group
            .and_then(|node| self.pane_tabs(node, cx))
            .and_then(|(panels, ix)| panels.get(ix).copied());
        self.dock.update(cx, |d, cx| {
            d.add_panel(panel.clone(), region, None, window, cx);
            if first_group.is_some() {
                match place {
                    Place::Pane(node, ix) => d.move_panel(
                        id,
                        InsertTarget::Tabs {
                            node,
                            ix,
                            activate: true,
                        },
                        window,
                        cx,
                    ),
                    Place::Beside(node, placement, size) => d.move_panel(
                        id,
                        InsertTarget::Split {
                            node,
                            placement,
                            size,
                        },
                        window,
                        cx,
                    ),
                    Place::Region(_) => {}
                }
            }
            if let Some(previous) = previous
                && d.layout(region)
                    .and_then(|layout| layout.find_panel_node(id))
                    != first_group
            {
                d.select_panel(previous, window, cx);
            }
            d.select_panel(id, window, cx);
        });
        self.show_region_of(panel, window, cx);
        self.layout_changed(window, cx);
        panel.read(cx).focus_handle(cx).focus(window, cx);
    }
    /// Opens a panel of `kind`: shows the open one of a single-instance kind,
    /// otherwise opens the saved instance or creates one in the workspace.
    fn open_panel(
        &mut self,
        kind: PanelKind,
        place: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Panel> {
        let single = kind.spec().instances == Instances::Single;
        if single && let Some(panel) = self.panel_of_kind(kind, cx) {
            self.reveal(&panel, window, cx);
            return panel;
        }
        let edit = self.begin_layout(cx);
        let closed = single
            .then(|| {
                let ix = self.closed.iter().position(|c| c.key == kind.key())?;
                Some(Arc::make_mut(&mut self.closed).remove(ix))
            })
            .flatten();
        let panel = self.open_record(kind, place, closed, window, cx);
        self.finish_layout("Open Panel", edit, cx);
        panel
    }
    fn open_record(
        &mut self,
        kind: PanelKind,
        place: Option<Place>,
        closed: Option<ClosedPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Panel> {
        let record = closed
            .as_ref()
            .map(|c| c.record.clone())
            .unwrap_or_default();
        let panel = self.restore_panel(kind, record, window, cx);
        let place = place.or_else(|| self.closed_place(closed.as_ref()?, cx));
        self.place(&panel, place, window, cx);
        if let Some(browser) = browser_of(&panel, cx) {
            self.services
                .router
                .update(cx, |r, cx| r.set_active(Some(&browser), cx));
        }
        panel
    }
    fn restore_panel(
        &mut self,
        kind: PanelKind,
        record: PanelRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Panel> {
        record
            .id
            .and_then(|id| self.closed_live.get(&id)?.upgrade())
            .unwrap_or_else(|| self.new_panel(kind, record, window, cx))
    }
    fn closed_place(&self, closed: &ClosedPanel, cx: &App) -> Option<Place> {
        if let Some(next) = closed.before.and_then(|id| self.panel_with(id, cx)) {
            let id = Self::panel_id(&next);
            if let Some(node) = self.find_panel_node(id, cx)
                && let Some((panels, _)) = self.pane_tabs(node, cx)
                && let Some(ix) = panels.iter().position(|peer| *peer == id)
            {
                return Some(Place::Pane(node, Some(ix)));
            }
        }
        closed
            .beside
            .iter()
            .find_map(|id| {
                let peer = self.panel_with(*id, cx)?;
                self.node_of(&peer, cx).map(|node| Place::Pane(node, None))
            })
            .or_else(|| {
                closed
                    .region
                    .filter(|region| docks::REGIONS.contains(region))
                    .map(Place::Region)
            })
    }
    /// Opens a Music Browser, in `node` or the active content group, showing
    /// `destination` or the view `state` describes.
    fn open_browser(
        &mut self,
        destination: Option<Destination>,
        state: Option<BrowserState>,
        place: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Browser> {
        let edit = self.begin_layout(cx);
        let record = state.map(PanelRecord::with_state).unwrap_or_default();
        let panel = self.new_panel(PanelKind::Browser, record, window, cx);
        self.place(&panel, place, window, cx);
        let browser = browser_of(&panel, cx).expect("a Music Browser pane shows a browser");
        self.services
            .router
            .update(cx, |r, cx| r.set_active(Some(&browser), cx));
        if let Some(destination) = destination {
            browser.update(cx, |b, cx| destination.apply(b, window, cx));
        }
        self.finish_layout("Open Browser", edit, cx);
        browser
    }
    /// The active browser, opening one when none is open.
    fn ensure_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Browser> {
        match self.browser(cx) {
            Some(browser) => browser,
            None => self.open_browser(None, None, None, window, cx),
        }
    }
    fn duplicate(&mut self, panel: &Entity<Panel>, window: &mut Window, cx: &mut Context<Self>) {
        let node = self.central_group(panel, cx);
        match browser_of(panel, cx) {
            Some(browser) => {
                let state = BrowserPane::new_tab_state(browser.read(cx), cx);
                self.open_browser(
                    None,
                    Some(state),
                    node.map(|node| Place::Pane(node, None)),
                    window,
                    cx,
                );
            }
            None => {
                let edit = self.begin_layout(cx);
                let p = panel.read(cx);
                let (kind, mut record) = (p.kind, p.record(cx));
                record.id = None;
                let copy = self.new_panel(kind, record, window, cx);
                self.place(&copy, node.map(|node| Place::Pane(node, None)), window, cx);
                self.finish_layout("Duplicate Panel", edit, cx);
            }
        }
    }
    fn reveal(&mut self, panel: &Entity<Panel>, window: &mut Window, cx: &mut Context<Self>) {
        self.close_settings(window, cx);
        let id = Self::panel_id(panel);
        self.dock.update(cx, |d, cx| d.select_panel(id, window, cx));
        self.show_region_of(panel, window, cx);
        panel.read(cx).focus_handle(cx).focus(window, cx);
    }
    fn active_browser_panel(&self, cx: &App) -> Option<Entity<Panel>> {
        let browser = self.browser(cx)?;
        self.ordered(cx)
            .into_iter()
            .find(|p| browser_of(p, cx).as_ref() == Some(&browser))
    }
    fn reveal_active_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_settings(window, cx);
        let panel = self.active_browser_panel(cx);
        if let Some(panel) = panel {
            if !self.is_displayed(&panel, cx) {
                let id = Self::panel_id(&panel);
                self.dock.update(cx, |d, cx| d.select_panel(id, window, cx));
            }
            self.show_region_of(&panel, window, cx);
        }
    }
    /// Closing is one recoverable layout edit.
    fn close_instance(
        &mut self,
        panel: &Entity<Panel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edit = self.begin_layout(cx);
        self.remove_instance(panel, window, cx);
        self.close_empty_docks(window, cx);
        self.finish_layout("Close Panel", edit, cx);
    }
    fn remove_instance(
        &mut self,
        panel: &Entity<Panel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let p = panel.read(cx);
        let group = self
            .node_of(panel, cx)
            .map(|node| self.pane_members(node, cx))
            .unwrap_or_default();
        let before = group
            .windows(2)
            .find(|pair| pair[0] == *panel)
            .map(|pair| pair[1].read(cx).id);
        let closed = ClosedPanel {
            key: p.kind.key().to_string(),
            record: p.record(cx),
            region: self.region_of(panel, cx),
            before,
            beside: group
                .iter()
                .filter(|other| *other != panel)
                .map(|other| other.read(cx).id)
                .collect(),
        };
        // Keep the most recently closed instance of each type in the picker.
        Arc::make_mut(&mut self.closed).retain(|c| c.key != closed.key);
        self.closed_live
            .retain(|_, panel| panel.upgrade().is_some());
        self.closed_live.insert(p.id, panel.downgrade());
        Arc::make_mut(&mut self.closed).push(closed);
        self.dock
            .update(cx, |d, cx| d.remove_panel(panel.clone(), window, cx));
    }
    fn reopen_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(closed) = self.closed.last() else {
            return;
        };
        let Some(kind) = PanelKind::from_key(&closed.key) else {
            return;
        };
        let edit = self.begin_layout(cx);
        let closed = Arc::make_mut(&mut self.closed).pop();
        self.open_record(kind, None, closed, window, cx);
        self.finish_layout("Reopen Panel", edit, cx);
    }
    /// Closes the panel behind a tab; `false` when it is not a pane, such as
    /// a placeholder for a type this build does not know.
    pub fn close_panel(
        &mut self,
        id: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(panel) = self.panels.get(&id).map(|t| t.panel.clone()) else {
            return false;
        };
        self.close_instance(&panel, window, cx);
        true
    }
    /// Move `pane` into a new group beside its own. A panel alone in its
    /// group stays where it is.
    fn split(
        &mut self,
        panel: &Entity<Panel>,
        placement: gpui_kit::base::Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.node_of(panel, cx) else {
            return;
        };
        if self.pane_members(node, cx).len() < 2 {
            return;
        }
        let edit = self.begin_layout(cx);
        let id = Self::panel_id(panel);
        // A move, not `split_at`: the tab leaves its group for the new one.
        let target = InsertTarget::Split {
            node,
            placement,
            size: None,
        };
        self.dock
            .update(cx, |d, cx| d.move_panel(id, target, window, cx));
        self.finish_layout("Split Panel", edit, cx);
    }
    /// The pane holding keyboard focus.
    fn focused_panel(&self, window: &Window, cx: &App) -> Option<Entity<Panel>> {
        self.ordered(cx).into_iter().find(|p| {
            let p = p.read(cx);
            p.focus_handle(cx).contains_focused(window, cx)
                || p.tab_focus.contains_focused(window, cx)
                || p.controls_focus.contains_focused(window, cx)
        })
    }

    /// The default arrangement: Library and Files, one Music Browser,
    /// Queue and History. Open instances keep their state; other panels close.
    fn reset(
        &mut self,
        initial: Option<BrowserState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edit = initial.is_none().then(|| self.begin_layout(cx));
        let mut initial = initial;
        let mut get = |s: &mut Self, kind: PanelKind, cx: &mut Context<Self>| {
            let open = if kind == PanelKind::Browser {
                let active = s.browser(cx);
                s.ordered(cx)
                    .into_iter()
                    .find(|p| active.is_some() && browser_of(p, cx) == active)
                    .or_else(|| s.panel_of_kind(kind, cx))
            } else {
                s.panel_of_kind(kind, cx)
            };
            open.unwrap_or_else(|| {
                let record = s
                    .closed
                    .iter()
                    .find(|c| c.key == kind.key())
                    .map(|c| c.record.clone())
                    .or_else(|| {
                        if kind == PanelKind::Browser {
                            initial.take().map(PanelRecord::with_state)
                        } else {
                            None
                        }
                    })
                    .unwrap_or_default();
                s.restore_panel(kind, record, window, cx)
            })
        };
        let library = get(self, PanelKind::Library, cx);
        let files = get(self, PanelKind::Files, cx);
        let browser = get(self, PanelKind::Browser, cx);
        let queue = get(self, PanelKind::Queue, cx);
        let history = get(self, PanelKind::History, cx);
        Arc::make_mut(&mut self.closed).retain(|c| {
            ![&library, &files, &browser, &queue, &history]
                .iter()
                .any(|p| {
                    c.record.id == Some(p.read(cx).id)
                        || (p.read(cx).kind.spec().instances == Instances::Single
                            && c.key == p.read(cx).kind.key())
                })
        });
        self.dock.update(cx, |d, cx| {
            d.set_center(
                DockLayout::h_split().child(DockLayout::tabs().panel(browser.clone()), None),
                window,
                cx,
            );
            // A sidebar panel may sit in the other sidebar, so neither is
            // filled while the other still holds it.
            for side in [DockPlacement::Left, DockPlacement::Right] {
                d.remove_dock(side, window, cx);
            }
            for (side, layout, width) in [
                (
                    DockPlacement::Left,
                    DockLayout::tabs().panel(library).panel(files),
                    LEADING_WIDTH,
                ),
                (
                    DockPlacement::Right,
                    DockLayout::tabs().panel(queue).panel(history),
                    TRAILING_WIDTH,
                ),
            ] {
                d.set_dock(side, layout, window, cx);
                d.set_dock_size(side, px(width), window, cx);
                if !d.is_dock_open(side) {
                    d.toggle_dock(side, window, cx);
                }
            }
        });
        self.sync_panels(window, cx);
        if let Some(b) = browser_of(&browser, cx) {
            self.services
                .router
                .update(cx, |r, cx| r.set_active(Some(&b), cx));
        }
        if let Some(edit) = edit {
            self.finish_layout("Restore Default Layout", edit, cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    // ----- The active Music Browser ----------------------------------------

    fn browser(&self, cx: &App) -> Option<Entity<Browser>> {
        self.services.router.read(cx).active()
    }
    /// Keeps the active browser among the open ones.
    fn sync_active_browser(&mut self, cx: &mut Context<Self>) {
        let open: Vec<Entity<Browser>> = self
            .ordered(cx)
            .iter()
            .filter_map(|p| browser_of(p, cx))
            .collect();
        let active = self.browser(cx);
        if active.as_ref().is_some_and(|b| open.contains(b)) {
            return;
        }
        let next = open.first().cloned();
        self.services
            .router
            .update(cx, |r, cx| r.set_active(next.as_ref(), cx));
    }
    fn snapshot(&self, cx: &App) -> WorkspaceSnapshot {
        let p = self.services.player.read(cx);
        let router = self.services.router.read(cx);
        let files = self.services.files.read(cx);
        let active = router.active().and_then(|browser| {
            self.ordered(cx)
                .into_iter()
                .find(|p| browser_of(p, cx).as_ref() == Some(&browser))
                .map(|p| p.read(cx).id)
        });
        WorkspaceSnapshot {
            volume: p.saved_volume(cx),
            output: self.output_policy.clone(),
            show_full_program: p.full_program,
            timeline: p.timeline(),
            layout: Some(self.dock.read(cx).dump(cx)),
            workspace: WorkspaceState {
                active,
                closed: self.closed.as_ref().clone(),
                overview_height: Some(self.overview_height),
                preferences: self.preferences.borrow().clone(),
            },
            table_layouts: Some(router.template.layouts.clone()),
            places: Some(files.places.state()),
            queue: None,
            window: self.prefs,
            appearance: crate::ui::theme::requested(cx),
            collection: router.template.prefs.clone(),
            expanded: files.expanded(cx),
        }
    }
    /// What a library action applies to: the table's selection, or the
    /// playing track when nothing is selected.
    fn targets(&self, cx: &App) -> Targets {
        let playing = || match &self.services.player.read(cx).status.track {
            Some(track) => Targets::Tracks(vec![track.clone()]),
            None => Targets::Tracks(vec![]),
        };
        let Some(browser) = self.browser(cx) else {
            return playing();
        };
        let t = browser.read(cx).table.read(cx);
        let targets = t.delegate().targets(None, t.selected_row());
        if !targets.is_empty()
            || t.selected_row()
                .is_some_and(|i| t.delegate().header(i).is_some())
        {
            return targets;
        }
        match &self.services.player.read(cx).status.track {
            Some(track) => Targets::Tracks(vec![track.clone()]),
            None => targets,
        }
    }
    fn extend_selection(&self, direction: isize, cx: &mut App) {
        let Some(browser) = self.browser(cx) else {
            return;
        };
        browser.read(cx).table.clone().update(cx, |t, cx| {
            let primary = t.selected_row();
            if let Some(row) = t.delegate_mut().extend_selection(primary, direction) {
                t.clear_selection(cx);
                t.scroll_to_row(row, cx);
            }
        });
    }
    fn move_selection(&self, down: bool, cx: &mut App) {
        let Some(browser) = self.browser(cx) else {
            return;
        };
        browser.read(cx).table.clone().update(cx, |t, cx| {
            t.delegate().move_selection(t.selected_row(), down, cx)
        });
    }
    fn rate(&mut self, stars: u8, cx: &mut Context<Self>) {
        let targets = self.targets(cx);
        self.services
            .catalog
            .update(cx, |c, cx| c.rate(targets, stars, cx));
    }
    fn add_music_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add to Library".into()),
        });
        let catalog = self.services.catalog.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(paths))) = result.await
                && let Some(path) = paths.into_iter().next()
            {
                catalog.update(cx, |c, cx| {
                    if crate::editing::accepting(cx) {
                        c.add_root(path, cx)
                    }
                });
            }
        })
        .detach();
    }
    /// Keep at most one debounced write in flight. A change during the write
    /// asks for another snapshot after it completes.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.workspace_file.is_none() || self.quitting {
            return;
        }
        self.save_dirty = true;
        if self.save_pending {
            return;
        }
        self.save_pending = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let Ok(Some((file, revision, snapshot))) = this.update(cx, |s, cx| {
                    if s.quitting {
                        s.save_pending = false;
                        return None;
                    }
                    s.save_dirty = false;
                    s.save_revision += 1;
                    let file = s.workspace_file.clone()?;
                    let mut snapshot = s.snapshot(cx);
                    let player = s.services.player.read(cx);
                    let queue = player.queue();
                    snapshot.queue =
                        (!queue.entries.is_empty()).then(|| audio_core::queue::SavedQueue {
                            queue: (**queue).clone(),
                            position: player.status.position,
                        });
                    Some((file, s.save_revision, snapshot))
                }) else {
                    return;
                };
                let result = cx
                    .background_spawn(async move { file.commit(revision, &snapshot) })
                    .await;
                let again = this.update(cx, |s, cx| {
                    if let Err(e) = result {
                        let _ = s.window.update(cx, |_, w, cx| {
                            w.push_notification(format!("Workspace save failed: {e}"), cx)
                        });
                    }
                    s.save_pending = s.save_dirty && !s.quitting;
                    s.save_pending
                });
                if !again.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }
    fn update_system(&mut self, cx: &mut Context<Self>) {
        let Some(system) = &mut self.system else {
            return;
        };
        let p = self.services.player.read(cx);
        system.update(p.now_playing().as_ref(), &p.status);
    }
    fn system_event(&mut self, e: SystemEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        let send = |s: &Self, c: Command, cx: &mut Context<Self>| {
            s.services.player.update(cx, |p, cx| p.command(c, cx))
        };
        match e {
            #[cfg(windows)]
            SystemEvent::AnimationPreferenceChanged => {
                crate::ui::theme::apply_requested(crate::ui::theme::requested(cx), cx)
            }
            SystemEvent::TrayUnavailable => {
                if self.hidden_to_tray {
                    self.show_window(window, cx);
                }
                cx.notify();
            }
            SystemEvent::ShowWindow => self.show_window(window, cx),
            SystemEvent::PlayPause => self.play_pause(cx),
            SystemEvent::Previous => send(self, Command::Step(-1), cx),
            SystemEvent::Next => send(self, Command::Step(1), cx),
            SystemEvent::ShowQueue => {
                self.show_window(window, cx);
                self.open_panel(PanelKind::Queue, None, window, cx);
            }
            SystemEvent::Quit => self.quit(window, cx),
        }
    }
    fn show_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::platform::system::show_window(self.hwnd);
        window.activate_window();
        self.hidden_to_tray = false;
        cx.notify();
    }
    fn tray_available(&self) -> bool {
        self.system.as_ref().is_some_and(System::tray_available)
    }
    fn hide_to_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.system.as_ref().is_some_and(System::confirm_tray) {
            window.minimize_window();
            return;
        }
        self.hidden_to_tray = true;
        crate::platform::system::hide_window(self.hwnd);
        self.services
            .player
            .update(cx, |p, cx| p.set_visible(false, cx));
        self.schedule_save(cx);
    }
    fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        let file = self.workspace_file.clone();
        self.quitting = true;
        window.close_all_dialogs(cx);
        self.focus.focus(window, cx);
        cx.notify();
        self.save_revision += 1;
        let revision = self.save_revision;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(450))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.quitting && s.save_revision == revision {
                    s.show_save_status = true;
                    cx.notify();
                }
            });
        })
        .detach();
        let edits = crate::editing::drain(cx);
        let reader = self.search.update(cx, |search, _| search.stop());
        let commands = self.transport.sender();
        let shutdown = commands.clone();
        let listening = self.listening.clone();
        // All personal edits issued before Quit must reach SQLite before process exit.
        let marker_edits = self
            .services
            .player
            .update(cx, |p, _| p.finish_marker_edits());
        let store = self.services.catalog.read(cx).handle();
        let flushed = store.as_ref().map(|s| s.drain());
        // Cover choices too, including an image being stored.
        let identities = crate::artwork::identity::authority(cx).and_then(|i| i.read(cx).drain());
        cx.spawn_in(window, async move |this, cx| {
            let edit_result = edits.recv().await;
            let Ok(mut snapshot) = this.update(cx, |s, cx| s.snapshot(cx)) else {
                return;
            };
            let result = cx
                .background_spawn(async move {
                    // The transport snapshot advances the preparation generation
                    // that captured cue point edits still need to verify.
                    marker_edits.await?;
                    edit_result??;
                    if let Some(flushed) = flushed {
                        flushed.await?;
                    }
                    if let Some(identities) = identities {
                        identities.await?;
                    }
                    snapshot.queue = commands.snapshot_for_exit()?;
                    if let Some(file) = file {
                        file.commit(revision, &snapshot)?;
                    }
                    if let Some(writer) = listening {
                        // Keep the live voice if an earlier database write has
                        // failed and the listener chooses to keep Dekzer open.
                        writer.barrier()?;
                        commands.finish_listening()?;
                        writer.barrier()?;
                    }
                    anyhow::Ok(())
                })
                .await;
            if let Err(error) = result {
                let Ok(answer) = this.update_in(cx, |s, w, cx| {
                    if s.hidden_to_tray {
                        s.show_window(w, cx);
                    }
                    w.prompt(
                        PromptLevel::Warning,
                        "Dekzer could not save all changes.",
                        Some(&error.to_string()),
                        &["Keep open", "Quit without saving"],
                        cx,
                    )
                }) else {
                    return;
                };
                if answer.await != Ok(1) {
                    let _ = this.update(cx, |s, cx| {
                        s.quitting = false;
                        s.show_save_status = false;
                        cx.notify();
                        crate::editing::resume(cx);
                        s.transport.sender().resume_after_save_failure();
                        if s.search_visible {
                            s.search.update(cx, |search, cx| search.query(true, cx));
                        }
                        s.services.player.update(cx, |p, _| p.resume_marker_edits());
                        if s.save_dirty {
                            s.schedule_save(cx);
                        }
                    });
                    return;
                }
            }
            // Once exit is final, disposable work may stop. Keep the profile
            // owned and the foreground executor available until workers settle.
            let Ok((indexer, analysis)) = this.update(cx, |s, cx| {
                let indexer = s
                    .services
                    .catalog
                    .update(cx, |catalog, _| catalog.stop_scans());
                let analysis = crate::analysis::host::AnalysisHost::shutdown(cx);
                (indexer, analysis)
            }) else {
                return;
            };
            let transport = cx.background_spawn(async move { shutdown.shutdown() });
            let workers = cx.background_spawn(async move {
                analysis.await;
                if let Some(reader) = reader
                    && let Err(error) = reader.await
                {
                    eprintln!("Search reader closed: {error:#}");
                }
                if let Some(indexer) = indexer
                    && indexer.join().is_err()
                {
                    eprintln!("Library indexer panicked during shutdown");
                }
            });
            if let Some(store) = store
                && let Err(error) = store.release_retired().await
            {
                eprintln!("Deferred library cleanup: {error:#}");
            }
            transport.await;
            workers.await;
            let _ = this.update(cx, |s, cx| {
                s.workspace_file.take();
                s.system = None;
                cx.quit();
            });
        })
        .detach();
    }
    fn play_selected(&self, cx: &mut App) {
        let Some(browser) = self.browser(cx) else {
            return;
        };
        let t = browser.read(cx).table.read(cx);
        if let Some(ix) = t
            .selected_row()
            .or_else(|| (!t.delegate().is_empty()).then(|| t.delegate().first_track()))
        {
            browser
                .read(cx)
                .table
                .clone()
                .update(cx, |t, cx| t.delegate().play(ix, cx));
        }
    }
    fn sync_favorite(&self, cx: &mut Context<Self>) {
        let player = self.services.player.clone();
        let favorite = player
            .read(cx)
            .status
            .track
            .as_ref()
            .is_some_and(|t| self.services.catalog.read(cx).mark_of(t).liked);
        player.update(cx, |p, cx| p.set_favorite(favorite, cx));
    }
    fn play_pause(&self, cx: &mut App) {
        let p = self.services.player.read(cx);
        if p.status.track.is_none() && p.queue().upcoming().is_empty() {
            self.play_selected(cx);
        } else {
            self.services
                .player
                .update(cx, |p, cx| p.command(Command::Toggle, cx));
        }
    }
    /// The application menu in the leading corner: what belongs to the whole
    /// window rather than to one panel. Panels are shown from one submenu;
    /// layout recovery and the window's own lifetime follow.
    fn application_menu(&self, cx: &Context<Self>) -> AnyElement {
        let shell = cx.weak_entity();
        let tray = self.tray_available();
        use crate::editing;
        use library_core::store::Direction;
        let can_reopen = !self.closed.is_empty();
        Button::new("application-menu")
            .ghost()
            .size(px(crate::ui::theme::metrics().icon_button))
            .icon(
                Icon::new(IconName::Menu)
                    .size(px(crate::ui::theme::size::ICON))
                    .text_color(materials(cx).text_muted),
            )
            .accessibility_label("Dekzer menu")
            .tooltip("Dekzer menu")
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, w, cx| {
                let panels = shell.clone();
                let output = shell.clone();
                let (reopen, reset) = (shell.clone(), shell.clone());
                let (hide, quit) = (shell.clone(), shell.clone());
                let mut menu = menu.min_w(px(248.));
                for (dir, verb, action) in [
                    (
                        Direction::Undo,
                        "Undo",
                        Box::new(UndoEdit) as Box<dyn Action>,
                    ),
                    (
                        Direction::Redo,
                        "Redo",
                        Box::new(RedoEdit) as Box<dyn Action>,
                    ),
                ] {
                    if let Some(label) = editing::label(dir, cx) {
                        menu =
                            menu.item(PopupMenuItem::new(format!("{verb} {label}")).action(action));
                    }
                }
                if let Some(failure) = editing::failed(cx) {
                    let title = if failure.0 == Direction::Undo {
                        "Skip Failed Undo"
                    } else {
                        "Discard Failed Redo"
                    };
                    menu = menu.item(
                        PopupMenuItem::new(title)
                            .on_click(move |_, _, cx| editing::skip_failed(failure, cx)),
                    );
                }
                menu.separator()
                    .menu("Open Folder…", Box::new(OpenFolder))
                    .menu("Go to Folder or File…", Box::new(FocusLocation))
                    .menu("Add Music Folder to Library…", Box::new(AddMusicFolder))
                    .menu("New Playlist", Box::new(NewPlaylist))
                    .separator()
                    .menu("New Music Browser Tab", Box::new(NewBrowserTab))
                    .submenu("Panels", w, cx, move |menu, _, cx| {
                        panel_menu(&panels, menu, None, cx)
                    })
                    .item(
                        PopupMenuItem::new("Reopen Closed Panel")
                            .disabled(!can_reopen)
                            .on_click(move |_, w, cx| {
                                let _ = reopen.update(cx, |s, cx| s.reopen_closed(w, cx));
                            }),
                    )
                    .item(
                        PopupMenuItem::new("Restore Default Layout").on_click(move |_, w, cx| {
                            let _ = reset.update(cx, |s, cx| s.reset(None, w, cx));
                        }),
                    )
                    .separator()
                    .menu("Settings…", Box::new(OpenSettings))
                    .item(
                        PopupMenuItem::new("Audio Output…").on_click(move |_, w, cx| {
                            let _ = output.update(cx, |s, cx| {
                                s.open_settings(Some(crate::ui::settings::Section::Audio), w, cx)
                            });
                        }),
                    )
                    .item(PopupMenuItem::new("About Dekzer").on_click(|_, w, cx| {
                        w.open_dialog(cx, |dialog, _, cx| {
                            const VERSION: &str = concat!("Version ", env!("CARGO_PKG_VERSION"));
                            dialog.w(px(300.)).title("About Dekzer").child(
                                h_flex()
                                    .gap_3()
                                    .child(img("brand/luminous-graphite-96.png").size(px(48.)))
                                    .child(
                                        v_flex().child("Dekzer").child(
                                            div()
                                                .id("about-version")
                                                .role(Role::Label)
                                                .aria_label(VERSION)
                                                .text_sm()
                                                .text_color(materials(cx).text_muted)
                                                .child(VERSION),
                                        ),
                                    ),
                            )
                        });
                    }))
                    .separator()
                    .item(PopupMenuItem::new("Hide to Tray").disabled(!tray).on_click(
                        move |_, w, cx| {
                            let _ = hide.update(cx, |s, cx| s.hide_to_tray(w, cx));
                        },
                    ))
                    .item(PopupMenuItem::new("Quit Dekzer").on_click(move |_, w, cx| {
                        let _ = quit.update(cx, |s, cx| s.quit(w, cx));
                    }))
            })
            .into_any_element()
    }
}

/// The panel picker: every other type this build provides. A single-instance
/// panel is checked while it is open, and choosing it shows it where it is;
/// any other choice adds an instance, in `region` when one is given and
/// otherwise in the center.
fn panel_menu(
    workspace: &WeakEntity<Shell>,
    mut menu: PopupMenu,
    region: Option<DockPlacement>,
    cx: &App,
) -> PopupMenu {
    // A Music Browser has its own command, New Music Browser Tab.
    for kind in PanelKind::ALL
        .into_iter()
        .filter(|kind| *kind != PanelKind::Browser)
    {
        let spec = kind.spec();
        let label = match spec.instances {
            Instances::Multiple => format!("New {}", spec.title),
            Instances::Single => spec.title.to_string(),
        };
        let open = spec.instances == Instances::Single
            && workspace
                .upgrade()
                .is_some_and(|w| w.read(cx).is_open(kind, cx));
        let workspace = workspace.clone();
        menu = menu.item(
            PopupMenuItem::new(label)
                .when(kind == PanelKind::Queue, |item| {
                    item.action(Box::new(ShowQueue))
                })
                .checked(open)
                .on_click(move |_, w, cx| {
                    let place = region.map(Place::Region);
                    let _ = workspace.update(cx, |s, cx| s.open_panel(kind, place, w, cx));
                }),
        );
    }
    menu
}

/// A tab's menu: what applies to this panel instance. Arranging panels is
/// direct: drag a tab onto another group, or toward an edge to split.
fn tab_menu(
    panel: &Entity<Panel>,
    menu: PopupMenu,
    _: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let address = browser_of(panel, cx).and_then(|b| {
        let b = b.read(cx);
        crate::browse::location::physical_address(&b.location, b.page.as_ref())
            .map(|p| p.display().to_string())
    });
    Panel::menu(panel, menu, cx)
        .when_some(address, |menu, path| {
            menu.item(
                PopupMenuItem::new("Copy Address").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                }),
            )
        })
        .separator()
        .item(Panel::close_item(panel, cx))
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::theme::sync_window(window, cx);
        let full_results = self.search_visible && self.search.read(cx).full_results();
        let covered = full_results || self.settings.is_some();
        if self.dock_covered != covered {
            self.dock_covered = covered;
            self.sync_panel_display(cx);
        }
        let m = *materials(cx);
        let player = self.services.player.read(cx);
        let resizable = player.timeline() == crate::playback::player::Timeline::Waveform;
        let player_height = player.allocated_height(self.overview_height);
        let minimum = self.dock.read(cx).min_size(cx);
        let dock = AnyView::from(self.dock.clone());
        // Cached drawing omits descendants from subsequent accessibility trees.
        let dock = if window.is_a11y_active() {
            dock.into_any_element()
        } else {
            dock.cached(StyleRefinement::default().size_full())
                .into_any_element()
        };
        let workspace = v_flex()
            .key_context("Dekzer")
            .on_drop(cx.listener(
                |s, paths: &gpui::ExternalPaths, window, cx| match paths.paths() {
                    [path] => s.open_argument(path.clone(), window, cx),
                    _ => window.push_notification("Drop one file or folder to open it.", cx),
                },
            ))
            .when(!self.quitting, |workspace| {
                workspace.track_focus(&self.focus)
            })
            .size_full()
            .bg(if m.canvas.a < 1. {
                transparent_black()
            } else {
                m.canvas
            })
            .text_color(m.text)
            .text_size(px(crate::ui::theme::size::text()))
            .on_action(|_: &UndoEdit, w, cx| {
                crate::editing::travel(library_core::store::Direction::Undo, w, cx)
            })
            .on_action(|_: &RedoEdit, w, cx| {
                crate::editing::travel(library_core::store::Direction::Redo, w, cx)
            })
            .on_action(cx.listener(|s, _: &OpenFolder, w, cx| {
                let browser = s.ensure_browser(w, cx);
                browser.update(cx, |b, cx| b.choose(w, cx))
            }))
            .on_action(cx.listener(|s, _: &GoBack, w, cx| {
                if let Some(b) = s.browser(cx) {
                    s.reveal_active_browser(w, cx);
                    b.update(cx, |b, cx| b.back(w, cx))
                }
            }))
            .on_action(cx.listener(|s, _: &GoForward, w, cx| {
                if let Some(b) = s.browser(cx) {
                    s.reveal_active_browser(w, cx);
                    b.update(cx, |b, cx| b.forward(w, cx))
                }
            }))
            .on_action(cx.listener(|s, _: &GoUp, w, cx| {
                if let Some(b) = s.browser(cx) {
                    s.reveal_active_browser(w, cx);
                    b.update(cx, |b, cx| b.up(w, cx))
                }
            }))
            .on_action(cx.listener(|s, _: &PreviousDestination, w, cx| {
                if let Some(b) = s.browser(cx) {
                    b.update(cx, |b, cx| b.step_sequence(None, false, w, cx));
                }
            }))
            .on_action(cx.listener(|s, _: &NextDestination, w, cx| {
                if let Some(b) = s.browser(cx) {
                    b.update(cx, |b, cx| b.step_sequence(None, true, w, cx));
                }
            }))
            .on_action(cx.listener(|s, _: &PreviousRelease, w, cx| {
                if let Some(b) = s.browser(cx) {
                    b.update(cx, |b, cx| {
                        b.step_sequence(
                            Some(crate::browse::browser::SequenceKind::Release),
                            false,
                            w,
                            cx,
                        )
                    });
                }
            }))
            .on_action(cx.listener(|s, _: &NextRelease, w, cx| {
                if let Some(b) = s.browser(cx) {
                    b.update(cx, |b, cx| {
                        b.step_sequence(
                            Some(crate::browse::browser::SequenceKind::Release),
                            true,
                            w,
                            cx,
                        )
                    });
                }
            }))
            .on_action(cx.listener(|s, _: &Refresh, w, cx| {
                if let Some(b) = s.browser(cx) {
                    b.update(cx, |b, cx| b.reload(w, cx))
                }
            }))
            .on_action(
                cx.listener(|s, _: &ToggleLeftDock, w, cx| {
                    s.toggle_dock(DockPlacement::Left, w, cx)
                }),
            )
            .on_action(cx.listener(|s, _: &ToggleRightDock, w, cx| {
                s.toggle_dock(DockPlacement::Right, w, cx)
            }))
            .on_action(cx.listener(|s, _: &FocusLocation, w, cx| {
                s.hide_suggestions(cx);
                s.ensure_browser(w, cx);
                s.reveal_active_browser(w, cx);
                let address = s
                    .browser(cx)
                    .and_then(|b| b.read(cx).address.as_ref()?.upgrade());
                if let Some(bar) = address {
                    bar.update(cx, |bar, cx| bar.edit(w, cx));
                }
            }))
            .on_action(cx.listener(|s, _: &SearchLibrary, w, cx| s.open_search(w, cx)))
            .on_action(cx.listener(|s, _: &FindTrack, w, cx| {
                s.open_filter(w, cx);
            }))
            .on_action(cx.listener(|s, _: &NewBrowserTab, w, cx| {
                let state = s
                    .browser(cx)
                    .map(|b| BrowserPane::new_tab_state(b.read(cx), cx));
                s.open_browser(None, state, None, w, cx);
            }))
            .on_action(cx.listener(|s, _: &SplitRight, w, cx| {
                if let Some(panel) = s.focused_panel(w, cx) {
                    s.split(&panel, gpui_kit::base::Placement::Right, w, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &SplitDown, w, cx| {
                if let Some(panel) = s.focused_panel(w, cx) {
                    s.split(&panel, gpui_kit::base::Placement::Bottom, w, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &CloseTab, w, cx| {
                if let Some(panel) = s.focused_panel(w, cx) {
                    s.close_instance(&panel, w, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &TogglePlaybackScope, _, cx| {
                s.services
                    .player
                    .update(cx, |p, cx| p.set_perspective(!p.full_program, cx))
            }))
            .on_action(cx.listener(|s, _: &PlayPause, _, cx| s.play_pause(cx)))
            .on_action(cx.listener(|s, _: &NextTrack, _, cx| {
                s.services
                    .player
                    .update(cx, |p, cx| p.command(Command::Step(1), cx))
            }))
            .on_action(cx.listener(|s, _: &PreviousTrack, _, cx| {
                s.services
                    .player
                    .update(cx, |p, cx| p.command(Command::Step(-1), cx))
            }))
            .on_action(cx.listener(|s, _: &ShowQueue, w, cx| {
                s.open_panel(PanelKind::Queue, None, w, cx);
            }))
            .on_action(cx.listener(|s, _: &ToggleLike, _, cx| {
                let targets = s.targets(cx);
                s.services
                    .catalog
                    .update(cx, |c, cx| c.toggle_like(targets, cx));
            }))
            .on_action(cx.listener(|s, _: &RateOne, _, cx| s.rate(1, cx)))
            .on_action(cx.listener(|s, _: &RateTwo, _, cx| s.rate(2, cx)))
            .on_action(cx.listener(|s, _: &RateThree, _, cx| s.rate(3, cx)))
            .on_action(cx.listener(|s, _: &RateFour, _, cx| s.rate(4, cx)))
            .on_action(cx.listener(|s, _: &RateFive, _, cx| s.rate(5, cx)))
            .on_action(cx.listener(|s, _: &ClearRating, _, cx| s.rate(0, cx)))
            .on_action(cx.listener(|s, _: &ExtendUp, _, cx| s.extend_selection(-1, cx)))
            .on_action(cx.listener(|s, _: &ExtendDown, _, cx| s.extend_selection(1, cx)))
            .on_action(cx.listener(|s, _: &MovePlaylistUp, _, cx| s.move_selection(false, cx)))
            .on_action(cx.listener(|s, _: &MovePlaylistDown, _, cx| s.move_selection(true, cx)))
            .on_action(cx.listener(|s, _: &RemoveFromPlaylist, _, cx| {
                let Some(b) = s.browser(cx) else { return };
                let t = b.read(cx).table.read(cx);
                if let Targets::Keys(Scope::Playlist(p), entries) =
                    t.delegate().targets(None, t.selected_row())
                    && !entries.is_empty()
                {
                    s.services.catalog.update(cx, |c, cx| {
                        c.remove_entries(p, library_core::store::EntryId::from_keys(&entries), cx)
                    });
                }
            }))
            .on_action(cx.listener(|s, _: &NewPlaylist, _, cx| {
                s.services
                    .catalog
                    .update(cx, |c, cx| c.new_playlist(Targets::Tracks(vec![]), cx));
            }))
            .on_action(cx.listener(|s, _: &AddMusicFolder, w, cx| s.add_music_folder(w, cx)))
            .on_action(cx.listener(|s, _: &HideToTray, w, cx| s.hide_to_tray(w, cx)))
            .on_action(cx.listener(|s, _: &OpenSettings, w, cx| s.open_settings(None, w, cx)))
            .on_action(cx.listener(|s, _: &Quit, w, cx| s.quit(w, cx)))
            .on_action(cx.listener(|s, _: &PlaySelected, w, cx| {
                let Some(browser) = s.browser(cx) else { return };
                if browser.read(cx).listing_shelf() {
                    browser.update(cx, |b, cx| {
                        let ix = b.discs.read(cx).selected_row().unwrap_or(0);
                        b.show_disc(ix, w, cx);
                    });
                } else {
                    browser.update(cx, |b, cx| {
                        let t = b.table.read(cx);
                        b.activate(
                            t.delegate()
                                .cursor_row(t.selected_row())
                                .unwrap_or_else(|| t.delegate().first_track()),
                            w,
                            cx,
                        );
                    });
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| s.finish_player_resize(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| s.finish_player_resize(cx)),
            )
            .on_drag_move(cx.listener(|s, e: &DragMoveEvent<PlayerResize>, _, cx| {
                // Measured from the press, so the edge keeps its place
                // under the pointer, at a limit and back from it.
                let Some((origin, start)) = s.player_resize else {
                    return;
                };
                let height = (start + f32::from(origin - e.event.position.y))
                    .clamp(OVERVIEW_MIN, OVERVIEW_MAX);
                if height != s.overview_height {
                    s.overview_height = height;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("workspace-region")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .map(|area| {
                        if let Some(settings) = self.settings.clone() {
                            area.child(settings)
                        } else if full_results {
                            // Full results replace the workspace. Their top row is
                            // the caption, as the panes' headers are.
                            area.child(
                                v_flex()
                                    .size_full()
                                    .bg(m.canvas)
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(crate::ui::theme::metrics().header))
                                            .flex_shrink_0()
                                            .bg(m.chrome)
                                            .window_control_area(WindowControlArea::Drag),
                                    )
                                    .child(div().flex_1().min_h_0().child(self.search.clone())),
                            )
                        } else {
                            area.child(
                                div()
                                    .id("workspace-viewport")
                                    .role(Role::Group)
                                    .aria_label("Workspace panels")
                                    .size_full()
                                    .overflow_scroll()
                                    .track_scroll(&self.dock_scroll)
                                    .child(
                                        div()
                                            .size_full()
                                            .min_w(minimum.width)
                                            .min_h(minimum.height)
                                            .child(dock),
                                    ),
                            )
                            .child(
                                div().absolute().inset_0().child(
                                    Scrollbar::new(&self.dock_scroll)
                                        .mode(ScrollbarMode::Always)
                                        .viewport_from_layout(),
                                ),
                            )
                        }
                    })
                    .child(self.leading_corner(cx))
                    .child(self.trailing_corner(window, cx))
                    .when(self.search_open && self.settings.is_none(), |area| {
                        area.child(self.search_field(window, cx))
                    }),
            )
            .child(
                div()
                    .id("player-slot")
                    .role(Role::Group)
                    .aria_label("Player bar")
                    .h(px(player_height))
                    .flex_shrink_0()
                    .relative()
                    .border_t_1()
                    .border_color(m.line)
                    .child(self.services.player.clone())
                    .when(resizable, |player| {
                        // The top edge of the overview waveform's player
                        // resizes it.
                        player.child(
                            div()
                                .id("player-edge")
                                .absolute()
                                .top(px(-3.))
                                .left_0()
                                .right_0()
                                .h(px(6.))
                                .cursor_row_resize()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|s, e: &MouseDownEvent, _, _| {
                                        s.player_resize = Some((e.position.y, s.overview_height));
                                    }),
                                )
                                .on_drag(PlayerResize, |_, _, _, cx| cx.new(|_| PlayerResize)),
                        )
                    }),
            )
            .when_some(self.playing_artwork.as_ref(), |shell, (viewer, _)| {
                shell.child(div().absolute().inset_0().child(viewer.clone()))
            })
            .into_any_element();
        if !self.quitting {
            return workspace;
        }
        // Keep the workspace visible. The focused sibling fences mouse and
        // keyboard input away from the captured layout and transport queue.
        div()
            .size_full()
            .relative()
            .child(workspace)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .track_focus(&self.focus)
                    .capture_key_down(|_, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                    })
                    .when(self.show_save_status, |shield| {
                        shield.child(
                            div()
                                .absolute()
                                .bottom_2()
                                .right_2()
                                .px_3()
                                .py_1()
                                .rounded_md()
                                .bg(m.chrome)
                                .text_color(m.text_muted)
                                .id("saving-workspace")
                                .role(Role::Status)
                                .aria_label("Saving changes…")
                                .child("Saving changes…"),
                        )
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{LAYOUT_VERSION, PanelRecord, current_layout, seed};

    #[test]
    fn new_instances_start_from_the_last_chosen_settings() {
        let preference = serde_json::json!({"axes": "Polar"});
        let mut fresh = PanelRecord::default();
        seed(&mut fresh, Some(&preference));
        assert_eq!(fresh.state, preference);
        let own = serde_json::json!({"axes": "XY"});
        let mut restored = PanelRecord {
            state: own.clone(),
            ..Default::default()
        };
        seed(&mut restored, Some(&preference));
        assert_eq!(restored.state, own);
        let mut untouched = PanelRecord::default();
        seed(&mut untouched, None);
        assert!(untouched.state.is_null());
    }
    use gpui_kit::component::dock::DockAreaState;

    #[test]
    fn only_a_layout_of_this_version_is_restored() {
        let layout = |version| DockAreaState {
            version,
            ..Default::default()
        };
        assert!(current_layout(Some(layout(Some(LAYOUT_VERSION)))).is_some());
        assert!(current_layout(Some(layout(Some(LAYOUT_VERSION - 1)))).is_none());
        assert!(current_layout(Some(layout(None))).is_none());
        assert!(current_layout(None).is_none());
    }
}
