//! Only supported positions use Frame. Continuations are signed distances
//! from an observed or authored knot in the waveform's time coordinates.
use super::{
    BAR_SPACING, Division, FULL_BAR_SPACING, GridStyle, MAJOR_SPACING, Mark, number, place,
};
use analysis_core::musical::{Frame, Position, Section, Shape, Timeline};
use std::ops::Range;
use waveform::{OrientedView, inspection::frame_x};

// Reserve numeral room and whitespace before admitting another tick.
const TICK_SPACING: f32 = 20.;

struct Projection {
    view: OrientedView,
    first: f64,
    scale: f32,
    pad: f64,
    lines: Vec<Division>,
}

impl GridStyle {
    pub(in crate::markers) fn divisions(
        &self,
        view: OrientedView,
        first: f64,
        scale: f32,
        reach: f32,
    ) -> Vec<Division> {
        let step = view.view.pixels_per_frame();
        if !(first.is_finite() && step.is_finite() && step > 0.) {
            return Vec::new();
        }
        // A partly visible label can itself collide with a neighbor beyond
        // the clip. Project one further label on both sides for that decision.
        let pad = 2. * f64::from(reach);
        let mut projection = Projection {
            view,
            first,
            scale,
            pad,
            lines: vec![],
        };
        let frame = |x: f64| {
            Frame(
                (view.view.origin as u64).saturating_add(
                    (first + x / step)
                        .ceil()
                        .clamp(0., view.view.frame_count as f64) as u64,
                ),
            )
        };
        let visible = frame(-pad)..frame(view.view.width as f64 + pad);
        let origin = self.reference.and_then(|f| self.grid.origin(f));
        for (&index, chapter) in &self.grid.tracks {
            let Some(grid) = chapter.data.timeline() else {
                continue;
            };
            let bounds = chapter.data.extent();
            let left = visible.start.max(bounds.start);
            let right = visible.end.min(bounds.end);
            let dp = step / f64::from(scale);
            let numbering = |section: usize| {
                let group = chapter.groups[section];
                let reference = origin.filter(|&(id, _)| id == group);
                let support = &self.grid.support[group];
                let limit = ((support.end.0 - support.start.0) as f64 * dp) as f32;
                Numbering {
                    origin: reference.map_or(1, |(_, n)| n),
                    enabled: self.reference.is_none() || reference.is_some(),
                    relative: reference.is_some(),
                    limit,
                }
            };
            // At sample zoom even the nearest anchor can be entirely offscreen.
            if index == self.grid.run.start
                && bounds.start.0 == 0
                && view.view.origin == 0
                && let Some(s) = grid.sections().first()
            {
                projection.extend(s, bounds.start, false, numbering(0));
            }
            if left < right {
                let from = grid.neighbor(left, false, false).unwrap_or(left);
                for (section, _, beats) in grid.visible(from..right) {
                    projection.section(grid, section, beats, left..right, numbering(section));
                }
            }
            if index + 1 == self.grid.run.end
                && bounds.end == self.grid.source_end
                && view.view.origin.saturating_add(view.view.frame_count) as u64 == bounds.end.0
                && let Some(s) = grid.sections().last()
            {
                projection.extend(s, bounds.end, true, numbering(grid.sections().len() - 1));
            }
        }
        projection.lines
    }
}

#[derive(Clone, Copy)]
struct Numbering {
    origin: i64,
    enabled: bool,
    relative: bool,
    limit: f32,
}

// Both measured and continued positions walk the same visible fractions.
fn subdivision_step(spacing: f32) -> usize {
    if spacing >= 4. * TICK_SPACING {
        1
    } else if spacing >= 2. * TICK_SPACING {
        2
    } else {
        4
    }
}

