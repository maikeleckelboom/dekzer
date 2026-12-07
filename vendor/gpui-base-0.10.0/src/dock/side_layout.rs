//! Dekzer change: one resolution of the side docks' widths.
//!
//! Rendering, resizing and the area's minimum all read the same answer, so a
//! sidebar is never drawn at one width and dragged from another. A side dock
//! keeps the width the listener chose while the window has room for it. When
//! it does not, the sidebars give way before the center does: first the one
//! the listener touched least recently, down to its panels' operating width,
//! then the other. A sidebar whose operating width cannot fit beside the
//! center's is folded away for as long as the window stays that narrow. None
//! of this changes the stored preference, so widening the window restores
//! the chosen composition.

use gpui::{Pixels, px};

/// The share of the area the center keeps before the sidebars give way.
pub const CENTER_SHARE: f32 = 0.4;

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

/// The width the center keeps before the sidebars give way.
pub fn center_floor(area: Pixels, center_min: Pixels) -> Pixels {
    center_min.max(area * CENTER_SHARE)
}

/// The widths the side docks occupy in an area `area` wide, or `None` for a
/// dock that is closed or folded. `keeper` indexes the side that yields last.
pub fn resolve(
    area: Pixels,
    center_min: Pixels,
    mut requests: Sides<Option<SideRequest>>,
    keeper: usize,
) -> Sides<Option<Pixels>> {
    let order = [1 - keeper, keeper];
    // Fold while the operating widths cannot fit beside the center's.
    for side in order {
        let minimums: Pixels = requests.iter().flatten().map(|r| r.min).sum();
        if minimums + center_min <= area {
            break;
        }
        requests[side] = None;
    }
    let mut widths = requests.map(|r| r.map(|r| r.preferred.max(r.min)));
    let room = (area - center_floor(area, center_min)).max(px(0.));
    let mut excess = widths.iter().flatten().copied().sum::<Pixels>() - room;
    for side in order {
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

/// The range a drag may give the side dock `side`, which becomes the keeper,
/// while the other side yields down to its operating width.
pub fn drag_range(
    area: Pixels,
    center_min: Pixels,
    requests: Sides<Option<SideRequest>>,
    side: usize,
) -> (Pixels, Pixels) {
    let min = requests[side].map_or(px(0.), |r| r.min);
    let other = requests[1 - side].map_or(px(0.), |r| r.min);
    let max = area - center_floor(area, center_min) - other;
    (min, max.max(min))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(preferred: f32, min: f32) -> Option<SideRequest> {
        Some(SideRequest {
            preferred: px(preferred),
            min: px(min),
        })
    }

    fn widths(area: f32, center: f32, sides: Sides<Option<SideRequest>>, keeper: usize) -> [f32; 2] {
        resolve(px(area), px(center), sides, keeper).map(|w| w.map_or(-1., f32::from))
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
    fn the_sidebar_touched_least_recently_gives_way_first() {
        // 900 wide: the center keeps 360, so the sidebars share 540.
        assert_eq!(widths(900., 294., [side(232., 168.), side(380., 176.)], 0), [232., 308.]);
        assert_eq!(widths(900., 294., [side(232., 168.), side(380., 176.)], 1), [168., 372.]);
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
        let mut sides = [side(232., 168.), side(380., 176.)];
        let (min, max) = drag_range(px(900.), px(294.), sides, 1);
        assert_eq!((f32::from(min), f32::from(max)), (176., 372.));
        sides[1] = side(f32::from(max), 176.);
        assert_eq!(widths(900., 294., sides, 1), [168., 372.]);
    }
}
