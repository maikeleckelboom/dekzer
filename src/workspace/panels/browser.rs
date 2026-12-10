//! The Music Browser: a content panel showing a folder, a collection, a disc
//! or release, Favorites or a playlist.
//!
//! Every instance is its own [`Browser`] with its own location, history,
//! search, selection, scroll position, view mode and column layouts. The
//! catalog, the player and the Files tree are shared.
use super::{Content, Panel, PanelContent, PanelSpec, Router, Services};
use crate::ui::header::HeaderContext;
use crate::{
    browse::browser::{Browser, Route, SavedVisit, SequenceKind, music_home},
    browse::collection::{ReleaseLayout, ViewMode, ViewPrefs},
    browse::location::LocationBar,
    browse::table::{Layouts, queue_targets},
    catalog::Location,
    playback::player::Player,
    ui::theme::{materials, size},
};
use audio_core::Command;
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable, ElementExt, Icon, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
        input::Input,
        menu::{DropdownMenu, PopupMenu, PopupMenuItem},
        v_flex,
    },
    prelude::*,
    *,
};
use serde::{Deserialize, Serialize};
use std::{cell::Cell, path::PathBuf, rc::Rc};

mod disc_navigator;

gpui_kit::actions!(music_browser, [ToggleSingleColumn]);

pub(super) static SPEC: PanelSpec = PanelSpec {
    key: "dekzer.browser",
    minimum_content: |metrics| {
        size(
            ToolbarLayout::fixed_with(true, metrics.icon_button) + PICKER_MIN + ADDRESS_MIN,
            2. * metrics.header + metrics.heading + metrics.row,
        )
    },
    title: "Music Browser",
    instances: super::Instances::Multiple,
    // Tracks read on one line from here, so sidebars yield to their own
    // operating widths before the browser narrows further.
    comfortable_width: Some(|_| crate::browse::table::LISTING_ARTIST_COLUMN),
    build: |services, record, window, cx| {
        let state: BrowserState = record.state();
        Content::Browser(BrowserPane::new(services, state, window, cx))
    },
};

/// What a Music Browser keeps between sessions.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserState {
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_visits"
    )]
    pub(crate) back: Vec<SavedVisit>,
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_visits"
    )]
    pub(crate) forward: Vec<SavedVisit>,
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_visits"
    )]
    pub(crate) recent: Vec<SavedVisit>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_current"
    )]
    pub(crate) current: Option<SavedVisit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefs: Option<ViewPrefs>,
    /// The folder shown, or the last one while a library view is shown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// The Place Files shows the folder under.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layouts: Option<Layouts>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub filter_open: bool,
    /// How the artwork reader presents a release.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reader: Option<crate::artwork::viewer::Preferences>,
}
fn read_visits<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<SavedVisit>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value::<Vec<serde_json::Value>>(value)
        .unwrap_or_default()
        .into_iter()
        .filter_map(read_visit)
        .collect())
}
fn read_current<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<SavedVisit>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(read_visit(value))
}

fn read_visit(value: serde_json::Value) -> Option<SavedVisit> {
    let mut visit: SavedVisit = serde_json::from_value(value).ok()?;
    if !visit.route.location.is_folder() {
        visit.subfolders = None;
    }
    Some(visit)
}

pub struct BrowserPane {
    pub browser: Entity<Browser>,
    router: Entity<Router>,
    _address: Entity<LocationBar>,
}

impl BrowserPane {
    fn new(services: &Services, state: BrowserState, window: &mut Window, cx: &mut App) -> Self {
        let state = match crate::browse::places::fixture_root() {
            Some(root) => state.confined_to(root),
            None => state,
        };
        let template = services.router.read(cx).template.clone();
        let layouts = state
            .layouts
            .clone()
            .map(Layouts::validate)
            .unwrap_or(template.layouts);
        let prefs = state.prefs.unwrap_or(template.prefs);
        let folders = services.files.read(cx).folders.clone();
        let (player, catalog) = (services.player.clone(), services.catalog.clone());
        let browser = cx.new(|cx| {
            let mode = prefs.mode;
            let mut b = Browser::new(player, catalog, folders, layouts, prefs, window, cx);
            b.path = state.folder.unwrap_or_else(music_home);
            b.tree_root = state.root.clone();
            let current = state.current.unwrap_or_else(|| {
                let mut visit =
                    SavedVisit::new(Route::new(Location::Folder(b.path.clone()), None), mode);
                visit.root = state.root;
                visit
            });
            b.restore_history(state.back, state.forward, state.recent);
            b.restore_visit(current, window, cx);
            b.filter_open = state.filter_open;
            b.reader = state.reader.unwrap_or_default();
            b
        });
        // Each browser edits its own path, in its own header.
        let address = cx.new(|cx| LocationBar::new(browser.clone(), window, cx));
        browser.update(cx, |b, cx| {
            b.address = Some(address.downgrade());
            b.router = Some(services.router.clone());
            b.tree.update(cx, |t, _| {
                t.delegate_mut().router = Some(services.router.clone())
            });
            b.discs.update(cx, |t, _| {
                t.delegate_mut().router = Some(services.router.clone())
            });
        });
        Self {
            browser,
            router: services.router.clone(),
            _address: address,
        }
    }
    /// What this instance saves, and what a new instance opened from it
    /// starts with.
    pub fn state(browser: &Browser, cx: &App) -> BrowserState {
        let (back, forward, recent) = browser.saved_history();
        BrowserState {
            back,
            forward,
            recent,
            current: Some(browser.saved_visit(cx)),
            folder: (!browser.path.as_os_str().is_empty()).then(|| browser.path.clone()),
            root: browser.tree_root.clone(),
            prefs: Some(browser.prefs.clone()),
            layouts: Some(browser_layouts(browser, cx)),
            filter_open: browser.filter_open,
            reader: (browser.reader != Default::default()).then_some(browser.reader),
        }
    }
    pub fn new_tab_state(browser: &Browser, cx: &App) -> BrowserState {
        let mut visit = SavedVisit::new(browser.route(), browser.prefs.mode);
        visit.root = browser.tree_root.clone();
        visit.subfolders = browser.location.is_folder().then_some(browser.subfolders);
        visit.query = browser.search.read(cx).value().to_string();
        BrowserState {
            current: Some(visit),
            folder: (!browser.path.as_os_str().is_empty()).then(|| browser.path.clone()),
            root: browser.tree_root.clone(),
            prefs: Some(browser.prefs.clone()),
            layouts: Some(browser_layouts(browser, cx)),
            ..Default::default()
        }
    }
}

impl BrowserState {
    /// Keeps only the folders and visits inside a qualification fixture
    /// root; the browser's folder falls back to the root itself.
    fn confined_to(mut self, root: &std::path::Path) -> Self {
        use crate::browse::places::is_inside;
        let before = (self.back.len(), self.forward.len(), self.recent.len());
        let outside = self
            .folder
            .as_deref()
            .is_some_and(|path| !is_inside(path, root))
            | self
                .root
                .as_deref()
                .is_some_and(|path| !is_inside(path, root))
            | self
                .current
                .as_ref()
                .is_some_and(|visit| !visit.is_within(root));
        self.folder = Some(
            self.folder
                .take()
                .filter(|path| is_inside(path, root))
                .unwrap_or_else(|| root.into()),
        );
        self.root = self.root.take().filter(|path| is_inside(path, root));
        self.current = self.current.take().filter(|visit| visit.is_within(root));
        self.back.retain(|visit| visit.is_within(root));
        self.forward.retain(|visit| visit.is_within(root));
        self.recent.retain(|visit| visit.is_within(root));
        if outside || before != (self.back.len(), self.forward.len(), self.recent.len()) {
            eprintln!(
                "Qualification dropped saved browser places outside the fixture root {}",
                root.display()
            );
        }
        self
    }
}

fn browser_layouts(browser: &Browser, cx: &App) -> Layouts {
    let mut layouts = browser.table.read(cx).delegate().layouts.clone();
    layouts.shelf = browser.discs.read(cx).delegate().shelf_layout.clone();
    layouts.artist_credits = browser
        .discs
        .read(cx)
        .delegate()
        .artist_credit_layout
        .clone();
    layouts
}

