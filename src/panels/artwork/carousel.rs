//! Where each image of a release sits on the reader's stage: one continuous
//! sequence along an axis, the current image fitted in the middle and its
//! neighbors partly in view on either side.
//!
//! Positions are fractional indexes, so travel between images, a drag and
//! a slideshow all move the same value. A looping sequence repeats every
//! `count` indexes, which lets a slideshow carry on forward from the last
//! image to the first instead of travelling back through the release.
use crate::artwork::edition::{Frame, MARGIN};
use serde::{Deserialize, Serialize};

/// The orientation a reader was asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Orientation {
    /// Along the stage's longer side.
    #[default]
    Automatic,
    Horizontal,
    Vertical,
}

/// The direction the sequence runs on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Axis {
    Horizontal,
    Vertical,
}

impl Orientation {
    /// The axis for the reader's area. An automatic reader keeps its
    /// previous axis while the area is close to square, so a resize near the
    /// boundary does not flip it back and forth.
    pub fn axis(self, area: (f32, f32), previous: Axis) -> Axis {
        match self {
            Self::Horizontal => Axis::Horizontal,
            Self::Vertical => Axis::Vertical,
            Self::Automatic => {
                let tall = area.1 / area.0.max(1.);
                if tall >= 1.3 {
                    Axis::Vertical
                } else if tall <= 1.05 {
                    Axis::Horizontal
                } else {
                    previous
                }
            }
        }
    }
}

impl Axis {
    /// Along and across the axis.
    pub fn split(self, (x, y): (f32, f32)) -> (f32, f32) {
        match self {
            Self::Horizontal => (x, y),
            Self::Vertical => (y, x),
        }
    }

    pub fn join(self, main: f32, cross: f32) -> (f32, f32) {
        match self {
            Self::Horizontal => (main, cross),
            Self::Vertical => (cross, main),
        }
    }
}

/// How much smaller and fainter a neighbor one index away is drawn. The
/// depth is restrained: neighbors stay legible and recede only slightly.
const DEPTH: f32 = 0.07;
const NEIGHBOR_OPACITY: f32 = 0.5;
const FAR_OPACITY: f32 = 0.22;
/// The shape a card takes for an attachment or an image whose size is not
/// yet known: a portrait page.
pub(crate) const CARD: (f32, f32) = (300., 400.);

/// One image as drawn at a position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placed {
    /// The sequence index, counting whole laps of a looping sequence.
    pub index: isize,
    pub origin: (f32, f32),
    pub size: (f32, f32),
    pub opacity: f32,
}

impl Placed {
    pub fn item(&self, count: usize) -> usize {
        self.index.rem_euclid(count as isize) as usize
    }

    pub fn contains(&self, point: (f32, f32)) -> bool {
        point.0 >= self.origin.0
            && point.1 >= self.origin.1
            && point.0 < self.origin.0 + self.size.0
            && point.1 < self.origin.1 + self.size.1
    }
}

/// The sequence laid out for one stage.
pub(crate) struct Track {
    pub axis: Axis,
    pub frame: Frame,
    pub looping: bool,
    /// Each image's fitted size.
    sizes: Vec<(f32, f32)>,
    /// Each image's center along the axis, the first at zero.
    centers: Vec<f32>,
    /// The distance one lap of a looping sequence covers.
    period: f32,
}

