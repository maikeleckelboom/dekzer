//! Library: built-in destinations, indexed collections, and user playlists.
//! Each opens in the active Music Browser.
//!
//! A folder dragged here from Files is added to the library as a
//! collection: it is indexed where it is, never moved or copied. Tracks
//! dropped on a playlist are added to it as new entries.
use super::{Content, PanelContent, PanelSpec, Services};
use crate::browse::router::{Destination, Router};
use crate::ui::nav::{
    ART, DraggedFolder, EDGE, GROUP_GAP, INDENT, ROW_INSET, identity_row, nav_row, nav_surface,
    section_row,
};
use crate::{
    artwork::identity::{self, Editor},
    browse::browser::ViewChanged,
    browse::playlists::{playlist_editing, playlist_playback},
    browse::table::playlist_target,
    catalog::Location,
    catalog::{Catalog, CatalogEvent},
    playback::player::Player,
    ui::theme::materials,
};
use gpui_kit::{
    assets::IconName,
    component::{
        Icon, Sizable, WindowExt, h_flex,
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt, PopupMenu, PopupMenuItem},
        v_flex,
    },
    prelude::*,
    *,
};
use library_core::store::{PlaylistId, RootId, Subject};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

mod pins;
use library_core::store::organization::{
    Arrangement, Entry, Folder, FolderId, Pin, Pinned, Place, move_to, order_by,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) static SPEC: PanelSpec = PanelSpec {
    key: "dekzer.library",
    minimum_content: |_| size(168., 104.),
    title: "Library",
    instances: super::Instances::Single,
    comfortable_width: None,
    build: |services, record, window, cx| {
        let state: LibraryState = record.state();
        Content::Library(cx.new(|cx| LibraryPanel::new(services, state, window, cx)))
    },
};

/// What a Library panel keeps between sessions.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryState {
    #[serde(skip_serializing_if = "is_zero")]
    pub scroll: f32,
    #[serde(skip_serializing_if = "is_false")]
    playlists_first: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    collections: Vec<RootId>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    playlists: Vec<PlaylistId>,
    #[serde(skip_serializing_if = "is_false")]
    pub collections_closed: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub playlists_closed: bool,
    /// Folders the listener made for playlists.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    folders: Vec<Folder>,
    /// The folder each playlist is in.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    homes: BTreeMap<PlaylistId, FolderId>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    folders_closed: BTreeSet<FolderId>,
}

impl LibraryState {
    fn arrangement(&self) -> Arrangement {
        Arrangement {
            order: self.playlists.clone(),
            collections: self.collections.clone(),
            pins: Vec::new(),
            folders: self.folders.clone(),
            homes: self.homes.clone(),
        }
    }
}
fn is_zero(v: &f32) -> bool {
    *v == 0.
}
fn is_false(v: &bool) -> bool {
    !*v
}

/// A collapsible group of Library rows with an overview of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Collections,
    Playlists,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Group(Section),
    Pin(Pin),
    Collection(RootId),
    Playlist(PlaylistId),
    Folder(FolderId),
}
impl Item {
    fn entry(self) -> Option<Entry> {
        match self {
            Item::Playlist(id) => Some(Entry::Playlist(id)),
            Item::Folder(id) => Some(Entry::Folder(id)),
            _ => None,
        }
    }
    fn accepts(self, from: Self) -> bool {
        if self == from {
            return false;
        }
        match (self, from) {
            // Playlists and folders go into folders, beside each other, and
            // onto the Playlists heading for the top level.
            (Item::Group(Section::Playlists), Item::Playlist(_) | Item::Folder(_)) => true,
            (Item::Folder(_), Item::Playlist(_) | Item::Folder(_)) => true,
            (Item::Playlist(_), Item::Playlist(_)) => true,
            _ => std::mem::discriminant(&self) == std::mem::discriminant(&from),
        }
    }
    /// Where a drop lands on this row, from the pointer's height in it.
    fn edge(self, from: Self, fraction: f32) -> Edge {
        match (self, from) {
            (Item::Group(Section::Playlists), Item::Playlist(_) | Item::Folder(_)) => Edge::Into,
            (Item::Folder(_), Item::Playlist(_)) => Edge::Into,
            (Item::Folder(_), Item::Folder(_)) if (0.25..0.75).contains(&fraction) => Edge::Into,
            _ if fraction > 0.5 => Edge::After,
            _ => Edge::Before,
        }
    }
}

/// Which side of a row a drop lands on, or inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Before,
    After,
    Into,
}
#[derive(Clone)]
struct SidebarDrag(Item, SharedString);
impl Render for SidebarDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::nav::chip(self.1.clone(), cx)
    }
}
/// A sidebar order a drop or a move produces.
#[derive(Clone, PartialEq)]
enum Reorder {
    Groups(bool),
    Collections(Vec<i64>),
    Organization(Arrangement),
}

/// What a name field edits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Naming {
    Subject(Subject),
    Folder(FolderId),
}
/// Rows beyond the viewport, on either side, that resolve artwork before
/// they are scrolled into view.
const OVERSCAN: usize = 8;
/// Before the first layout, artwork resolves for as many rows as a tall
/// sidebar shows.
const FIRST_ROWS: usize = 64;

/// Something saved with the panel changed.
struct LibraryChanged;
impl EventEmitter<LibraryChanged> for LibraryPanel {}

pub struct LibraryPanel {
    catalog: Entity<Catalog>,
    router: Entity<Router>,
    player: Entity<Player>,
    state: LibraryState,
    renaming: Option<(Naming, Entity<InputState>)>,
    /// Where a dragged sidebar item would land: beside this item or inside
    /// it. Only a drop that changes the order has one.
    insertion: Option<(Item, Edge)>,

    scroll: ScrollHandle,
    focus: FocusHandle,
    /// Follows the active browser, whose view the rows mark.
    browser: Option<Subscription>,
}

