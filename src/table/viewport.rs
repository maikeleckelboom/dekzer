use crate::theme::size;
use gpui_kit::{
    component::{h_flex, scroll::Scrollbar},
    prelude::*,
    *,
};

/// Row backgrounds and hit targets end one shared gap before the native track.
pub(super) fn scrollbar_gutter() -> Pixels {
    Scrollbar::width() + px(size::GAP)
}

pub(crate) fn rows_with_scrollbar(rows: Div, scrollbar: Scrollbar, heading: Pixels) -> Div {
    h_flex()
        .size_full()
        .child(
            rows.relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden(),
        )
        .child(
            div()
                .relative()
                .w(scrollbar_gutter())
                .flex_shrink_0()
                .h_full()
                .child(
                    div()
                        .absolute()
                        .top(heading)
                        .right_0()
                        .bottom_0()
                        .w(Scrollbar::width())
                        .child(scrollbar.viewport_from_layout()),
                ),
        )
}
