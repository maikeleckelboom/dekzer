//! Rows shared by the navigation panels, and what they drag.
use crate::{
    disclosure::Disclosure,
    theme::{Materials, materials},
};
use gpui_kit::{
    component::{Icon, h_flex},
    prelude::*,
    *,
};
use std::path::PathBuf;

/// Library destinations, playlists and section headings.
pub const ROW: f32 = crate::theme::size::NAV_ROW;
/// Each level of the Locations filesystem tree.
pub const INDENT: f32 = 14.;

/// A folder dragged from Locations: onto Library to add it there. Dragging
/// never moves or copies the folder itself.
#[derive(Clone)]
pub struct DraggedFolder {
    pub path: PathBuf,
    pub label: SharedString,
    /// The Place it is, so Locations can reorder Places by dragging.
    pub place: bool,
}
impl Render for DraggedFolder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        chip(self.label.clone(), cx)
    }
}

/// The small label that follows the pointer while something is dragged.
pub fn chip(label: SharedString, cx: &App) -> Div {
    let m = materials(cx);
    div()
        .px(px(10.))
        .py(px(5.))
        .rounded(px(crate::theme::size::RADIUS))
        .bg(m.overlay)
        .border_1()
        .border_color(m.control_line)
        .text_size(px(crate::theme::size::TEXT))
        .text_color(m.text)
        .child(label)
}

/// The leading icon column every navigation row shares.
pub const ICON: f32 = crate::theme::size::ICON;
/// Space between the leading icon column and the label.
const ICON_GAP: f32 = 4.;
const ROW_GAP: f32 = 6.;
/// A row's distance from the sidebar's edges. With the row's own padding
/// and focus border, its icon column lines up with the sheet label above.
const ROW_MARGIN: f32 = 7.;
const ROW_PADDING: f32 = 8.;
/// Section headings: quieter and shorter than the rows they introduce.
pub const HEADING_ROW: f32 = 28.;

/// The surface every navigation row shares: height, insets, hover,
/// selection and keyboard focus. Rows add their own leading column and label.
pub fn nav_surface(
    id: ElementId,
    label: SharedString,
    selected: bool,
    m: &Materials,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .aria_selected(selected)
        .key_context("NavigationRow")
        .focusable()
        .tab_stop(true)
        .h(px(ROW))
        .mx(px(ROW_MARGIN))
        .px(px(ROW_PADDING))
        .gap(px(ROW_GAP))
        .rounded(px(crate::theme::size::RADIUS))
        .flex_shrink_0()
        .items_center()
        .text_size(px(crate::theme::size::TEXT))
        .text_color(if selected { m.text } else { m.text_muted })
        .when(selected, |d| d.bg(m.selected))
        .when(!selected, |d| d.hover(|d| d.bg(m.hover).text_color(m.text)))
        // Keyboard focus outlines the row inside a border it always reserves.
        .border_1()
        .border_color(transparent_black())
        .focus_visible(|d| d.text_color(m.text).border_color(m.focus_line()))
}

/// Every Library row shares the same leading icon and label columns. A
/// destination names itself with its icon. Collections and playlists leave
/// the column empty: their heading already says what they are, and the
/// indent shows that they belong to it.
pub fn nav_row(
    id: ElementId,
    icon: Option<Icon>,
    label: SharedString,
    selected: bool,
    m: &Materials,
) -> Stateful<Div> {
    nav_surface(id, label.clone(), selected, m)
        .child(match icon {
            Some(icon) => icon
                .size(px(ICON))
                .flex_shrink_0()
                .mr(px(ICON_GAP))
                .text_color(if selected { m.accent } else { m.text_faint })
                .into_any_element(),
            None => div()
                .w(px(ICON + ICON_GAP))
                .flex_shrink_0()
                .into_any_element(),
        })
        .child(div().flex_1().min_w_0().truncate().child(label))
}

/// A Library section heading: a quiet label with its disclosure beside it.
/// The section's add button stays in place and appears with the pointer or
/// keyboard focus, so the heading never shifts.
pub fn section_row(
    id: ElementId,
    title: SharedString,
    open: bool,
    selected: bool,
    m: &Materials,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
    add_button: Stateful<Div>,
) -> Stateful<Div> {
    let group: SharedString = format!("section-{title}").into();
    nav_surface(id, format!("Browse {title}").into(), selected, m)
        .group(group.clone())
        .h(px(HEADING_ROW))
        .aria_expanded(open)
        .text_size(px(crate::theme::size::LABEL))
        .font_weight(FontWeight::MEDIUM)
        .when(!selected, |d| d.text_color(m.text_faint))
        .child(
            div()
                .flex_shrink(1.)
                .min_w_0()
                .truncate()
                .child(title.clone()),
        )
        .child(Disclosure::new("disclosure", open, title).on_toggle(on_toggle))
        .child(div().flex_1())
        .child(
            add_button
                .invisible()
                .group_hover(group, |d| d.visible())
                .focus_visible(|d| d.visible()),
        )
}