/// Where the browser can go from here: its history, the enclosing location
/// and the neighboring discs or releases. Mouse buttons and shortcuts reach
/// the same places; this keeps them discoverable and accessible.
fn go_menu(browser: &Entity<Browser>, mut menu: PopupMenu, cx: &App) -> PopupMenu {
    use crate::workspace::shell::{GoBack, GoForward, GoUp, NextDestination, PreviousDestination};
    let b = browser.read(cx);
    let target = |action: &str, target: Option<String>| match target {
        Some(target) => format!("{action} · {target}"),
        None => action.to_owned(),
    };
    for (forward, name) in [(false, "Back"), (true, "Forward")] {
        let destination = b.history_label(forward, cx);
        let enabled = destination.is_some();
        let browser = browser.clone();
        let action: Box<dyn Action> = if forward {
            Box::new(GoForward)
        } else {
            Box::new(GoBack)
        };
        menu = menu.item(
            PopupMenuItem::new(target(name, destination))
                .action(action)
                .disabled(!enabled)
                .on_click(move |_, w, cx| {
                    browser.update(cx, |b, cx| {
                        if forward {
                            b.forward(w, cx)
                        } else {
                            b.back(w, cx)
                        }
                    })
                }),
        );
    }
    if b.up_in_toolbar() {
        let up = browser.clone();
        menu = menu.item(
            PopupMenuItem::new(target("Up", b.up_label(cx)))
                .action(Box::new(GoUp))
                .disabled(!b.can_go_up())
                .on_click(move |_, w, cx| up.update(cx, |b, cx| b.up(w, cx))),
        );
    }
    let axis = b.sequence_kind();
    let extra_axis = axis
        .filter(|kind| *kind == SequenceKind::Disc)
        .map(|_| SequenceKind::Release);
    let mut separated = false;
    for kind in axis.into_iter().chain(extra_axis) {
        for next in [false, true] {
            let Some(target) = b.sequence_label(kind, next) else {
                continue;
            };
            if !separated {
                menu = menu.separator();
                separated = true;
            }
            let browser = browser.clone();
            let item = PopupMenuItem::new(format!("{} · {target}", kind.action(next))).on_click(
                move |_, w, cx| {
                    browser.update(cx, |b, cx| b.step_sequence(Some(kind), next, w, cx));
                },
            );
            // The shortcut steps along the first axis this place offers.
            let item = match (Some(kind) == axis, next) {
                (true, false) => item.action(Box::new(PreviousDestination)),
                (true, true) => item.action(Box::new(NextDestination)),
                _ => item,
            };
            menu = menu.item(item);
        }
    }
    menu
}

/// The panel menu: play or queue what the browser shows, go somewhere from
/// it, and act on the place itself. Tab commands live on the tab.
fn browser_menu(
    browser: &Entity<Browser>,
    player: &Entity<Player>,
    mut menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    use crate::catalog::Page;
    let b = browser.read(cx);
    let table = b.table.read(cx).delegate();
    let empty = table.is_empty();
    let location = b.location.clone();
    let catalog = b.catalog.clone();
    let in_library = catalog
        .read(cx)
        .collections
        .iter()
        .any(|c| b.path.starts_with(&c.root.path));
    use crate::analysis::host::presentation::Preparation;
    let instance = catalog.read(cx).instance;
    let name = b.title(cx);
    let prepare = b
        .program_page()
        .and_then(|page| Preparation::program(instance, &page, name.clone()))
        .or_else(|| {
            let (scope, noun) = match location {
                Location::Playlist(id) => (analysis_core::Scope::Playlist(id), "Playlist"),
                Location::Library(Some(id)) => (analysis_core::Scope::Collection(id), "Collection"),
                Location::Library(None) => (analysis_core::Scope::Library, "Library"),
                _ => return None,
            };
            Some(Preparation::catalog(instance?, scope, name, noun))
        });
    let filtered = (!b.listing_tree())
        .then(|| table.filtered_preparation())
        .flatten();
    let go = browser.clone();
    let go_submenu = move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
        let go = go.clone();
        menu.separator()
            .submenu("Go", window, cx, move |menu, _, cx| go_menu(&go, menu, cx))
    };
    let b = browser.read(cx);
    let table = b.table.read(cx).delegate();
    if b.listing_tree() {
        let targets = b.tree_visible_tracks(cx);
        let empty = targets.is_empty();
        for (label, shuffle) in [
            ("Play Visible Tracks", false),
            ("Shuffle Visible Tracks", true),
        ] {
            let (targets, catalog, player) = (targets.clone(), catalog.clone(), player.clone());
            menu = menu.item(PopupMenuItem::new(label).disabled(empty).on_click(
                move |_, _, cx| {
                    queue_targets(
                        &catalog,
                        &player,
                        targets.clone(),
                        move |selection| Command::PlayList(selection, shuffle),
                        cx,
                    );
                },
            ));
        }
        let (catalog, player) = (catalog.clone(), player.clone());
        menu = menu.item(
            PopupMenuItem::new("Add Visible Tracks to Queue")
                .disabled(empty)
                .on_click(move |_, _, cx| {
                    queue_targets(&catalog, &player, targets.clone(), Command::Enqueue, cx)
                }),
        );
        let refresh = browser.clone();
        return go_submenu(menu, window, cx).separator().item(
            PopupMenuItem::new("Refresh")
                .action(Box::new(crate::workspace::shell::Refresh))
                .on_click(move |_, w, cx| refresh.update(cx, |b, cx| b.reload(w, cx))),
        );
    }
    let shuffle_table = b.table.clone();
    let add_table = b.table.clone();
    let add_player = player.clone();
    let add_catalog = catalog.clone();
    let refresh = browser.clone();
    let folder = b.path.clone();
    // The page shown: a disc, or every disc of a release.
    let page = b.program_page();
    let release = match &page {
        Some(Page::Release(_)) => None,
        _ => b.release_key().map(Page::Release),
    };
    let playing = player
        .read(cx)
        .playing_entry()
        .filter(|e| match &page {
            Some(Page::Disc(id)) => table.page_contains(id, &e.track),
            Some(Page::Release(_)) => table.lists(&e.track),
            None => false,
        })
        .cloned();
    let cd_table = b.table.clone();
    let release_table = b.table.clone();
    let collection =
        b.can_list_discs() && !matches!(b.location, Location::Artist { .. } | Location::Releases);
    let play_label = match &page {
        Some(Page::Disc(_)) => "Play Disc",
        Some(Page::Release(_)) => "Play Release",
        None if collection => "Play Collection",
        None => "Play All",
    };
    let menu = menu.when_some(playing, |menu, mut entry| {
        entry.disc_context = library_core::library::DiscContext::Selected;
        let player = player.clone();
        menu.item(
            PopupMenuItem::new("Continue This Disc").on_click(move |_, _, cx| {
                player.update(cx, |_, cx| {
                    cx.emit(crate::playback::player::PlayerEvent::ContinueDisc(
                        entry.clone(),
                    ))
                })
            }),
        )
    });
    let menu = menu
        .item(
            PopupMenuItem::new(play_label)
                .disabled(empty && page.is_none())
                .on_click(move |_, _, cx| match &page {
                    Some(page) => cd_table.update(cx, |t, cx| t.delegate().play_page(page, cx)),
                    None if collection => {
                        cd_table.update(cx, |t, cx| t.delegate().play_collection(cx))
                    }
                    None => cd_table.update(cx, |t, cx| t.delegate().play_all(false, cx)),
                }),
        )
        .when_some(release, |menu, release| {
            menu.item(
                PopupMenuItem::new("Play Release").on_click(move |_, _, cx| {
                    release_table.update(cx, |t, cx| t.delegate().play_page(&release, cx))
                }),
            )
        })
        .item(
            PopupMenuItem::new("Shuffle All")
                .disabled(empty)
                .on_click(move |_, _, cx| {
                    shuffle_table.update(cx, |t, cx| t.delegate().play_all(true, cx))
                }),
        )
        .item(
            PopupMenuItem::new("Add All to Queue")
                .disabled(empty)
                .on_click(move |_, _, cx| {
                    queue_targets(
                        &add_catalog,
                        &add_player,
                        add_table.read(cx).delegate().all_targets(),
                        Command::Enqueue,
                        cx,
                    )
                }),
        );
    let artwork = b.is_page().then(|| b.artwork.is_some());
    let toggle = browser.clone();
    let menu = menu.when_some(artwork, |menu, shown| {
        menu.item(
            PopupMenuItem::new(if shown { "Show Tracks" } else { "Show Artwork" }).on_click(
                move |_, w, cx| {
                    toggle.update(cx, |b, cx| {
                        if shown {
                            b.close_artwork(w, cx)
                        } else {
                            b.show_artwork(w, cx)
                        }
                    })
                },
            ),
        )
        .menu_with_check(
            "Single column",
            b.prefs.release_layout == ReleaseLayout::Single,
            Box::new(ToggleSingleColumn),
        )
    });
    // Analysis is an occasional command: after listening, before navigation.
    let menu = if filtered.is_some() || prepare.is_some() {
        let menu = menu.separator();
        let menu = menu.when_some(filtered, |menu, p| p.items(menu, window, cx));
        menu.when_some(prepare, |menu, p| p.items(menu, window, cx))
    } else {
        menu
    };
    let menu = go_submenu(menu, window, cx).separator();
    match location {
        Location::Folder(_) => menu
            .when(!in_library, |menu| {
                menu.item(
                    PopupMenuItem::new("Add Folder to Library").on_click(move |_, _, cx| {
                        catalog.update(cx, |c, cx| c.add_root(folder.clone(), cx))
                    }),
                )
            })
            .item(
                PopupMenuItem::new("Refresh")
                    .action(Box::new(crate::workspace::shell::Refresh))
                    .on_click(move |_, w, cx| refresh.update(cx, |b, cx| b.reload(w, cx))),
            ),
        Location::Library(root) | Location::Disc { root, .. } | Location::Release { root, .. } => {
            menu.item(
                PopupMenuItem::new(if root.is_some() {
                    "Rescan Collection"
                } else {
                    "Rescan Collections"
                })
                .action(Box::new(crate::workspace::shell::Refresh))
                .on_click(move |_, w, cx| refresh.update(cx, |b, cx| b.reload(w, cx))),
            )
        }
        Location::Playlist(id) => {
            let name = catalog
                .read(cx)
                .playlist(id)
                .map(|p| p.name.clone())
                .unwrap_or_default();
            crate::browse::playlists::playlist_editing(menu, &name, id, catalog, window, cx)
        }
        Location::Artist { id, .. } => {
            let origin = browser.read(cx).list_focus(cx);
            menu.item(
                PopupMenuItem::new("Organize Artist…").on_click(move |_, w, cx| {
                    origin.focus(w, cx);
                    crate::browse::artists::organize(catalog.clone(), id, w, cx);
                }),
            )
        }
        Location::Liked
        | Location::RecentlyPlayed
        | Location::Collections
        | Location::Playlists
        | Location::Artists
        | Location::Artwork { .. }
        | Location::Releases => menu,
    }
}