impl Projection {
    fn section(
        &mut self,
        grid: &Timeline,
        section: usize,
        beats: Range<usize>,
        bounds: Range<Frame>,
        numbering: Numbering,
    ) {
        let s = &grid.sections()[section];
        let b = s.beats();
        let dp = self.view.view.pixels_per_frame() / f64::from(self.scale);
        for beat in beats {
            let i = beat.min(b.len() - 2);
            let spacing = ((b[i + 1].0 - b[i].0) as f64 * dp) as f32;
            if bounds.contains(&b[beat]) {
                let time = self.time(b[beat]);
                if let Some(bar) = s.bar(beat).filter(|b| b.pulse == 1) {
                    let delta = bar.number as i64 - numbering.origin;
                    // Use the same one-bar neighborhood at every rank. A
                    // distant tempo change cannot select this bar's detail.
                    let pulses = s.meter().unwrap().pulses as usize;
                    let lo = beat.saturating_sub(pulses);
                    let hi = (beat + pulses).min(b.len() - 1);
                    let width =
                        ((b[hi].0 - b[lo].0) as f64 * dp * pulses as f64 / (hi - lo) as f64) as f32;
                    self.bar(time, delta, width, numbering, 1.);
                } else {
                    self.tick(time, 0, spacing, 1.);
                }
            }
            if beat + 1 < b.len() {
                let step = subdivision_step(spacing);
                for numerator in (step as u64..4).step_by(step) {
                    if let Some(f) = grid.frame(Position {
                        section,
                        beat,
                        numerator,
                        denominator: 4,
                    }) && bounds.contains(&f)
                    {
                        self.tick(self.time(f), numerator, spacing, 1.);
                    }
                }
            }
        }
    }

    fn time(&self, frame: Frame) -> f64 {
        frame_x(&self.view.view, self.first, frame.0)
    }

    fn add(
        &mut self,
        time: f64,
        mark: Mark,
        space: f32,
        full: bool,
        alpha: f32,
        label: Option<i64>,
    ) {
        if time < -self.pad || time > self.view.view.width as f64 + self.pad {
            return;
        }
        let size = self.view.surface_size().map(|n| n as f64);
        let [x, y] = self.view.axis.to_surface([time, 0.], size);
        let stem = if self.view.axis.vertical() { y } else { x } as f32;
        place(
            &mut self.lines,
            Division {
                stem,
                mark,
                full,
                space,
                alpha,
                label,
            },
            self.scale,
        );
    }

    fn bar(&mut self, time: f64, delta: i64, width: f32, n: Numbering, contrast: f32) {
        let rank = delta.trailing_zeros().min(24);
        let mut space = width * (1u32 << rank) as f32;
        if !n.relative || delta != 0 {
            space = space.min(n.limit);
        }
        if space < BAR_SPACING {
            return;
        }
        let full = width >= FULL_BAR_SPACING && space >= MAJOR_SPACING;
        self.add(
            time,
            Mark::Bar(rank),
            space,
            full,
            contrast,
            n.enabled.then(|| number(delta)),
        );
    }

    fn tick(&mut self, time: f64, quarter: u64, spacing: f32, contrast: f32) {
        if spacing < TICK_SPACING {
            return;
        }
        let (mark, alpha) = match quarter {
            0 => (Mark::Beat, 0.81),
            2 => (Mark::Half, 0.68),
            _ => (Mark::Quarter, 0.54),
        };
        self.add(time, mark, 0., false, alpha * contrast, None);
    }

    fn extend(&mut self, s: &Section, edge: Frame, after: bool, n: Numbering) {
        let Some(meter) = s.meter() else { return };
        let b = s.beats();
        let k = if after { b.len() - 1 } else { 0 };
        let time = self.time(b[k]);
        let far = self.view.view.width as f64 + self.pad;
        if (after && time > far) || (!after && time < -self.pad) {
            return;
        }
        let Some(period) = boundary_period(s, edge, after) else {
            return;
        };
        // Presentation must stay bounded even with corrupt short intervals.
        if period < f64::from(self.view.view.rate) * 0.1 {
            return;
        }
        let step = period * self.view.view.pixels_per_frame();
        let spacing = (step / f64::from(self.scale)) as f32;
        let pulses = i64::from(meter.pulses);
        let bar = s.bar(k).unwrap();
        let limit = if s.shape() == Shape::Changing {
            16 * pulses
        } else {
            i64::MAX
        };
        let lo = ((-self.pad - time) * 4. / step).ceil() as i64;
        let hi = ((far - time) * 4. / step).floor() as i64;
        let range = if after {
            lo.max(1)..=hi.min(limit)
        } else {
            lo.max(-limit)..=hi.min(-1)
        };
        let stride = subdivision_step(spacing) as i64;
        let start = range
            .start()
            .saturating_add(range.start().saturating_neg().rem_euclid(stride));
        for q in (start..=*range.end()).step_by(stride as usize) {
            let t = time + q as f64 * step * 0.25;
            let pulse = i64::from(bar.pulse) - 1 + q.div_euclid(4);
            let quarter = q.rem_euclid(4) as u64;
            if quarter == 0 && pulse.rem_euclid(pulses) == 0 {
                let delta = bar.number as i64 - n.origin + pulse.div_euclid(pulses);
                self.bar(t, delta, spacing * pulses as f32, n, 0.67);
            } else {
                self.tick(t, quarter, spacing, 0.67);
            }
        }
    }
}

