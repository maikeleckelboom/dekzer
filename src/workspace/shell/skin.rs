//! Pane headers: a pane names its panel and holds the panel's controls in
//! one row, or shows a tab strip while it holds several panels. Headers in
//! the window's top row are its caption. The dock owns the layout, panel
//! dragging, tab order and selection.
mod seams;
mod side_layout;
mod tabs;
use super::{
    Shell,
    chrome::{Corner, TopRow},
};
use crate::{
    browse::table::DraggedTracks,
    ui::header::HeaderContext,
    ui::nav::DraggedFolder,
    ui::theme::materials,
    workspace::panels::{Panel, PanelRequest},
};
use gpui_kit::{
    assets::IconName,
    base::ResizeHandleContext,
    component::{
        ElementExt, Icon, Sizable,
        button::{Button, ButtonVariants},
        dock::{
            DockAreaRenderer, DockContext, DockPlacement, DockSkin, DragPanel, DropIndicator,
            NodeId, PanelId, PanelState, TabGroupContext, TabGroupRenderer,
        },
        h_flex,
        input::Input,
        menu::{ContextMenuExt, DropdownMenu, PopupMenuItem},
        v_flex,
    },
    prelude::*,
    *,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

/// How long an item dragged over a tab rests there before the tab opens.
const DWELL: Duration = Duration::from_millis(550);
const PREVIEW_HEIGHT: f32 = 28.;
const ADD_PANEL_WIDTH: f32 = 26.;
use crate::ui::theme::size::TAB_X;
const TAB_GAP: f32 = 8.;
const TAB_CLOSE: f32 = 20.;
const TAB_END: f32 = 6.;
/// How far a tab's pointer fill stands in from the strip's edges.
const TAB_FILL_INSET: f32 = 5.;
/// The space between a pane's identity and its controls.
const IDENTITY_GAP: f32 = 4.;
/// The least room beside a pane's identity for its controls. With less,
/// they take a row of their own below it, as below a strip of tabs.
const CONTROLS_ROOM: f32 = 100.;
/// The Kit sidebar handle's band inside the dock edge: its line and padding.
const SIDEBAR_HANDLE: f32 = 5.;

/// How a panel's tab is presented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabStyle {
    /// One of several tabs in a strip.
    Strip,
    /// The name of the only panel in a pane, at the head of its controls.
    Identity,
    /// The contextual controls already identify this pane.
    Controls,
}

/// Shared panel commands and hover activation for all dock groups.
pub struct SkinState {
    pub workspace: WeakEntity<Shell>,
    dwell: RefCell<Dwell<PanelId>>,
    /// The left edge and width of each group's content, as last painted.
    extents: RefCell<HashMap<NodeId, (Pixels, Pixels)>>,
    /// The panes of one panel whose controls take a row of their own, as
    /// their header's last layout decided.
    own_row: RefCell<HashSet<NodeId>>,
    /// The panes whose tab strip moved below a corner cluster onto a row of
    /// its own, as their strip's last layout decided.
    strip_below: RefCell<HashSet<NodeId>>,
    /// The panes of one panel whose name, too cut short beside a corner
    /// cluster to read, leads their controls' own row instead.
    name_below: RefCell<HashSet<NodeId>>,
    /// The panes that make up the window's top row.
    top: RefCell<TopRow>,
    /// Whether the main area holds no panel, so it offers to open one.
    center_empty: Cell<bool>,
    /// The docks shown with nothing in them, leading and trailing.
    empty_docks: Cell<[bool; 2]>,
    /// The panes whose header is a strip of several tabs, on the chrome, as
    /// last drawn. Any other header continues its panel's canvas.
    strips: RefCell<HashSet<NodeId>>,
}