/// What the browser is doing, when it is worth showing: a slow folder scan or
/// a collection being indexed.
fn activity(b: &Browser, cx: &App) -> Option<crate::ui::activity::Activity> {
    let catalog = b.catalog.read(cx);
    if b.busy && b.slow {
        let n = b.count;
        return Some(crate::ui::activity::Activity::running(
            "browser-activity",
            format!("Scanning · {n} {}", if n == 1 { "track" } else { "tracks" }),
        ));
    }
    match &b.location {
        Location::Library(Some(r)) => catalog.collection(*r).and_then(|c| c.status),
        Location::Library(None) => catalog
            .collections
            .iter()
            .filter(|c| catalog.is_scanning(c.root.id))
            .find_map(|c| c.status),
        _ => None,
    }
    .and_then(|status| status.activity("browser-activity"))
}

impl PanelContent for BrowserPane {
    fn view(&self) -> AnyView {
        self.browser.clone().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.browser.read(cx).list_focus(cx)
    }
    fn title(&self, cx: &App) -> SharedString {
        self.browser.read(cx).title(cx).into()
    }
    fn save(&self, cx: &App) -> serde_json::Value {
        serde_json::to_value(BrowserPane::state(self.browser.read(cx), cx)).unwrap_or_default()
    }
    fn set_presented(&self, presented: bool, cx: &mut App) {
        self.browser.update(cx, |b, cx| {
            b.presented = presented;
            if let Some(library) = &b.visual_library {
                library.update(cx, |l, cx| l.set_presented(presented, cx));
            }
            if let Some(reader) = &b.artwork {
                reader
                    .viewer
                    .update(cx, |v, cx| v.set_presented(presented, cx));
            }
            b.table.update(cx, |t, cx| {
                t.delegate_mut().present_thumbnails(presented, cx)
            });
        });
    }
    fn focused(&self, _: &mut Window, cx: &mut App) {
        let browser = self.browser.clone();
        self.router
            .update(cx, |r, cx| r.set_active(Some(&browser), cx));
    }
    fn header(&self, header: HeaderContext, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        let browser = self.browser.clone();
        Some(
            container_query(move |size, window, cx| {
                browser.update(cx, |b, cx| b.bar(size.width, header.clone(), window, cx))
            })
            .flex_1()
            .h_full()
            .into_any_element(),
        )
    }
    fn names_itself(&self) -> bool {
        true
    }
    fn watch(&self, cx: &mut Context<Panel>) -> Vec<Subscription> {
        vec![
            cx.observe(&self.browser, |pane, _, cx| pane.refresh(cx)),
            cx.subscribe(
                &self.browser,
                |_, _, _: &crate::browse::browser::ViewChanged, cx| {
                    cx.emit(super::PanelRequest::Changed)
                },
            ),
        ]
    }
}

/// The space between the toolbar's edge and its first and last controls.
const BAR_INSET: f32 = 6.;
/// The space between neighboring toolbar controls.
const CONTROL_GAP: f32 = 2.;
/// The space around work in progress in the toolbar's free space.
const ACTIVITY_INSET: f32 = 6.;
/// The space between the breadcrumb and the controls on either side.
const ADDRESS_GAP: f32 = size::GAP;
const PICKER_PADDING: f32 = 8.;
const VIEW_CHOICES: [(ViewMode, &str, IconName); 3] = [
    (ViewMode::Tracks, "Tracks", IconName::ListMusic),
    (ViewMode::Releases, "Releases", IconName::DiscAlbum),
    (ViewMode::Tree, "Tree", IconName::ListTree),
];
const SCOPE_CHOICES: [(bool, &str, IconName); 2] = [
    (false, "This folder only", IconName::Folder),
    (true, "Include subfolders", IconName::Folders),
];

#[derive(Clone, Copy)]
struct BrowserViews {
    mode: Option<ViewMode>,
    /// Whether Tracks is grouped by release, where it can be.
    grouped: Option<bool>,
    subfolders: Option<bool>,
    /// The presentations the destination offers.
    choices: &'static [ViewMode],
}

#[derive(Clone, Copy)]
struct ViewSelection {
    label: &'static str,
    option: &'static str,
    icon: IconName,
}

impl ViewSelection {
    fn width(self, window: &Window) -> Pixels {
        // The medium Kit button uses 1-rem icon and caret slots and two
        // half-rem gaps. Allow for the button border and layout rounding
        // on both sides of the measured label.
        crate::ui::theme::label_width(self.label.into(), px(size::text_small()), window)
            + window.rem_size() * 3.
            + px(2. * (PICKER_PADDING + 2.))
    }
}

impl BrowserViews {
    /// The views the destination offers, in their usual order.
    fn offered(self) -> impl Iterator<Item = (usize, (ViewMode, &'static str, IconName))> {
        VIEW_CHOICES
            .into_iter()
            .enumerate()
            .filter(move |(_, (mode, _, _))| self.choices.contains(mode))
    }

    fn selection(self) -> Option<ViewSelection> {
        if let Some(mode) = self.mode {
            let (_, label, icon) = VIEW_CHOICES
                .into_iter()
                .find(|(view, _, _)| *view == mode)?;
            Some(ViewSelection {
                label,
                option: label,
                icon,
            })
        } else {
            let (_, option, icon) = SCOPE_CHOICES[usize::from(self.subfolders?)];
            Some(ViewSelection {
                label: "Scope",
                option,
                icon,
            })
        }
    }

    fn menu(self, mut menu: PopupMenu, browser: &Entity<Browser>) -> PopupMenu {
        if let Some(mode) = self.mode {
            for (_, (value, name, _)) in self.offered() {
                let browser = browser.clone();
                menu =
                    menu.item(PopupMenuItem::new(name).checked(mode == value).on_click(
                        move |_, w, cx| browser.update(cx, |b, cx| b.view(value, w, cx)),
                    ));
            }
            if let Some(grouped) = self.grouped {
                let browser = browser.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new("Group by Release")
                        .checked(grouped)
                        .on_click(move |_, _, cx| {
                            browser.update(cx, |b, cx| b.set_grouped(!grouped, cx))
                        }),
                );
            }
            if self.subfolders.is_some() {
                menu = menu.separator();
            }
        }
        if let Some(include) = self.subfolders {
            menu = menu.label("Folder scope");
            for (value, name, _) in SCOPE_CHOICES {
                let browser = browser.clone();
                menu = menu.item(PopupMenuItem::new(name).checked(include == value).on_click(
                    move |_, w, cx| {
                        browser.update(cx, |b, cx| {
                            // Reapplying a scope would clear descendant overrides.
                            if b.subfolders != value {
                                b.set_subfolders(value, w, cx);
                            }
                        })
                    },
                ));
            }
        }
        menu
    }
}

/// The Music Browser toolbar has one composition at every width:
///
/// ```text
/// Breadcrumb ……………………………  Filter  View ▾  More
/// ```
///
/// History has no permanent buttons: the mouse's Back and Forward buttons,
/// Alt+Left and Alt+Right, and the panel menu's Go submenu reach it.
///
/// Width changes sizes, never the controls. The breadcrumb takes every
/// pixel the controls leave: it folds its earliest ancestors into a menu,
/// then truncates the current location. Once the breadcrumb reaches
/// [`ADDRESS_MIN`], so the current location stays identifiable, the view
/// picker's label truncates instead, down to [`PICKER_MIN`]. The dock
/// reserves both floors even while a different tab is selected.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ToolbarLayout {
    /// The breadcrumb's width.
    address: Pixels,
    /// The view picker's width, when the destination offers one.
    picker: Option<Pixels>,
}