// Freeze a measured terminal rate. Never infer a slope, cross a gap or
// continue from a lone downbeat. Changing material needs eight stable intervals.
fn boundary_period(s: &Section, edge: Frame, after: bool) -> Option<f64> {
    let b = s.beats();
    let count = (b.len() - 1).min(8);
    if count < if s.shape() == Shape::Changing { 8 } else { 4 } {
        return None;
    }
    let i = if after { b.len() - 1 - count } else { 0 };
    let window = &b[i..=i + count];
    let period = (window[count].0 - window[0].0) as f64 / count as f64;
    let anchor = window[if after { count } else { 0 }];
    if anchor.0.abs_diff(edge.0) as f64 > 1.05 * period
        || window
            .windows(2)
            .any(|p| ((p[1].0 - p[0].0) as f64 - period).abs() > period * 0.02)
    {
        return None;
    }
    Some(period)
}

#[cfg(test)]
mod tests {
    use super::*;
    use waveform::{PixelViewport, Role, TimeAxis, Viewport};

    fn section(shape: Shape, phase: u8, frames: Vec<u64>) -> Section {
        serde_json::from_value(serde_json::json!({
            "frames":frames, "meter":{"pulses":4,"phase":phase}, "first_bar":0, "shape":shape
        }))
        .unwrap()
    }

    fn projection(axis: TimeAxis, first: f64, span: f64) -> Projection {
        let view = PixelViewport {
            role: Role::Detail,
            style: Default::default(),
            rate: 48000,
            origin: 0,
            frames: 192001,
            viewport: Viewport { first, span },
        }
        .project_on(axis, 1024, 1024);
        Projection {
            view,
            first,
            scale: 1.,
            pad: 60.,
            lines: vec![],
        }
    }

    const ABSOLUTE: Numbering = Numbering {
        origin: 1,
        enabled: true,
        relative: false,
        limit: 1024.,
    };

    #[test]
    fn pre_roll_is_signed_phase_locked_and_reversible() {
        let s = section(Shape::Steady, 0, (0..=8).map(|i| i * 24000).collect());
        for axis in [
            TimeAxis::Left,
            TimeAxis::Right,
            TimeAxis::Up,
            TimeAxis::Down,
        ] {
            let mut p = projection(axis, -384000.25, 768000.);
            p.extend(&s, Frame(0), false, ABSOLUTE);
            let labels: Vec<_> = p.lines.iter().filter_map(|l| l.label).collect();
            assert_eq!(labels, [-4, -3, -2, -1]);
            for line in &p.lines {
                let t = if axis.reversed() {
                    1024. - line.stem
                } else {
                    line.stem
                };
                let offset = (t as f64 - p.time(Frame(0))) / 32.;
                let pulse = match line.mark {
                    Mark::Half => 0.5,
                    Mark::Beat | Mark::Bar(_) => 0.,
                    Mark::Quarter => panic!("quarter beat below display density"),
                };
                assert!(
                    offset < 0. && ((offset - offset.round()).abs() - pulse).abs() < 1e-5,
                    "{offset} {:?}",
                    line.mark
                );
            }
            let mut p = projection(axis, 0., 768000.);
            p.extend(
                &s,
                Frame(192001),
                true,
                Numbering {
                    origin: 3,
                    relative: true,
                    ..ABSOLUTE
                },
            );
            assert_eq!(p.lines.iter().find_map(|l| l.label), Some(2));
        }
    }

    #[test]
    fn pickup_and_partial_beat_keep_phase_at_sample_zoom() {
        let s = section(
            Shape::Steady,
            2,
            (0..=8).map(|i| 6000 + i * 24000).collect(),
        );
        let mut p = projection(TimeAxis::Right, -16., 32.);
        p.extend(&s, Frame(0), false, ABSOLUTE);
        assert_eq!(p.lines.len(), 1);
        assert_eq!(p.lines[0].stem, 512.);
        assert_eq!(p.lines[0].mark, Mark::Quarter);
        let mut p = projection(TimeAxis::Right, -96000., 192000.);
        p.extend(&s, Frame(0), false, ABSOLUTE);
        assert_eq!(p.lines.iter().find_map(|l| l.label), Some(-1));
    }

