//! The window's chrome. There is no title bar: the panes that meet the
//! window's top edge are its caption, and two corner clusters that belong to
//! the shell sit over the panes at the top corners.
use super::*;
use gpui_kit::component::dock::{PaneNode, PaneRef};
use std::collections::HashSet;

/// The width of a Windows caption button.
const CAPTION_BUTTON: f32 = 46.;
/// The space between a corner cluster and the window edge or a caption
/// button.
const CLUSTER_INSET: f32 = 6.;
const CLUSTER_GAP: f32 = 2.;

/// The leading corner: the application menu and the left dock.
pub(super) fn leading_width() -> f32 {
    let m = crate::ui::theme::metrics();
    2. * CLUSTER_INSET + 2. * m.icon_button + CLUSTER_GAP
}

/// The trailing corner: Library search, the right dock and the caption
/// buttons.
pub(super) fn trailing_width() -> f32 {
    let m = crate::ui::theme::metrics();
    2. * CLUSTER_INSET + 2. * m.icon_button + CLUSTER_GAP + 3. * CAPTION_BUTTON
}

/// The leading corner while a destination such as Settings replaces the
/// workspace: the application menu alone.
pub(super) fn destination_leading_width() -> f32 {
    2. * CLUSTER_INSET + crate::ui::theme::metrics().icon_button
}

/// The trailing corner while a destination replaces the workspace: the
/// caption buttons alone.
pub(super) fn destination_trailing_width() -> f32 {
    3. * CAPTION_BUTTON
}

/// What sits under a corner cluster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    /// The header of a pane.
    Pane(NodeId),
    /// The top of a dock that is shown with nothing in it.
    EmptyDock(DockPlacement),
}

/// The panes whose headers make up the window's top row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TopRow {
    pub panes: HashSet<NodeId>,
    pub leading: Option<Corner>,
    pub trailing: Option<Corner>,
    /// The top pane of each side dock where it meets the center, leading
    /// and trailing.
    pub inner: [Option<NodeId>; 2],
}

/// The panes of a region that meet its top edge: every column of a
/// side-by-side split, and the first row of a stacked one.
pub(super) fn top_panes(node: &PaneNode, out: &mut HashSet<NodeId>) {
    match node.kind() {
        PaneRef::Tabs { .. } => {
            out.insert(node.id());
        }
        PaneRef::Split {
            axis: Axis::Horizontal,
            children,
            ..
        } => {
            for child in children {
                top_panes(child, out);
            }
        }
        PaneRef::Split { children, .. } => {
            if let Some(first) = children.first() {
                top_panes(first, out);
            }
        }
    }
}

/// The pane in a region's top leading or top trailing corner.
pub(super) fn corner_pane(node: &PaneNode, trailing: bool) -> Option<NodeId> {
    match node.kind() {
        PaneRef::Tabs { .. } => Some(node.id()),
        PaneRef::Split {
            axis: Axis::Horizontal,
            children,
            ..
        } => {
            let child = if trailing {
                children.last()
            } else {
                children.first()
            };
            child.and_then(|c| corner_pane(c, trailing))
        }
        PaneRef::Split { children, .. } => children.first().and_then(|c| corner_pane(c, trailing)),
    }
}

impl Shell {
    /// The window's top row as the layout stands: the center's top panes and
    /// those of each dock on screen, and what sits under each corner.
    pub(super) fn top_row(&self, cx: &App) -> TopRow {
        let dock = self.dock.read(cx);
        let mut row = TopRow::default();
        let corner = |side: DockPlacement, trailing: bool| {
            let shown = side == DockPlacement::Center || dock.is_dock_shown(side);
            let tree = dock.layout(side).filter(|_| shown)?;
            if side != DockPlacement::Center && dock.is_empty(side, cx) {
                return Some(Corner::EmptyDock(side));
            }
            corner_pane(tree.root(), trailing).map(Corner::Pane)
        };
        row.leading =
            corner(DockPlacement::Left, false).or_else(|| corner(DockPlacement::Center, false));
        row.trailing =
            corner(DockPlacement::Right, true).or_else(|| corner(DockPlacement::Center, true));
        let inner = |side, trailing| match corner(side, trailing) {
            Some(Corner::Pane(node)) if side != DockPlacement::Center => Some(node),
            _ => None,
        };
        row.inner = [
            inner(DockPlacement::Left, true),
            inner(DockPlacement::Right, false),
        ];
        for region in docks::REGIONS {
            let shown = region == DockPlacement::Center || dock.is_dock_shown(region);
            if let Some(tree) = dock.layout(region).filter(|_| shown) {
                top_panes(tree.root(), &mut row.panes);
            }
        }
        row
    }