/// The narrowest breadcrumb before the view picker gives way: room for the
/// Earlier locations button and the start of the current location.
const ADDRESS_MIN: f32 = 132.;
/// The narrowest view picker: its icon, caret and the start of its label.
const PICKER_MIN: f32 = 78.;

impl ToolbarLayout {
    /// Everything but the breadcrumb and the view picker: insets, the gap
    /// after the breadcrumb, Filter and the panel menu.
    const fn fixed_with(picker: bool, icon_button: f32) -> f32 {
        2. * BAR_INSET
            + ADDRESS_GAP
            + 2. * icon_button
            + (if picker { 2. } else { 1. }) * CONTROL_GAP
    }

    /// `picker` is the view picker's full width, when the destination
    /// offers one.
    fn new(width: Pixels, picker: Option<Pixels>) -> Self {
        Self::fit(width, picker, crate::ui::theme::metrics().icon_button)
    }

    /// The layout at a density whose icon buttons are `icon_button` wide.
    fn fit(width: Pixels, picker: Option<Pixels>, icon_button: f32) -> Self {
        let available = (width - px(Self::fixed_with(picker.is_some(), icon_button))).max(px(0.));
        let picker =
            picker.map(|full| (available - px(ADDRESS_MIN)).clamp(px(PICKER_MIN).min(full), full));
        Self {
            address: (available - picker.unwrap_or_default()).max(px(0.)),
            picker,
        }
    }

    /// The controls to the right of the breadcrumb.
    fn controls(self) -> Pixels {
        px(2. * crate::ui::theme::metrics().icon_button + CONTROL_GAP)
            + self
                .picker
                .map_or(px(0.), |picker| picker + px(CONTROL_GAP))
    }
}

#[derive(Clone)]
struct ViewFocus {
    view: FocusHandle,
    filter: FocusHandle,
    menu: FocusHandle,
}

/// The breadcrumb and the track list belong to the same history even when
/// the dock renders the breadcrumb in its own header.
fn browser_history<E: InteractiveElement>(surface: E, cx: &Context<Browser>) -> E {
    surface
        .on_mouse_down(
            MouseButton::Navigate(NavigationDirection::Back),
            cx.listener(|b, _, w, cx| b.back(w, cx)),
        )
        .on_mouse_down(
            MouseButton::Navigate(NavigationDirection::Forward),
            cx.listener(|b, _, w, cx| b.forward(w, cx)),
        )
}

impl Browser {
    /// The browser's controls in its pane's header: the location, which
    /// names the browser, then Filter, the view picker and the panel menu.
    fn bar(
        &self,
        width: Pixels,
        header: HeaderContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let m = *materials(cx);
        let browser = cx.entity();
        let focus = window
            .use_keyed_state(("view-focus", browser.entity_id()), cx, |_, cx| ViewFocus {
                view: cx.focus_handle(),
                filter: cx.focus_handle(),
                menu: cx.focus_handle(),
            })
            .read(cx)
            .clone();
        let views = self.header_views();
        let selection = views.selection();
        // A top-edge browser reserves its drag grip beside the location.
        let leading = px(header.leading_room());
        let layout = ToolbarLayout::new(
            (width - leading).max(px(0.)),
            selection.map(|selected| selected.width(window)),
        );
        // Work on the listed rows rests at the end of the free space after
        // the location. It is drawn over that space, so it takes no width
        // from the location or the controls, and it waits for room there.
        // An empty view shows the work in place of its rows instead.
        let free = window
            .use_keyed_state(("browser-free-space", browser.entity_id()), cx, |_, _| {
                Rc::new(Cell::new(px(0.)))
            })
            .read(cx)
            .clone();
        let activity = activity(self, cx)
            .filter(|_| self.listed_rows(cx) > 0)
            .filter(|_| {
                free.get() - leading >= px(crate::ui::activity::SIZE + 2. * ACTIVITY_INSET)
            });
        if let Some(address) = self.address.as_ref().and_then(WeakEntity::upgrade) {
            address.update(cx, |bar, cx| bar.set_width(layout.address, cx));
        }
        let address = self.address.as_ref().and_then(WeakEntity::upgrade);
        let editing = address.as_ref().is_some_and(|a| a.read(cx).is_editing());
        let player = self.table.read(cx).delegate().player.clone();
        let filter_applied = !self.search.read(cx).value().is_empty();
        let filter_shown = self.filter_shown(cx);
        h_flex()
            .id("browser-bar")
            .on_action(cx.listener(|b, _: &ToggleSingleColumn, _, cx| {
                let before = b.prefs.release_layout;
                let after = match before {
                    ReleaseLayout::Automatic => ReleaseLayout::Single,
                    ReleaseLayout::Single => ReleaseLayout::Automatic,
                };
                b.prefs.release_layout = after;
                let browser = cx.weak_entity();
                crate::editing::record(cx, "Change Release Columns", move |dir, _, cx| {
                    browser.update(cx, |b, cx| {
                        b.prefs.release_layout = *dir.values(&before, &after).1;
                        cx.emit(crate::browse::browser::ViewChanged);
                        cx.notify();
                    })?;
                    Ok(())
                });
                cx.emit(crate::browse::browser::ViewChanged);
                cx.notify();
            }))
            .map(|bar| browser_history(bar, cx))
            .w(width)
            .h_full()
            .flex_shrink_0()
            .items_center()
            .px(px(BAR_INSET))
            .overflow_hidden()
            // The location is as wide as its trail, so the space beside it
            // stays free; typing an address takes the whole width.
            .child(
                h_flex()
                    .map(|d| {
                        if editing {
                            d.w(layout.address)
                        } else {
                            d.max_w(layout.address)
                        }
                    })
                    .flex_shrink_0()
                    .h_full()
                    .min_w_0()
                    .items_center()
                    .children(address),
            )
            .child({
                let free = free.clone();
                header
                    .space()
                    .min_w(leading + px(ADDRESS_GAP))
                    .relative()
                    .when_some(activity, |space, activity| {
                        // The indicator's spot belongs to it, not to the
                        // window caption or the panel drag beneath.
                        space.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right(px(ACTIVITY_INSET))
                                .flex()
                                .items_center()
                                .child(div().occlude().child(activity)),
                        )
                    })
                    .on_prepaint(move |bounds, _, _| free.set(bounds.size.width))
            })
            .child(
                h_flex()
                    .id("browser-controls")
                    .w(layout.controls())
                    .flex_shrink_0()
                    .gap(px(CONTROL_GAP))
                    .items_center()
                    .child(
                        crate::ui::header::icon_button("open-filter")
                            .icon(
                                Icon::new(IconName::ListFilter)
                                    .size(px(size::ICON))
                                    // A filter that hides rows stays visible.
                                    .text_color(if filter_applied {
                                        m.accent
                                    } else {
                                        m.text_muted
                                    }),
                            )
                            // Pressed while the filter row is shown; the name
                            // stays the same in every state.
                            .toggled(filter_shown)
                            .track_focus(&focus.filter)
                            .tab_stop(true)
                            .accessibility_label("Filter this view")
                            // The accent says a filter hides rows; the
                            // tooltip names the command and its keys.
                            .tooltip_with_action(
                                if filter_applied {
                                    "Filtered: some rows are hidden"
                                } else {
                                    "Filter this view"
                                },
                                &crate::workspace::shell::FindTrack,
                                Some("Dekzer"),
                            )
                            .on_click(cx.listener(|b, _, w, cx| b.set_filter_open(true, w, cx))),
                    )
                    .when_some(layout.picker.zip(selection), |row, (picker, selected)| {
                        row.child(view_picker(
                            &browser,
                            views,
                            selected,
                            picker,
                            &focus.view,
                            m,
                        ))
                    })
                    .child(
                        crate::ui::header::icon_button("browser-menu")
                            .icon(
                                Icon::new(IconName::Ellipsis)
                                    .size(px(size::ICON))
                                    .text_color(m.text_muted),
                            )
                            .accessibility_label("Panel menu")
                            .track_focus(&focus.menu)
                            .tab_stop(true)
                            .tooltip("Panel menu")
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, w, cx| {
                                browser_menu(
                                    &browser,
                                    &player,
                                    menu.action_context(focus.menu.clone()),
                                    w,
                                    cx,
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    /// The rows of the table this browser lists in its current view.
    fn listed_rows(&self, cx: &App) -> usize {
        use gpui_kit::component::table::TableDelegate as _;
        if self.listing_tree() {
            self.tree.read(cx).delegate().rows_count(cx)
        } else if self.listing_shelf() {
            self.discs.read(cx).delegate().rows_count(cx)
        } else {
            self.table.read(cx).delegate().rows_count(cx)
        }
    }

    /// Whether the filter row is shown: once asked for, and for as long as
    /// a filter hides rows.
    fn filter_shown(&self, cx: &App) -> bool {
        self.filter_open || !self.search.read(cx).value().is_empty()
    }

    fn header_views(&self) -> BrowserViews {
        BrowserViews {
            mode: self
                .has_presentations()
                .then(|| self.presentation())
                .flatten(),
            grouped: self.grouping(),
            subfolders: self.folder_scope(),
            choices: self.presentations(),
        }
    }

    /// The filter field, in its own row below the toolbar, so opening it
    /// never moves the toolbar's controls.
    fn filter_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.filter_shown(cx) {
            return None;
        }
        let m = *materials(cx);
        let input = self.search.clone();
        let empty = input.read(cx).value().is_empty();
        let scope = self.tree_filter_scope();
        Some(
            h_flex()
                .id("browser-filter")
                .w_full()
                .h(px(crate::ui::theme::metrics().header))
                .flex_shrink_0()
                .pl(px(size::INSET))
                .pr(px(BAR_INSET))
                .gap(px(size::GAP))
                .items_center()
                .bg(m.canvas)
                .border_b_1()
                .border_color(m.line)
                .when_some(scope, |d, (scope, limit)| {
                    d.tooltip(move |w, cx| {
                        gpui_kit::component::tooltip::Tooltip::element(move |_, cx| {
                            crate::ui::tooltips::stacked(scope, limit, cx)
                        })
                        .build(w, cx)
                    })
                })
                .child(
                    Icon::new(IconName::ListFilter)
                        .size(px(size::ICON_SMALL))
                        .flex_shrink_0()
                        .text_color(if empty { m.text_faint } else { m.accent }),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&input)
                            .small()
                            .appearance(false)
                            .aria_label(scope.map_or("Filter this view", |(scope, _)| scope)),
                    ),
                )
                .child(
                    crate::ui::header::icon_button("close-filter")
                        .icon(
                            Icon::new(IconName::X)
                                .size(px(size::ICON_SMALL))
                                .text_color(m.text_muted),
                        )
                        .accessibility_label("Clear and close filter")
                        .tooltip("Clear and close filter")
                        .on_click(cx.listener(|b, _, w, cx| b.dismiss_filter(w, cx))),
                )
                .capture_key_down(cx.listener(|b, e: &KeyDownEvent, w, cx| {
                    if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                        b.dismiss_filter(w, cx);
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                }))
                .into_any_element(),
        )
    }
}

const PLAYLIST_ART: f32 = 104.;
const COMPACT_PLAYLIST_ART: f32 = 40.;
const PLAYLIST_PADDING: f32 = 16.;
const PLAYLIST_HEADER_ROOM: f32 = 460.;
const PAGE_EDGE: f32 = 4. + size::INSET;
/// A release's title beside its tracks.
/// A page at least this wide leads its tracks with larger artwork.
const STACKED_WIDE: f32 = 520.;

fn playlist_header_height(compact: bool) -> f32 {
    if compact {
        COMPACT_PLAYLIST_ART + 2. * size::GAP
    } else {
        PLAYLIST_ART + 2. * PLAYLIST_PADDING
    }
}

/// What a page's play action does.
type Play = Box<dyn Fn(&mut App)>;

/// A page's play action: quiet, labeled and keyboard reachable. `None`
/// disables it.
fn play_action(
    id: &'static str,
    label: &'static str,
    compact: bool,
    m: &crate::ui::theme::Materials,
    on_play: Option<Play>,
) -> Stateful<Div> {
    let enabled = on_play.is_some();
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .when(!enabled, |d| d.aria_description("Nothing to play"))
        .when(enabled, |d| d.focusable().tab_stop(true))
        .flex_shrink_0()
        .h(px(if compact {
            28.
        } else {
            crate::ui::theme::metrics().control + 2.
        }))
        .pl(px(size::INSET))
        .pr(px(size::INSET + 2.))
        .gap(px(size::GAP))
        .items_center()
        .rounded(px(size::radius()))
        .bg(m.control)
        .border_1()
        .border_color(m.line)
        .when(!enabled, |d| d.opacity(0.5))
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(|d| d.bg(m.hover))
                .active(|d| d.bg(m.raised))
                .focus_visible(|d| d.border_color(m.focus_line()))
        })
        .child(
            Icon::default()
                .path(crate::ui::assets::PLAY_FILL)
                .size(px(size::ICON_SMALL))
                .text_color(m.text),
        )
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(size::text()))
                .text_color(m.text)
                .child(label),
        )
        .when_some(on_play, |d, play| d.on_click(move |_, _, cx| play(cx)))
}

