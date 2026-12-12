//! Ruler geometry shared by retained and fallback waveform drawing.
mod projection;
use analysis_core::musical::Frame;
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
    source_end: Frame,
    pub(super) digits: u32,
}

impl Grid {
    pub fn new(run: Range<usize>, mut tracks: BTreeMap<usize, Chapter>, frames: usize) -> Self {
        // Only a pair of shared interpolation knots and the same musical
        // coordinates certify continuity across two clipped chapters.
        let mut last = None;
        let mut support = Vec::new();
        let mut largest = 0;
        for chapter in tracks.values_mut() {
            let bounds = chapter.data.extent();
            let Some(t) = chapter.data.timeline() else {
                last = None;
                continue;
            };
            for (section, s) in t.sections().iter().enumerate() {
                let b = s.beats();
                if let Some(bar) = s.bar(b.len() - 1) {
                    largest = largest.max(bar.number);
                }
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
            source_end: Frame(frames as u64),
            // Include a carry and room for the visible continuation at the
            // widest detail span. A relative count never spans two groups.
            digits: (largest.max(1).ilog10() + 2).max(4),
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
    alpha: f32,
    mark: Mark,
    space: f32,
    label: Option<i64>,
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

    pub fn strokes(&self, cross: f32, scale: f32) -> impl Iterator<Item = (Range<f32>, f32)> {
        let length = match self.mark {
            Mark::Bar(_) => 14.,
            Mark::Beat => 9.,
            Mark::Half => 6.,
            Mark::Quarter => 3.,
        };
        let depth = length * scale.min(cross / 62.);
        // Keep the edge rhythm at wide spans. The center of a bar opens
        // continuously, in order of its musically anchored display group.
        let middle = if matches!(self.mark, Mark::Bar(_)) {
            0.58 * fade(self.space, 72.)
        } else {
            0.
        };
        [
            (0.0..depth, self.alpha),
            (cross - depth..cross, self.alpha),
            (depth..cross - depth, middle * self.alpha),
        ]
        .into_iter()
        .filter(|(_, a)| *a > 0.)
    }
}

/// A continuous contrast ramp along the amplitude edges. No per-label fills.
pub(super) fn edges(cross: f32, unit: f32) -> impl Iterator<Item = (Range<f32>, f32)> {
    // Align the contrast bands to device rows so they meet without seams
    // at fractional Windows scales.
    let depth = unit.min(cross / 62.);
    (0..=9).flat_map(move |i| {
        let start = if i == 0 {
            0.
        } else {
            ((i + 7) as f32 * depth).round()
        };
        let end = ((i + 8) as f32 * depth).round();
        let t = i as f32 / 10.;
        let alpha = 0.81 * (1. - t * t * (3. - 2. * t));
        [(start..end, alpha), (cross - end..cross - start, alpha)]
    })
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
}

pub(super) const NUMERAL: f32 = 11.;

/// Measured in device pixels. Digits occupy tabular cells. The minus has
/// its own advance and does not change the gap to the bar.
#[derive(Clone, Copy)]
pub(super) struct Metrics {
    pub digit: f32,
    pub minus: f32,
    pub height: f32,
}

impl Metrics {
    fn width(self, n: i64) -> f32 {
        (n.unsigned_abs().ilog10() + 1) as f32 * self.digit + if n < 0 { self.minus } else { 0. }
    }

    pub fn reach(self, vertical: bool, unit: f32, digits: u32) -> f32 {
        (if vertical {
            self.height
        } else {
            self.digit * digits as f32 + self.minus
        }) + 6. * unit
    }
}

pub(super) struct Label {
    pub rect: gpui_kit::Bounds<f32>,
    pub number: i64,
    pub alpha: f32,
}

impl Label {
    pub fn text(&self) -> String {
        if self.number < 0 {
            format!("−{}", self.number.unsigned_abs())
        } else {
            self.number.to_string()
        }
    }
}

pub(super) fn labels<'a>(
    lines: &'a [Division],
    cues: &'a [super::Placed],
    axis: waveform::TimeAxis,
    [width, height]: [f32; 2],
    unit: f32,
    metrics: Metrics,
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
    let reach = metrics.reach(vertical, unit, 11);
    let measure = move |d: &Division| {
        let number = d.label?;
        let (w, h) = (metrics.width(number), metrics.height);
        let (length, depth) = if vertical { (h, w) } else { (w, h) };
        let alpha = fade(d.space, (length / unit + 12.).max(39.)) * d.alpha;
        if alpha <= 0. || cross < depth + 6. * unit {
            return None;
        }
        let start = direction * d.stem + 1.5 * unit;
        let end = start + length;
        let (near, far) = if direction < 0. {
            (-end, -start)
        } else {
            (start, end)
        };
        let pos = if vertical {
            point(unit, near)
        } else {
            point(near, 0.)
        };
        let rect = Bounds::new(pos, size(w, h));
        Some((
            Label {
                rect,
                number,
                alpha,
            },
            near,
            far,
        ))
    };
    lines.iter().enumerate().filter_map(move |(i, d)| {
        let (mut label, near, far) = measure(d)?;
        // Test intersection only. Never clamp the text origin or change
        // collision priority when a neighbor crosses the clip.
        if far <= 0. || near >= along {
            return None;
        }
        let rect = label.rect;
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
        let close = |n: &&Division| (n.stem - d.stem).abs() <= reach;
        for n in lines[..i]
            .iter()
            .rev()
            .take_while(close)
            .chain(lines[i + 1..].iter().take_while(close))
        {
            if (n.mark, -direction * n.stem) > (d.mark, -direction * d.stem)
                && let Some((_, a, b)) = measure(n)
            {
                label.alpha *= fade((a - far).max(near - b) / unit, 3.);
            }
        }
        (label.alpha > 0.).then_some(label)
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
            space: 120.,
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
                let spans: Vec<_> = division(0., mark)
                    .strokes(cross, 1.5)
                    .map(|p| p.0)
                    .collect();
                assert_eq!(spans.len(), 2);
                assert!(spans[0].end > last && spans[0].end < cross / 4.);
                assert_eq!(spans[1], cross - spans[0].end..cross);
                last = spans[0].end;
            }
            assert_eq!(division(0., Mark::Bar(2)).strokes(cross, 1.).count(), 3);
        }
    }

    #[test]
    fn measured_labels_follow_the_forward_side_and_clear_cue_flags() {
        for axis in [Right, Left, Down, Up] {
            for unit in [1., 1.5, 2.] {
                let dims = [240. * unit, 240. * unit];
                let stem = 120. * unit;
                let mut line = division(stem, Mark::Bar(0));
                line.label = Some(-103);
                line.space = 90.;
                let lines = [line];
                let r = labels(
                    &lines,
                    &[],
                    axis,
                    dims,
                    unit,
                    Metrics {
                        digit: 7. * unit,
                        minus: 8. * unit,
                        height: 16. * unit,
                    },
                )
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
                    labels(
                        &lines,
                        &[cue],
                        axis,
                        dims,
                        unit,
                        Metrics {
                            digit: 7. * unit,
                            minus: 8. * unit,
                            height: 16. * unit
                        }
                    )
                    .next()
                    .is_none()
                );
                let mut lines = lines;
                lines[0].space = 35.;
                if !axis.vertical() {
                    assert!(
                        labels(
                            &lines,
                            &[],
                            axis,
                            dims,
                            unit,
                            Metrics {
                                digit: 7. * unit,
                                minus: 8. * unit,
                                height: 16. * unit
                            }
                        )
                        .next()
                        .is_none()
                    );
                }
            }
        }
    }