impl LibraryPanel {
    fn new(
        services: &Services,
        state: LibraryState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&services.catalog, |_, _, cx| cx.notify())
            .detach();
        if let Some(identities) = identity::authority(cx) {
            cx.observe(&identities, |_, _, cx| cx.notify()).detach();
        }
        cx.subscribe_in(&services.catalog, window, |s, _, e, window, cx| {
            if let CatalogEvent::Created(id) = e {
                s.set_closed(Section::Playlists, false, cx);
                if let Some(folder) = s.catalog.read(cx).organization.homes.get(id) {
                    s.state.folders_closed.remove(folder);
                }
                s.rename(Naming::Subject(Subject::Playlist(*id)), window, cx);
            } else if matches!(e, CatalogEvent::OrganizationAdopted)
                && s.state.arrangement() == s.catalog.read(cx).organization
            {
                s.state.collections.clear();
                s.state.playlists.clear();
                s.state.homes.clear();
                s.state.folders.clear();
                cx.emit(LibraryChanged);
            } else if let CatalogEvent::FolderCreated(id) = e {
                s.rename(Naming::Folder(*id), window, cx);
            }
        })
        .detach();
        cx.observe(&services.router, |s: &mut Self, _, cx| {
            s.follow(cx);
            cx.notify();
        })
        .detach();
        let scroll = ScrollHandle::new();
        scroll.set_offset(point(px(0.), px(-state.scroll.max(0.))));
        let mut this = Self {
            catalog: services.catalog.clone(),
            router: services.router.clone(),
            player: services.player.clone(),
            state,
            renaming: None,
            insertion: None,

            scroll,
            focus: cx.focus_handle(),
            browser: None,
        };
        this.follow(cx);
        this
    }
    fn adopt_legacy_order(&self, cx: &mut Context<Self>) {
        if self.catalog.read(cx).loaded {
            let legacy = self.state.arrangement();
            if legacy != Arrangement::default() {
                self.catalog
                    .update(cx, |c, cx| c.adopt_organization(legacy, cx));
            }
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        self.browser = self
            .router
            .read(cx)
            .active()
            .map(|browser| cx.subscribe(&browser, |_, _, _: &ViewChanged, cx| cx.notify()));
    }
    fn state(&self) -> LibraryState {
        LibraryState {
            scroll: -f32::from(self.scroll.offset().y),
            ..self.state.clone()
        }
    }
    fn closed(&self, section: Section) -> bool {
        match section {
            Section::Collections => self.state.collections_closed,
            Section::Playlists => self.state.playlists_closed,
        }
    }
    /// Expands or collapses a section. It never navigates, so the browser's
    /// destination and playback are unaffected.
    fn set_closed(&mut self, section: Section, closed: bool, cx: &mut Context<Self>) {
        if self.closed(section) == closed {
            return;
        }
        match section {
            Section::Collections => self.state.collections_closed = closed,
            Section::Playlists => self.state.playlists_closed = closed,
        }
        cx.emit(LibraryChanged);
        cx.notify();
    }
    /// The view the active browser shows.
    fn location(&self, cx: &App) -> Option<Location> {
        self.router
            .read(cx)
            .active()
            .map(|b| b.read(cx).location.clone())
    }
    fn open(
        router: &Entity<Router>,
        location: Location,
        new_tab: bool,
        w: &mut Window,
        cx: &mut App,
    ) {
        Router::open(router, Destination::View(location), new_tab, w, cx);
    }
    /// Edits the display name while keeping the catalog identity.
    fn rename(&mut self, id: Naming, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = (match id {
            Naming::Subject(Subject::Playlist(id)) => {
                self.catalog.read(cx).playlist(id).map(|p| p.name.clone())
            }
            Naming::Subject(Subject::Collection(id)) => self
                .catalog
                .read(cx)
                .collection(id)
                .map(|c| c.root.name.clone()),
            Naming::Folder(id) => self
                .catalog
                .read(cx)
                .organization
                .folders
                .iter()
                .find(|f| f.id == id)
                .map(|f| f.name.clone()),
        }) else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        cx.subscribe_in(&input, window, move |s, input, e, window, cx| match e {
            InputEvent::PressEnter { .. } | InputEvent::Blur
                if s.renaming
                    .as_ref()
                    .is_some_and(|(p, editor)| *p == id && editor == input) =>
            {
                let name = input.read(cx).value().to_string();
                s.renaming = None;
                match id {
                    Naming::Subject(Subject::Playlist(id)) => s
                        .catalog
                        .update(cx, |c, cx| c.rename_playlist(id, name, cx)),
                    Naming::Subject(Subject::Collection(id)) => {
                        s.catalog.update(cx, |c, cx| c.rename_root(id, name, cx))
                    }
                    Naming::Folder(id) => {
                        if let Some(next) = s.catalog.read(cx).organization.renamed(id, name) {
                            s.apply(Reorder::Organization(next), "Rename Folder", cx);
                        }
                    }
                }
                if matches!(e, InputEvent::PressEnter { .. }) {
                    s.focus.focus(window, cx);
                }
                cx.notify();
            }
            _ => {}
        })
        .detach();
        input.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        self.renaming = Some((id, input));
        cx.notify();
    }
    /// The catalog's playlists, in its own order.
    fn playlist_ids(&self, cx: &App) -> Vec<PlaylistId> {
        self.catalog
            .read(cx)
            .playlists
            .iter()
            .map(|p| p.id)
            .collect()
    }
    /// The order `from` would take if dropped at `edge` of `to`, or `None`
    /// when the drop would leave the order as it is.
    fn reordered(&self, from: Item, (to, edge): (Item, Edge), cx: &App) -> Option<Reorder> {
        let catalog = self.catalog.read(cx);
        let after = edge == Edge::After;
        let reorder = match (from, to) {
            // Two groups: the dragged one leads when dropped before the other.
            (Item::Group(from), Item::Group(_)) => {
                Reorder::Groups((from == Section::Playlists) != after)
            }
            (Item::Pin(from), Item::Pin(to)) => {
                let mut next = catalog.organization.clone();
                let index = next.pins.iter().position(|pin| pin.target == from)?;
                let pinned = next.pins.remove(index);
                let target =
                    next.pins.iter().position(|pin| pin.target == to)? + usize::from(after);
                if target == index {
                    return None;
                }
                next.pins.insert(target, pinned);
                return Some(Reorder::Organization(next));
            }
            (Item::Collection(from), Item::Collection(to)) => Reorder::Collections(move_to(
                &self.catalog.read(cx).organization.collections,
                catalog.collections.iter().map(|c| c.root.id),
                from,
                (to, after),
            )),
            (Item::Playlist(_) | Item::Folder(_), to) => {
                let entry = from.entry()?;
                let place = match (to, edge) {
                    (Item::Group(Section::Playlists), _) => Place::Into(None),
                    (Item::Folder(id), Edge::Into) => Place::Into(Some(id)),
                    (to, Edge::Before) => Place::Before(to.entry()?),
                    (to, Edge::After) => Place::After(to.entry()?),
                    _ => return None,
                };
                let ids = self.playlist_ids(cx);
                return self
                    .catalog
                    .read(cx)
                    .organization
                    .placed(entry, place, &ids)
                    .map(Reorder::Organization);
            }
            _ => return None,
        };
        let unchanged = match &reorder {
            Reorder::Groups(first) => *first == self.state.playlists_first,
            Reorder::Collections(ids) => {
                let mut current: Vec<_> = catalog.collections.iter().map(|c| c.root.id).collect();
                order_by(
                    &mut current,
                    &self.catalog.read(cx).organization.collections,
                    |id| *id,
                );
                current == *ids
            }
            Reorder::Organization(_) => false,
        };
        (!unchanged).then_some(reorder)
    }
    fn apply(&mut self, reorder: Reorder, name: &'static str, cx: &mut Context<Self>) {
        let first = match reorder {
            Reorder::Groups(first) => first,
            Reorder::Collections(ids) => {
                let mut next = self.catalog.read(cx).organization.clone();
                next.collections = ids;
                self.catalog
                    .update(cx, |c, cx| c.edit_organization(next, name, None, cx));
                return;
            }
            Reorder::Organization(next) => {
                self.catalog
                    .update(cx, |c, cx| c.edit_organization(next, name, None, cx));
                return;
            }
        };
        let before = self.state.playlists_first;
        let panel = cx.weak_entity();
        crate::editing::record(cx, name, move |dir, _, cx| {
            let (expected, target) = dir.values(&before, &first);
            panel.update(cx, |p, cx| {
                anyhow::ensure!(
                    p.state.playlists_first == *expected,
                    "The sidebar sections have changed."
                );
                p.state.playlists_first = *target;
                cx.emit(LibraryChanged);
                cx.notify();
                Ok(())
            })?
        });
        self.state.playlists_first = first;
        cx.emit(LibraryChanged);
        cx.notify();
    }

    /// The items that share `item`'s place: its section's collections, or
    /// the playlists or folders in the same folder.
    fn siblings(&self, item: Item, cx: &App) -> Vec<Item> {
        let catalog = self.catalog.read(cx);
        match item {
            Item::Group(_) => vec![],
            Item::Pin(_) => catalog
                .organization
                .pins
                .iter()
                .map(|p| Item::Pin(p.target))
                .collect(),
            Item::Collection(_) => {
                let mut ids: Vec<_> = catalog.collections.iter().map(|c| c.root.id).collect();
                order_by(
                    &mut ids,
                    &self.catalog.read(cx).organization.collections,
                    |id| *id,
                );
                ids.into_iter().map(Item::Collection).collect()
            }
            Item::Playlist(_) | Item::Folder(_) => {
                let a = &self.catalog.read(cx).organization;
                let Some(entry) = item.entry() else {
                    return vec![];
                };
                let parent = a.parent(entry);
                a.rows(&self.playlist_ids(cx), |_| false)
                    .into_iter()
                    .filter(|(e, _)| {
                        a.parent(*e) == parent
                            && std::mem::discriminant(e) == std::mem::discriminant(&entry)
                    })
                    .map(|(e, _)| match e {
                        Entry::Folder(id) => Item::Folder(id),
                        Entry::Playlist(id) => Item::Playlist(id),
                    })
                    .collect()
            }
        }
    }

    /// Moves an item one place up or down among its siblings, for the
    /// keyboard and the context menu.
    fn nudge(&mut self, item: Item, down: bool, cx: &mut Context<Self>) {
        let siblings = self.siblings(item, cx);
        let Some(at) = siblings.iter().position(|i| *i == item) else {
            return;
        };
        let neighbor = if down {
            siblings.get(at + 1)
        } else {
            at.checked_sub(1).and_then(|i| siblings.get(i))
        };
        let edge = if down { Edge::After } else { Edge::Before };
        if let Some(reorder) = neighbor.and_then(|n| self.reordered(item, (*n, edge), cx)) {
            self.apply(reorder, "Reorder Sidebar", cx);
        }
    }

    /// Whether `item` can move one place up and one place down.
    fn movable(&self, item: Item, cx: &App) -> (bool, bool) {
        let siblings = self.siblings(item, cx);
        let at = siblings.iter().position(|i| *i == item);
        (
            at.is_some_and(|at| at > 0),
            at.is_some_and(|at| at + 1 < siblings.len()),
        )
    }

    /// Move Up and Move Down, the keyboard's way to reorder `item`.
    fn order_items(
        menu: PopupMenu,
        panel: WeakEntity<Self>,
        item: Item,
        (up, down): (bool, bool),
    ) -> PopupMenu {
        let lower = panel.clone();
        menu.item(
            PopupMenuItem::new("Move Up")
                .disabled(!up)
                .on_click(move |_, _, cx| {
                    let _ = panel.update(cx, |p, cx| p.nudge(item, false, cx));
                }),
        )
        .item(
            PopupMenuItem::new("Move Down")
                .disabled(!down)
                .on_click(move |_, _, cx| {
                    let _ = lower.update(cx, |p, cx| p.nudge(item, true, cx));
                }),
        )
    }

    /// Makes a row draggable among its siblings. While a sibling is dragged
    /// over it, the half under the pointer decides whether the item lands
    /// before or after it, and a line on that edge shows where. The line
    /// overlays the boundary, so nothing moves while dragging.
    fn reorderable(
        &self,
        row: Stateful<Div>,
        item: Item,
        label: String,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let panel = cx.weak_entity();
        let tracker = cx.weak_entity();
        let accent = materials(cx).accent;
        let line = self
            .insertion
            .filter(|(target, _)| *target == item && cx.has_active_drag())
            .map(|(_, edge)| match edge {
                // A folder that would take the item outlines itself.
                Edge::Into => div()
                    .absolute()
                    .inset_0()
                    .mx(px(crate::ui::nav::ROW_INSET))
                    .rounded(px(crate::ui::theme::size::radius()))
                    .border_2()
                    .border_color(accent),
                Edge::Before | Edge::After => div()
                    .absolute()
                    .left(px(2.))
                    .right(px(2.))
                    .h(px(2.))
                    .rounded(px(1.))
                    .bg(accent)
                    .map(|d| {
                        if edge == Edge::After {
                            d.bottom(px(-1.))
                        } else {
                            d.top(px(-1.))
                        }
                    }),
            });
        row.relative()
            .children(line)
            .on_drag(SidebarDrag(item, label.into()), |drag, _, _, cx| {
                cx.new(|_| drag.clone())
            })
            .on_drag_move::<SidebarDrag>(move |event, _, cx| {
                let bounds = event.bounds;
                let position = event.event.position;
                let from = event.drag(cx).0;
                let over = bounds.contains(&position) && item.accepts(from);
                let fraction = f32::from(position.y - bounds.top()) / f32::from(bounds.size.height);
                let edge = item.edge(from, fraction);
                let _ = tracker.update(cx, |p, cx| {
                    let next = if over {
                        p.reordered(from, (item, edge), cx).map(|_| (item, edge))
                    } else if p.insertion.is_some_and(|(target, _)| target == item) {
                        None
                    } else {
                        return;
                    };
                    if p.insertion != next {
                        p.insertion = next;
                        cx.notify();
                    }
                });
            })
            .on_drop(move |drag: &SidebarDrag, _, cx| {
                if !item.accepts(drag.0) {
                    return;
                }
                cx.stop_propagation();
                let _ = panel.update(cx, |p, cx| {
                    let target = p.insertion.take().filter(|(target, _)| *target == item);
                    if let Some(reorder) = target.and_then(|t| p.reordered(drag.0, t, cx)) {
                        p.apply(reorder, "Reorder Sidebar", cx);
                    }
                    cx.notify();
                });
            })
    }

    /// Deeply nested rows still need room for their icon, title and disclosure.
    fn indentation(&self, depth: usize) -> f32 {
        let width = f32::from(self.scroll.bounds().size.width);
        let available = (width - 2. * EDGE - ART - 80.).max(0.);
        (depth as f32 * INDENT).min(available)
    }

    /// The name field that replaces a row while it is renamed, at the
    /// row's depth and with its identity.
    fn name_editor(
        &self,
        naming: Naming,
        row: usize,
        depth: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (_, input) = self.renaming.as_ref().filter(|(id, _)| *id == naming)?;
        let (label, art) = match naming {
            Naming::Subject(subject @ Subject::Playlist(_)) => {
                ("Playlist name", self.identity(subject, row, window, cx))
            }
            Naming::Subject(subject @ Subject::Collection(_)) => {
                ("Collection name", self.identity(subject, row, window, cx))
            }
            Naming::Folder(_) => ("Folder name", folder_glyph(true, materials(cx))),
        };
        Some(
            h_flex()
                .h(px(crate::ui::theme::metrics().art_row))
                .pl(px(EDGE + self.indentation(depth)))
                .pr(px(EDGE - 4.))
                .gap(px(6.))
                .flex_shrink_0()
                .items_center()
                .key_context("LocationBar")
                .on_action(
                    cx.listener(|s, _: &crate::browse::location::CancelEdit, w, cx| {
                        if s.renaming.take().is_some() {
                            s.focus.focus(w, cx);
                            cx.notify();
                        }
                    }),
                )
                .child(art.mr(px(4.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(input).xsmall().aria_label(label)),
                )
                .into_any_element(),
        )
    }

    fn confirm_remove_root(&mut self, id: RootId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.catalog.read(cx).collection(id) else {
            return;
        };
        let name = c.root.name.clone();
        let catalog = self.catalog.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let catalog = catalog.clone();
            alert
                .title(format!("Remove “{name}” from the library?"))
                .description(
                    "Music files stay in their current folder. Favorites, ratings, and \
                     playlist entries are kept and reconnect if you add the folder again.",
                )
                .show_cancel(true)
                .ok_text("Remove from Library")
                .on_ok(move |_, _, cx| {
                    catalog.update(cx, |c, cx| c.remove_root(id, cx));
                    true
                })
        });
    }
    fn library_menu(menu: PopupMenu) -> PopupMenu {
        menu.item(
            PopupMenuItem::new("Add Music Folder…")
                .action(Box::new(crate::browse::table::AddMusicFolder)),
        )
        .item(
            PopupMenuItem::new("New Playlist")
                .action(Box::new(crate::workspace::shell::NewPlaylist)),
        )
    }
    /// Open in New Tab and Open Beside for a view. Clicking the row or
    /// pressing Enter opens it here.
    fn open_items(menu: PopupMenu, router: Entity<Router>, location: Location) -> PopupMenu {
        Destination::View(location).open_items(menu, router)
    }
    /// A row that opens `location`: in the active browser, or in a new one
    /// with Ctrl.
    fn opens(row: Stateful<Div>, router: &Entity<Router>, location: Location) -> Stateful<Div> {
        let router = router.clone();
        row.on_click(move |e, w, cx| {
            Self::open(
                &router,
                location.clone(),
                e.modifiers().secondary(cx),
                w,
                cx,
            )
        })
    }

    /// A built-in destination: a row that opens `location`, with the same
    /// open actions as every other. Tracks also offers the library's own
    /// commands, as the whole library's entry point.
    fn destination_row(
        &self,
        (id, label): (&'static str, &'static str),
        icon: IconName,
        location: Location,
        selected: bool,
        gap: f32,
        m: &crate::ui::theme::Materials,
    ) -> AnyElement {
        let router = self.router.clone();
        let catalog = self.catalog.clone();
        let target = location.clone();
        let library = location == Location::Library(None);
        Self::opens(
            nav_row(id.into(), Icon::new(icon), label.into(), selected, m).mt(px(gap)),
            &self.router,
            location,
        )
        .context_menu(move |menu, _, cx| {
            let menu = Self::open_items(menu, router.clone(), target.clone());
            let menu = Self::pin_item(menu, &catalog, &target, label, cx);
            if library {
                Self::library_menu(menu.separator())
            } else {
                menu
            }
        })
        .into_any_element()
    }
    /// Whether row `ix` is in view or close to it. The panel draws every
    /// row, so only these resolve artwork: a long list of playlists must not
    /// crowd the covers a table shows out of the shared cache.
    fn near_view(&self, ix: usize) -> bool {
        if self.scroll.bounds_for_item(0).is_none() {
            return ix < FIRST_ROWS;
        }
        let first = self.scroll.top_item().saturating_sub(OVERSCAN);
        (first..=self.scroll.bottom_item() + OVERSCAN).contains(&ix)
    }
    /// The identity of `subject`, shown by row `ix`, at the sidebar's size.
    fn identity(&self, subject: Subject, ix: usize, window: &mut Window, cx: &mut App) -> Div {
        if self.near_view(ix) {
            identity::tile(subject, ART, window, cx)
        } else {
            identity::placeholder(ART, cx)
        }
    }

    /// Ways to browse the whole library, the listener's own destinations,
    /// collections and playlists, in that order. Spacing alone separates the
    /// first two groups; collections and playlists have headings.
    fn render_rows(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let m = *materials(cx);
        let location = self.location(cx);
        let mut rows = vec![];
        let destinations = [
            (
                ("tracks", "Tracks"),
                IconName::Music,
                Location::Library(None),
                matches!(
                    location,
                    Some(
                        Location::Library(None)
                            | Location::Disc { root: None, .. }
                            | Location::Release { root: None, .. }
                    )
                ),
                0.,
            ),
            (
                ("releases", "Releases"),
                IconName::DiscAlbum,
                Location::Releases,
                location == Some(Location::Releases),
                0.,
            ),
            (
                ("visual-library", "Artwork"),
                IconName::Images,
                Location::artwork(),
                matches!(location, Some(Location::Artwork { .. })),
                0.,
            ),
            (
                ("artists", "Artists"),
                IconName::UserRound,
                Location::Artists,
                matches!(location, Some(Location::Artists | Location::Artist { .. })),
                0.,
            ),
            (
                ("liked", "Favorites"),
                IconName::Heart,
                Location::Liked,
                location == Some(Location::Liked),
                GROUP_GAP,
            ),
            (
                ("recently-played", "Recently Played"),
                IconName::ClockFading,
                Location::RecentlyPlayed,
                location == Some(Location::RecentlyPlayed),
                0.,
            ),
        ];
        for (name, icon, target, selected, gap) in destinations {
            rows.push(self.destination_row(name, icon, target, selected, gap, &m));
        }
        self.pinned_rows(&mut rows, location.as_ref(), window, cx);
        let first = rows.len();
        if self.state.playlists_first {
            rows.extend(self.render_playlists(location.clone(), first, window, cx));
        }
        rows.push(self.section_header(
            (Section::Collections, "Collections", Location::Collections),
            location.as_ref(),
            ("Add Music Folder…", crate::browse::table::AddMusicFolder),
            cx,
        ));
        let mut collections = if self.state.collections_closed {
            vec![]
        } else {
            self.catalog.read(cx).collections.clone()
        };
        order_by(
            &mut collections,
            &self.catalog.read(cx).organization.collections,
            |c| c.root.id,
        );
        for c in collections {
            let id = c.root.id;
            if let Some(edit) = self.name_editor(
                Naming::Subject(Subject::Collection(id)),
                rows.len(),
                0,
                window,
                cx,
            ) {
                rows.push(edit);
                continue;
            }
            let path = c.root.path.clone();
            let status = c.status;
            let tip = (!c.online).then_some("Not available");
            let this = cx.weak_entity();
            let router = self.router.clone();
            let scanning = self.catalog.read(cx).is_scanning(id);
            let selected = match location {
                Some(
                    Location::Library(Some(r))
                    | Location::Disc { root: Some(r), .. }
                    | Location::Release { root: Some(r), .. },
                ) => r == id,
                _ => false,
            };
            let view = Location::Library(Some(id));
            // A collection is a folder on disk: one that cannot be reached
            // says so in place of its identity.
            // Its own work shows over its tile, taking nothing from its name.
            let art = if !c.online {
                identity::unavailable(ART, cx)
            } else if self.near_view(rows.len()) {
                identity::browsing_tile(
                    Subject::Collection(id),
                    ART,
                    status.filter(|_| scanning),
                    window,
                    cx,
                )
            } else {
                identity::placeholder(ART, cx)
            };
            let name = c.root.name.clone();
            let row = identity_row(
                ("collection", id as usize).into(),
                art,
                name.clone().into(),
                selected,
                &m,
            )
            .when(!c.online, |d| d.opacity(0.45))
            .when_some(tip, |d, tip| d.tooltip(crate::ui::tooltips::text(tip)));
            let row = self.reorderable(row, Item::Collection(id), name.clone(), cx);
            let pin_catalog = self.catalog.clone();
            let row =
                Self::opens(row, &self.router, view.clone()).context_menu(move |menu, _, cx| {
                    let movable = this
                        .upgrade()
                        .map(|p| p.read(cx).movable(Item::Collection(id), cx))
                        .unwrap_or_default();
                    let menu = Self::pin_item(menu, &pin_catalog, &view, &name, cx);
                    let (b, c, rename) = (this.clone(), this.clone(), this.clone());
                    let folder = path.clone();
                    let name = name.clone();
                    let r = router.clone();
                    let menu = Self::open_items(menu, router.clone(), view.clone())
                        .item(
                            PopupMenuItem::new("Browse Folder").on_click(move |_, w, cx| {
                                let destination = Destination::Folder {
                                    path: folder.clone(),
                                    root: None,
                                };
                                Router::open(&r, destination, false, w, cx)
                            }),
                        )
                        .item(PopupMenuItem::new("Rename").on_click(move |_, w, cx| {
                            let _ = rename.update(cx, |s, cx| {
                                s.rename(Naming::Subject(Subject::Collection(id)), w, cx)
                            });
                        }));
                    let menu = Self::order_items(menu, b.clone(), Item::Collection(id), movable)
                        .separator()
                        .item(PopupMenuItem::new("Appearance…").on_click(move |_, w, cx| {
                            Editor::open(Subject::Collection(id), name.clone().into(), w, cx)
                        }))
                        .item(PopupMenuItem::new("Rescan").disabled(scanning).on_click(
                            move |_, _, cx| {
                                let _ = b.update(cx, |s, cx| {
                                    s.catalog.update(cx, |c, cx| c.rescan(id, cx))
                                });
                            },
                        ))
                        .item(PopupMenuItem::new("Remove from Library…").on_click(
                            move |_, w, cx| {
                                let _ = c.update(cx, |s, cx| s.confirm_remove_root(id, w, cx));
                            },
                        ))
                        .separator();
                    Self::library_menu(menu)
                });
            rows.push(row.into_any_element());
        }
        if !self.state.playlists_first {
            rows.extend(self.render_playlists(location, rows.len(), window, cx));
        }
        rows
    }
    /// A section heading: its chevron collapses the section, the heading
    /// opens its overview, and the plus at the right adds a folder or playlist.
    fn section_header<A: Action + Clone>(
        &self,
        (section, title, location): (Section, &'static str, Location),
        current: Option<&Location>,
        (add_label, action): (&'static str, A),
        cx: &Context<Self>,
    ) -> AnyElement {
        let selected = current == Some(&location);
        let open = !self.closed(section);
        let m = *materials(cx);
        let browse = self.router.clone();
        let menu_action = action.clone();
        // Historic panel records have no catalog instance. Import their local
        // IDs only when the listener explicitly assigns them to this library.
        let legacy = self.state.arrangement();
        let adopt = cx.weak_entity();
        let offer_import = section == Section::Playlists
            && legacy != Arrangement::default()
            && self.catalog.read(cx).loaded
            && self.catalog.read(cx).organization == Arrangement::default();
        let (toggle, keys, folders) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let add = crate::ui::row_icon_button::new("add", add_label, IconName::Plus, true, cx)
            .aria_description(add_label)
            .tooltip(crate::ui::tooltips::text(add_label))
            .on_click(move |_, w, cx| {
                cx.stop_propagation();
                w.dispatch_action(Box::new(action.clone()), cx);
            });
        self.reorderable(
            section_row(
                title.into(),
                title.into(),
                open,
                selected,
                &m,
                move |_, cx| {
                    let _ = toggle.update(cx, |s, cx| s.set_closed(section, open, cx));
                },
                add,
            ),
            Item::Group(section),
            title.to_owned(),
            cx,
        )
        .mt(px(crate::ui::theme::metrics().section))
        .on_click(move |e, w, cx| {
            Self::open(
                &browse,
                location.clone(),
                e.modifiers().secondary(cx),
                w,
                cx,
            )
        })
        // Left collapses and Right expands, as in the Files tree.
        .on_key_down(move |e, _, cx| {
            if e.keystroke.modifiers.modified() {
                return;
            }
            let closed = match e.keystroke.key.as_str() {
                "left" => true,
                "right" => false,
                _ => return,
            };
            let _ = keys.update(cx, |s, cx| s.set_closed(section, closed, cx));
            cx.stop_propagation();
        })
        .context_menu(move |menu, _, _| {
            let menu =
                menu.item(PopupMenuItem::new(add_label).action(Box::new(menu_action.clone())));
            if section != Section::Playlists {
                return menu;
            }
            let menu = if offer_import {
                let adopt = adopt.clone();
                menu.item(PopupMenuItem::new("Use Saved Sidebar Order").on_click(
                    move |_, _, cx| {
                        let _ = adopt.update(cx, |panel, cx| panel.adopt_legacy_order(cx));
                    },
                ))
            } else {
                menu
            };
            let panel = folders.clone();
            menu.item(PopupMenuItem::new("New Folder").on_click(move |_, w, cx| {
                let _ = panel.update(cx, |s, cx| s.new_folder(None, w, cx));
            }))
        })
        .into_any_element()
    }

    /// The Playlists heading and its rows, the first being row `first`.
    /// Folders lead each level; what a folder holds is indented beneath it.
    fn render_playlists(
        &self,
        location: Option<Location>,
        first: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let m = *materials(cx);
        let catalog_playlists = self.catalog.read(cx).playlists.clone();
        let ids: Vec<_> = catalog_playlists.iter().map(|p| p.id).collect();
        let arrangement = self.catalog.read(cx).organization.clone();
        let mut rows = vec![self.section_header(
            (Section::Playlists, "Playlists", Location::Playlists),
            location.as_ref(),
            ("New Playlist", crate::workspace::shell::NewPlaylist),
            cx,
        )];
        if self.state.playlists_closed {
            return rows;
        }
        if catalog_playlists.is_empty() && arrangement.folders.is_empty() {
            rows.push(self.new_playlist_row(&m));
            return rows;
        }
        let lookup: std::collections::HashMap<_, _> =
            catalog_playlists.iter().map(|p| (p.id, p)).collect();
        let counts = arrangement.folder_counts(&ids);
        let closed = &self.state.folders_closed;
        for (entry, depth) in arrangement.rows(&ids, |id| closed.contains(&id)) {
            let ix = first + rows.len();
            match entry {
                Entry::Folder(id) => {
                    if let Some(edit) = self.name_editor(Naming::Folder(id), ix, depth, window, cx)
                    {
                        rows.push(edit);
                        continue;
                    }
                    rows.push(self.folder_row(
                        &arrangement,
                        id,
                        depth,
                        counts.get(&id).copied().unwrap_or_default(),
                        cx,
                    ));
                }
                Entry::Playlist(id) => {
                    let Some(p) = lookup.get(&id) else {
                        continue;
                    };
                    if let Some(edit) = self.name_editor(
                        Naming::Subject(Subject::Playlist(id)),
                        ix,
                        depth,
                        window,
                        cx,
                    ) {
                        rows.push(edit);
                        continue;
                    }
                    rows.push(self.playlist_row(p, (ix, depth), location.as_ref(), window, cx));
                }
            }
        }
        rows
    }

    /// The first playlist's place: a quiet row that makes one.
    fn new_playlist_row(&self, m: &crate::ui::theme::Materials) -> AnyElement {
        nav_row(
            "new-playlist".into(),
            Icon::new(IconName::Plus),
            "New Playlist".into(),
            false,
            m,
        )
        .on_click(|_, w, cx| w.dispatch_action(Box::new(crate::workspace::shell::NewPlaylist), cx))
        .into_any_element()
    }

    fn playlist_row(
        &self,
        p: &library_core::store::Playlist,
        (ix, depth): (usize, usize),
        location: Option<&Location>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let m = *materials(cx);
        let id = p.id;
        let selected = location == Some(&Location::Playlist(id));
        let row = identity_row(
            ("playlist", id as usize).into(),
            self.identity(Subject::Playlist(id), ix, window, cx),
            p.name.clone().into(),
            selected,
            &m,
        )
        .pl(px(EDGE - 1. - ROW_INSET + self.indentation(depth)));
        let (player, catalog, router) = (
            self.player.clone(),
            self.catalog.clone(),
            self.router.clone(),
        );
        let this = cx.weak_entity();
        let name = p.name.clone();
        let row = self.reorderable(row, Item::Playlist(id), name.clone(), cx);

        playlist_target(
            Self::opens(row, &self.router, Location::Playlist(id)),
            id,
            p.name.clone().into(),
            catalog.clone(),
            cx,
        )
        .context_menu(move |menu, w, cx| {
            let movable = this
                .upgrade()
                .map(|p| p.read(cx).movable(Item::Playlist(id), cx))
                .unwrap_or_default();
            let menu = Self::open_items(menu, router.clone(), Location::Playlist(id));
            let menu =
                Self::pin_item(menu, &catalog, &Location::Playlist(id), &name, cx).separator();
            let this = this.clone();
            let menu = playlist_playback(menu, id, catalog.clone(), player.clone())
                .separator()
                .item(PopupMenuItem::new("Rename").on_click({
                    let this = this.clone();
                    move |_, w, cx| {
                        let _ = this.update(cx, |s, cx| {
                            s.rename(Naming::Subject(Subject::Playlist(id)), w, cx)
                        });
                    }
                }));
            let menu = Self::order_items(menu, this.clone(), Item::Playlist(id), movable);
            let menu = Self::move_to_menu(menu, this, Entry::Playlist(id), &catalog, w, cx);
            playlist_editing(menu, &name, id, catalog.clone(), w, cx)
        })
        .into_any_element()
    }

    /// A folder of playlists: it opens and closes in place, never
    /// navigating, and takes playlists and folders dropped on it.
    fn folder_row(
        &self,
        arrangement: &Arrangement,
        id: FolderId,
        depth: usize,
        held: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let m = *materials(cx);
        let Some(folder) = arrangement.folder(id) else {
            return div().into_any_element();
        };
        let open = !self.state.folders_closed.contains(&id);
        let name = folder.name.clone();
        let row = nav_surface(
            ("playlist-folder", id as usize).into(),
            name.clone().into(),
            false,
            &m,
        )
        .h(px(crate::ui::theme::metrics().art_row))
        .pl(px(EDGE - 1. - ROW_INSET + self.indentation(depth)))
        .aria_expanded(open)
        .aria_description(match held {
            1 => "1 playlist".to_owned(),
            n => format!("{n} playlists"),
        })
        .child(folder_glyph(open, &m))
        .child(div().flex_1().min_w_0().truncate().child(name.clone()))
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(px(crate::ui::theme::size::ICON_SMALL))
            .text_color(m.text_faint),
        );
        let (toggle, keys) = (cx.weak_entity(), cx.weak_entity());
        let row = self
            .reorderable(row, Item::Folder(id), name.clone(), cx)
            .on_click(move |_, _, cx| {
                let _ = toggle.update(cx, |s, cx| s.set_folder_open(id, !open, cx));
            })
            .on_key_down(move |e, _, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                let open = match e.keystroke.key.as_str() {
                    "left" => false,
                    "right" => true,
                    _ => return,
                };
                let _ = keys.update(cx, |s, cx| s.set_folder_open(id, open, cx));
                cx.stop_propagation();
            });
        let this = cx.weak_entity();
        let catalog = self.catalog.clone();
        row.context_menu(move |menu, w, cx| {
            let movable = this
                .upgrade()
                .map(|p| p.read(cx).movable(Item::Folder(id), cx))
                .unwrap_or_default();
            let (playlist, folder, rename, remove) =
                (this.clone(), this.clone(), this.clone(), this.clone());
            let menu = menu
                .item(
                    PopupMenuItem::new("New Playlist").on_click(move |_, _, cx| {
                        let _ = playlist.update(cx, |s, cx| {
                            s.catalog.update(cx, |catalog, cx| {
                                catalog.create_playlist_in(
                                    crate::catalog::Targets::Tracks(Vec::new()).into(),
                                    "New Playlist".into(),
                                    Some(id),
                                    cx,
                                );
                            })
                        });
                    }),
                )
                .item(PopupMenuItem::new("New Folder").on_click(move |_, w, cx| {
                    let _ = folder.update(cx, |s, cx| s.new_folder(Some(id), w, cx));
                }))
                .separator()
                .item(PopupMenuItem::new("Rename").on_click(move |_, w, cx| {
                    let _ = rename.update(cx, |s, cx| s.rename(Naming::Folder(id), w, cx));
                }));
            let menu = Self::order_items(menu, this.clone(), Item::Folder(id), movable);
            Self::move_to_menu(menu, this.clone(), Entry::Folder(id), &catalog, w, cx)
                .separator()
                .item(
                    PopupMenuItem::new("Remove Folder").on_click(move |_, _, cx| {
                        let _ = remove.update(cx, |s, cx| {
                            if let Some(next) = s.catalog.read(cx).organization.without_folder(id) {
                                s.apply(Reorder::Organization(next), "Remove Folder", cx);
                            }
                        });
                    }),
                )
        })
        .into_any_element()
    }

    /// Move To, the keyboard's way into and out of folders.
    fn move_to_menu(
        menu: PopupMenu,
        panel: WeakEntity<Self>,
        entry: Entry,
        catalog: &Entity<Catalog>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let arrangement = &catalog.read(cx).organization;
        let home = arrangement.parent(entry);
        let folders: Vec<_> = arrangement
            .folder_tree()
            .into_iter()
            .filter(|(f, _)| match entry {
                Entry::Folder(id) => !arrangement.within(*f, id),
                Entry::Playlist(_) => true,
            })
            .filter_map(|(id, depth)| Some((id, depth, arrangement.folder(id)?.name.clone())))
            .collect();
        if folders.is_empty() && home.is_none() {
            return menu;
        }
        menu.submenu("Move To", window, cx, move |mut menu, _, _| {
            let top = panel.clone();
            menu = menu.item(
                PopupMenuItem::new("Playlists")
                    .checked(home.is_none())
                    .on_click(move |_, _, cx| {
                        let _ = top.update(cx, |s, cx| s.place(entry, Place::Into(None), cx));
                    }),
            );
            for (id, depth, name) in &folders {
                let (id, panel) = (*id, panel.clone());
                if Entry::Folder(id) == entry {
                    continue;
                }
                menu = menu.item(
                    PopupMenuItem::new(format!("{}{name}", "    ".repeat(depth + 1)))
                        .checked(home == Some(id))
                        .on_click(move |_, _, cx| {
                            let _ =
                                panel.update(cx, |s, cx| s.place(entry, Place::Into(Some(id)), cx));
                        }),
                );
            }
            menu
        })
    }

    fn place(&mut self, entry: Entry, place: Place, cx: &mut Context<Self>) {
        let ids = self.playlist_ids(cx);
        if let Some(next) = self
            .catalog
            .read(cx)
            .organization
            .placed(entry, place, &ids)
        {
            if let Place::Into(Some(folder)) = place {
                self.state.folders_closed.remove(&folder);
            }
            self.apply(Reorder::Organization(next), "Move Playlist", cx);
        }
    }

    /// A new folder, named at once, at the end of `parent`.
    fn new_folder(
        &mut self,
        parent: Option<FolderId>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (next, id) = self
            .catalog
            .read(cx)
            .organization
            .with_folder("New Folder".into(), parent);
        if let Some(parent) = parent {
            self.state.folders_closed.remove(&parent);
        }
        self.state.playlists_closed = false;
        cx.emit(LibraryChanged);
        self.catalog.update(cx, |c, cx| {
            c.edit_organization(next, "New Folder", Some(id), cx)
        });
    }

    fn set_folder_open(&mut self, id: FolderId, open: bool, cx: &mut Context<Self>) {
        let changed = if open {
            self.state.folders_closed.remove(&id)
        } else {
            self.state.folders_closed.insert(id)
        };
        if changed {
            cx.emit(LibraryChanged);
            cx.notify();
        }
    }
}