impl Browser {
    /// A playlist page leads with the playlist's identity, name and
    /// contents, and an action that plays the whole playlist in its own
    /// order from its first entry. Activating a row instead plays from that
    /// row, as the table shows it. The identity opens its editor.
    fn playlist_header(
        &self,
        id: library_core::store::PlaylistId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use crate::artwork::identity::{self, Editor};
        use library_core::store::Subject;
        let playlist = self.catalog.read(cx).playlist(id)?.clone();
        let m = *materials(cx);
        let compact = self.compact_playlist_header;
        let edge = if compact {
            COMPACT_PLAYLIST_ART
        } else {
            PLAYLIST_ART
        };
        let holds = if playlist.entries == 0 {
            crate::ui::facts::Facts::new(["Empty".to_owned()])
        } else {
            crate::catalog::discs::Disc::extent(
                1,
                playlist.entries,
                playlist.duration.unwrap_or(0.),
                playlist.duration.is_some(),
            )
        };
        let (catalog, player) = (
            self.catalog.clone(),
            self.table.read(cx).delegate().player.clone(),
        );
        let play = play_action(
            "play-playlist",
            "Play Playlist",
            compact,
            &m,
            (playlist.entries > 0).then(|| -> Play {
                Box::new(move |cx| {
                    crate::browse::playlists::play_playlist(&catalog, &player, id, cx)
                })
            }),
        );
        let name: SharedString = playlist.name.clone().into();
        let editor_name = name.clone();
        let cover = div()
            .id("playlist-identity")
            .role(Role::Button)
            .aria_label("Appearance…")
            .focusable()
            .tab_stop(true)
            .flex_shrink_0()
            .rounded(px(identity::radius(edge) + 2.))
            .border_2()
            .border_color(gpui_kit::transparent_black())
            .focus_visible(|d| d.border_color(m.focus_line()))
            .cursor_pointer()
            .when(!compact, |d| d.shadow_md())
            .tooltip(crate::ui::tooltips::text("Appearance…"))
            .on_click(move |_, w, cx| {
                Editor::open(Subject::Playlist(id), editor_name.clone(), w, cx)
            })
            .child(identity::tile(Subject::Playlist(id), edge, window, cx));
        let title = div()
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(m.text)
            .child(name);
        let detail_size = if compact {
            size::text()
        } else {
            size::text_small()
        };
        let detail = holds
            .separated(detail_size)
            .run()
            .text_size(px(detail_size))
            .text_color(if compact { m.text_muted } else { m.text_faint })
            .font_features(crate::ui::theme::number_features());
        let header = if compact {
            h_flex()
                .h(px(playlist_header_height(true)))
                .gap(px(size::INSET))
                .child(cover)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(size::INSET))
                        .child(title.text_size(px(size::title())))
                        .child(detail),
                )
                .child(play)
        } else {
            h_flex()
                .h(px(playlist_header_height(false)))
                .gap(px(PLAYLIST_PADDING + 4.))
                .child(cover)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h(px(PLAYLIST_ART))
                        .justify_between()
                        .child(
                            v_flex()
                                .min_w_0()
                                .gap(px(3.))
                                .child(title.text_size(px(28.)).line_height(px(34.)))
                                .child(detail),
                        )
                        .child(h_flex().child(play)),
                )
        };
        Some(
            header
                .id("page-header")
                .w_full()
                .flex_shrink_0()
                .items_center()
                .pl(px(PAGE_EDGE))
                .pr(px(20.))
                .into_any_element(),
        )
    }

    /// A release or disc page names what it lists: its artwork, title, artist
    /// and year, and what it holds, then its play actions. A release of
    /// several discs adds its disc navigator, the whole release and each of
    /// its discs, so a release and its discs read as one place with a scope.
    /// Without `navigator` it is left out, to measure the rest.
    ///
    /// With `side`, the identity is a column `width` wide beside the tracks,
    /// its artwork `side` logical pixels square, or left out at zero to
    /// measure the rest of the column. Without it, the identity leads the
    /// track list across `width`.
    pub(crate) fn release_identity(
        &self,
        width: Pixels,
        side: Option<f32>,
        navigator: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use crate::catalog::discs::Disc;
        use crate::playback::playback_indicator::AncestorPlayback;
        let table = self.table.read(cx);
        let delegate = table.delegate();
        let bytes = delegate.page_source_bytes;
        let discs = delegate.page_discs.clone();
        let first = discs.first()?.clone();
        let revision = delegate.cover_revision(first.root, cx);
        let playback = discs
            .iter()
            .find_map(|disc| delegate.disc_playback(disc, cx));
        let empty = delegate.is_empty();
        let m = *materials(cx);
        let width = f32::from(width);
        // Fixed sizes rather than shares of the page, so resizing the
        // window moves nothing in the identity until its layout changes.
        let edge = side.unwrap_or(if width >= STACKED_WIDE { 128. } else { 96. });
        let side = side.is_some();
        let title_size = if side {
            size::release_title()
        } else {
            size::page_title()
        };
        let is_member = first.release.is_some() || self.membership.is_some();
        let view = if is_member
            && (matches!(delegate.folder_page, Some(crate::catalog::Page::Disc(_)))
                || matches!(self.scope(), Some(library_core::store::Scope::Disc(_))))
        {
            crate::artwork::cover::View::Disc
        } else {
            crate::artwork::cover::View::Release
        };
        let art = (edge > 0.)
            .then(|| first.cover_query(view, revision))
            .flatten()
            .and_then(|query| query.image(None, edge, window, cx))
            .map(|(_, image)| image);
        let release = first.release.clone().or_else(|| self.membership.clone());
        let title = release
            .as_ref()
            .map_or_else(|| first.title.clone(), |m| m.title.clone());
        // A disc of a release says which one it is, and its authored title,
        // where the release counts its discs, so the identity keeps its
        // height and the artwork its place across them.
        let mut holds = crate::ui::facts::Facts::default();
        if discs.len() == 1 && release.is_some() {
            holds.push(first.disc_label());
            if let Some(subtitle) = release.as_ref().map(|m| &m.subtitle) {
                holds.push(subtitle.clone());
            }
        }
        holds.extend(Disc::extent(
            discs.len(),
            discs.iter().map(|d| d.count).sum(),
            discs.iter().map(|d| d.duration()).sum(),
            discs.iter().all(|d| d.has_known_duration()),
        ));
        // What the audio is, as the library already knows it: the format
        // and the size of its files, each counted once.
        let format =
            if discs.iter().all(|d| d.format() == first.format()) && first.format() != "Mixed" {
                first.format().to_owned()
            } else {
                "Mixed formats".to_owned()
            };
        holds.push(format);
        if let Some(bytes) = bytes {
            holds.push(library_core::library::byte_size(bytes));
        }
        let page = self.program_page()?;
        let is_release = matches!(page, crate::catalog::Page::Release(_));
        let action = if is_release { "Play" } else { "Play Disc" };
        let year = if is_release {
            first.heading_year
        } else {
            first.year()
        };
        let suggested = if is_release {
            title.clone()
        } else {
            first.playlist_name()
        };
        let source_page = page.clone();
        let browser = cx.weak_entity();
        let add = crate::ui::header::icon_button("add-program-to-playlist")
            .icon(IconName::ListPlus)
            .accessibility_label("Add to Playlist")
            .tooltip("Add to Playlist")
            .disabled(self.location.is_folder() && self.busy)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                let Some(browser) = browser.upgrade() else {
                    return menu;
                };
                let browser = browser.read(cx);
                let Some(source) = browser.playlist_source(&source_page) else {
                    return menu;
                };
                crate::browse::playlists::playlist_destinations(
                    menu,
                    &browser.catalog,
                    source,
                    suggested.clone(),
                    cx,
                )
            });
        let tracks = self.table.downgrade();
        let play = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = tracks.update(cx, |t, cx| t.delegate().play_page(&page, cx));
        };
        let tracks = self.table.downgrade();
        let shuffle = crate::ui::header::icon_button("shuffle-program")
            .icon(IconName::Shuffle)
            .accessibility_label("Shuffle")
            .tooltip("Shuffle")
            .disabled(empty)
            .on_click(move |_, _, cx| {
                let _ = tracks.update(cx, |t, cx| t.delegate().play_all(true, cx));
            });
        let browser = cx.weak_entity();
        let show_artwork = crate::ui::header::icon_button("release-artwork-button")
            .icon(IconName::Images)
            .accessibility_label("Artwork")
            .tooltip("Artwork")
            .on_click(move |_, w, cx| {
                let _ = browser.update(cx, |b, cx| b.show_artwork(w, cx));
            });
        let actions = h_flex()
            .items_center()
            .gap(px(size::GAP))
            .child(
                Button::new("play-page")
                    .small()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(size::text()))
                    .h(px(crate::ui::theme::metrics().icon_button))
                    .key_context("PanelIconButton")
                    .icon(Icon::default().path(crate::ui::assets::PLAY_FILL))
                    .label(action)
                    .on_click(play),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(CONTROL_GAP))
                    .child(shuffle)
                    .child(add)
                    .child(show_artwork),
            );
        // A long title wraps rather than truncating, so it needs no tooltip.
        let name = div()
            .id("release-page-title")
            .aria_label(title.clone())
            .role(Role::Heading)
            .when_some(playback, |label, state| {
                label.aria_label(format!("{title} · {}", state.label()))
            })
            .min_w_0()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(AncestorPlayback::new(playback, false).title_color(m.text, m.accent))
            .text_size(px(title_size))
            .line_height(px(title_size + if side { 5. } else { 2. }))
            .child(title);
        let open_artwork = cx.listener(|b, _: &ClickEvent, w, cx| b.show_artwork(w, cx));
        let artwork = div()
            .id("release-artwork")
            .role(Role::Button)
            .aria_label(format!("Artwork of {}", first.release_title()))
            .key_context("PanelIconButton")
            .focusable()
            .tab_stop(true)
            .flex_shrink_0()
            // The focus ring stands outside the artwork, so the image itself
            // starts at the content origin the tracks share.
            .m(px(-1.))
            .rounded(px(size::radius()))
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|d| d.border_color(m.focus_line()))
            .cursor_pointer()
            .on_click(open_artwork)
            .child(crate::browse::table::cover_tile(edge, art, cx));
        let credit = crate::ui::facts::Facts::new(
            [
                first.album_artist().map(str::to_owned),
                year.map(|y| y.to_string()),
            ]
            .into_iter()
            .flatten(),
        );
        let info = v_flex()
            .min_w_0()
            .gap(px(4.))
            .child(name)
            .when(!credit.is_empty(), |d| {
                d.child(
                    credit
                        .separated(size::text())
                        .wrap()
                        .text_size(px(size::text()))
                        .text_color(m.text_muted)
                        .line_height(px(20.)),
                )
            });
        // What the release holds and what its audio is: one quiet group of
        // footnotes to the identity that wraps between facts, never within
        // one, leaving the artwork and title in front.
        let facts = holds
            .wrap()
            .text_size(px(size::label()))
            .line_height(px(16.))
            .text_color(m.text_faint)
            .font_features(crate::ui::theme::number_features());
        // The discs follow what the release is, so the scope stays in view
        // beside the tracks while they scroll, and leads them above.
        let navigator = navigator
            .then(|| self.disc_navigator(width - 2. * size::INSET, window, cx))
            .flatten();
        let content = if side {
            v_flex()
                .w_full()
                .when(edge > 0., |d| d.child(artwork))
                .child(info.pt(px(if edge > 0. { 20. } else { 0. })))
                .child(actions.pt(px(16.)))
                .child(facts.pt(px(20.)))
                .children(navigator.map(|navigator| navigator.mt(px(20.))))
        } else {
            // Beside the artwork while the actions fit there in one row;
            // in a narrower page they and the facts run beneath it, the
            // full width of the page, rather than crowding the title.
            let gap = size::INSET + size::GAP / 2.;
            let column = width - 2. * size::INSET - edge - gap;
            let icon = crate::ui::theme::metrics().icon_button;
            let play = f32::from(crate::ui::theme::label_width_weighted(
                action.into(),
                px(size::text()),
                FontWeight::SEMIBOLD,
                window,
            )) + size::ICON
                + 3. * size::INSET;
            let beside = column >= play + size::GAP + 3. * icon + 2. * CONTROL_GAP;
            let (near, below) = if beside {
                (
                    Some(v_flex().child(actions.pt(px(12.))).child(facts.pt(px(12.)))),
                    None,
                )
            } else {
                let below = v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(12.))
                    .child(actions)
                    .child(facts);
                (None, Some(below))
            };
            v_flex()
                .w_full()
                .gap(px(size::INSET))
                .child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(px(gap))
                        .child(artwork)
                        .child(v_flex().flex_1().min_w_0().child(info).children(near)),
                )
                .children(below)
                .children(navigator)
        };
        // Beside the tracks the column ends with room to scroll past its
        // last choice. Above them, the space before a release's first disc
        // heading is the section break a later disc's heading brings.
        let bottom = if side {
            crate::ui::theme::metrics().section
        } else if discs.len() > 1 {
            size::GAP / 2. + crate::browse::table::LISTING_DIVIDER
                - crate::browse::table::LISTING_FIRST_DIVIDER
        } else {
            size::INSET
        };
        Some(
            v_flex()
                .w(px(width))
                .p(px(size::INSET))
                .pb(px(bottom))
                .child(content)
                .into_any_element(),
        )
    }

    /// What leads the tracks beside the identity column: the content origin
    /// the artwork shares, so the first track or disc heading starts level
    /// with the artwork. It scrolls with the tracks, and nothing stays
    /// pinned above the list.
    pub(crate) fn tracks_lead(&self) -> AnyElement {
        div().w_full().pt(px(size::INSET)).into_any_element()
    }
}

