//! The Music Browser: a content panel showing a folder, a collection, a CD
//! or release, Favorites or a playlist.
//!
//! Every instance is its own [`Browser`] with its own location, history,
//! search, selection, scroll position, view mode and column layouts. The
//! catalog, the player and the Locations tree are shared.
use super::{Pane, PaneContent, PanelType, Router, Services};
use crate::{
    audio::Command,
    browser::{Browser, Location, Route, SavedVisit, SequenceKind, music_home},
    collection::{ViewMode, ViewPrefs},
    location::LocationBar,
    player::Player,
    table::{Layouts, queue_targets},
    theme::{materials, size},
};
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
use std::{path::PathBuf, rc::Rc};

pub static TYPE: PanelType = PanelType {
    key: "disqro.browser",
    minimum_content: size(
        MIN_WIDTH,
        size::BAR + size::HEADER + size::HEADING + size::ROW,
    ),
    title: "Music Browser",
    instances: super::Instances::Multiple,
    home: super::Home::Main,
    build: |services, record, window, cx| {
        let state: BrowserState = record.state();
        Rc::new(BrowserPane::new(services, state, window, cx))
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
    /// The Place Locations shows the folder under.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layouts: Option<Layouts>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub filter_open: bool,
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
        let template = services.router.read(cx).template.clone();
        let layouts = state
            .layouts
            .clone()
            .map(Layouts::validate)
            .unwrap_or(template.layouts);
        let prefs = state.prefs.unwrap_or(template.prefs);
        let folders = services.locations.read(cx).folders.clone();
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
            b
        });
        // Each browser edits its own path, in its own header.
        let address = cx.new(|cx| LocationBar::new(browser.clone(), window, cx));
        browser.update(cx, |b, cx| {
            b.address = Some(address.downgrade());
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

fn browser_layouts(browser: &Browser, cx: &App) -> Layouts {
    let mut layouts = browser.table.read(cx).delegate().layouts.clone();
    layouts.shelf = browser.discs.read(cx).delegate().shelf_layout.clone();
    layouts.artists = browser.discs.read(cx).delegate().artist_layout.clone();
    layouts
}

/// Where the browser can go from here: its history, the enclosing location
/// and the neighboring CDs or releases. Mouse buttons and shortcuts reach
/// the same places; this keeps them discoverable and accessible.
fn go_menu(browser: &Entity<Browser>, mut menu: PopupMenu, cx: &App) -> PopupMenu {
    use crate::workspace::{GoBack, GoForward, GoUp, NextDestination, PreviousDestination};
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
    use crate::collection::Page;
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
    let go = browser.clone();
    let go_submenu = move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
        let go = go.clone();
        menu.separator()
            .submenu("Go", window, cx, move |menu, _, cx| go_menu(&go, menu, cx))
    };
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
                .action(Box::new(crate::workspace::Refresh))
                .on_click(move |_, w, cx| refresh.update(cx, |b, cx| b.reload(w, cx))),
        );
    }
    let shuffle_table = b.table.clone();
    let add_table = b.table.clone();
    let add_player = player.clone();
    let add_catalog = catalog.clone();
    let refresh = browser.clone();
    let folder = b.path.clone();
    // The page shown: a CD, or every CD of a release.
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
        Some(Page::Disc(_)) => "Play CD",
        Some(Page::Release(_)) => "Play Release",
        None if collection => "Play Collection",
        None => "Play All",
    };
    let menu = menu.when_some(playing, |menu, mut entry| {
        entry.disc_context = crate::library::DiscContext::Selected;
        let player = player.clone();
        menu.item(
            PopupMenuItem::new("Continue This CD").on_click(move |_, _, cx| {
                player.update(cx, |_, cx| {
                    cx.emit(crate::player::PlayerEvent::ContinueCd(entry.clone()))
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
                    .action(Box::new(crate::workspace::Refresh))
                    .on_click(move |_, w, cx| refresh.update(cx, |b, cx| b.reload(w, cx))),
            ),
        Location::Library(root) | Location::Album { root, .. } | Location::Release { root, .. } => {
            menu.item(
                PopupMenuItem::new(if root.is_some() {
                    "Rescan Collection"
                } else {
                    "Rescan Collections"
                })
                .action(Box::new(crate::workspace::Refresh))
                .on_click(move |_, w, cx| refresh.update(cx, |b, cx| b.reload(w, cx))),
            )
        }
        Location::Playlist(id) => {
            let name = catalog
                .read(cx)
                .playlist(id)
                .map(|p| p.name.clone())
                .unwrap_or_default();
            super::library::playlist_editing(menu, &name, id, catalog, window, cx)
        }
        Location::Liked
        | Location::RecentlyPlayed
        | Location::Collections
        | Location::Playlists
        | Location::Artists
        | Location::Artist { .. }
        | Location::Releases => menu,
    }
}

/// What the browser is doing, when it is worth saying: a slow folder scan or
/// a collection being indexed.
fn status(b: &Browser, cx: &App) -> Option<String> {
    let catalog = b.catalog.read(cx);
    let indexing = match &b.location {
        Location::Library(Some(r)) => catalog.collection(*r).and_then(|c| c.status.clone()),
        Location::Library(None) => catalog.collections.iter().find_map(|c| c.status.clone()),
        _ => None,
    };
    if b.busy && b.slow {
        let n = b.count;
        Some(format!(
            "Scanning · {n} {}",
            if n == 1 { "track" } else { "tracks" }
        ))
    } else {
        indexing
    }
}

impl PaneContent for BrowserPane {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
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
        let table = self.browser.read(cx).table.clone();
        table.update(cx, |t, cx| {
            t.delegate_mut().present_thumbnails(presented, cx);
        });
    }
    fn focused(&self, _: &mut Window, cx: &mut App) {
        let browser = self.browser.clone();
        self.router
            .update(cx, |r, cx| r.set_active(Some(&browser), cx));
    }
    fn watch(&self, cx: &mut Context<Pane>) -> Vec<Subscription> {
        let pane = cx.weak_entity();
        self.browser.update(cx, |b, _| b.pane = Some(pane));
        vec![
            cx.observe(&self.browser, |pane, _, cx| pane.refresh(cx)),
            cx.subscribe(
                &self.browser,
                |_, _, _: &crate::browser::ViewChanged, cx| cx.emit(super::PaneEvent::Changed),
            ),
        ]
    }
}

/// The space between the toolbar's edge and its first and last controls.
const BAR_INSET: f32 = 6.;
/// The space between neighboring toolbar controls.
const CONTROL_GAP: f32 = 2.;
/// The space between the breadcrumb and the controls on either side.
const ADDRESS_GAP: f32 = size::GAP;
const ICON_BUTTON: f32 = size::ICON_BUTTON;
const PICKER_PADDING: f32 = 8.;
const VIEW_CHOICES: [(ViewMode, &str, IconName); 3] = [
    (ViewMode::Tracks, "Tracks", IconName::ListMusic),
    (ViewMode::Albums, "Releases", IconName::DiscAlbum),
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
        crate::theme::label_width(self.label.into(), px(size::TEXT_SMALL), window)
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

const MIN_WIDTH: f32 = ToolbarLayout::fixed(true) + PICKER_MIN + ADDRESS_MIN;

impl ToolbarLayout {
    /// Everything but the breadcrumb and the view picker: insets, the gap
    /// after the breadcrumb, Filter and the panel menu.
    const fn fixed(picker: bool) -> f32 {
        2. * BAR_INSET
            + ADDRESS_GAP
            + 2. * ICON_BUTTON
            + (if picker { 2. } else { 1. }) * CONTROL_GAP
    }

    /// `picker` is the view picker's full width, when the destination
    /// offers one.
    fn new(width: Pixels, picker: Option<Pixels>) -> Self {
        let available = (width - px(Self::fixed(picker.is_some()))).max(px(0.));
        let picker =
            picker.map(|full| (available - px(ADDRESS_MIN)).clamp(px(PICKER_MIN).min(full), full));
        Self {
            address: (available - picker.unwrap_or_default()).max(px(0.)),
            picker,
        }
    }

    /// The controls to the right of the breadcrumb.
    fn controls(self) -> Pixels {
        px(2. * ICON_BUTTON + CONTROL_GAP)
            + self
                .picker
                .map_or(px(0.), |picker| picker + px(CONTROL_GAP))
    }
}

#[derive(Clone)]
struct ViewFocus {
    view: FocusHandle,
    filter: FocusHandle,
}

impl Browser {
    /// The shared toolbar for standalone and tabbed browsers.
    fn bar(&self, width: Pixels, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let m = *materials(cx);
        let browser = cx.entity();
        let focus = window
            .use_keyed_state(("view-focus", browser.entity_id()), cx, |_, cx| ViewFocus {
                view: cx.focus_handle(),
                filter: cx.focus_handle(),
            })
            .read(cx)
            .clone();
        let views = self.header_views();
        let selection = views.selection();
        let layout = ToolbarLayout::new(width, selection.map(|selected| selected.width(window)));
        if let Some(address) = self.address.as_ref().and_then(WeakEntity::upgrade) {
            address.update(cx, |bar, cx| bar.set_width(layout.address, cx));
        }
        let address = self.address.as_ref().and_then(WeakEntity::upgrade);
        let player = self.table.read(cx).delegate().player.clone();
        let filter_applied = !self.search.read(cx).value().is_empty();
        let filter_shown = self.filter_shown(cx);
        h_flex()
            .id("browser-bar")
            .w(width)
            .h(px(size::BAR))
            .flex_shrink_0()
            .items_center()
            .px(px(BAR_INSET))
            .gap(px(ADDRESS_GAP))
            .overflow_hidden()
            .bg(m.canvas)
            .when(!filter_shown, |bar| bar.border_b_1().border_color(m.line))
            .child(
                h_flex()
                    .w(layout.address)
                    .flex_shrink_0()
                    .h_full()
                    .min_w_0()
                    .items_center()
                    .children(address),
            )
            .child(
                h_flex()
                    .id("browser-controls")
                    .ml_auto()
                    .w(layout.controls())
                    .flex_shrink_0()
                    .gap(px(CONTROL_GAP))
                    .items_center()
                    .child(
                        super::header::icon_button("open-filter")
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
                            .tooltip(if filter_applied {
                                "Filter this view · A filter hides rows · Ctrl+F"
                            } else {
                                "Filter this view · Ctrl+F"
                            })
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
                        super::header::icon_button("browser-menu")
                            .icon(
                                Icon::new(IconName::Ellipsis)
                                    .size(px(size::ICON))
                                    .text_color(m.text_muted),
                            )
                            .accessibility_label("Panel menu")
                            .tab_stop(true)
                            .tooltip("Panel menu")
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, w, cx| {
                                browser_menu(&browser, &player, menu, w, cx)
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
                .h(px(size::HEADER))
                .flex_shrink_0()
                .pl(px(size::INSET))
                .pr(px(BAR_INSET))
                .gap(px(size::GAP))
                .items_center()
                .bg(m.canvas)
                .border_b_1()
                .border_color(m.line)
                .when_some(scope, |d, scope| {
                    d.tooltip(move |w, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(scope).build(w, cx)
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
                            .aria_label(scope.unwrap_or("Filter this view")),
                    ),
                )
                .child(
                    super::header::icon_button("close-filter")
                        .icon(
                            Icon::new(IconName::X)
                                .size(px(size::ICON_SMALL))
                                .text_color(m.text_muted),
                        )
                        .accessibility_label("Clear and close filter")
                        .tooltip("Clear and close filter · Esc")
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

/// The artwork edge of a release page header, and of its compact form.
const PAGE_ART: f32 = 136.;
const COMPACT_PAGE_ART: f32 = 40.;
/// The space above and below a release page header's artwork.
const PAGE_PADDING: f32 = 20.;
/// A release page's content edge, where its rows' number gutter starts.
const PAGE_EDGE: f32 = 4. + size::INSET;
/// The title of a release page, a display size above the panel title.
const PAGE_TITLE: f32 = 28.;
/// The release's artist, between body text and the panel title.
const PAGE_ARTIST: f32 = 15.;
/// Below this height for header and tracks together, the header compacts.
const PAGE_HEADER_ROOM: f32 = 460.;
/// A playlist's identity in its header. A playlist page is first a table to
/// work in, so its header stays lower than a release's.
const PLAYLIST_ART: f32 = 104.;
/// The space above and below a playlist header's identity.
const PLAYLIST_PADDING: f32 = 16.;

/// The height of a page header: a release's, a playlist's, or either
/// compacted.
fn page_header_height(playlist: bool, compact: bool) -> f32 {
    match (compact, playlist) {
        (true, _) => COMPACT_PAGE_ART + 2. * size::GAP,
        (false, false) => PAGE_ART + 2. * PAGE_PADDING,
        (false, true) => PLAYLIST_ART + 2. * PLAYLIST_PADDING,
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
    m: &crate::theme::Materials,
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
        .h(px(if compact { 28. } else { size::CONTROL + 2. }))
        .pl(px(size::INSET))
        .pr(px(size::INSET + 2.))
        .gap(px(size::GAP))
        .items_center()
        .rounded(px(size::RADIUS))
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
                .path(crate::assets::PLAY_FILL)
                .size(px(size::ICON_SMALL))
                .text_color(m.text),
        )
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(size::TEXT))
                .text_color(m.text)
                .child(label),
        )
        .when_some(on_play, |d, play| d.on_click(move |_, _, cx| play(cx)))
}

impl Browser {
    /// Whether the destination is one release or CD.
    fn shows_page(&self) -> bool {
        self.is_page()
            || matches!(
                self.location,
                Location::Album { .. } | Location::Release { .. }
            )
    }
    /// The height of the page header the destination shows, if any.
    fn header_height(&self) -> Option<f32> {
        let playlist = matches!(self.location, Location::Playlist(_));
        (playlist || self.shows_page())
            .then(|| page_header_height(playlist, self.compact_page_header))
    }

    /// A playlist page leads with the playlist's identity, name and
    /// contents, and an action that plays the whole playlist in its own
    /// order from its first entry. Activating a row instead plays from that
    /// row, as the table shows it. The identity opens its editor.
    fn playlist_header(
        &self,
        id: crate::store::PlaylistId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use crate::artwork::identity::{self, Editor, Subject};
        let playlist = self.catalog.read(cx).playlist(id)?.clone();
        let m = *materials(cx);
        let compact = self.compact_page_header;
        let edge = if compact {
            COMPACT_PAGE_ART
        } else {
            PLAYLIST_ART
        };
        let holds = if playlist.entries == 0 {
            "Empty".to_string()
        } else {
            crate::collection::Disc::extent(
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
                Box::new(move |cx| super::library::play_playlist(&catalog, &player, id, cx))
            }),
        );
        let name: SharedString = playlist.name.clone().into();
        let editor_name = name.clone();
        let cover = div()
            .id("playlist-identity")
            .role(Role::Button)
            .aria_label("Change Cover…")
            .focusable()
            .tab_stop(true)
            .flex_shrink_0()
            .rounded(px(identity::radius(edge) + 2.))
            .border_2()
            .border_color(gpui_kit::transparent_black())
            .focus_visible(|d| d.border_color(m.focus_line()))
            .cursor_pointer()
            .when(!compact, |d| d.shadow_md())
            .tooltip(|w, cx| {
                gpui_kit::component::tooltip::Tooltip::new("Change Cover…").build(w, cx)
            })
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
        let detail = div()
            .min_w_0()
            .truncate()
            .text_size(px(if compact {
                size::TEXT
            } else {
                size::TEXT_SMALL
            }))
            .text_color(if compact { m.text_muted } else { m.text_faint })
            .font_features(crate::theme::tabular())
            .child(holds);
        let header = if compact {
            h_flex()
                .h(px(page_header_height(true, true)))
                .gap(px(size::INSET))
                .child(cover)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(size::INSET))
                        .child(title.text_size(px(size::TITLE)))
                        .child(detail),
                )
                .child(play)
        } else {
            h_flex()
                .h(px(page_header_height(true, false)))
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
                                .child(
                                    title
                                        .text_size(px(PAGE_TITLE))
                                        .line_height(px(PAGE_TITLE + 6.)),
                                )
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
                .pr(px(PAGE_PADDING))
                .bg(m.canvas)
                .into_any_element(),
        )
    }

    /// A release or CD page names what it lists above its tracks: its
    /// artwork, title, artist and year, and what it holds. Its play action
    /// stands apart, below that description. Its discs open sections of the
    /// track list below only when there are several.
    fn page_header(
        &self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use crate::collection::Disc;
        use crate::playback_indicator::{AncestorPlayback, PlaybackOwner};
        if let Location::Playlist(id) = self.location {
            return self.playlist_header(id, window, cx);
        }
        if !self.shows_page() {
            return None;
        }
        let table = self.table.read(cx);
        let delegate = table.delegate();
        let discs = delegate.page_discs.clone();
        let first = discs.first()?.clone();
        let revision = delegate.artwork_revision;
        let playback = discs
            .iter()
            .find_map(|disc| delegate.disc_playback(disc, cx));
        let playback_cue = AncestorPlayback::new(
            playback,
            playback.is_some() && !delegate.has_visible_playback_below(PlaybackOwner::Release, cx),
        );
        let m = *materials(cx);
        let compact = self.compact_page_header;
        let edge = if compact { COMPACT_PAGE_ART } else { PAGE_ART };
        let art = discs
            .iter()
            .find_map(|disc| disc.section_cover(edge, revision, window, cx))
            .map(|(_, image)| image);
        let release = first.release.clone().or_else(|| self.membership.clone());
        let title = release
            .as_ref()
            .map_or_else(|| first.title.clone(), |m| m.title.clone());
        // A CD of a release says which one it is beneath the release title.
        let disc_line = (discs.len() == 1 && release.is_some()).then(|| {
            let mut label = first.disc_label();
            if let Some(subtitle) = release
                .as_ref()
                .map(|m| &m.subtitle)
                .filter(|s| !s.is_empty())
            {
                label = format!("{label}  \u{b7}  {subtitle}");
            }
            label
        });
        let page = self.program_page()?;
        let is_release = matches!(page, crate::collection::Page::Release(_));
        let year = if is_release {
            first.heading_year
        } else {
            first.year()
        };
        let credit = [
            first.album_artist().map(str::to_owned),
            year.map(|year| year.to_string()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("  \u{b7}  ");
        let mut holds = vec![Disc::extent(
            discs.len(),
            discs.iter().map(|d| d.count).sum(),
            discs.iter().map(|d| d.duration()).sum(),
            discs.iter().all(|d| d.is_complete()),
        )];
        if discs.iter().all(|d| d.format() == first.format()) {
            holds.push(first.format().to_owned());
        }
        let action = if is_release {
            "Play Release"
        } else {
            "Play CD"
        };
        let suggested = if is_release {
            title.clone()
        } else {
            first.playlist_name()
        };
        let source_page = page.clone();
        let browser = cx.weak_entity();
        let add = Button::new("add-program-to-playlist")
            .ghost()
            .small()
            .icon(IconName::Plus)
            .when(
                !compact && width >= px(PAGE_ART + 2. * PAGE_PADDING + 280.),
                |button| button.label("Add to Playlist"),
            )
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
                super::library::playlist_destinations(
                    menu,
                    &browser.catalog,
                    source,
                    suggested.clone(),
                    cx,
                )
            });
        let tracks = self.table.downgrade();
        let play = play_action(
            "play-page",
            action,
            compact,
            &m,
            Some(Box::new(move |cx| {
                let _ = tracks.update(cx, |t, cx| t.delegate().play_page(&page, cx));
            })),
        );
        let actions = h_flex()
            .flex_shrink_0()
            .gap(px(size::GAP))
            .child(play)
            .child(add);
        let quiet = |text: String, size: f32, color: Hsla| {
            div()
                .min_w_0()
                .truncate()
                .text_size(px(size))
                .text_color(color)
                .child(text)
        };
        let name = div()
            .id("release-page-title")
            .role(Role::Heading)
            .when_some(playback, |label, state| {
                label.aria_label(format!("{title} · {}", state.label()))
            })
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(playback_cue.title_color(m.text, m.accent))
            .child(title);
        let artwork = div()
            .flex_shrink_0()
            .rounded(px(if compact { 4. } else { 6. }))
            .when(!compact, |d| d.shadow_md())
            .child(playback_cue.on_artwork(crate::table::cover_tile(edge, art, cx), cx));
        let header = if compact {
            h_flex()
                .h(px(page_header_height(false, true)))
                .gap(px(size::INSET))
                .child(artwork)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(size::INSET))
                        .child(name.text_size(px(size::TITLE)))
                        .child(quiet(credit, size::TEXT, m.text_muted)),
                )
                .child(actions)
        } else {
            h_flex()
                .h(px(page_header_height(false, false)))
                .gap(px(PAGE_PADDING + 4.))
                .child(artwork)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h(px(PAGE_ART))
                        .justify_between()
                        .child(
                            v_flex()
                                .min_w_0()
                                .gap(px(3.))
                                .child(
                                    name.text_size(px(PAGE_TITLE))
                                        .line_height(px(PAGE_TITLE + 6.)),
                                )
                                .children(disc_line.map(|line| quiet(line, PAGE_ARTIST, m.text)))
                                .child(quiet(credit, PAGE_ARTIST, m.text_muted))
                                .child(
                                    quiet(holds.join("  \u{b7}  "), size::TEXT_SMALL, m.text_faint)
                                        .font_features(crate::theme::tabular()),
                                ),
                        )
                        .child(actions),
                )
        };
        Some(
            header
                .id("page-header")
                .w_full()
                .flex_shrink_0()
                .items_center()
                .pl(px(PAGE_EDGE))
                .pr(px(PAGE_PADDING))
                .bg(m.canvas)
                .into_any_element(),
        )
    }
}

/// The current view and a menu of the views and folder scope this destination offers.
fn view_picker(
    browser: &Entity<Browser>,
    views: BrowserViews,
    selected: ViewSelection,
    width: Pixels,
    focus: &FocusHandle,
    m: crate::theme::Materials,
) -> AnyElement {
    let browser = browser.clone();
    let ViewSelection {
        label,
        option,
        icon,
    } = selected;
    let description = if views.mode.is_some() {
        format!("View · {option}")
    } else {
        format!("Folder scope · {option}")
    };
    Button::new("browser-view")
        .ghost()
        .w(width)
        .h(px(ICON_BUTTON))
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
                .text_size(px(size::TEXT_SMALL))
                .text_color(m.text)
                .child(label),
        )
        .dropdown_caret(true)
        .track_focus(focus)
        .tab_stop(true)
        .accessibility_label(description.clone())
        .tooltip(description)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            views.menu(menu, &browser)
        })
        .into_any_element()
}

