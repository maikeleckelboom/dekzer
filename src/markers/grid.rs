//! Musical ink for the existing oriented waveform layer. Positions always
//! come from source frames, including when a viewport spans CUE chapters.
use analysis_core::musical::{Frame, Position};
use library_core::store::markers::music::Interpretation;
use std::{collections::BTreeMap, ops::Range, sync::Arc};

pub(crate) struct Chapter {
    pub data: Arc<Interpretation>,
    pub tempo: Option<f64>,
    pub alternate: Option<f64>,
    groups: Vec<usize>,
}

impl Chapter {
    pub fn new(data: Interpretation) -> Self {
        let (tempo, alternate) = if data.corrections.grid.is_some() {
            (data.corrections.tempo(), None)
        } else if let Some(p) = data.automatic.as_ref().and_then(|a| a.pulse_rates()) {
            (Some(p.bpm), p.alternative)
        } else {
            (None, None)
        };
        Self {
            groups: vec![],
            tempo,
            alternate,
            data: Arc::new(data),
        }
    }
}

pub(crate) struct Grid {
    pub run: Range<usize>,
    pub tracks: BTreeMap<usize, Chapter>,
    support: Vec<Range<Frame>>,
}

impl Grid {
    pub fn new(run: Range<usize>, mut tracks: BTreeMap<usize, Chapter>) -> Self {
        // Only a pair of shared interpolation knots and the same musical
        // coordinates certify continuity across two clipped chapters.
        let mut last = None;
        let mut support = Vec::new();
        for chapter in tracks.values_mut() {
            let bounds = chapter.data.extent();
            let Some(t) = chapter.data.timeline() else {
                last = None;
                continue;
            };
            for (section, s) in t.sections().iter().enumerate() {
                let b = s.beats();
                let pair = |i| {
                    (
                        b[i],
                        b[i + 1],
                        s.bar(i),
                        s.bar(i + 1),
                        s.meter().map(|m| m.pulses),
                    )
                };
                if section != 0 || last != Some((bounds.start, pair(0))) {
                    support.push(b[0]..b[b.len() - 1]);
                } else if let Some(span) = support.last_mut() {
                    span.end = b[b.len() - 1];
                }
                chapter.groups.push(support.len() - 1);
                last = Some((bounds.end, pair(b.len() - 2)));
            }
        }
        Self {
            run,
            tracks,
            support,
        }
    }

