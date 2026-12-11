//! The seams between panes. At rest a seam is a quiet hairline that begins
//! below the window's caption row, so the top of the window reads as one
//! continuous chrome. The toolkit's indicator rises over the seam while it is
//! hovered or dragged. The hit area belongs to the toolkit and is wider than
//! what is drawn.
use super::*;
use gpui_kit::base::ResizeHandleContext;

/// Where a seam starts painting, in window coordinates: below the caption
/// row when it reaches into it.
fn painted_top(top: Pixels, caption: Pixels) -> Pixels {
    top.max(caption)
}

/// The hairline of a split's seam. Vertical seams that reach the window's
/// top edge start below the caption row; every other seam is drawn whole.
pub(super) fn hairline(handle: &ResizeHandleContext, cx: &App) -> AnyElement {
    let line = materials(cx).line;
    let vertical = handle.axis() == Axis::Horizontal;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let caption = px(crate::ui::theme::metrics().header);
            let top = if vertical {
                painted_top(bounds.top(), caption)
            } else {
                bounds.top()
            };
            if top < bounds.bottom() {
                window.paint_quad(fill(
                    Bounds::from_corners(point(bounds.left(), top), bounds.bottom_right()),
                    line,
                ));
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// A split seam: this hairline under the toolkit's own indicator.
pub(super) fn split(
    handle: &ResizeHandleContext,
    indicator: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    div()
        .flex_none()
        .relative()
        .map(|d| match handle.axis() {
            Axis::Horizontal => d.w(px(1.)).h_full(),
            _ => d.h(px(1.)).w_full(),
        })
        .child(hairline(handle, cx))
        .children(indicator)
        .into_any_element()
}

/// Covers a side dock's own hairline where it crosses the caption row, in
/// the surface of the dock's header at that edge. The dock's line is the
/// toolkit's; below the caption row it is left as it is.
pub(super) fn dock_caption_cover(side: DockPlacement, surface: Hsla) -> AnyElement {
    div()
        .absolute()
        .top_0()
        .w(px(1.))
        .h(px(crate::ui::theme::metrics().header))
        .map(|d| match side {
            DockPlacement::Left => d.right_0(),
            _ => d.left_0(),
        })
        .bg(surface)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::painted_top;
    use gpui_kit::px;

    #[test]
    fn seams_reaching_the_top_edge_start_below_the_caption_row() {
        assert_eq!(painted_top(px(0.), px(40.)), px(40.));
        assert_eq!(painted_top(px(12.), px(40.)), px(40.));
    }

    #[test]
    fn seams_below_the_caption_row_are_drawn_whole() {
        assert_eq!(painted_top(px(120.), px(40.)), px(120.));
    }
}