/// Which tab a dragged item rests over. Each arrival starts a new rest, and
/// only the rest still under way when its time is up opens the tab.
struct Dwell<T> {
    over: Option<(T, u64)>,
    epoch: u64,
}
impl<T> Default for Dwell<T> {
    fn default() -> Self {
        Self {
            over: None,
            epoch: 0,
        }
    }
}
impl<T: Copy + PartialEq> Dwell<T> {
    /// The item moved inside or outside `tab`. Returns the rest to time when
    /// it just arrived over a tab that is not shown.
    fn moved(&mut self, tab: T, inside: bool, shown: bool) -> Option<u64> {
        let current = self.over.map(|(t, _)| t);
        if !inside {
            if current == Some(tab) {
                self.over = None;
            }
            return None;
        }
        if current == Some(tab) || shown {
            return None;
        }
        self.epoch += 1;
        self.over = Some((tab, self.epoch));
        Some(self.epoch)
    }
    /// Whether the rest `epoch` over `tab` lasted; it ends either way.
    fn lasted(&mut self, tab: T, epoch: u64) -> bool {
        let lasted = self.over == Some((tab, epoch));
        if lasted {
            self.over = None;
        }
        lasted
    }
}
impl SkinState {
    pub fn new(workspace: WeakEntity<Shell>) -> Rc<Self> {
        Rc::new(Self {
            workspace,
            dwell: RefCell::new(Dwell::default()),
            extents: RefCell::default(),
            own_row: RefCell::default(),
            strip_below: RefCell::default(),
            name_below: RefCell::default(),
            top: RefCell::default(),
            center_empty: Cell::new(false),
            empty_docks: Cell::new([false; 2]),
            strips: RefCell::default(),
        })
    }
    /// Follows the layout: which panes make up the top row, and which
    /// regions are empty.
    /// Returns whether anything a header draws changed.
    pub fn set_layout(&self, top: TopRow, center_empty: bool, empty_docks: [bool; 2]) -> bool {
        let changed = *self.top.borrow() != top
            || self.center_empty.get() != center_empty
            || self.empty_docks.get() != empty_docks;
        *self.top.borrow_mut() = top;
        self.center_empty.set(center_empty);
        self.empty_docks.set(empty_docks);
        changed
    }
    /// Whether a pane's header is part of the window's caption.
    fn caption(&self, node: NodeId) -> bool {
        self.top.borrow().panes.contains(&node)
    }
    /// The room a header leaves at its leading and trailing ends for the
    /// shell's corner clusters.
    /// A pane of the top row leaves the part of each cluster that lies over
    /// it, as it was last painted, so a cluster wider than the pane in its
    /// corner never covers the controls of the pane beside it.
    fn reserves(&self, at: Corner, window: &Window) -> (Pixels, Pixels) {
        let top = self.top.borrow();
        let (leading, trailing) = (
            px(super::chrome::leading_width()),
            px(super::chrome::trailing_width()),
        );
        let extent = match at {
            Corner::Pane(node) if top.panes.contains(&node) => {
                self.extents.borrow().get(&node).copied()
            }
            _ => None,
        };
        match extent {
            Some(extent) => {
                cluster_reserves(extent, window.viewport_size().width, leading, trailing)
            }
            // Not painted yet: the corner's own pane leaves the whole cluster.
            None => (
                if top.leading == Some(at) {
                    leading
                } else {
                    px(0.)
                },
                if top.trailing == Some(at) {
                    trailing
                } else {
                    px(0.)
                },
            ),
        }
    }
    fn dock_empty(&self, side: DockPlacement) -> bool {
        let [leading, trailing] = self.empty_docks.get();
        match side {
            DockPlacement::Left => leading,
            DockPlacement::Right => trailing,
            _ => false,
        }
    }
    pub fn can_open_beside(&self, node: NodeId) -> bool {
        // Keep both tables readable when opening a browser beside this group.
        self.extents.borrow().get(&node).is_some_and(|(_, width)| {
            *width
                >= px(2.
                    * crate::workspace::panels::PanelKind::Browser
                        .spec()
                        .content_floor()
                        .width)
        })
    }
    pub fn retain_groups(&self, nodes: &[NodeId]) {
        self.extents
            .borrow_mut()
            .retain(|node, _| nodes.contains(node));
        self.own_row
            .borrow_mut()
            .retain(|node| nodes.contains(node));
        self.strip_below
            .borrow_mut()
            .retain(|node| nodes.contains(node));
        self.name_below
            .borrow_mut()
            .retain(|node| nodes.contains(node));
        self.strips.borrow_mut().retain(|node| nodes.contains(node));
    }
    fn note_strip(&self, node: NodeId, strip: bool) {
        let mut strips = self.strips.borrow_mut();
        if strip {
            strips.insert(node);
        } else {
            strips.remove(&node);
        }
    }
    /// The surface of a side dock's header where it meets the center: the
    /// chrome behind a strip of tabs, otherwise the panel's canvas.
    fn inner_corner_surface(&self, side: DockPlacement, m: &crate::ui::theme::Materials) -> Hsla {
        let node = match side {
            DockPlacement::Left => self.top.borrow().inner[0],
            DockPlacement::Right => self.top.borrow().inner[1],
            _ => None,
        };
        match node {
            Some(node) if !self.strips.borrow().contains(&node) => m.canvas,
            _ => m.chrome,
        }
    }
    fn controls_own_row(&self, node: NodeId) -> bool {
        self.own_row.borrow().contains(&node)
    }
    /// Returns whether the decision changed.
    fn set_controls_own_row(&self, node: NodeId, own_row: bool) -> bool {
        let mut rows = self.own_row.borrow_mut();
        if own_row {
            rows.insert(node)
        } else {
            rows.remove(&node)
        }
    }
    fn name_below(&self, node: NodeId) -> bool {
        self.name_below.borrow().contains(&node)
    }
    /// Returns whether the decision changed.
    fn set_name_below(&self, node: NodeId, below: bool) -> bool {
        let mut names = self.name_below.borrow_mut();
        if below {
            names.insert(node)
        } else {
            names.remove(&node)
        }
    }
    fn strip_below(&self, node: NodeId) -> bool {
        self.strip_below.borrow().contains(&node)
    }
    /// Returns whether the decision changed.
    fn set_strip_below(&self, node: NodeId, below: bool) -> bool {
        let mut strips = self.strip_below.borrow_mut();
        if below {
            strips.insert(node)
        } else {
            strips.remove(&node)
        }
    }
    /// Draws a pane again on the next frame, after its header changed how
    /// many rows it needs. The dock and each of its groups are drawn from
    /// cache, so the group itself is told.
    fn relayout(&self, group: &TabGroupContext, window: &mut Window, cx: &App) {
        let group = group
            .panels()
            .iter()
            .find_map(|p| panel_of(p)?.read(cx).group.clone());
        let workspace = self.workspace.clone();
        window.on_next_frame(move |_, cx| {
            if let Some(group) = group.and_then(|g| g.upgrade()) {
                group.update(cx, |_, cx| cx.notify());
            }
            let _ = workspace.update(cx, |s, cx| s.dock.update(cx, |_, cx| cx.notify()));
        });
    }
    /// The width a row of controls below a pane's header may take.
    fn row_width(&self, node: NodeId) -> Option<f32> {
        self.extents
            .borrow()
            .get(&node)
            .map(|(_, w)| f32::from(*w) - crate::ui::theme::size::INSET)
    }
    /// An item dragged over `panel`'s tab: open the tab once it rests there.
    /// Hovering alone never changes anything but which tab is shown.
    fn hover(
        self: &Rc<Self>,
        group: &TabGroupContext,
        ix: usize,
        panel: PanelId,
        inside: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let shown = group.active_ix() == ix;
        let Some(epoch) = self.dwell.borrow_mut().moved(panel, inside, shown) else {
            return;
        };
        let (state, group) = (self.clone(), group.clone());
        window
            .spawn(cx, async move |cx| {
                cx.background_executor().timer(DWELL).await;
                let _ = cx.update(|window, cx| {
                    let lasted = state.dwell.borrow_mut().lasted(panel, epoch);
                    if lasted && cx.has_active_drag() {
                        group.select_tab(ix, window, cx);
                    }
                });
            })
            .detach();
    }
}

/// The renderer installed on the dock area.
pub struct Skin {
    inner: Rc<DockSkin>,
    state: Rc<SkinState>,
}
impl Skin {
    pub fn new(inner: Rc<DockSkin>, state: Rc<SkinState>) -> Self {
        Self { inner, state }
    }
}

impl DockAreaRenderer for Skin {
    fn side_dock_widths(
        &self,
        layout: gpui_kit::base::dock::side_layout::SideLayout,
    ) -> [Option<Pixels>; 2] {
        side_layout::widths_for(layout)
    }

    fn panel_min_size(
        &self,
        panel: &dyn gpui_kit::component::dock::BasePanelView,
        cx: &App,
    ) -> Size<Pixels> {
        if let Some(pane) = panel.as_any().downcast_ref::<Entity<Panel>>() {
            let content = pane.read(cx).kind.spec().content_floor();
            size(
                px(content.width),
                px(content.height + crate::ui::theme::metrics().header),
            )
        } else {
            self.inner.panel_min_size(panel, cx)
        }
    }
    fn panel_comfortable_width(
        &self,
        panel: &dyn gpui_kit::component::dock::BasePanelView,
        cx: &App,
    ) -> Pixels {
        match panel.as_any().downcast_ref::<Entity<Panel>>() {
            Some(pane) => px(pane.read(cx).kind.spec().comfortable_width()),
            None => self.panel_min_size(panel, cx).width,
        }
    }
    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.inner.frame(window, cx).bg(transparent_black())
    }
    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        let frame = self.inner.center_frame(window, cx).relative();
        if self.state.center_empty.get() {
            frame.child(empty_center(self.state.workspace.clone(), cx))
        } else {
            frame
        }
    }
    fn split_frame(
        &self,
        node: NodeId,
        axis: Axis,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        // The layout tree has no material of its own. Painting the Kit tab
        // recess here would compound opacity at every level of nesting.
        self.inner
            .split_frame(node, axis, window, cx)
            .bg(transparent_black())
    }
    fn render_split_handle(
        &self,
        handle: &ResizeHandleContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let indicator = self.inner.render_split_handle(handle, window, cx);
        Some(seams::split(handle, indicator, cx))
    }
    fn closed_dock_extent(&self, placement: gpui_kit::component::dock::DockPlacement) -> Pixels {
        self.inner.closed_dock_extent(placement)
    }
    /// A dock shown with nothing in it offers panels to open there.
    fn render_dock(
        &self,
        dock: &DockContext,
        content: AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let side = dock.placement();
        let content = if self.state.dock_empty(side) {
            empty_dock(side, &self.state, window, cx)
        } else {
            content
        };
        // The Kit handle starts its drag only after the pointer travels, and
        // without the press. This band over it reports the press, so the
        // sidebar's edge keeps its place under the pointer from the start.
        // It neither occludes nor stops the press, so the Kit handle below
        // still owns the cursor and the drag.
        let press = dock.clone();
        let band = div()
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(SIDEBAR_HANDLE))
            .map(|band| match side {
                DockPlacement::Left => band.right_0(),
                _ => band.left_0(),
            })
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                press.begin_resize(event.position, window, cx);
            });
        let surface = self.state.inner_corner_surface(side, materials(cx));
        div()
            .size_full()
            .relative()
            .child(self.inner.render_dock(dock, content, window, cx))
            .when(dock.is_open(), |frame| {
                frame
                    .child(seams::dock_caption_cover(side, surface))
                    .child(band)
            })
            .into_any_element()
    }
    /// A panel type this build does not know, from a layout a newer build
    /// wrote: kept, and saved back unchanged.
    fn build_placeholder(
        &self,
        state: &PanelState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<dyn gpui_kit::component::dock::BasePanelView>> {
        self.inner.build_placeholder(state, window, cx)
    }
    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(Tabs {
            state: self.state.clone(),
        })
    }
}