    #[test]
    fn beat_ticks_leave_room_for_the_number_at_medium_zoom() {
        let mut p = projection(TimeAxis::Right, 0., 1440000.);
        // At 180 BPM on a 1240 logical pixel panel these are the
        // projected beat distances at 30 and 15 second spans.
        p.tick(12., 0, 1240. / 90., 1.);
        assert!(p.lines.is_empty());
        p.tick(24., 0, 1240. / 45., 1.);
        assert_eq!(p.lines.len(), 1);
        assert_eq!(p.lines[0].mark, Mark::Beat);
    }

    #[test]
    fn wide_views_keep_only_anchored_edge_groups_and_sparse_numbers() {
        use super::super::{Metrics, labels};
        let metrics = Metrics {
            digit: 6.,
            minus: 7.,
            height: 14.,
        };
        // 1,240 logical pixels, four beats per bar. Include the origin and
        // negative counts, whose high ranks must not force a crossing.
        for (bpm, span, bars, numbers) in [
            (150., 120., 4, 8),
            (180., 120., 4, 16),
            (210., 120., 4, 16),
            (180., 60., 2, 8),
            (180., 34.04, 1, 4),
            (180., 30., 1, 4),
        ] {
            let width = 1240. * 240. / (bpm * span);
            for offset in [0., 0.375, 4.] {
                let mut p = projection(TimeAxis::Right, 0., 48000.);
                let window = (480. / width) as i64;
                for delta in -window - 4..=window + 4 {
                    let x = 512. + offset + delta as f32 * width;
                    p.bar(
                        f64::from(x),
                        delta,
                        width,
                        ABSOLUTE,
                        if delta < 0 { 0.67 } else { 1. },
                    );
                }
                let mut expected = Vec::new();
                for delta in -window..=window {
                    let n = number(delta);
                    let bar = p.lines.iter().find(|line| line.label == Some(n));
                    assert_eq!(bar.is_some(), delta % bars == 0);
                    if let Some(line) = bar {
                        assert_eq!(line.strokes(160., 1.).count(), 2);
                        assert_eq!(line.alpha, if delta < 0 { 0.67 } else { 1. });
                    }
                    if delta % numbers == 0 {
                        expected.push(n);
                    }
                }
                let shown: Vec<_> =
                    labels(&p.lines, &[], TimeAxis::Right, [1024., 160.], 1., metrics)
                        .filter(|l| (-window..=window + 1).contains(&l.number))
                        .map(|l| {
                            assert_eq!(l.alpha, if l.number < 0 { 0.67 } else { 1. });
                            l.number
                        })
                        .collect();
                assert_eq!(shown, expected);
            }
        }
    }

    #[test]
    fn medium_crossings_are_grouped_and_close_bars_retain_all_subdivisions() {
        let mut p = projection(TimeAxis::Right, 0., 48000.);
        for (index, (delta, width, strokes)) in [
            (0, 60., 2),
            (1, 80., 2),
            (2, 80., 3),
            (1, 110., 2),
            (1, 112., 3),
        ]
        .into_iter()
        .enumerate()
        {
            p.bar(index as f64 * 150., delta, width, ABSOLUTE, 1.);
            assert_eq!(p.lines[index].strokes(160., 1.).count(), strokes);
        }
        assert_eq!([39.99, 40., 79.99, 80.].map(subdivision_step), [4, 2, 2, 1]);
        let s = section(Shape::Steady, 0, (0..=8).map(|i| i * 24000).collect());
        let mut p = projection(TimeAxis::Left, -96000., 192000.);
        p.extend(&s, Frame(0), false, ABSOLUTE);
        let counts = [Mark::Beat, Mark::Half, Mark::Quarter].map(|mark| {
            p.lines
                .iter()
                .filter(|d| d.mark == mark && d.stem <= 1024.)
                .count()
        });
        assert_eq!(counts, [3, 4, 8]);
    }

    #[test]
    fn distant_unstable_and_short_edges_stay_unmarked() {
        let mut frames: Vec<_> = (0..=8).map(|i| i * 24000).collect();
        let s = section(Shape::Changing, 0, frames.clone());
        assert_eq!(boundary_period(&s, Frame(0), false), Some(24000.));
        assert_eq!(boundary_period(&s, Frame(230000), true), None);
        let mut p = projection(TimeAxis::Right, -960000., 1920000.);
        p.extend(&s, Frame(0), false, ABSOLUTE);
        assert_eq!(p.lines.iter().filter(|d| d.label.is_some()).count(), 4);
        frames[4] += 1000;
        let s = section(Shape::Changing, 0, frames.clone());
        assert_eq!(boundary_period(&s, Frame(0), false), None);
        let s = section(Shape::Steady, 0, frames[..4].to_vec());
        assert_eq!(boundary_period(&s, Frame(0), false), None);
    }
}