impl Track {
    /// `dims` holds each image's source pixels, or `None` for a card.
    pub fn new(
        axis: Axis,
        stage: (f32, f32),
        device: f32,
        dims: &[Option<(f32, f32)>],
        looping: bool,
    ) -> Self {
        let (main, cross) = axis.split(stage);
        let several = dims.len() > 1;
        // Neighbors take part of the stage on either side, so the current
        // image never fills it while there is another to travel to.
        let reserve = if several {
            (main * 0.2).clamp(36., 360.)
        } else {
            0.
        };
        let room = axis.join(
            (main - 2. * (reserve + MARGIN)).max(main * 0.4).max(1.),
            (cross - 2. * MARGIN).max(1.),
        );
        let frame = Frame {
            stage,
            room,
            device,
        };
        let gap = (main * 0.025).clamp(12., 32.);
        let sizes: Vec<_> = dims
            .iter()
            .map(|d| frame.fitted(d.unwrap_or(CARD)))
            .collect();
        let mut centers = Vec::with_capacity(sizes.len());
        let mut at = 0.;
        for (i, size) in sizes.iter().enumerate() {
            if i > 0 {
                at += axis.split(sizes[i - 1]).0 / 2. + gap + axis.split(*size).0 / 2.;
            }
            centers.push(at);
        }
        let period = match (sizes.first(), sizes.last()) {
            (Some(first), Some(last)) => {
                at + axis.split(*last).0 / 2. + gap + axis.split(*first).0 / 2.
            }
            _ => 0.,
        };
        Self {
            axis,
            frame,
            looping,
            sizes,
            centers,
            period,
        }
    }

    pub fn count(&self) -> usize {
        self.sizes.len()
    }

    /// The fitted size of an item at rest in the middle.
    #[cfg(test)]
    pub fn size(&self, item: usize) -> (f32, f32) {
        self.sizes[item]
    }

    fn center(&self, index: isize) -> f32 {
        let n = self.count() as isize;
        let lap = index.div_euclid(n);
        self.centers[index.rem_euclid(n) as usize] + lap as f32 * self.period
    }

    /// The axis offset of a fractional position.
    pub fn offset_of(&self, position: f32) -> f32 {
        if self.count() == 0 {
            return 0.;
        }
        let position = self.bounded(position);
        let below = position.floor();
        let fraction = position - below;
        let below = below as isize;
        if fraction == 0. {
            return self.center(below);
        }
        let (a, b) = (self.center(below), self.center(below + 1));
        a + (b - a) * fraction
    }

    /// A position kept within the sequence unless it loops.
    fn bounded(&self, position: f32) -> f32 {
        if self.looping || self.count() == 0 {
            position
        } else {
            position.clamp(0., (self.count() - 1) as f32)
        }
    }

    /// The position `delta` pixels further along the axis from `position`.
    /// Past either end of a sequence that does not loop, the travel resists,
    /// so a drag there shows the edge rather than stopping dead.
    pub fn moved(&self, position: f32, delta: f32) -> f32 {
        let n = self.count();
        if n == 0 {
            return 0.;
        }
        let target = self.offset_of(position) + delta;
        let last = (n - 1) as f32;
        if !self.looping {
            let (start, end) = (self.centers[0], self.centers[n - 1]);
            let spacing = |i: usize| {
                if n > 1 {
                    (self.centers[i.min(n - 2) + 1] - self.centers[i.min(n - 2)]).max(1.)
                } else {
                    self.axis.split(self.sizes[0]).0.max(1.)
                }
            };
            if target < start {
                return (target - start) / spacing(0) * 0.35;
            }
            if target > end {
                return last + (target - end) / spacing(n - 1) * 0.35;
            }
        }
        let mut index = position.floor() as isize;
        let limit = 4 * n as isize + 4;
        for _ in 0..limit {
            let (a, b) = (self.center(index), self.center(index + 1));
            if target < a {
                index -= 1;
            } else if target >= b {
                index += 1;
            } else {
                return index as f32 + (target - a) / (b - a).max(1.);
            }
        }
        position
    }