    fn origin(&self, frame: Frame) -> Option<(usize, i64)> {
        let c = self
            .tracks
            .values()
            .find(|c| c.data.extent().contains(&frame))?;
        let t = c.data.timeline()?;
        let p = t.position(frame)?;
        let b = t.sections()[p.section].bar(p.beat)?;
        Some((c.groups[p.section], b.number as i64))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Mark {
    Quarter,
    Half,
    Beat,
    Bar(u32),
}

pub(super) struct Division {
    pub stem: f32,
    pub alpha: f32,
    mark: Mark,
    pub label: Option<(i64, f32)>,
}

impl Division {
    pub fn width(&self, scale: f32) -> f32 {
        scale
            * match self.mark {
                Mark::Bar(_) => 1.4,
                Mark::Beat => 1.3,
                Mark::Half => 1.15,
                Mark::Quarter => 1.,
            }
    }

    pub fn strokes(&self, cross: f32, scale: f32) -> impl Iterator<Item = Range<f32>> {
        let length = match self.mark {
            Mark::Bar(_) => None,
            Mark::Beat => Some(13.),
            Mark::Half => Some(8.),
            Mark::Quarter => Some(4.),
        };
        let depth = length.map(|d: f32| d * scale.min(cross / 62.));
        std::iter::once(0.0..depth.unwrap_or(cross)).chain(depth.map(|d| cross - d..cross))
    }
}

fn place(lines: &mut Vec<Division>, line: Division, scale: f32) {
    // Events arrive in musical order even when projection is reversed.
    // Replace a subordinate tick instead of letting it erase a boundary.
    if let Some(prev) = lines.last()
        && (line.stem - prev.stem).abs() < 4. * scale
    {
        if prev.mark >= line.mark {
            return;
        }
        lines.pop();
    }
    lines.push(line);
}

fn number(delta: i64) -> i64 {
    if delta < 0 { delta } else { delta + 1 }
}

#[derive(Clone)]
pub(crate) struct GridStyle {
    pub grid: std::sync::Arc<Grid>,
    pub ink: gpui_kit::Rgba,
    pub background: gpui_kit::Rgba,
    pub reference: Option<Frame>,
}

impl GridStyle {
    pub fn same(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.grid, &other.grid)
            && self.reference == other.reference
            && self.ink == other.ink
            && self.background == other.background
    }
    pub(super) fn divisions(
        &self,
        view: waveform::OrientedView,
        first: f64,
        scale: f32,
    ) -> Vec<Division> {
        let visible = waveform::inspection::visible_frames(&view.view, first);
        let mut lines = Vec::new();
        let origin = self.reference.and_then(|f| self.grid.origin(f));
        for chapter in self.grid.tracks.values() {
            let Some(grid) = chapter.data.timeline() else {
                continue;
            };
            let bounds = chapter.data.extent();
            let left = Frame(visible.start.max(bounds.start.0));
            let right = Frame(visible.end.min(bounds.end.0));
            if left >= right {
                continue;
            }
            let dp = view.view.pixels_per_second / grid.sample_rate() as f64 / scale as f64;
            let mut add = |frame: Frame, mark: Mark, alpha: f32, label: Option<(i64, f32)>| {
                if alpha <= 0. || frame < left || frame >= right {
                    return;
                }
                let [x, y] = view.marker_point(first, frame.0, 0.);
                let stem = if view.axis.vertical() { y } else { x } as f32;
                place(
                    &mut lines,
                    Division {
                        stem,
                        mark,
                        alpha,
                        label,
                    },
                    scale,
                );
            };
            // Include the predecessor for subdivisions at close zoom.
            let from = grid.neighbor(left, false, false).unwrap_or(left);
            for (section, s, r) in grid.visible(from..right) {
                let b = s.beats();
                let group = chapter.groups[section];
                let reference = origin.filter(|&(id, _)| id == group);
                let support = &self.grid.support[group];
                let projected = ((support.end.0 - support.start.0) as f64 * dp) as f32;
                for beat in r {
                    let i = beat.min(b.len() - 2);
                    let spacing = ((b[i + 1].0 - b[i].0) as f64 * dp) as f32;
                    if let Some(bar) = s.bar(beat).filter(|b| b.pulse == 1) {
                        let delta = bar.number as i64 - reference.map_or(1, |(_, n)| n);
                        let rank = delta.trailing_zeros().min(24);
                        let pulses = s.meter().unwrap().pulses as usize;
                        // Dyadic display grouping, anchored to musical coordinates.
                        // A division fades in where its own neighborhood opens up.
                        let stride = pulses << rank;
                        let lo = beat.saturating_sub(stride);
                        let hi = (beat + stride).min(b.len() - 1);
                        let space = ((b[hi].0 - b[lo].0) as f64 * dp * stride as f64
                            / (hi - lo) as f64) as f32;
                        // Bar one has no coarser parent. Don't let a succession
                        // of disconnected fragments become full-height stripes.
                        let space = if reference.is_some() && delta == 0 {
                            space
                        } else {
                            space.min(projected)
                        };
                        let label = (self.reference.is_none() || reference.is_some())
                            .then(|| (number(delta), space));
                        add(b[beat], Mark::Bar(rank), 0.72 * fade(space, 32.), label);
                    } else {
                        add(b[beat], Mark::Beat, 0.86 * fade(spacing, 14.), None);
                    }
                    if spacing > 32. && beat + 1 < b.len() {
                        for numerator in 1..4 {
                            let (mark, alpha) = if numerator == 2 {
                                (Mark::Half, 0.74 * fade(spacing * 0.5, 16.))
                            } else {
                                (Mark::Quarter, 0.6 * fade(spacing * 0.25, 18.))
                            };
                            if alpha > 0.
                                && let Some(f) = grid.frame(Position {
                                    section,
                                    beat,
                                    numerator,
                                    denominator: 4,
                                })
                            {
                                add(f, mark, alpha, None);
                            }
                        }
                    }
                }
            }
        }
        lines
    }
}

pub(super) const NUMERAL: f32 = 12.;

pub(super) struct Label {
    pub rect: gpui_kit::Bounds<f32>,
    pub text: String,
    pub alpha: f32,
}

pub(super) fn labels<'a>(
    lines: &'a [Division],
    cues: &'a [super::Placed],
    axis: waveform::TimeAxis,
    [width, height]: [f32; 2],
    unit: f32,
    digit: f32,
    line_height: f32,
) -> impl Iterator<Item = Label> + 'a {
    use gpui_kit::{Bounds, point, size};
    let lane = Bounds::new(point(0., 0.), size(width, height));
    let vertical = axis.vertical();
    let (along, cross) = if vertical {
        (height, width)
    } else {
        (width, height)
    };
    let direction = if axis.reversed() { -1. } else { 1. };
    let mut occupied = f32::NEG_INFINITY;
    lines.iter().filter_map(move |d| {
        let (number, space) = d.label?;
        let digits = number.unsigned_abs().ilog10() + 1 + u32::from(number < 0);
        let w = digits as f32 * digit + 5. * unit;
        let h = line_height + unit;
        let (length, depth) = if vertical { (h, w) } else { (w, h) };
        let alpha = fade(space, (length / unit + 10.).max(32.));
        if alpha <= 0. || cross < depth + 12. * unit {
            return None;
        }
        let start = direction * d.stem + 2. * unit;
        let end = start + length;
        let (near, far) = if direction < 0. {
            (-end, -start)
        } else {
            (start, end)
        };
        if near < 0. || far > along || start < occupied {
            return None;
        }
        let pos = if vertical {
            point(unit, near)
        } else {
            point(near, unit)
        };
        let rect = Bounds::new(pos, size(w, h));
        if cues.iter().any(|cue| {
            let f = super::flag_bounds(lane, cue.stem, axis, cue.number, cue.lane, unit);
            (near - unit..far + unit).contains(&cue.stem)
                || (rect.left() < f.right() + unit
                    && rect.right() > f.left() - unit
                    && rect.top() < f.bottom() + unit
                    && rect.bottom() > f.top() - unit)
        }) {
            return None;
        }
        occupied = end + 3. * unit;
        Some(Label {
            rect,
            text: number.to_string().replace('-', "−"),
            alpha,
        })
    })
}