/// A playlist folder's glyph, in the identity column.
fn folder_glyph(open: bool, m: &crate::ui::theme::Materials) -> Div {
    div()
        .w(px(ART))
        .flex_shrink_0()
        .flex()
        .justify_center()
        .child(
            Icon::new(if open {
                IconName::FolderOpen
            } else {
                IconName::Folder
            })
            .size(px(crate::ui::nav::ICON))
            .text_color(m.text_faint),
        )
}

/// Adds a folder to the library where it is.
fn add_folder(catalog: &Entity<Catalog>, path: PathBuf, cx: &mut App) {
    catalog.update(cx, |c, cx| c.add_root(path, cx));
}

impl Render for LibraryPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let catalog = self.catalog.clone();
        let rows = self.render_rows(window, cx);
        v_flex()
            .id("library-panel")
            .group("library-panel")
            .key_context("Library")
            .track_focus(&self.focus)
            .size_full()
            .bg(m.canvas)
            // A folder from Files, anywhere over the panel, joins the library.
            .drag_over::<DraggedFolder>(move |d, _, _, _| d.bg(m.accent.opacity(0.06)))
            .on_drop(move |d: &DraggedFolder, _, cx| add_folder(&catalog, d.path.clone(), cx))
            .context_menu(|menu, _, _| Self::library_menu(menu))
            .child(
                v_flex()
                    .id("library")
                    .flex_1()
                    .min_h_0()
                    .pt(px(6.))
                    .pb(px(12.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows),
            )
            .child(
                // Says what a folder dropped here will do, only while one is
                // dragged over the panel.
                h_flex()
                    .hidden()
                    .group_drag_over::<DraggedFolder>("library-panel", |s| s.flex())
                    .flex_shrink_0()
                    .h(px(34.))
                    .mx(px(8.))
                    .mb(px(8.))
                    .px(px(10.))
                    .gap(px(8.))
                    .items_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(m.accent.opacity(0.5))
                    .text_size(px(12.5))
                    .text_color(m.text)
                    .child(
                        Icon::new(IconName::FolderPlus)
                            .size(px(14.))
                            .text_color(m.accent),
                    )
                    .child("Add folder to Library"),
            )
    }
}