/// One tab group's appearance.
struct Tabs {
    state: Rc<SkinState>,
}

impl TabGroupRenderer for Tabs {
    fn frame(&self, _: &TabGroupContext, _: &mut Window, _: &mut App) -> Stateful<Div> {
        div().id("tab-group")
    }
    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let tabs = group
            .panels()
            .iter()
            .enumerate()
            .filter(|(_, panel)| panel.visible(cx))
            .map(|(ix, _)| ix)
            .collect::<Vec<_>>();
        let editing = tabs.iter().copied().find(|&ix| {
            panel_of(&group.panels()[ix]).is_some_and(|p| p.read(cx).renaming.is_some())
        });
        let several = tabs.len() > 1;
        self.state.note_strip(group.node(), several);
        let tabs = shown_tabs(tabs, editing);
        if tabs.is_empty() {
            return Empty.into_any_element();
        }
        let m = *materials(cx);
        let node = group.node();
        let header = px(crate::ui::theme::metrics().header);
        let caption = self.state.caption(node);
        let (lead, trail) = self.state.reserves(Corner::Pane(node), window);
        // A panel rests on the same surface wherever it is placed.
        let surface = m.canvas;
        let state = self.state.clone();
        if !several {
            return pane_header(group, tabs[0], editing.is_some(), &state, window, cx);
        }
        let allow_add = editing.is_none()
            && state
                .workspace
                .upgrade()
                .and_then(|s| s.read(cx).region_of_node(node, cx))
                == Some(DockPlacement::Center);
        let selected = if tabs.contains(&group.active_ix()) {
            group.active_ix()
        } else {
            tabs[0]
        };
        let shown = editing.unwrap_or(selected);
        let active = panel_of(&group.panels()[selected]);
        let actions = active
            .as_ref()
            .map_or(0, |p| p.read(cx).content.tab_actions(cx));
        let action_room = px(crate::ui::header::tab_action_room(actions));
        let tabs: Vec<_> = tabs
            .into_iter()
            .map(|ix| (ix, tabs::label_width(group, ix, window, cx)))
            .collect();
        let group = group.clone();
        // Decided by an earlier layout, as the strip's height depends on it.
        let below = self.state.strip_below(node);
        container_query(move |size, window, cx| {
            let hover = allow_add.then(|| header_hover(node, window, cx));
            let trailing = action_room
                + if allow_add {
                    window.pixel_snap(px(ADD_PANEL_WIDTH))
                } else {
                    px(0.)
                };
            let gap = window.pixel_snap(px(tabs::SPACING));
            let labels = tabs::TabLabels::new(&tabs, gap);
            // Beside a corner cluster a strip shows every label whole, or it
            // moves below the cluster onto a row of its own the full width of
            // the pane, where its labels may shorten. The top row stays the
            // window's caption. A strip below returns only with room to spare,
            // so a resize at the threshold never flips it back and forth.
            let budget = (size.width - lead - trail - trailing).max(px(0.));
            let beside = labels.fit(budget, |width| window.pixel_snap(px(width)));
            let wanted = lead + trail > px(0.)
                && !labels.fits_whole(budget, below, |width| window.pixel_snap(px(width)));
            if wanted != below && state.set_strip_below(node, wanted) {
                state.relayout(&group, window, cx);
            }
            let snap = |width| window.pixel_snap(px(width));
            let (lead, trail, widths) = if below {
                (
                    px(0.),
                    px(0.),
                    labels.fit((size.width - trailing).max(px(0.)), snap),
                )
            } else {
                (lead, trail, beside)
            };
            let overflow = widths.overflow;
            let visible: Vec<_> = tabs
                .iter()
                .filter(|&&(ix, _)| !overflow || ix == shown)
                .map(|&(ix, natural)| {
                    let width = widths.tab(natural);
                    let compact_width = (width < natural).then_some(width);
                    // Short of its reserved close slot only, a label stays
                    // whole and the close button rises over the tab's end.
                    let snug = compact_width.is_some()
                        && width + tabs::close_room(|w| window.pixel_snap(px(w))) >= natural;
                    (
                        ix,
                        tab(
                            &group,
                            ix,
                            &state,
                            width,
                            compact_width,
                            snug,
                            TabStyle::Strip,
                            surface,
                            cx,
                        ),
                    )
                })
                .collect();
            let bounds = Rc::new(RefCell::new(Vec::new()));
            let measured = bounds.clone();
            let indices: Vec<_> = visible.iter().map(|(ix, _)| *ix).collect();
            // Panel commands live on each tab's own context menu, where their
            // scope is the tab. The strip offers a switcher only while it is
            // too narrow to show every tab.
            let switcher = overflow.then(|| {
                let select = group.clone();
                div().occlude().child(
                    Button::new("tab-switcher")
                        .ghost()
                        .xsmall()
                        .w(widths.switcher)
                        .icon(
                            Icon::new(IconName::ChevronDown)
                                .size(px(12.))
                                .text_color(m.text_muted),
                        )
                        .accessibility_label("Show another panel")
                        .tooltip("Show another panel")
                        .tab_stop(true)
                        .dropdown_menu(move |mut menu, _, cx| {
                            for (ix, panel) in select
                                .panels()
                                .iter()
                                .enumerate()
                                .filter(|(_, p)| p.visible(cx))
                            {
                                let label = tab_label(panel, cx);
                                let select = select.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(label)
                                        .checked(ix == selected)
                                        .on_click(move |_, w, cx| select.select_tab(ix, w, cx)),
                                );
                            }
                            menu
                        }),
                )
            });
            let strip = h_flex()
                .id(("tab-strip", node.as_u64()))
                .when_some(hover.as_ref(), |d, hover| {
                    d.child(header_tracker(hover.clone()))
                })
                .relative()
                .w(size.width)
                .h(header)
                .flex_shrink_0()
                .items_center()
                .bg(m.chrome)
                .when(caption && !below, |d| {
                    d.window_control_area(WindowControlArea::Drag)
                })
                .child(div().w(lead).h_full().flex_shrink_0())
                .child(
                    h_flex()
                        .on_children_prepainted(move |rects, _, _| {
                            *measured.borrow_mut() = indices.iter().copied().zip(rects).collect();
                        })
                        .id(("tabs", node.as_u64()))
                        .h_full()
                        .min_w_0()
                        .w(widths.tabs)
                        .flex_shrink_0()
                        .gap(gap)
                        .tab_group()
                        .role(Role::TabList)
                        .overflow_hidden()
                        .children(visible.into_iter().map(|(_, tab)| tab)),
                )
                .when_some(hover, |d, hover| {
                    d.child(add_panel(&group, &state, hover.get(), window, cx))
                })
                .children(switcher)
                .child({
                    // Tabs move their panels. Free strip space is the
                    // window's caption in the top row; elsewhere it moves
                    // the panel shown, as its tab does.
                    let top = caption && !below;
                    let context = HeaderContext {
                        caption: top,
                        drag: if top {
                            None
                        } else {
                            drag_space(&group, selected, &state, None, false, cx)
                        },
                        grip: false,
                        available: None,
                    };
                    active
                        .as_ref()
                        .filter(|_| actions > 0)
                        .and_then(|pane| panel_controls(pane, context.clone(), window, cx))
                        .unwrap_or_else(|| context.space().into_any_element())
                })
                .child(div().w(trail).h_full().flex_shrink_0())
                .child(tabs::drop_targets(&group, bounds, widths.switcher, cx));
            if below {
                // The pane's share of the caption, under the corner cluster.
                v_flex()
                    .w(size.width)
                    .child(
                        div()
                            .id(("caption-band", node.as_u64()))
                            .w_full()
                            .h(header)
                            .flex_shrink_0()
                            .bg(m.chrome)
                            .when(caption, |d| d.window_control_area(WindowControlArea::Drag)),
                    )
                    .child(strip)
                    .into_any_element()
            } else {
                strip.into_any_element()
            }
        })
        .h(if below { header * 2. } else { header })
        .flex_shrink_0()
        .into_any_element()
    }
    fn render_active_panel(
        &self,
        panel: AnyView,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        // Each group's width decides whether a browser can open beside it,
        // whether or not the group shows tabs.
        let (node, headers) = (group.node(), self.state.clone());
        let owner = group
            .panels()
            .iter()
            .find_map(|p| panel_of(p)?.read(cx).group.clone());
        // Below a strip of several tabs, the shown panel's controls take a
        // row of their own. A pane of one panel holds them in its header
        // while they have room there.
        let several = group.panels().iter().filter(|p| p.visible(cx)).count() > 1;
        let own_row = if several {
            group
                .active_panel()
                .and_then(panel_of)
                .is_some_and(|p| p.read(cx).content.tab_actions(cx) == 0)
        } else {
            self.state.controls_own_row(node)
        };
        let name =
            (!several && own_row && self.state.name_below(node)).then_some((group, &self.state));
        let controls = own_row
            .then(|| group.active_panel().and_then(panel_of))
            .flatten()
            .and_then(|pane| {
                let width = self.state.row_width(node);
                controls_row(&pane, width, name, window, cx)
            });
        v_flex()
            .id("tab-content")
            .flex_1()
            .min_h_0()
            .children(controls)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .on_prepaint(move |bounds, _window, _| {
                        #[cfg(all(windows, feature = "qualification"))]
                        if let Some(start) = diagnostics::begin_stage() {
                            let x =
                                (f32::from(bounds.left()) * _window.scale_factor()).round() as i32;
                            diagnostics::stage(
                                Some(start),
                                "dock_group_left",
                                x as u32 as u64,
                                node.as_u64(),
                            );
                        }
                        let extent = (bounds.left(), bounds.size.width);
                        let moved =
                            headers.extents.borrow_mut().insert(node, extent) != Some(extent);
                        // A header's corner reserves follow where its pane
                        // lies; it was drawn earlier in this frame.
                        if moved
                            && headers.caption(node)
                            && let Some(group) = owner.as_ref().and_then(|g| g.upgrade())
                        {
                            _window.on_next_frame(move |_, cx| {
                                group.update(cx, |_, cx| cx.notify());
                            });
                        }
                    })
                    .child(if window.is_a11y_active() {
                        div().absolute().size_full().child(panel).into_any_element()
                    } else {
                        panel
                            .cached(StyleRefinement::default().absolute().size_full())
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }
    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let m = materials(cx);
        let to = indicator.to();
        let inset = px(crate::ui::theme::size::PREVIEW_INSET);
        Some(
            div()
                .absolute()
                .left(to.origin().x + inset)
                .top(to.origin().y + inset)
                .w((to.size().width - inset * 2.).max(px(0.)))
                .h((to.size().height - inset * 2.).max(px(0.)))
                .bg(m.preview_fill())
                .border_1()
                .border_color(m.preview_edge())
                .rounded(px(6.))
                .into_any_element(),
        )
    }
}

