//! Compact icon buttons embedded in navigation and tree rows.
use crate::ui::theme::materials;
use gpui_kit::{assets::IconName, prelude::*, *};

pub const SIZE: f32 = 20.;
const GLYPH: f32 = 12.;

pub fn new(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: IconName,
    interactive: bool,
    cx: &App,
) -> Stateful<Div> {
    let id = id.into();
    let m = *materials(cx);
    let group: SharedString = format!("row-icon-{id:?}").into();
    div()
        .id(id)
        .group(group.clone())
        .role(Role::Button)
        .aria_label(label)
        .size(px(SIZE))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(transparent_black())
        .when(!interactive, |d| {
            d.a11y_synthetic_children(|tree| tree.parent_node().set_disabled())
        })
        .when(interactive, |d| {
            d.focusable()
                .tab_stop(true)
                .hover(|d| d.bg(m.control))
                .active(|d| d.bg(m.control_hover))
                .focus_visible(|d| d.border_color(m.focus_line()))
        })
        .child(
            svg()
                .path(icon.path())
                .size(px(GLYPH))
                .flex_shrink_0()
                .text_color(m.text_faint)
                .when(interactive, |svg| {
                    svg.group_hover(group, |s| s.text_color(m.text_muted))
                }),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}