    /// The application menu and the left dock's button.
    pub(super) fn leading_corner(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .id("leading-corner")
            .absolute()
            .top_0()
            .left_0()
            .h(px(crate::ui::theme::metrics().header))
            .px(px(CLUSTER_INSET))
            .gap(px(CLUSTER_GAP))
            .items_center()
            .occlude()
            .child(self.application_menu(cx))
            .when(self.settings.is_none(), |corner| {
                corner.child(self.dock_button(DockPlacement::Left, cx))
            })
    }

    /// Library search, the right dock's button and the caption buttons.
    pub(super) fn trailing_corner(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let m = *materials(cx);
        let searching = self.search_open;
        h_flex()
            .id("trailing-corner")
            .absolute()
            .top_0()
            .right_0()
            .h(px(crate::ui::theme::metrics().header))
            .items_center()
            .occlude()
            .when(self.settings.is_none(), |corner| {
                corner.child(
                    h_flex()
                        .px(px(CLUSTER_INSET))
                        .gap(px(CLUSTER_GAP))
                        .items_center()
                        .child(
                            Button::new("library-search")
                                .ghost()
                                .size(px(crate::ui::theme::metrics().icon_button))
                                .toggled(searching)
                                .icon(
                                    Icon::new(IconName::Search)
                                        .size(px(crate::ui::theme::size::ICON))
                                        .text_color(if searching { m.text } else { m.text_muted }),
                                )
                                .accessibility_label("Search Library")
                                .tooltip_with_action(
                                    "Search Library",
                                    &SearchLibrary,
                                    Some("Dekzer"),
                                )
                                .on_click(cx.listener(|s, _, w, cx| {
                                    if s.search_open {
                                        s.close_search(w, cx);
                                    } else {
                                        s.open_search(w, cx);
                                    }
                                })),
                        )
                        .child(self.dock_button(DockPlacement::Right, cx)),
                )
            })
            .child(caption_buttons(window, cx))
    }
}

/// Minimize, maximize or restore, and close. Windows handles them as its
/// own caption buttons, so Snap layouts open from maximize.
fn caption_buttons(window: &Window, cx: &App) -> impl IntoElement {
    let maximized = window.is_maximized();
    h_flex()
        .h_full()
        .child(caption_button(
            "minimize",
            "Minimize",
            IconName::WindowMinimize,
            WindowControlArea::Min,
            cx,
        ))
        .child(if maximized {
            caption_button(
                "restore",
                "Restore",
                IconName::WindowRestore,
                WindowControlArea::Max,
                cx,
            )
        } else {
            caption_button(
                "maximize",
                "Maximize",
                IconName::WindowMaximize,
                WindowControlArea::Max,
                cx,
            )
        })
        .child(caption_button(
            "close",
            "Close",
            IconName::WindowClose,
            WindowControlArea::Close,
            cx,
        ))
}

fn caption_button(
    id: &'static str,
    label: &'static str,
    icon: IconName,
    area: WindowControlArea,
    cx: &App,
) -> Stateful<Div> {
    let m = materials(cx);
    let close = area == WindowControlArea::Close;
    let (hover, pressed) = if close {
        (m.danger, m.danger.opacity(0.8))
    } else {
        (m.control, m.control_hover)
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .w(px(CAPTION_BUTTON))
        .h_full()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .text_color(m.text_muted)
        .hover(|d| {
            d.bg(hover)
                .text_color(if close { m.on_accent } else { m.text })
        })
        .active(|d| d.bg(pressed))
        .window_control_area(area)
        .child(Icon::new(icon).size(px(crate::ui::theme::size::ICON)))
}
