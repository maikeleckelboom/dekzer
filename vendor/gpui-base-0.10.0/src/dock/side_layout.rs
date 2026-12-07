//! Dekzer change: one resolution of the side docks' widths.
//!
//! Rendering, resizing and the area's minimum all read the same answer, so a
//! sidebar is never drawn at one width and dragged from another. A side dock
//! keeps the width the listener chose while the window has room for it
//! beside the center's minimum; the center takes what is left, however small
//! a share that is, so a composition led by its sidebars stays as built.
//! When the window is too narrow, the sidebars give way: first the one the
//! listener touched least recently, down to its panels' operating width,
//! then the other. A sidebar whose operating width cannot fit at all is
//! folded away, the least recently touched first, for as long as the window
//! stays that narrow. Folding depends only on operating widths, never on a
//! drag in progress. None of this changes the stored preferences, so
//! widening the window restores the chosen composition.

use gpui::{Pixels, px};

/// One open side dock's request.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SideRequest {
    /// The width the listener chose.
    pub preferred: Pixels,
    /// The widest operating width among its visible panels.
    pub min: Pixels,
}

/// Left and right, in that order.
pub type Sides<T> = [T; 2];

/// The requests that remain shown: a side is folded while the operating
/// widths cannot fit beside the center's, the side other than `keeper` first.
fn unfolded(
    area: Pixels,
    center_min: Pixels,
    mut requests: Sides<Option<SideRequest>>,
    keeper: usize,
) -> Sides<Option<SideRequest>> {
    for side in [1 - keeper, keeper] {
        let minimums: Pixels = requests.iter().flatten().map(|r| r.min).sum();
        if minimums + center_min <= area {
            break;
        }
        requests[side] = None;
    }
    requests
}

/// The widths the side docks occupy in an area `area` wide, or `None` for a
/// dock that is closed or folded. `keeper` indexes the side that yields last.
pub fn resolve(
    area: Pixels,
    center_min: Pixels,
    requests: Sides<Option<SideRequest>>,
    keeper: usize,
) -> Sides<Option<Pixels>> {
    let requests = unfolded(area, center_min, requests, keeper);
    let mut widths = requests.map(|r| r.map(|r| r.preferred.max(r.min)));
    let room = (area - center_min).max(px(0.));
    let mut excess = widths.iter().flatten().copied().sum::<Pixels>() - room;
    for side in [1 - keeper, keeper] {
        if excess <= px(0.) {
            break;
        }
        if let (Some(width), Some(request)) = (&mut widths[side], requests[side]) {
            let give = (*width - request.min).max(px(0.)).min(excess);
            *width -= give;
            excess -= give;
        }
    }
    widths
}

/// The range a drag may give the side dock `side`. The dragged side becomes
/// the keeper, so the other yields down to its operating width, and a side
/// that is folded reserves nothing.
pub fn drag_range(
    area: Pixels,
    center_min: Pixels,
    requests: Sides<Option<SideRequest>>,
    side: usize,
) -> (Pixels, Pixels) {
    let shown = unfolded(area, center_min, requests, side);
    let min = shown[side].map_or(px(0.), |r| r.min);
    let other = shown[1 - side].map_or(px(0.), |r| r.min);
    let max = area - center_min - other;
    (min, max.max(min))
}

/// A sidebar drag from the press until it ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Drag {
    pub side: usize,
    /// Where travel is measured from, and the width shown there. `None`
    /// after folding changed under the drag: the next move measures afresh
    /// from the width then shown, so the edge stays under the pointer.
    anchor: Option<(Pixels, Pixels)>,
    /// The preference when the press began. The gesture's resize event
    /// reports it however often the drag was re-anchored, so one undo
    /// restores the composition from before the press.
    pub before: (Pixels, bool),
}

impl Drag {
    pub fn new(side: usize, x: Pixels, width: Pixels, before: (Pixels, bool)) -> Self {
        Self {
            side,
            anchor: Some((x, width)),
            before,
        }
    }

    /// Folding changed while the drag was under way.
    pub fn refold(&mut self) {
        self.anchor = None;
    }

