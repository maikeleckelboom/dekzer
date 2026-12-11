//! The seams between panes, in one of three treatments under evaluation.
//! `DEKZER_SEAMS` picks one for a review build: `full` (the default) draws
//! every seam whole, `interrupted` starts seams that reach the window's top
//! edge below the chrome band, and `hover` leaves side-by-side panes without
//! a line until the pointer rests on the seam or drags it. In every treatment
//! a taken seam strengthens, the toolkit's indicator rises over a split, and
//! the hit area and the drag stay the toolkit's, wider than any line.
use super::*;
use gpui_kit::base::{ResizeHandleContext, ResizeHandleState};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Treatment {
    Full,
    Interrupted,
    Hover,
}

impl Treatment {
    fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("interrupted") => Self::Interrupted,
            Some("hover") => Self::Hover,
            _ => Self::Full,
        }
    }

    pub(super) fn current() -> Self {
        static TREATMENT: OnceLock<Treatment> = OnceLock::new();
        *TREATMENT.get_or_init(|| Self::parse(std::env::var("DEKZER_SEAMS").ok().as_deref()))
    }
}

/// How a seam is drawn, by the way it runs and how far the pointer has gone
/// with it. `None` draws nothing.
fn seam_line(
    treatment: Treatment,
    vertical: bool,
    state: ResizeHandleState,
    m: &crate::ui::theme::Materials,
) -> Option<Hsla> {
    match (treatment, vertical, state) {
        (Treatment::Hover, true, ResizeHandleState::Idle) => None,
        (_, _, ResizeHandleState::Idle) => Some(m.line),
        _ => Some(m.control_line),
    }
}

/// Where a seam starts painting: an interrupted vertical seam that reaches
/// into the chrome band starts below it.
fn painted_top(treatment: Treatment, vertical: bool, top: Pixels, band: Pixels) -> Pixels {
    if treatment == Treatment::Interrupted && vertical {
        top.max(band)
    } else {
        top
    }
}

/// A split seam: its line, if any, under the toolkit's own indicator.
pub(super) fn split(
    handle: &ResizeHandleContext,
    indicator: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let treatment = Treatment::current();
    let vertical = handle.axis() == Axis::Horizontal;
    let line = seam_line(treatment, vertical, handle.state(), materials(cx));
    let held = handle.state() != ResizeHandleState::Idle;
    div()
        .flex_none()
        .relative()
        .map(|d| match handle.axis() {
            Axis::Horizontal => d.w(px(1.)).h_full(),
            _ => d.h(px(1.)).w_full(),
        })
        .when_some(line, |d, line| {
            d.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let band = px(crate::ui::theme::metrics().header);
                        // A taken seam shows its whole extent.
                        let top = if held {
                            bounds.top()
                        } else {
                            painted_top(treatment, vertical, bounds.top(), band)
                        };
                        if top < bounds.bottom() {
                            window.paint_quad(fill(
                                Bounds::from_corners(
                                    point(bounds.left(), top),
                                    bounds.bottom_right(),
                                ),
                                line,
                            ));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
        })
        .children(indicator)
        .into_any_element()
}

/// What a side dock adds over the toolkit's own line along its inner edge,
/// which the toolkit always paints whole. An interrupted edge covers it in
/// the chrome band; a hover edge covers it throughout, in the chrome band's
/// color and then the panels' surface, and draws it while the edge is
/// pressed. [`dock_edge_reveal`] draws it while the pointer rests there.
pub(super) fn dock_edge(
    side: DockPlacement,
    pressed: Rc<Cell<Option<DockPlacement>>>,
    cx: &App,
) -> Option<AnyElement> {
    let treatment = Treatment::current();
    if treatment == Treatment::Full {
        return None;
    }
    let m = *materials(cx);
    Some(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let header = px(crate::ui::theme::metrics().header);
                let x = match side {
                    DockPlacement::Left => bounds.right() - px(1.),
                    _ => bounds.left(),
                };
                let column = |top: Pixels, bottom: Pixels| {
                    Bounds::from_corners(point(x, top), point(x + px(1.), bottom))
                };
                let chrome_bottom = (bounds.top() + header).min(bounds.bottom());
                window.paint_quad(fill(column(bounds.top(), chrome_bottom), m.chrome));
                if treatment != Treatment::Hover {
                    return;
                }
                let line = if pressed.get() == Some(side) {
                    m.control_line
                } else {
                    m.canvas
                };
                window.paint_quad(fill(column(chrome_bottom, bounds.bottom()), m.canvas));
                if line != m.canvas {
                    window.paint_quad(fill(column(bounds.top(), bounds.bottom()), line));
                }
                let pressed = pressed.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, window, _| {
                    if phase.bubble() && pressed.take().is_some() {
                        window.refresh();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element(),
    )
}

/// A hover edge's line while the pointer rests on the edge's grab band,
/// drawn by the band itself, which `group` names.
pub(super) fn dock_edge_reveal(
    side: DockPlacement,
    group: SharedString,
    cx: &App,
) -> Option<AnyElement> {
    (Treatment::current() == Treatment::Hover).then(|| {
        let line = materials(cx).control_line;
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(1.))
            .map(|d| match side {
                DockPlacement::Left => d.right_0(),
                _ => d.left_0(),
            })
            .invisible()
            .bg(line)
            .group_hover(group, |d| d.visible())
            .into_any_element()
    })
}

#[cfg(test)]
mod tests {
    use super::{Treatment, painted_top, seam_line};
    use crate::ui::theme::Materials;
    use gpui_kit::base::ResizeHandleState::{Dragging, Hovered, Idle, Pressed};
    use gpui_kit::px;

    #[test]
    fn the_review_build_names_its_seam_treatment() {
        assert_eq!(Treatment::parse(None), Treatment::Full);
        assert_eq!(
            Treatment::parse(Some("interrupted")),
            Treatment::Interrupted
        );
        assert_eq!(Treatment::parse(Some(" hover ")), Treatment::Hover);
        assert_eq!(Treatment::parse(Some("other")), Treatment::Full);
    }

    #[test]
    fn hover_seams_between_side_by_side_panes_rest_unpainted() {
        let m = Materials::dark();
        assert_eq!(seam_line(Treatment::Hover, true, Idle, &m), None);
        assert_eq!(seam_line(Treatment::Hover, false, Idle, &m), Some(m.line));
        for treatment in [Treatment::Full, Treatment::Interrupted, Treatment::Hover] {
            assert_eq!(
                seam_line(treatment, true, Idle, &m).is_some(),
                treatment != Treatment::Hover
            );
            for state in [Hovered, Pressed, Dragging] {
                assert_eq!(seam_line(treatment, true, state, &m), Some(m.control_line));
            }
        }
    }

    #[test]
    fn only_interrupted_vertical_seams_start_below_the_chrome_band() {
        let (top, band) = (px(0.), px(40.));
        assert_eq!(painted_top(Treatment::Interrupted, true, top, band), band);
        assert_eq!(
            painted_top(Treatment::Interrupted, true, px(120.), band),
            px(120.)
        );
        assert_eq!(painted_top(Treatment::Interrupted, false, top, band), top);
        assert_eq!(painted_top(Treatment::Full, true, top, band), top);
        assert_eq!(painted_top(Treatment::Hover, true, top, band), top);
    }
}
