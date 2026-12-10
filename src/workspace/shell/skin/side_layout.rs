//! Sidebar space policy for the listening workspace. The dock applies the
//! widths and owns layout, gestures and restoration.
use gpui_kit::base::dock::side_layout::{SideLayout, SideRequest, Sides};
use gpui_kit::{Pixels, px};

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
pub(super) fn widths_for(layout: SideLayout) -> Sides<Option<Pixels>> {
    let SideLayout {
        area,
        center,
        requests,
        last_touched: keeper,
    } = layout;
    let requests = unfolded(area, center.min, requests, keeper);
    let mut widths = requests.map(|r| r.map(|r| r.preferred.max(r.min)));
    // The other sidebar gives way first, for as long as the center is below
    // its comfortable width. Then the center narrows to its operating
    // width, and only then the keeper and anything left of the other.
    let mut give_way = |sides: &[usize], center: Pixels| {
        let room = (area - center).max(px(0.));
        let mut excess = widths.iter().flatten().copied().sum::<Pixels>() - room;
        for &side in sides {
            if excess <= px(0.) {
                break;
            }
            if let (Some(width), Some(request)) = (&mut widths[side], requests[side]) {
                let give = (*width - request.min).max(px(0.)).min(excess);
                *width -= give;
                excess -= give;
            }
        }
    };
    give_way(&[1 - keeper], center.comfortable.max(center.min));
    give_way(&[1 - keeper, keeper], center.min);
    widths
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::base::dock::side_layout::Center;

    fn side(preferred: f32, min: f32) -> Option<SideRequest> {
        Some(SideRequest {
            preferred: px(preferred),
            min: px(min),
        })
    }

    /// A center whose content asks for no more than its operating width.
    fn operating(min: f32) -> Center {
        Center {
            min: px(min),
            comfortable: px(min),
        }
    }

    fn widths(
        area: f32,
        center: f32,
        sides: Sides<Option<SideRequest>>,
        keeper: usize,
    ) -> [f32; 2] {
        widths_beside(area, operating(center), sides, keeper)
    }

    fn widths_beside(
        area: f32,
        center: Center,
        sides: Sides<Option<SideRequest>>,
        keeper: usize,
    ) -> [f32; 2] {
        widths_for(SideLayout {
            area: px(area),
            center,
            requests: sides,
            last_touched: keeper,
        })
        .map(|w| w.map_or(-1., f32::from))
    }

    fn range(area: f32, center: f32, sides: Sides<Option<SideRequest>>, side: usize) -> (f32, f32) {
        let layout = SideLayout {
            area: px(area),
            center: operating(center),
            requests: sides,
            last_touched: side,
        };
        let (min, max) = layout.drag_range(widths_for(layout));
        (f32::from(min), f32::from(max))
    }

    #[test]
    fn preferences_hold_while_the_window_has_room() {
        assert_eq!(
            widths(1440., 294., [side(232., 168.), side(280., 176.)], 0),
            [232., 280.]
        );
    }

    #[test]
    fn a_preference_below_the_operating_width_shows_at_that_width() {
        // A Waveform moved into a narrow sidebar: it is drawn at the width a
        // drag would start from, not clipped at the stored one.
        assert_eq!(
            widths(1440., 294., [None, side(200., 256.)], 0),
            [-1., 256.]
        );
    }

    #[test]
    fn the_center_gives_way_before_the_sidebars() {
        // A composition led by wide sidebars keeps them while the center's
        // minimum fits, whatever share of the window that leaves it.
        assert_eq!(
            widths(1200., 294., [side(420., 168.), side(480., 176.)], 0),
            [420., 480.]
        );
    }

    #[test]
    fn the_sidebar_touched_least_recently_gives_way_before_the_center_reads_cramped() {
        // A browser operable at 294 that reads comfortably at 520.
        let center = Center {
            min: px(294.),
            comfortable: px(520.),
        };
        let sides = [side(232., 168.), side(280., 176.)];
        assert_eq!(widths_beside(1040., center, sides, 0), [232., 280.]);
        // The right sidebar, touched least recently, gives way to its
        // operating width for the center's 520, then the center narrows,
        // and the left keeps what the listener chose.
        assert_eq!(widths_beside(900., center, sides, 0), [232., 176.]);
        assert_eq!(widths_beside(820., center, sides, 0), [232., 176.]);
        assert_eq!(widths_beside(820., center, sides, 1), [168., 280.]);
        // At the center's operating width the keeper gives way too.
        assert_eq!(widths_beside(640., center, sides, 0), [170., 176.]);
        // Folding still reads operating widths only.
        assert_eq!(widths_beside(600., center, sides, 0), [232., -1.]);
        // A drag may take the center to its operating width, and the
        // resolution shows exactly what it reached.
        let layout = SideLayout {
            area: px(820.),
            center,
            requests: sides,
            last_touched: 0,
        };
        let (min, max) = layout.drag_range(widths_for(layout));
        assert_eq!((f32::from(min), f32::from(max)), (168., 350.));
        assert_eq!(
            widths_beside(820., center, [side(350., 168.), side(280., 176.)], 0),
            [350., 176.]
        );
    }

    #[test]
    fn the_sidebar_touched_least_recently_gives_way_next() {
        // 900 wide with a 294 center leaves the sidebars 606.
        assert_eq!(
            widths(900., 294., [side(232., 168.), side(420., 176.)], 0),
            [232., 374.]
        );
        assert_eq!(
            widths(900., 294., [side(232., 168.), side(420., 176.)], 1),
            [186., 420.]
        );
    }

    #[test]
    fn both_give_way_to_their_operating_widths_before_folding() {
        // The center needs 294 and both sidebars 344.
        assert_eq!(
            widths(638., 294., [side(232., 168.), side(280., 176.)], 0),
            [168., 176.]
        );
        assert_eq!(
            widths(720., 294., [side(232., 168.), side(280., 176.)], 0),
            [232., 194.]
        );
    }

    #[test]
    fn a_sidebar_folds_when_its_operating_width_cannot_fit() {
        // A center of two columns needs 550; only the keeper fits beside it.
        assert_eq!(
            widths(800., 550., [side(232., 168.), side(280., 176.)], 0),
            [232., -1.]
        );
        assert_eq!(
            widths(800., 550., [side(232., 168.), side(280., 176.)], 1),
            [-1., 250.]
        );
        assert_eq!(
            widths(700., 550., [side(232., 168.), side(280., 176.)], 1),
            [-1., -1.]
        );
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
        assert_eq!(
            widths(800., 550., [side(250., 168.), side(280., 176.)], 0),
            [250., -1.]
        );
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