    /// The width for the pointer at `x`, within `range`. `toward_center` is
    /// 1 when travel to the right widens the side and -1 when it narrows it.
    /// `shown` is the side's resolved width, `None` while it is folded, when
    /// the drag holds until room returns.
    pub fn width_at(
        &mut self,
        x: Pixels,
        toward_center: f32,
        shown: Option<Pixels>,
        (min, max): (Pixels, Pixels),
    ) -> Option<Pixels> {
        if self.anchor.is_none() {
            self.anchor = Some((x, shown?));
        }
        let (origin, from) = self.anchor?;
        Some((from + (x - origin) * toward_center).clamp(min, max))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_under_a_drag_keeps_its_press_and_the_edge_under_the_pointer() {
        let before = (px(232.), true);
        let mut drag = Drag::new(0, px(232.), px(232.), before);
        let range = (px(168.), px(500.));
        assert_eq!(drag.width_at(px(300.), 1., Some(px(232.)), range), Some(px(300.)));
        // The window narrows mid-drag and the other side folds: the next
        // move measures from the width now shown, without a jump.
        drag.refold();
        assert_eq!(drag.width_at(px(310.), 1., Some(px(280.)), range), Some(px(280.)));
        assert_eq!(drag.width_at(px(320.), 1., Some(px(280.)), range), Some(px(290.)));
        // The dragged side itself folds: it holds, then follows again once
        // it is shown.
        drag.refold();
        assert_eq!(drag.width_at(px(330.), 1., None, range), None);
        assert_eq!(drag.width_at(px(340.), 1., Some(px(250.)), range), Some(px(250.)));
        assert_eq!(drag.width_at(px(330.), 1., Some(px(250.)), range), Some(px(240.)));
        // Whatever happened in between, the gesture began where it began.
        assert_eq!(drag.before, before);
        // A right sidebar widens as the pointer moves left.
        let mut right = Drag::new(1, px(900.), px(280.), (px(280.), true));
        assert_eq!(right.width_at(px(880.), -1., Some(px(280.)), range), Some(px(300.)));
    }

    fn side(preferred: f32, min: f32) -> Option<SideRequest> {
        Some(SideRequest {
            preferred: px(preferred),
            min: px(min),
        })
    }

    fn widths(area: f32, center: f32, sides: Sides<Option<SideRequest>>, keeper: usize) -> [f32; 2] {
        resolve(px(area), px(center), sides, keeper).map(|w| w.map_or(-1., f32::from))
    }

    fn range(area: f32, center: f32, sides: Sides<Option<SideRequest>>, side: usize) -> (f32, f32) {
        let (min, max) = drag_range(px(area), px(center), sides, side);
        (f32::from(min), f32::from(max))
    }

    #[test]
    fn preferences_hold_while_the_window_has_room() {
        assert_eq!(widths(1440., 294., [side(232., 168.), side(280., 176.)], 0), [232., 280.]);
    }

    #[test]
    fn a_preference_below_the_operating_width_shows_at_that_width() {
        // A Waveform moved into a narrow sidebar: it is drawn at the width a
        // drag would start from, not clipped at the stored one.
        assert_eq!(widths(1440., 294., [None, side(200., 256.)], 0), [-1., 256.]);
    }

    #[test]
    fn the_center_gives_way_before_the_sidebars() {
        // A composition led by wide sidebars keeps them while the center's
        // minimum fits, whatever share of the window that leaves it.
        assert_eq!(widths(1200., 294., [side(420., 168.), side(480., 176.)], 0), [420., 480.]);
    }

    #[test]
    fn the_sidebar_touched_least_recently_gives_way_next() {
        // 900 wide with a 294 center leaves the sidebars 606.
        assert_eq!(widths(900., 294., [side(232., 168.), side(420., 176.)], 0), [232., 374.]);
        assert_eq!(widths(900., 294., [side(232., 168.), side(420., 176.)], 1), [186., 420.]);
    }

    #[test]
    fn both_give_way_to_their_operating_widths_before_folding() {
        // The center needs 294 and both sidebars 344.
        assert_eq!(widths(638., 294., [side(232., 168.), side(280., 176.)], 0), [168., 176.]);
        assert_eq!(widths(720., 294., [side(232., 168.), side(280., 176.)], 0), [232., 194.]);
    }

    #[test]
    fn a_sidebar_folds_when_its_operating_width_cannot_fit() {
        // A center of two columns needs 550; only the keeper fits beside it.
        assert_eq!(widths(800., 550., [side(232., 168.), side(280., 176.)], 0), [232., -1.]);
        assert_eq!(widths(800., 550., [side(232., 168.), side(280., 176.)], 1), [-1., 250.]);
        assert_eq!(widths(700., 550., [side(232., 168.), side(280., 176.)], 1), [-1., -1.]);
    }

    #[test]
    fn restoring_room_restores_the_preferences() {
        let sides = [side(232., 168.), side(280., 176.)];
        let narrow = widths(720., 294., sides, 0);
        assert_ne!(narrow, [232., 280.]);
        assert_eq!(widths(1300., 294., sides, 0), [232., 280.]);
    }

    #[test]
    fn a_drag_reaches_exactly_what_resolution_then_shows() {
        let mut sides = [side(232., 168.), side(420., 176.)];
        assert_eq!(range(900., 294., sides, 1), (176., 438.));
        sides[1] = side(438., 176.);
        assert_eq!(widths(900., 294., sides, 1), [168., 438.]);
    }

    #[test]
    fn a_folded_sidebar_reserves_nothing_from_a_drag() {
        // 800 wide with a 550 center: the right sidebar is folded, so the
        // left one can be dragged to everything the center leaves, and is
        // shown at exactly the width the drag gives it.
        let sides = [side(232., 168.), side(280., 176.)];
        assert_eq!(widths(800., 550., sides, 0), [232., -1.]);
        assert_eq!(range(800., 550., sides, 0), (168., 250.));
        assert_eq!(widths(800., 550., [side(250., 168.), side(280., 176.)], 0), [250., -1.]);
    }

    #[test]
    fn a_drag_never_folds_or_reveals_a_sidebar() {
        // Folding reads operating widths, so the preferred width a drag
        // writes cannot change which sidebars are shown.
        for preferred in [168., 200., 250.] {
            let sides = [side(preferred, 168.), side(280., 176.)];
            assert_eq!(widths(800., 550., sides, 0)[1], -1.);
        }
        for preferred in [176., 300., 438.] {
            let sides = [side(232., 168.), side(preferred, 176.)];
            assert!(widths(900., 294., sides, 1).iter().all(|w| *w > 0.));
        }
    }
}