    /// The images in view at a position, nearest last so it draws on top.
    pub fn placed(&self, position: f32) -> Vec<Placed> {
        let n = self.count();
        if n == 0 {
            return Vec::new();
        }
        let (main, cross) = self.axis.split(self.frame.stage);
        let here = self.offset_of(position);
        let nearest = position.round() as isize;
        let reach = (n as isize).min(6);
        let mut out = Vec::new();
        for index in nearest - reach..=nearest + reach {
            if !self.looping && !(0..n as isize).contains(&index) {
                continue;
            }
            let distance = (index as f32 - position).abs();
            let scale = 1. - DEPTH * distance.min(1.);
            let opacity = if distance <= 1. {
                1. - (1. - NEIGHBOR_OPACITY) * distance
            } else {
                NEIGHBOR_OPACITY - (NEIGHBOR_OPACITY - FAR_OPACITY) * (distance - 1.).min(1.)
            };
            let item = index.rem_euclid(n as isize) as usize;
            let (size_main, size_cross) = self.axis.split(self.sizes[item]);
            let (size_main, size_cross) = (size_main * scale, size_cross * scale);
            let center = main / 2. + self.center(index) - here;
            let start = center - size_main / 2.;
            if start + size_main <= 0. || start >= main {
                continue;
            }
            let origin = self
                .axis
                .join(start.round(), ((cross - size_cross) / 2.).round());
            out.push(Placed {
                index,
                origin,
                size: self.axis.join(size_main, size_cross),
                opacity,
            });
        }
        // A lap of a short looping sequence can bring an item into view
        // twice; the nearer copy wins. The nearest draws last, on top.
        let distance = |p: &Placed| (p.index as f32 - position).abs();
        out.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
        let mut seen = Vec::with_capacity(out.len());
        out.retain(|p| {
            let item = p.item(n);
            let first = !seen.contains(&item);
            seen.push(item);
            first
        });
        out.reverse();
        out
    }

    /// The index under a point at a position, if any.
    pub fn hit(&self, position: f32, point: (f32, f32)) -> Option<isize> {
        self.placed(position)
            .into_iter()
            .rev()
            .find(|p| p.contains(point))
            .map(|p| p.index)
    }