/// The current view and a menu of the views and folder scope this destination offers.
fn view_picker(
    browser: &Entity<Browser>,
    views: BrowserViews,
    selected: ViewSelection,
    width: Pixels,
    focus: &FocusHandle,
    m: crate::ui::theme::Materials,
) -> AnyElement {
    let browser = browser.clone();
    let ViewSelection {
        label,
        option,
        icon,
    } = selected;
    // The button shows the choice; its tooltip names what is chosen.
    let (tooltip, description) = if views.mode.is_some() {
        ("View", format!("View: {option}"))
    } else {
        ("Folder scope", format!("Folder scope: {option}"))
    };
    Button::new("browser-view")
        .ghost()
        .w(width)
        .h(px(crate::ui::theme::metrics().icon_button))
        .px(px(PICKER_PADDING))
        .justify_start()
        .icon(
            Icon::new(icon)
                .size(px(size::ICON))
                .text_color(m.text_muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(size::text_small()))
                .text_color(m.text)
                .child(label),
        )
        .dropdown_caret(true)
        .track_focus(focus)
        .tab_stop(true)
        .accessibility_label(description)
        .tooltip(tooltip)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            views.menu(menu, &browser)
        })
        .into_any_element()
}

/// The table of Tracks, or of releases and discs.
impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = diagnostics::Timer::measure(|d| &d.browser_render_us);
        self.navigation_trace.rows(self.listed_rows(cx));
        let m = *materials(cx);
        // Rows follow the Cover column, also while its boundary is dragged:
        // the table's changes re-render this view.
        let table = self.table.clone();
        let tracks = self.visual_library.is_none()
            && self.artwork.is_none()
            && !self.listing_shelf()
            && !self.listing_tree();
        let row_height = table.update(cx, |t, cx| {
            t.delegate_mut().show_track_thumbnails(tracks, cx);
            crate::browse::table::MusicTable::sync_rows(t)
        });
        let mut view = v_flex()
            .size_full()
            .bg(m.canvas)
            .capture_any_mouse_down(cx.listener(|b, e: &MouseDownEvent, _, cx| {
                if matches!(e.button, MouseButton::Left | MouseButton::Right) {
                    b.cancel_context_for_input(cx);
                }
            }))
            .on_scroll(cx.listener(|b, _: &ScrollEvent, _, cx| {
                b.cancel_context_for_input(cx);
            }))
            .map(|body| browser_history(body, cx));
        if let Some(row) = self.filter_row(cx) {
            view = view.child(row);
        }
        if let Some(library) = &self.visual_library {
            return view.child(div().flex_1().min_h_0().child(library.clone()));
        }
        if let Some(notice) = &self.notice {
            view = view.child(
                gpui_kit::component::h_flex()
                    .mx(px(10.))
                    .my(px(4.))
                    .px(px(10.))
                    .py(px(5.))
                    .gap(px(8.))
                    .rounded(px(5.))
                    .bg(m.warning.opacity(0.08))
                    .text_size(px(crate::ui::theme::size::label()))
                    .text_color(m.warning)
                    .child(Icon::new(IconName::TriangleAlert).size(px(13.)))
                    .child(div().truncate().child(notice.clone())),
            );
        }
        if self.waiting_for_context() {
            return view;
        }
        if self.listing_tree() {
            let table = self.tree.clone();
            let focused = keyboard_focus(table.read(cx).focus_handle(cx), window);
            return view.child(
                div()
                    .id("tree-viewport")
                    .relative()
                    .mx(px(4.))
                    .flex_1()
                    .min_h_0()
                    .capture_key_down(
                        cx.listener(|b, e: &KeyDownEvent, w, cx| b.tree_key_down(e, w, cx)),
                    )
                    .capture_any_mouse_down({
                        // A right click below the rows offers the whole tree's
                        // actions; a row claims the click for itself first.
                        let table = self.tree.clone();
                        move |event, _, cx| {
                            if event.button == MouseButton::Right {
                                table.update(cx, |t, cx| {
                                    t.set_right_clicked_row(Some(usize::MAX), cx)
                                });
                            }
                        }
                    })
                    // A hierarchy of names: no column headings to label.
                    .child(crate::browse::table::browser_table(
                        &self.tree,
                        crate::browse::table::row_height(),
                        px(0.),
                        "Music tree",
                    ))
                    .children(focus_outline(focused, &m)),
            );
        }
        if self.listing_shelf() {
            let table = self.discs.clone();
            let state = table.read(cx);
            let label = state.delegate().directory_label.unwrap_or("Releases");
            let height = state.delegate().row_height();
            let identities = state.delegate().lists_identities();
            let focused = keyboard_focus(state.focus_handle(cx), window);
            return view.child(
                div()
                    .id("albums-viewport")
                    .relative()
                    .mx(px(4.))
                    .flex_1()
                    .min_h_0()
                    .on_key_down(cx.listener(|b, e: &KeyDownEvent, w, cx| {
                        if e.keystroke.key == "enter"
                            && !e.keystroke.modifiers.modified()
                            && let Some(row) = b.discs.read(cx).selected_row()
                        {
                            b.show_disc(row, w, cx);
                            w.prevent_default();
                            cx.stop_propagation();
                        }
                    }))
                    .child(crate::browse::table::browser_table(
                        &self.discs,
                        height,
                        px(if identities {
                            0.
                        } else {
                            crate::ui::theme::metrics().heading
                        }),
                        label,
                    ))
                    .children(focus_outline(focused, &m)),
            );
        }
        if self.is_page()
            && let Some(viewer) = self.artwork.as_ref().map(|a| a.viewer.clone())
        {
            self.open_artwork(cx);
            return view.child(div().flex_1().min_h_0().child(viewer));
        }
        let focused = keyboard_focus(self.table.read(cx).focus_handle(cx), window);
        if self.table.read(cx).delegate().is_listing() {
            return view.child(crate::browse::table::release_list::surface(cx));
        }
        self.identity_scroll.leave();
        let header_height = if let Location::Playlist(id) = self.location {
            view = view.children(self.playlist_header(id, window, cx));
            Some(playlist_header_height(self.compact_playlist_header))
        } else {
            None
        };
        let this = cx.entity().downgrade();
        view.child(
            div()
                .id("tracks-viewport")
                .relative()
                .when_some(
                    match self.location {
                        Location::Playlist(id) => self
                            .catalog
                            .read(cx)
                            .playlist(id)
                            .map(|p| (id, p.name.clone())),
                        _ => None,
                    },
                    |d, (id, name)| {
                        crate::browse::table::playlist_target(
                            d.border_1().border_color(m.canvas),
                            id,
                            name.into(),
                            self.catalog.clone(),
                            cx,
                        )
                    },
                )
                // Keep the outermost header grips clear of the dock splitters.
                .mx(px(4.))
                .on_prepaint(move |bounds, w, _| {
                    if let Some(d) = diagnostics::get() {
                        d.browser_prepaints
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    // A short pane gives the tracks the room a full header
                    // would take.
                    if let Some(header) = header_height {
                        let compact = f32::from(bounds.size.height) + header < PLAYLIST_HEADER_ROOM;
                        let this = this.clone();
                        w.on_next_frame(move |_, cx| {
                            let _ = this.update(cx, |b, cx| {
                                if b.compact_playlist_header != compact {
                                    b.compact_playlist_header = compact;
                                    cx.notify();
                                }
                            });
                        });
                    }
                })
                .key_context("MusicTracks")
                .flex_1()
                .min_h_0()
                .text_size(px(crate::ui::theme::size::text()))
                .child(crate::browse::table::browser_table(
                    &self.table,
                    row_height,
                    px(crate::ui::theme::metrics().heading),
                    "Track list",
                ))
                .children(focus_outline(focused, &m)),
        )
    }
}

