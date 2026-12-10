//! Inputs and gesture geometry shared by the dock and its renderer.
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

/// What the center needs: the width that keeps its panels operable, and the
/// wider one its content reads comfortably at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Center {
    pub min: Pixels,
    pub comfortable: Pixels,
}

/// Layout inputs for the two side docks in logical left/right order.
#[derive(Clone, Copy, Debug)]
pub struct SideLayout {
    pub area: Pixels,
    pub center: Center,
    pub requests: Sides<Option<SideRequest>>,
    /// The side last shown or resized, also the side being dragged.
    pub last_touched: usize,
}

impl SideLayout {
    /// Drag limits use the same presentation decision as rendering.
    pub fn drag_range(self, widths: Sides<Option<Pixels>>) -> (Pixels, Pixels) {
        let minimum = |side: usize| {
            widths[side]
                .and(self.requests[side])
                .map_or(px(0.), |r| r.min)
        };
        let min = minimum(self.last_touched);
        let max = self.area - self.center.min - minimum(1 - self.last_touched);
        (min, max.max(min))
    }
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
        assert_eq!(
            drag.width_at(px(300.), 1., Some(px(232.)), range),
            Some(px(300.))
        );
        // The window narrows mid-drag and the other side folds: the next
        // move measures from the width now shown, without a jump.
        drag.refold();
        assert_eq!(
            drag.width_at(px(310.), 1., Some(px(280.)), range),
            Some(px(280.))
        );
        assert_eq!(
            drag.width_at(px(320.), 1., Some(px(280.)), range),
            Some(px(290.))
        );
        // The dragged side itself folds: it holds, then follows again once
        // it is shown.
        drag.refold();
        assert_eq!(drag.width_at(px(330.), 1., None, range), None);
        assert_eq!(
            drag.width_at(px(340.), 1., Some(px(250.)), range),
            Some(px(250.))
        );
        assert_eq!(
            drag.width_at(px(330.), 1., Some(px(250.)), range),
            Some(px(240.))
        );
        // Whatever happened in between, the gesture began where it began.
        assert_eq!(drag.before, before);
        // A right sidebar widens as the pointer moves left.
        let mut right = Drag::new(1, px(900.), px(280.), (px(280.), true));
        assert_eq!(
            right.width_at(px(880.), -1., Some(px(280.)), range),
            Some(px(300.))
        );
    }
}