/// Whether the pointer is over a group's header, which reveals its
/// contextual controls. Every part of a header (tabs, grip, free space and
/// Add Panel) occludes what lies behind it, so GPUI's group hover never
/// answers for the header as a whole; the header compares the pointer with
/// its own bounds instead.
fn header_hover(node: NodeId, window: &mut Window, cx: &mut App) -> Rc<Cell<bool>> {
    window
        .use_keyed_state(("header-hover", node.as_u64()), cx, |_, _| {
            Rc::new(Cell::new(false))
        })
        .read(cx)
        .clone()
}

/// Follows the pointer into and out of a header for [`header_hover`]. It
/// takes no part in hit testing, so it never changes who owns a press.
fn header_tracker(hovered: Rc<Cell<bool>>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let inside = hovered.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
                if phase == DispatchPhase::Bubble && bounds.contains(&e.position) != inside.get() {
                    inside.set(!inside.get());
                    window.refresh();
                }
            });
            let left = hovered.clone();
            window.on_mouse_event(move |_: &MouseExitEvent, phase, window, _| {
                if phase == DispatchPhase::Bubble && left.replace(false) {
                    window.refresh();
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

fn grip_group(node: NodeId) -> SharedString {
    format!("drag-grip-{}", node.as_u64()).into()
}

/// The group's Add Panel button. It rests hidden in its reserved place, so
/// showing it never moves the tabs or controls, and appears while the
/// pointer is over the group's header or keyboard focus is in it.
fn add_panel(
    group: &TabGroupContext,
    state: &SkinState,
    hovered: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let node = group.node();
    let focus = window
        .use_keyed_state(("add-panel-focus", node.as_u64()), cx, |_, cx| {
            cx.focus_handle()
        })
        .read(cx)
        .clone();
    let shown = hovered
        || focus.is_focused(window)
        || group
            .panels()
            .iter()
            .filter_map(panel_of)
            .any(|p| p.read(cx).tab_focus.is_focused(window));
    let workspace = state.workspace.clone();
    let color = materials(cx).text_muted;
    div()
        .occlude()
        .flex_shrink_0()
        .when(!shown, |d| d.opacity(0.))
        .child(
            Button::new(("add-panel-tab", node.as_u64()))
                .ghost()
                .size(px(ADD_PANEL_WIDTH))
                .icon(Icon::new(IconName::Plus).size(px(14.)).text_color(color))
                .track_focus(&focus)
                .tab_stop(true)
                .tooltip("Add Panel")
                .accessibility_label("Add Panel")
                .dropdown_menu(move |mut menu, _, cx| {
                    for kind in crate::workspace::panels::PanelKind::ALL {
                        let spec = kind.spec();
                        if spec.instances == crate::workspace::panels::Instances::Single
                            && workspace
                                .upgrade()
                                .is_some_and(|s| s.read(cx).is_open(kind, cx))
                        {
                            continue;
                        }
                        let shell = workspace.clone();
                        menu =
                            menu.item(PopupMenuItem::new(spec.title).on_click(move |_, w, cx| {
                                let _ = shell.update(cx, |s, cx| {
                                    s.open_panel(kind, Some(super::Place::Pane(node, None)), w, cx)
                                });
                            }));
                    }
                    menu
                }),
        )
        .into_any_element()
}

/// What moves a panel in its header besides its tab: free space away from
/// the window's top edge, and in the top row, for a panel that names
/// itself, a grip beside its location, shown while the header is hovered.
/// A panel without a tab takes keyboard focus as one in `tab_zone`.
fn drag_space(
    group: &TabGroupContext,
    ix: usize,
    state: &SkinState,
    tab_zone: Option<crate::ui::header::DragZone>,
    hovered: bool,
    cx: &App,
) -> Option<crate::ui::header::DragSpace> {
    use crate::ui::header::DragZone;
    let drag = group
        .is_draggable()
        .then(|| group.drag_panel(ix, cx))
        .flatten()?;
    let node = group.node();
    let id = drag.panel();
    let label = tab_label(&group.panels()[ix], cx);
    let workspace = state.workspace.clone();
    let pane = panel_of(&group.panels()[ix]);
    let m = *materials(cx);
    let tab_focus = pane
        .as_ref()
        .filter(|_| tab_zone.is_some())
        .map(|p| p.read(cx).tab_focus.clone());
    Some(Rc::new(move |zone| {
        let (workspace, label) = (workspace.clone(), label.clone());
        let pane = pane.clone();
        let grip = zone == DragZone::Grip;
        div()
            .id(if grip {
                ("drag-header-grip", node.as_u64())
            } else {
                ("drag-header-space", node.as_u64())
            })
            .occlude()
            .flex_1()
            .min_w_0()
            .h_full()
            .cursor_grab()
            .when(grip, |d| {
                d.relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    // The grip reads as a tab under the pointer.
                    .child(
                        div()
                            .absolute()
                            .top(px(TAB_FILL_INSET))
                            .bottom(px(TAB_FILL_INSET))
                            .left_0()
                            .right_0()
                            .rounded(px(crate::ui::theme::size::radius()))
                            .invisible()
                            .bg(m.hover)
                            .group_hover(grip_group(node), |d| d.visible()),
                    )
                    .child(
                        div().flex().when(!hovered, |d| d.opacity(0.)).child(
                            Icon::new(IconName::GripVertical)
                                .size(px(crate::ui::theme::size::ICON_SMALL))
                                .text_color(m.text_faint),
                        ),
                    )
                    .group(grip_group(node))
                    .tooltip({
                        let label = label.clone();
                        crate::ui::tooltips::text(format!("Move {label}"))
                    })
            })
            .when_some(
                tab_focus.as_ref().filter(|_| tab_zone == Some(zone)),
                |d, focus| {
                    d.role(Role::Tab)
                        .aria_label(label.clone())
                        .aria_selected(true)
                        .track_focus(focus)
                        .tab_index(0)
                        .tab_stop(true)
                        .rounded(px(crate::ui::theme::size::radius()))
                        .focus_visible(|d| d.bg(m.focus_line().opacity(0.18)))
                        .on_key_down(|e, w, cx| {
                            if matches!(e.keystroke.key.as_str(), "space" | "enter") {
                                w.prevent_default();
                                cx.stop_propagation();
                            }
                        })
                },
            )
            .on_drag(drag.clone(), move |drag, offset, _, cx| {
                let _ = workspace.update(cx, |s, cx| s.start_panel_drag(id, node, ix, cx));
                drag.set_drag_offset(offset);
                drag.set_preview_size(size(px(140.), px(PREVIEW_HEIGHT)));
                cx.new(|_| TabPreview {
                    label: label.clone(),
                })
            })
            .context_menu(move |m, w, cx| match &pane {
                Some(p) => super::tab_menu(p, m, w, cx),
                None => m,
            })
            .into_any_element()
    }))
}

/// A pane holding one panel: the panel's identity and its controls in one
/// row. A panel whose controls name it uses the free space for dragging.
fn pane_header(
    group: &TabGroupContext,
    ix: usize,
    renaming: bool,
    state: &Rc<SkinState>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let m = *materials(cx);
    let node = group.node();
    let header = px(crate::ui::theme::metrics().header);
    let caption = state.caption(node);
    let (lead, trail) = state.reserves(Corner::Pane(node), window);
    let surface = m.canvas;
    let pane = panel_of(&group.panels()[ix]);
    let style = if !renaming
        && pane
            .as_ref()
            .is_some_and(|p| p.read(cx).content.names_itself())
    {
        TabStyle::Controls
    } else {
        TabStyle::Identity
    };
    let natural = match style {
        TabStyle::Controls => px(0.),
        _ => tabs::label_width(group, ix, window, cx),
    };
    let (group, state) = (group.clone(), state.clone());
    container_query(move |size, window, cx| {
        let free = (size.width - lead - trail).max(px(0.));
        let width = natural.min(free);
        let compact = (width < natural).then_some(width);
        let room = f32::from(free - width) - IDENTITY_GAP;
        let names_itself = style == TabStyle::Controls;
        let hover = (names_itself && caption).then(|| header_hover(node, window, cx));
        let context = HeaderContext {
            caption,
            drag: drag_space(
                &group,
                ix,
                &state,
                names_itself.then_some(if caption {
                    crate::ui::header::DragZone::Grip
                } else {
                    crate::ui::header::DragZone::Fill
                }),
                hover.as_ref().is_some_and(|h| h.get()),
                cx,
            ),
            // Only in the top row, where free space is the window's caption,
            // does a panel without a tab need a grip to be moved.
            grip: names_itself && caption,
            available: Some(room.max(0.)),
        };
        let needed = if names_itself {
            crate::workspace::panels::PanelKind::Browser
                .spec()
                .content_floor()
                .width
                + context.leading_room()
        } else {
            CONTROLS_ROOM
        };
        let space = context.clone();
        let controls = pane
            .as_ref()
            .and_then(|pane| panel_controls(pane, context, window, cx));
        // Controls without room beside the name take a row of their own
        // below it. Controls that name their panel move only from under a
        // corner cluster, leaving the window's caption and the panel's grip
        // above them; elsewhere they make do with the pane's width. The
        // content was laid out with the last decision, so a change shows
        // from the next frame.
        let crowded = !names_itself || lead + trail > px(0.);
        let readable = tabs::tab_width(px(3. * crate::ui::theme::size::text()), px);
        let below = !names_itself && lead + trail > px(0.) && width < natural && width < readable;
        let wanted = below || (controls.is_some() && room < needed && crowded);
        let own_row = state.controls_own_row(node);
        let row_changed = state.set_controls_own_row(node, wanted);
        let name_changed = state.set_name_below(node, below);
        if row_changed || name_changed {
            state.relayout(&group, window, cx);
        }
        let controls = controls.filter(|_| !own_row);
        let name_below = state.name_below(node);
        let bounds = Rc::new(RefCell::new(Vec::new()));
        let measured = bounds.clone();
        h_flex()
            .id(("pane-header", node.as_u64()))
            .when_some(hover, |d, hover| d.child(header_tracker(hover)))
            .relative()
            .w(size.width)
            .h(header)
            .flex_shrink_0()
            .items_center()
            .bg(surface)
            .when(caption, |d| d.window_control_area(WindowControlArea::Drag))
            .child(div().w(lead).h_full().flex_shrink_0())
            .child(
                h_flex()
                    .h_full()
                    .flex_shrink_0()
                    .pr(px(IDENTITY_GAP))
                    .on_children_prepainted(move |rects, _, _| {
                        *measured.borrow_mut() = rects.into_iter().map(|r| (ix, r)).collect();
                    })
                    .when(style != TabStyle::Controls && !name_below, |strip| {
                        strip.child(tab(
                            &group, ix, &state, width, compact, false, style, surface, cx,
                        ))
                    }),
            )
            .child(controls.unwrap_or_else(|| {
                if names_itself {
                    space.space().into_any_element()
                } else {
                    HeaderContext {
                        caption,
                        drag: drag_space(&group, ix, &state, None, false, cx),
                        grip: false,
                        available: None,
                    }
                    .space()
                    .into_any_element()
                }
            }))
            .child(div().w(trail).h_full().flex_shrink_0())
            .child(tabs::drop_targets(&group, bounds, px(0.), cx))
    })
    .h(header)
    .flex_shrink_0()
    .into_any_element()
}

/// A panel's controls in its pane's header. They take input, so they are
/// never caption; the panel marks its own flexible space as caption.
fn panel_controls(
    pane: &Entity<Panel>,
    header: HeaderContext,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let (content, focus) = {
        let p = pane.read(cx);
        (p.content.clone(), p.controls_focus.clone())
    };
    let controls = content.header(header, window, cx)?;
    let pane = pane.downgrade();
    Some(
        h_flex()
            .id("panel-controls")
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            // Controls that still do not fit are cut off rather than drawn
            // under a corner cluster or a neighboring pane.
            .overflow_hidden()
            .occlude()
            .track_focus(&focus)
            // Working with a panel's controls makes it the panel the
            // workspace addresses, as a press inside the panel does.
            .capture_any_mouse_down(move |_, w, cx| {
                let _ = pane.update(cx, |p, cx| {
                    p.content.clone().focused(w, cx);
                    cx.emit(PanelRequest::Activated);
                });
            })
            .child(controls)
            .into_any_element(),
    )
}

/// The shown panel's controls below a strip of several tabs.
fn controls_row(
    pane: &Entity<Panel>,
    width: Option<f32>,
    name: Option<(&TabGroupContext, &Rc<SkinState>)>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let m = *materials(cx);
    let context = HeaderContext::plain(width);
    let inset = if pane.read(cx).content.names_itself() {
        0.
    } else {
        crate::ui::theme::size::INSET
    };
    let controls = panel_controls(pane, context, window, cx);
    if name.is_none() && controls.is_none() {
        return None;
    }
    let name = name.map(|(group, state)| {
        let ix = group.active_ix();
        let natural = tabs::label_width(group, ix, window, cx);
        let width = width.map_or(natural, |w| natural.min(px(w) / 2.));
        let compact = (width < natural).then_some(width);
        tab(
            group,
            ix,
            state,
            width,
            compact,
            false,
            TabStyle::Identity,
            m.canvas,
            cx,
        )
    });
    Some(
        h_flex()
            .w_full()
            .h(px(crate::ui::theme::metrics().header))
            .flex_shrink_0()
            .when(name.is_none(), |d| d.pl(px(inset)))
            .items_center()
            .bg(m.canvas)
            .children(name)
            .children(controls)
            .into_any_element(),
    )
}

/// The room a header from `left`, `width` wide, leaves under the leading
/// and trailing clusters of a window `viewport` wide.
fn cluster_reserves(
    (left, width): (Pixels, Pixels),
    viewport: Pixels,
    leading: Pixels,
    trailing: Pixels,
) -> (Pixels, Pixels) {
    let right = left + width;
    (
        (leading - left).clamp(px(0.), width),
        (right - (viewport - trailing)).clamp(px(0.), width),
    )
}

/// A dock shown with nothing in it: the top of the dock is still part of
/// the window's top row, and the dock offers panels to open there. Hiding
/// it, or opening a panel, ends the offer.
fn empty_dock(
    side: DockPlacement,
    state: &Rc<SkinState>,
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    let m = *materials(cx);
    let (lead, trail) = state.reserves(Corner::EmptyDock(side), window);
    let workspace = state.workspace.clone();
    let name = match side {
        DockPlacement::Left => "left",
        _ => "right",
    };
    v_flex()
        .size_full()
        .bg(m.chrome)
        .child(
            h_flex()
                .w_full()
                .h(px(crate::ui::theme::metrics().header))
                .flex_shrink_0()
                .window_control_area(WindowControlArea::Drag)
                .child(div().w(lead).flex_shrink_0())
                .child(div().flex_1())
                .child(div().w(trail).flex_shrink_0()),
        )
        .child(
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .px(px(crate::ui::theme::size::INSET))
                .child(
                    div()
                        .text_center()
                        .text_size(px(crate::ui::theme::size::text_small()))
                        .text_color(m.text_muted)
                        .child(format!("Nothing is in the {name} dock")),
                )
                .child(
                    Button::new(SharedString::from(format!("empty-dock-open-{name}")))
                        .small()
                        .label("Open a Panel Here")
                        .dropdown_menu(move |menu, _, cx| {
                            super::panel_menu(&workspace, menu, Some(side), cx)
                        }),
                ),
        )
        .into_any_element()
}

/// The pane behind a dock handle; `None` for a placeholder.
pub fn panel_of(
    panel: &Arc<dyn gpui_kit::component::dock::BasePanelView>,
) -> Option<Entity<Panel>> {
    panel.as_any().downcast_ref::<Entity<Panel>>().cloned()
}

fn tab_label(panel: &Arc<dyn gpui_kit::component::dock::BasePanelView>, cx: &App) -> SharedString {
    panel_of(panel).map_or_else(
        || format!("Unavailable: {}", panel.panel_name(cx)).into(),
        |p| p.read(cx).label(cx),
    )
}

/// The tabs a group's strip shows, of the visible panels in `visible`.
///
/// Tabs are ordinary workspace chrome: every group names its panels,
/// whether it holds one panel or several, and whether or not the layout is
/// being customized. While a tab is renamed, its strip shows only that tab.
fn shown_tabs(visible: Vec<usize>, renaming: Option<usize>) -> Vec<usize> {
    match renaming {
        Some(ix) => visible.into_iter().filter(|&v| v == ix).collect(),
        None => visible,
    }
}

/// The main area with no panel in it: a way to open one.
fn empty_center(workspace: WeakEntity<Shell>, cx: &mut App) -> AnyElement {
    let m = *materials(cx);
    v_flex()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .bg(m.canvas)
        .child(
            Icon::new(IconName::LayoutPanelLeft)
                .size(px(28.))
                .text_color(m.text_faint),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(m.text_muted)
                .child("No panels are open here"),
        )
        .child(
            Button::new("empty-open")
                .small()
                .label("Open a Panel")
                .dropdown_menu(move |menu, _, cx| {
                    let menu = menu
                        .menu("New Music Browser Tab", Box::new(super::NewBrowserTab))
                        .separator();
                    super::panel_menu(&workspace, menu, None, cx)
                }),
        )
        .into_any_element()
}

/// A named tab shows its close button on hover. It
/// selects on click, closes on middle-click, drags to another group or edge,
/// takes tabs dropped on it, and opens when a track or folder rests over it
/// while being dragged. `surface` is the panel's own surface.
#[expect(
    clippy::too_many_arguments,
    reason = "a tab element drawn from its group, shared skin state and measured widths"
)]
fn tab(
    group: &TabGroupContext,
    ix: usize,
    state: &Rc<SkinState>,
    width: Pixels,
    compact_width: Option<Pixels>,
    snug: bool,
    style: TabStyle,
    surface: Hsla,
    cx: &mut App,
) -> AnyElement {
    let m = *materials(cx);
    let panel = group.panels()[ix].clone();
    let id = panel.panel_id(cx);
    let pane = panel_of(&panel);
    let active_browser = pane
        .as_ref()
        .and_then(|p| super::browser_of(p, cx))
        .is_some_and(|browser| browser.read(cx).active);
    // The panel the listener is working in: its selected tab's label is at
    // full strength, while another group's selected tab rests a step back.
    let active_pane = pane.as_ref().is_some_and(|p| p.read(cx).is_active());
    let selected = group.active_panel().map(|p| p.panel_id(cx)) == Some(id);
    let (label, short, renaming, accepts_folder) = match &pane {
        Some(pane) => {
            let p = pane.read(cx);
            (
                p.label(cx),
                p.short_label(cx),
                p.renaming.clone(),
                p.content.accepts_folder(),
            )
        }
        None => (tab_label(&panel, cx), None, None, false),
    };
    let hover_group = SharedString::from(format!("tab-{}", id.as_u64()));
    let workspace = state.workspace.clone();
    let close = {
        let workspace = workspace.clone();
        let group = group.clone();
        move |window: &mut Window, cx: &mut App| {
            let handled = workspace
                .update(cx, |w, cx| w.close_panel(id, window, cx))
                .unwrap_or(false);
            if !handled {
                group.close(id, window, cx);
            }
        }
    };
    let close_click = close.clone();
    let editing = renaming.is_some();
    let compact = compact_width.is_some() && !snug;
    // Keep at least three ems for the name when the strip compresses a tab.
    let fits_close = compact_width
        .is_none_or(|width| width >= tabs::tab_width(px(3. * crate::ui::theme::size::text()), px));
    // What shows behind a close button that rises over a snug tab's end.
    let backing = if style == TabStyle::Strip && selected {
        surface
    } else {
        m.chrome.blend(m.hover)
    };
    let label_element = match renaming {
        Some(input) => {
            let pane = pane.clone();
            div()
                .flex_1()
                .min_w_0()
                .key_context("LocationBar")
                .on_action(move |_: &crate::browse::location::CancelEdit, w, cx| {
                    if let Some(pane) = &pane {
                        pane.update(cx, |p, cx| p.cancel_rename(w, cx));
                    }
                })
                .child(Input::new(&input).xsmall().aria_label("Tab name"))
                .into_any_element()
        }
        // A compressed tab shows its short label, where it has one, rather
        // than a few letters of its title.
        None => div()
            .flex_1()
            .min_w_0()
            .truncate()
            .child(short.filter(|_| compact).unwrap_or_else(|| label.clone()))
            .into_any_element(),
    };
    let long = label.len() > 26;
    let select = group.clone();
    let (folder_drop_pane, menu_pane, click_pane) = (pane.clone(), pane.clone(), pane.clone());
    let (hover_tracks, hover_folders) = (
        (state.clone(), group.clone()),
        (state.clone(), group.clone()),
    );
    let drag = (!editing && group.is_draggable())
        .then(|| group.drag_panel(ix, cx))
        .flatten();
    let strip = style == TabStyle::Strip;
    let tab = h_flex()
        .id(("tab", id.as_u64()))
        .group(hover_group.clone())
        .occlude()
        .role(Role::Tab)
        .aria_label(label.clone())
        .aria_selected(selected)
        .when(!editing, |d| tabs::keyboard_tab(d, group, ix, selected, cx))
        .relative()
        // A block the full height of the strip. Selected, it takes its
        // panel's surface and continues straight into it, its upper corners
        // rounded like a sheet lifted from the recess. Otherwise it rests on
        // the recess with a quieter label, and the pointer shows an inset
        // fill within it rather than lifting the whole block. As a pane's
        // identity it already rests on its panel's surface.
        .h(px(crate::ui::theme::metrics().header))
        .w(width)
        .min_w_0()
        .pl(px(TAB_X))
        .pr(px(TAB_END))
        .gap(px(TAB_GAP))
        .flex_shrink_0()
        // Reserved for the keyboard focus outline.
        .border_1()
        .border_color(transparent_black())
        .when(strip, |d| d.rounded_t(px(crate::ui::theme::size::radius())))
        .items_center()
        .text_size(px(crate::ui::theme::size::text()))
        .font_weight(FontWeight::MEDIUM)
        // Three distinct steps: the panel in use, the panel each other pane
        // shows, and the panels waiting behind them. The browser that
        // Library and Files open into keeps a full-strength label while the
        // listener works elsewhere.
        .text_color(if selected && (active_pane || active_browser || !strip) {
            m.text
        } else if selected {
            m.text.opacity(0.8)
        } else {
            m.text_faint
        })
        .when(strip && selected, |d| d.bg(surface))
        .when(!(strip && selected), |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(TAB_FILL_INSET))
                    .bottom(px(TAB_FILL_INSET))
                    .left(px(TAB_FILL_INSET / 2.))
                    .right(px(TAB_FILL_INSET / 2.))
                    .rounded(px(crate::ui::theme::size::radius()))
                    .invisible()
                    .bg(m.hover)
                    .group_hover(hover_group.clone(), |d| d.visible()),
            )
            .hover(|d| d.text_color(m.text))
        })
        .when(!strip, |d| d.cursor_grab())
        .child(label_element)
        // Keep hover geometry stable. In overflow the tab menu and middle
        // click still close the panel when its label needs this space.
        .when(!editing && fits_close, |d| {
            d.child(
                div()
                    .id(("tab-close", id.as_u64()))
                    .size(px(TAB_CLOSE))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px((crate::ui::theme::size::radius() - 2.).max(0.)))
                    .when(snug, |d| {
                        d.absolute()
                            .right(px(TAB_END))
                            .top(px(
                                (crate::ui::theme::metrics().header - TAB_CLOSE) / 2. - 1.
                            ))
                            .bg(backing)
                    })
                    .hover(|d| d.bg(m.control_hover))
                    // Shown only while the pointer is over the tab, always in
                    // the same place. Its space stays reserved, so the label
                    // never moves.
                    .invisible()
                    .group_hover(hover_group, |s| s.visible())
                    .child(
                        Icon::new(IconName::X)
                            .size(px(12.))
                            .text_color(m.text_faint),
                    )
                    .tooltip(crate::ui::tooltips::text("Close"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, w, cx| {
                        cx.stop_propagation();
                        close_click(w, cx)
                    }),
            )
        })
        .when(long || compact, |d| {
            let tip = label.clone();
            d.tooltip(crate::ui::tooltips::text(tip))
        })
        .on_click(move |_, w, cx| {
            select.select_tab(ix, w, cx);
            // A tab chosen by the listener is the panel they are working in.
            if let Some(pane) = &click_pane {
                let content = pane.read(cx).content.clone();
                content.focused(w, cx);
            }
        })
        .on_mouse_down(MouseButton::Middle, move |_, w, cx| {
            cx.stop_propagation();
            close(w, cx)
        })
        .when_some(drag, |d, drag| {
            let preview = label.clone();
            let workspace = workspace.clone();
            let node = group.node();
            d.on_drag(drag, move |drag, offset, _, cx| {
                let _ = workspace.update(cx, |s, cx| s.start_panel_drag(id, node, ix, cx));
                drag.set_drag_offset(offset);
                drag.set_preview_size(size(px(140.), px(PREVIEW_HEIGHT)));
                let label = preview.clone();
                cx.new(|_| TabPreview { label })
            })
        })
        // Library-bound items: rest over a tab to open it, then drop inside.
        .on_drag_move::<DraggedTracks>(move |e, w, cx| {
            let inside = e.bounds.contains(&e.event.position);
            hover_tracks.0.hover(&hover_tracks.1, ix, id, inside, w, cx)
        })
        .on_drag_move::<DraggedFolder>(move |e, w, cx| {
            let inside = e.bounds.contains(&e.event.position);
            hover_folders
                .0
                .hover(&hover_folders.1, ix, id, inside, w, cx)
        })
        .when(accepts_folder, |d| {
            d.drag_over::<DraggedFolder>(move |d, _, _, _| {
                d.bg(m.accent.opacity(0.16)).text_color(m.text)
            })
            .on_drop(move |dragged: &DraggedFolder, _, cx| {
                if let Some(pane) = &folder_drop_pane {
                    let content = pane.read(cx).content.clone();
                    content.drop_folder(dragged.path.clone(), cx);
                }
            })
        });
    tab.context_menu(move |menu, w, cx| match &menu_pane {
        Some(pane) => super::tab_menu(pane, menu, w, cx),
        None => menu,
    })
    .into_any_element()
}