    #[test]
    fn label_origin_is_rigid_through_both_edges() {
        for axis in [Right, Left, Down, Up] {
            for unit in [1., 1.25, 1.5, 2.] {
                let metrics = Metrics {
                    digit: 6. * unit,
                    minus: 7. * unit,
                    height: 14. * unit,
                };
                let length = if axis.vertical() {
                    metrics.height
                } else {
                    metrics.width(-103)
                };
                let extent = 240. * unit;
                for sample in -140..=1000 {
                    let t = sample as f32 * unit / 4.;
                    let stem = if axis.reversed() { extent - t } else { t };
                    let mut line = division(stem, Mark::Bar(1));
                    line.label = Some(-103);
                    let lines = [line];
                    let label = labels(&lines, &[], axis, [extent; 2], unit, metrics).next();
                    let expected = t + 1.5 * unit;
                    assert_eq!(label.is_some(), expected < extent && expected + length > 0.);
                    if let Some(l) = label {
                        let offset = match axis {
                            Right => l.rect.left(),
                            Left => extent - l.rect.right(),
                            Down => l.rect.top(),
                            Up => extent - l.rect.bottom(),
                        };
                        assert!((offset - expected).abs() < 0.001);
                        assert_eq!(l.number, -103);
                        assert_eq!(l.alpha, 1.);
                    }
                }
            }
        }
    }

    #[test]
    fn higher_rank_wins_even_when_its_own_text_is_offscreen() {
        let metrics = Metrics {
            digit: 7.,
            minus: 8.,
            height: 14.,
        };
        for offset in [-21., 0., 75., 186., 197.] {
            let mut first = division(offset, Mark::Bar(0));
            first.label = Some(-100);
            let mut second = division(offset + 15., Mark::Bar(3));
            second.label = Some(9);
            let pair = [first, second];
            let out: Vec<_> = labels(&pair, &[], Right, [200., 80.], 1., metrics)
                .map(|l| l.number)
                .collect();
            assert!(!out.contains(&-100));
            assert_eq!(out.contains(&9), offset < 183.5);
        }
    }

    #[test]
    fn subdivisions_enter_continuously_with_zoom() {
        for threshold in [15., 17., 20., 39., 72.] {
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