/// The table of recordings, or of albums and CDs.
impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = crate::diagnostics::Timer::measure(|d| &d.browser_render_us);
        self.navigation_trace.rows(self.listed_rows(cx));
        let m = *materials(cx);
        // Rows follow the Cover column, also while its boundary is dragged:
        // the table's changes re-render this view.
        let table = self.table.clone();
        let tracks = !self.listing_shelf() && !self.listing_tree();
        let row_height = table.update(cx, |t, cx| {
            t.delegate_mut().show_track_thumbnails(tracks, cx);
            crate::table::MusicTable::sync_rows(t)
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
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|b, _, w, cx| b.back(w, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|b, _, w, cx| b.forward(w, cx)),
            );
        let browser = cx.entity();
        view = view.child(
            container_query(move |size, window, cx| {
                browser.update(cx, |b, cx| b.bar(size.width, window, cx))
            })
            .w_full()
            .h(px(size::BAR))
            .flex_shrink_0(),
        );
        if let Some(row) = self.filter_row(cx) {
            view = view.child(row);
        }
        if let Some(message) = status(self, cx) {
            view = view.child(
                div()
                    .px(px(10.))
                    .text_size(px(size::TEXT_SMALL))
                    .text_color(m.text_muted)
                    .child(message),
            );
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
                    .text_size(px(crate::theme::size::LABEL))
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
                    .on_prepaint(move |bounds, w, cx| {
                        crate::table::fit_columns(
                            &table,
                            f32::from(bounds.size.width).floor(),
                            w,
                            cx,
                        );
                    })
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
                    .child(
                        crate::table::browser_table(
                            &self.tree,
                            crate::table::ROW_HEIGHT,
                            "Music tree",
                        )
                        .header_row_height(px(0.)),
                    )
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
                    .on_prepaint(move |bounds, w, cx| {
                        crate::table::fit_columns(
                            &table,
                            f32::from(bounds.size.width).floor(),
                            w,
                            cx,
                        );
                    })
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
                    .child(
                        crate::table::browser_table(&self.discs, height, label)
                            .when(identities, |table| table.header_row_height(px(0.))),
                    )
                    .children(focus_outline(focused, &m)),
            );
        }
        let fit = table.clone();
        let focused = keyboard_focus(self.table.read(cx).focus_handle(cx), window);
        if let Some(height) = self.header_height() {
            let browser = cx.weak_entity();
            view = view.child(
                container_query(move |size, w, cx| {
                    browser
                        .update(cx, |b, cx| b.page_header(size.width, w, cx))
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| div().into_any_element())
                })
                .w_full()
                .h(px(height))
                .flex_shrink_0(),
            );
        }
        let listing = self.table.read(cx).delegate().is_listing();
        let header_height = self.header_height();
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
                        crate::table::playlist_target(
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
                .on_prepaint(move |bounds, w, cx| {
                    if let Some(d) = crate::diagnostics::get() {
                        d.browser_prepaints
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    crate::table::fit_columns(&fit, f32::from(bounds.size.width).floor(), w, cx);
                    // A short pane gives the tracks the room a full header
                    // would take.
                    if let Some(header) = header_height {
                        let compact = f32::from(bounds.size.height) + header < PAGE_HEADER_ROOM;
                        let this = this.clone();
                        w.on_next_frame(move |_, cx| {
                            let _ = this.update(cx, |b, cx| {
                                if b.compact_page_header != compact {
                                    b.compact_page_header = compact;
                                    cx.notify();
                                }
                            });
                        });
                    }
                })
                .key_context("MusicTracks")
                .flex_1()
                .min_h_0()
                .text_size(px(crate::theme::size::TEXT))
                .child(
                    crate::table::browser_table(&self.table, row_height, "Recordings")
                        // A release page is a track list: no column headings.
                        .when(listing, |table| table.header_row_height(px(0.))),
                )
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
fn focus_outline(focused: bool, m: &crate::theme::Materials) -> Option<Div> {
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
    use crate::browser::Location;
    use crate::browser::{Route, SavedVisit};
    use std::path::PathBuf;

    #[test]
    fn panel_minimum_fits_the_leaf_ancestor_overflow_and_all_controls() {
        let layout = ToolbarLayout::new(px(super::TYPE.minimum_content.width), Some(px(130.)));
        assert_eq!(layout.address, px(ADDRESS_MIN));
        assert_eq!(layout.picker, Some(px(PICKER_MIN)));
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
            prefs: Some(crate::collection::ViewPrefs {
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
        assert!(saved["back"][0].get("albums").is_none());
    }

    #[test]
    fn legacy_folder_scope_survives_only_on_physical_folder_visits() {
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
        use crate::panels::PanelRecord;
        let pinned = PanelRecord::with_state(serde_json::json!({
            "current":{"location":{"Playlist":2},"query":"Evening","bookmark":{"selected":{"Key":42}}},
            "back":[{"location":"Liked"}],
            "prefs":{"mode":"tracks","subfolders":[]}
        }));
        let browse = PanelRecord::with_state(serde_json::json!({
            "current":{"location":{"Folder":"C:/Collection"},"mode":"albums","subfolders":true},
            "forward":[{"location":{"Library":11},"mode":"albums"}],
            "recent":[{"location":{"Playlist":2},"query":"Morning"}],
            "prefs":{"mode":"albums","subfolders":[{"path":"C:/Collection","include":true}]}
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