impl PanelContent for Entity<LibraryPanel> {
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus.clone()
    }
    fn title(&self, _: &App) -> SharedString {
        SPEC.title.into()
    }
    fn save(&self, cx: &App) -> serde_json::Value {
        serde_json::to_value(self.read(cx).state()).unwrap_or_default()
    }
    fn watch(&self, cx: &mut Context<super::Panel>) -> Vec<Subscription> {
        vec![cx.subscribe(self, |_, _, _: &LibraryChanged, cx| {
            cx.emit(super::PanelRequest::Changed)
        })]
    }
    fn accepts_folder(&self) -> bool {
        true
    }
    fn drop_folder(&self, path: PathBuf, cx: &mut App) {
        let catalog = self.read(cx).catalog.clone();
        add_folder(&catalog, path, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::LibraryState;
    use crate::catalog::Targets;
    use library_core::store::Scope;

    #[test]
    fn sections_restore_their_disclosure_independently_with_the_scroll_position() {
        // Workspaces saved before Collections could collapse keep Playlists'.
        let state: LibraryState = serde_json::from_value(serde_json::json!({
            "playlists_closed": true, "scroll": 114.
        }))
        .unwrap();
        assert!(state.playlists_closed && !state.collections_closed);
        assert_eq!(
            serde_json::to_value(state).unwrap(),
            serde_json::json!({"scroll": 114., "playlists_closed": true})
        );
        let state: LibraryState =
            serde_json::from_value(serde_json::json!({"collections_closed": true})).unwrap();
        assert!(state.collections_closed && !state.playlists_closed);
        assert_eq!(
            serde_json::to_value(LibraryState::default()).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn saved_sidebar_order_survives_additions_and_deletions() {
        let ids = super::move_to(&[4, 2, 1], [1, 2, 3].into_iter(), 3, (2, false));
        assert_eq!(ids, [3, 2, 1]);
        // The edge the insertion line shows is where the item lands, in
        // either direction.
        let moved = |from, to| super::move_to(&[], [1, 2, 3].into_iter(), from, to);
        assert_eq!(moved(1, (2, true)), [2, 1, 3]);
        assert_eq!(moved(1, (2, false)), [1, 2, 3]);
        assert_eq!(moved(3, (1, false)), [3, 1, 2]);
        assert_eq!(moved(3, (2, true)), [1, 2, 3]);
        assert_eq!(moved(1, (3, true)), [2, 3, 1]);
        let state = LibraryState {
            collections: ids,
            playlists_first: true,
            ..Default::default()
        };
        let restored: LibraryState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        let mut current = [1, 2, 3, 7];
        super::order_by(&mut current, &restored.collections, |id| *id);
        assert!(restored.playlists_first);
        assert_eq!(current, [3, 2, 1, 7]);
    }

    #[test]
    fn a_playlist_takes_tracks_and_other_playlists_entries_but_not_its_own() {
        assert!(Targets::Keys(Scope::Library(None), vec![1, 2]).can_copy_to(7));
        assert!(Targets::Keys(Scope::Playlist(3), vec![1, 1]).can_copy_to(7));
        assert!(Targets::Keys(Scope::Liked, vec![4]).can_copy_to(7));
        assert!(!Targets::Keys(Scope::Playlist(7), vec![1]).can_copy_to(7));
        assert!(!Targets::Tracks(vec![]).can_copy_to(7));
    }
}