fn fade(spacing: f32, start: f32) -> f32 {
    let t = ((spacing - start) / (0.55 * start)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use waveform::TimeAxis::{Down, Left, Right, Up};

    fn division(stem: f32, mark: Mark) -> Division {
        Division {
            stem,
            mark,
            alpha: 1.,
            label: None,
        }
    }

    #[test]
    fn subdivision_never_erases_a_boundary_in_either_direction() {
        for direction in [-1., 1.] {
            for scale in [1., 1.25, 1.5, 2.] {
                let mut lines = vec![];
                for (i, mark) in [
                    Mark::Quarter,
                    Mark::Half,
                    Mark::Beat,
                    Mark::Bar(1),
                    Mark::Quarter,
                ]
                .into_iter()
                .enumerate()
                {
                    place(
                        &mut lines,
                        division(scale * (60. + direction * i as f32), mark),
                        scale,
                    );
                }
                assert_eq!(lines.len(), 1);
                assert_eq!(lines[0].mark, Mark::Bar(1));
                assert_eq!(lines[0].stem, scale * (60. + direction * 3.));
            }
        }
        assert_eq!([-2, -1, 0, 1, 2].map(number), [-2, -1, 1, 2, 3]);
    }

    #[test]
    fn paired_ticks_preserve_the_middle_even_in_a_shallow_panel() {
        for cross in [32., 72., 240.] {
            let mut last = 0.;
            for mark in [Mark::Quarter, Mark::Half, Mark::Beat] {
                let spans: Vec<_> = division(0., mark).strokes(cross, 1.5).collect();
                assert_eq!(spans.len(), 2);
                assert!(spans[0].end > last && spans[0].end < cross / 4.);
                assert_eq!(spans[1], cross - spans[0].end..cross);
                last = spans[0].end;
            }
            assert_eq!(
                division(0., Mark::Bar(2)).strokes(cross, 1.).next(),
                Some(0.0..cross)
            );
        }
    }

    #[test]
    fn measured_labels_follow_the_forward_side_and_clear_cue_flags() {
        for axis in [Right, Left, Down, Up] {
            for unit in [1., 1.5, 2.] {
                let dims = [240. * unit, 240. * unit];
                let stem = 120. * unit;
                let mut line = division(stem, Mark::Bar(0));
                line.label = Some((-103, 90.));
                let lines = [line];
                let r = labels(&lines, &[], axis, dims, unit, 7. * unit, 16. * unit)
                    .next()
                    .unwrap()
                    .rect;
                let (lo, hi) = if axis.vertical() {
                    (r.top(), r.bottom())
                } else {
                    (r.left(), r.right())
                };
                assert!(if axis.reversed() {
                    hi < stem
                } else {
                    lo > stem
                });
                let cue = super::super::Placed {
                    stem: (lo + hi) * 0.5,
                    color: gpui_kit::rgb(0),
                    number: 1,
                    lane: 0,
                };
                assert!(
                    labels(&lines, &[cue], axis, dims, unit, 7. * unit, 16. * unit)
                        .next()
                        .is_none()
                );
                let mut lines = lines;
                lines[0].label = Some((-103, 35.));
                if !axis.vertical() {
                    assert!(
                        labels(&lines, &[], axis, dims, unit, 7. * unit, 16. * unit)
                            .next()
                            .is_none()
                    );
                }
            }
        }
    }

    #[test]
    fn subdivisions_enter_continuously_with_zoom() {
        for threshold in [14., 16., 18., 32.] {
            let mut last = 0.;
            for i in 0..=1000 {
                let a = fade(threshold * (0.5 + i as f32 / 800.), threshold);
                assert!(a >= last && a - last < 0.004);
                last = a;
            }
            assert_eq!(last, 1.);
        }
    }
}