/// Whether the keyboard brought focus to a table, as `:focus-visible` would.
fn keyboard_focus(handle: FocusHandle, window: &Window) -> bool {
    window.last_input_was_keyboard() && handle.is_focused(window)
}

/// The shared keyboard-focus outline, drawn inside a table's viewport so it
/// is never clipped and never moves the rows.
fn focus_outline(focused: bool, m: &crate::ui::theme::Materials) -> Option<Div> {
    focused.then(|| {
        div()
            .absolute()
            .inset_0()
            .rounded(px(5.))
            .border_1()
            .border_color(m.focus_line())
    })
}

#[cfg(test)]
mod tests {
    use super::{ADDRESS_MIN, BrowserState, PICKER_MIN, ToolbarLayout, ViewMode, px};
    use crate::browse::browser::{Route, SavedVisit};
    use crate::catalog::Location;
    use crate::ui::theme::Density;
    use std::path::PathBuf;

    #[test]
    fn panel_minimum_fits_the_leaf_ancestor_overflow_and_all_controls() {
        for &(density, _) in Density::OPTIONS {
            let metrics = density.metrics();
            let width = px((super::SPEC.minimum_content)(metrics).width);
            let layout = ToolbarLayout::fit(width, Some(px(130.)), metrics.icon_button);
            assert_eq!(layout.address, px(ADDRESS_MIN), "{density:?}");
            assert_eq!(layout.picker, Some(px(PICKER_MIN)), "{density:?}");
        }
    }