/// What follows the pointer while a tab is dragged.
struct TabPreview {
    label: SharedString,
}
impl Render for TabPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = materials(cx);
        div()
            .h(px(PREVIEW_HEIGHT))
            .max_w(px(220.))
            .px(px(12.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .bg(m.overlay)
            .border_1()
            .border_color(m.control_line)
            .text_size(px(crate::ui::theme::size::text()))
            .text_color(m.text)
            .opacity(0.9)
            .child(div().truncate().child(self.label.clone()))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn clusters_reserve_what_lies_over_each_pane() {
        use super::px;
        let reserves = |left: f32, width: f32| {
            let (l, t) =
                super::cluster_reserves((px(left), px(width)), px(1200.), px(70.), px(208.));
            (f32::from(l), f32::from(t))
        };
        // The corner panes leave their clusters; a pane between leaves none.
        assert_eq!(reserves(0., 240.), (70., 0.));
        assert_eq!(reserves(240., 600.), (0., 0.));
        // A sidebar narrower than the trailing cluster: the pane beside it
        // leaves the cluster's overhang, so its controls stay uncovered.
        assert_eq!(reserves(1024., 176.), (0., 176.));
        assert_eq!(reserves(240., 783.), (0., 31.));
    }

    use super::Dwell;

    #[test]
    fn every_group_shows_its_tabs_whether_it_holds_one_panel_or_several() {
        assert_eq!(super::shown_tabs(vec![0], None), [0]);
        assert_eq!(super::shown_tabs(vec![0, 2, 3], None), [0, 2, 3]);
        assert!(super::shown_tabs(vec![], None).is_empty());
    }

    #[test]
    fn renaming_a_tab_shows_only_that_tab() {
        assert_eq!(super::shown_tabs(vec![0, 2, 3], Some(2)), [2]);
        assert_eq!(super::shown_tabs(vec![4], Some(4)), [4]);
    }

    #[test]
    fn resting_over_a_hidden_tab_opens_it_once() {
        let mut dwell = Dwell::default();
        let rest = dwell.moved(1, true, false).expect("arriving starts a rest");
        // Moving within the tab does not restart it.
        assert_eq!(dwell.moved(1, true, false), None);
        assert!(dwell.lasted(1, rest));
        assert!(!dwell.lasted(1, rest), "a rest opens its tab only once");
    }

    #[test]
    fn leaving_or_moving_on_cancels_the_rest() {
        let mut dwell = Dwell::default();
        let first = dwell.moved(1, true, false).unwrap();
        dwell.moved(1, false, false);
        assert!(!dwell.lasted(1, first), "the item left the tab");

        let first = dwell.moved(1, true, false).unwrap();
        let second = dwell.moved(2, true, false).unwrap();
        assert!(!dwell.lasted(1, first), "the item moved to another tab");
        assert!(dwell.lasted(2, second));
    }

    #[test]
    fn the_shown_tab_needs_no_rest() {
        let mut dwell = Dwell::default();
        assert_eq!(dwell.moved(1, true, true), None);
        // Leaving a tab the item never rested on changes nothing.
        let rest = dwell.moved(2, true, false).unwrap();
        dwell.moved(1, false, false);
        assert!(dwell.lasted(2, rest));
    }
}