    /// The sequence index for `item` nearest a position: in a looping
    /// sequence, the copy in the lap travelled to.
    pub fn nearest_index(&self, item: usize, position: f32) -> isize {
        let n = self.count() as isize;
        if !self.looping || n == 0 {
            return item as isize;
        }
        let lap = (position / n as f32).floor() as isize;
        [lap - 1, lap, lap + 1]
            .into_iter()
            .map(|l| item as isize + l * n)
            .min_by(|a, b| {
                (*a as f32 - position)
                    .abs()
                    .total_cmp(&(*b as f32 - position).abs())
            })
            .unwrap_or(item as isize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(dims: &[(f32, f32)], looping: bool) -> Track {
        let dims: Vec<_> = dims.iter().map(|d| Some(*d)).collect();
        Track::new(Axis::Horizontal, (1400., 800.), 1.5, &dims, looping)
    }

    #[test]
    fn the_current_image_is_centered_and_its_neighbors_partly_in_view() {
        let t = track(&[(3000., 3000.); 5], false);
        let placed = t.placed(2.);
        let current = placed.iter().find(|p| p.index == 2).unwrap();
        // Centered on the stage, at its fitted size.
        assert_eq!(current.size, t.size(2));
        assert!((current.origin.0 + current.size.0 / 2. - 700.).abs() <= 1.);
        assert_eq!(current.opacity, 1.);
        for side in [1, 3] {
            let n = placed.iter().find(|p| p.index == side).unwrap();
            let visible = (n.origin.0 + n.size.0).min(1400.) - n.origin.0.max(0.);
            let shown = visible / n.size.0;
            assert!((0.25..0.75).contains(&shown), "{side}: {shown}");
            assert!(n.opacity < 1. && n.size.0 < current.size.0);
        }
        // Nothing beyond the neighbors fits in at this size.
        assert!(placed.iter().all(|p| (1..=3).contains(&p.index)));
        // The current image draws last, over its neighbors.
        assert_eq!(placed.last().unwrap().index, 2);
    }

    #[test]
    fn aspect_ratios_are_kept_and_a_small_scan_is_not_blown_up() {
        let t = track(&[(5600., 2800.), (1000., 1500.), (300., 300.)], false);
        for item in 0..3 {
            let size = t.size(item);
            let dims = [(5600., 2800.), (1000., 1500.), (300., 300.)][item];
            assert!((size.0 / size.1 - dims.0 / dims.1).abs() < 0.01);
        }
        // Twice the source in device pixels at most.
        assert!(t.size(2).0 * 1.5 <= 600. + 0.01);
    }

    #[test]
    fn a_position_between_images_moves_continuously() {
        let t = track(&[(2000., 3000.), (4000., 3000.), (3000., 3000.)], false);
        let mut previous = t.offset_of(0.);
        for step in 1..=40 {
            let offset = t.offset_of(step as f32 * 0.05);
            assert!(offset > previous);
            previous = offset;
        }
        // Moving by pixels and back returns to the same position.
        let there = t.moved(0.3, 450.);
        assert!((t.offset_of(there) - t.offset_of(0.3) - 450.).abs() < 0.01);
        assert!((t.moved(there, -450.) - 0.3).abs() < 1e-4);
    }

    #[test]
    fn the_ends_resist_unless_the_sequence_loops() {
        let t = track(&[(3000., 3000.); 3], false);
        let past = t.moved(2., 400.);
        assert!(past > 2. && past < 2. + 400. / 600.);
        let before = t.moved(0., -400.);
        assert!(before < 0. && before > -0.5);
        let looping = track(&[(3000., 3000.); 3], true);
        let past = looping.moved(2., looping.offset_of(3.) - looping.offset_of(2.));
        assert!((past - 3.).abs() < 1e-4);
        // Index 3 is the first image again, drawn after the last.
        let placed = looping.placed(3.);
        let current = placed.last().unwrap();
        assert_eq!((current.index, current.item(3)), (3, 0));
        assert!(
            placed
                .iter()
                .any(|p| p.item(3) == 2 && p.origin.0 < current.origin.0)
        );
    }

    #[test]
    fn a_short_looping_sequence_shows_each_image_once() {
        let t = Track::new(
            Axis::Horizontal,
            (2400., 600.),
            1.,
            &[Some((400., 400.)), Some((400., 400.))],
            true,
        );
        let placed = t.placed(0.5);
        let mut items: Vec<_> = placed.iter().map(|p| p.item(2)).collect();
        items.sort();
        assert_eq!(items, [0, 1]);
        assert_eq!(t.nearest_index(0, 1.8), 2);
        assert_eq!(t.nearest_index(1, 1.8), 1);
    }

    #[test]
    fn a_vertical_track_runs_down_the_stage() {
        let dims = [Some((3000., 2000.)); 3];
        let t = Track::new(Axis::Vertical, (500., 1200.), 1., &dims, false);
        let placed = t.placed(1.);
        let (above, current) = (
            placed.iter().find(|p| p.index == 0).unwrap(),
            placed.iter().find(|p| p.index == 1).unwrap(),
        );
        assert!(above.origin.1 + above.size.1 <= current.origin.1);
        assert!((current.origin.0 + current.size.0 / 2. - 250.).abs() <= 1.);
        assert_eq!(t.hit(1., (250., 600.)), Some(1));
        assert_eq!(t.hit(1., (250., 200.)), Some(0));
        assert_eq!(t.hit(1., (250., 5.)), None);
    }

    #[test]
    fn automatic_orientation_holds_near_square_stages() {
        let o = Orientation::Automatic;
        assert_eq!(o.axis((1200., 700.), Axis::Vertical), Axis::Horizontal);
        assert_eq!(o.axis((400., 900.), Axis::Horizontal), Axis::Vertical);
        assert_eq!(o.axis((800., 950.), Axis::Vertical), Axis::Vertical);
        assert_eq!(o.axis((800., 950.), Axis::Horizontal), Axis::Horizontal);
        assert_eq!(
            Orientation::Vertical.axis((1200., 700.), Axis::Horizontal),
            Axis::Vertical
        );
    }
}