    #[test]
    fn every_width_keeps_the_same_controls_and_narrowing_only_shrinks_them() {
        for full in [None, Some(px(130.))] {
            let mut previous: Option<ToolbarLayout> = None;
            for width in (100..=2400).rev() {
                let layout = ToolbarLayout::new(px(width as f32), full);
                // The same controls at every width: the picker never leaves.
                assert_eq!(layout.picker.is_some(), full.is_some(), "width {width}");
                if let Some(previous) = previous {
                    assert!(layout.address <= previous.address, "width {width}");
                    assert!(layout.picker <= previous.picker, "width {width}");
                }
                previous = Some(layout);
            }
        }
    }

    #[test]
    fn the_breadcrumb_keeps_the_current_location_before_the_picker_gives_way() {
        let full = Some(px(130.));
        let wide = ToolbarLayout::new(px(900.), full);
        let narrower = ToolbarLayout::new(px(800.), full);
        assert_eq!(wide.picker, full);
        assert_eq!(wide.address - narrower.address, px(100.));
        for width in 100..900 {
            let layout = ToolbarLayout::new(px(width as f32), full);
            if layout.picker < full {
                // The picker shrinks only once the breadcrumb is at its minimum.
                assert!(
                    layout.address >= px(ADDRESS_MIN) || layout.picker == Some(px(PICKER_MIN)),
                    "width {width}: {layout:?}"
                );
            }
        }
        let tight = ToolbarLayout::new(px(10.), full);
        assert_eq!(
            (tight.address, tight.picker),
            (px(0.), Some(px(PICKER_MIN)))
        );
    }

    #[test]
    fn a_saved_browser_keeps_its_view_and_a_new_one_starts_fresh() {
        let state = BrowserState {
            current: Some(SavedVisit::new(
                Route::new(Location::Playlist(3), None),
                ViewMode::Tree,
            )),
            folder: Some(PathBuf::from("C:\\Music")),
            prefs: Some(crate::browse::collection::ViewPrefs {
                mode: ViewMode::Tree,
                ..Default::default()
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&state).unwrap();
        assert!(json.get("root").is_none());
        assert!(json.get("layouts").is_none());
        assert!(json.get("back").is_none() && json.get("forward").is_none());
        let back: BrowserState = serde_json::from_value(json).unwrap();
        assert_eq!(back.current.unwrap().route.location, Location::Playlist(3));
        assert_eq!(back.prefs.unwrap().mode, ViewMode::Tree);
        // A fresh instance has no saved view and takes the template's.
        let fresh: BrowserState =
            serde_json::from_value(serde_json::Value::Null).unwrap_or_default();
        assert!(fresh.current.is_none() && fresh.prefs.is_none());
    }

    #[test]
    fn a_confined_browser_state_cannot_restore_an_external_folder() {
        let fixture = tempfile::tempdir().unwrap();
        let personal = tempfile::tempdir().unwrap();
        let mut state: BrowserState = serde_json::from_value(serde_json::json!({
            "folder": personal.path(),
            "root": personal.path(),
            "current": {"location":{"Folder":personal.path()}},
            "back": [
                {"location":{"Folder":personal.path()}},
                {"location":"Liked"}
            ],
            "forward": [{"location":{"Folder":personal.path()}}],
            "recent": [{"location":{"Folder":personal.path()}}]
        }))
        .unwrap();

        state = state.confined_to(fixture.path());

        assert_eq!(state.folder.as_deref(), Some(fixture.path()));
        assert!(state.root.is_none());
        assert!(state.current.is_none());
        assert!(state.forward.is_empty() && state.recent.is_empty());
        assert_eq!(state.back.len(), 1);
        assert_eq!(state.back[0].route.location, Location::Liked);
    }

    #[test]
    fn a_folder_cd_page_and_both_navigation_stacks_round_trip() {
        let state = serde_json::json!({
            "current":{"location":{"Folder":"C:/Music"},"page":{"Disc":{"Cue":"C:/Music/Disc.cue"}}},
            "back":[{"location":"Liked","mode":"tracks","query":"mix"}],
            "forward":[{"location":{"Playlist":4},"mode":"tracks","query":"set"}]
        });
        let restored: BrowserState = serde_json::from_value(state).unwrap();
        assert_eq!(restored.back[0].mode, ViewMode::Tracks);
        assert_eq!(restored.forward[0].mode, ViewMode::Tracks);
        let saved = serde_json::to_value(restored).unwrap();
        assert_eq!(saved["back"][0]["mode"], "tracks");
        assert_eq!(saved["forward"][0]["mode"], "tracks");
    }

    #[test]
    fn folder_scope_is_kept_only_on_physical_folder_visits() {
        let collection =
            serde_json::json!({"location":{"Library":11},"subfolders":false,"query":"mix"});
        let folder = serde_json::json!({"location":{"Folder":"C:/Music"},"subfolders":true});
        let state: BrowserState = serde_json::from_value(serde_json::json!({
            "current": collection,
            "back": [folder, collection],
            "forward": [collection],
            "recent": [collection, folder],
            "prefs": {"mode":"tracks","local_collections":[11]}
        }))
        .unwrap();
        let saved = serde_json::to_value(state).unwrap();
        for visit in [
            &saved["current"],
            &saved["back"][1],
            &saved["forward"][0],
            &saved["recent"][0],
        ] {
            assert_eq!(visit["location"]["Library"], 11);
            assert_eq!(visit["query"], "mix");
            assert!(visit.get("subfolders").is_none());
        }
        assert_eq!(saved["back"][0]["subfolders"], true);
        assert_eq!(saved["recent"][1]["subfolders"], true);
        assert!(saved["prefs"].get("local_collections").is_none());
    }

    #[test]
    fn obsolete_visits_and_row_keys_do_not_discard_usable_browser_state() {
        let restored: BrowserState = serde_json::from_value(serde_json::json!({
            "back":[{"location":"ObsoleteView"}, {"location":"Liked","query":"mix"}],
            "current":{
                "location":{"Playlist":4},
                "sort":["ObsoleteColumn",true],
                "query":"Retained",
                "bookmark":{"selected":{"ObsoleteRow":42}}
            }
        }))
        .unwrap();
        assert_eq!(restored.back.len(), 1);
        assert_eq!(restored.back[0].query, "mix");
        let current = restored.current.unwrap();
        assert_eq!(current.route.location, Location::Playlist(4));
        assert_eq!(current.query, "Retained");
    }

    #[test]
    fn two_docked_browser_records_restore_their_own_routes_and_history() {
        use crate::workspace::panels::PanelRecord;
        let pinned = PanelRecord::with_state(serde_json::json!({
            "current":{"location":{"Playlist":2},"query":"Evening","bookmark":{"selected":{"Key":42}}},
            "back":[{"location":"Liked"}],
            "prefs":{"mode":"tracks","subfolders":[]}
        }));
        let browse = PanelRecord::with_state(serde_json::json!({
            "current":{"location":{"Folder":"C:/Collection"},"mode":"releases","subfolders":true},
            "forward":[{"location":{"Library":11},"mode":"releases"}],
            "recent":[{"location":{"Playlist":2},"query":"Morning"}],
            "prefs":{"mode":"releases","subfolders":[{"path":"C:/Collection","include":true}]}
        }));
        let on_disk = serde_json::to_vec(&[pinned, browse]).unwrap();
        let [pinned, browse]: [PanelRecord; 2] = serde_json::from_slice(&on_disk).unwrap();
        let pinned: BrowserState = pinned.state();
        let browse: BrowserState = browse.state();
        assert_eq!(pinned.current.unwrap().query, "Evening");
        assert_eq!(pinned.back[0].route.location, Location::Liked);
        assert!(pinned.forward.is_empty() && browse.back.is_empty());
        assert_eq!(
            browse.forward[0].route.location,
            Location::Library(Some(11))
        );
        assert_eq!(browse.recent[0].query, "Morning");
        assert_eq!(
            browse.current.unwrap().route.location,
            Location::Folder(PathBuf::from("C:/Collection"))
        );
        assert_ne!(pinned.prefs.unwrap().mode, browse.prefs.unwrap().mode);
    }
}
