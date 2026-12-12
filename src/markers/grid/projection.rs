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
            if self.program.as_ref().is_none_or(|p| index == p.start)
                && view.view.origin as u64 == bounds.start.0
                && let Some(s) = grid.sections().first()
            {
                projection.extend(s, bounds.start, false, numbering(0), chapter.observations());
            }
            if left < right {
                let from = grid.neighbor(left, false, false).unwrap_or(left);
                for (section, _, beats) in grid.visible(from..right) {
                    projection.section(grid, section, beats, left..right, numbering(section));
                }
            }
            if self.program.as_ref().is_none_or(|p| index + 1 == p.end)
                && view.view.origin.saturating_add(view.view.frame_count) as u64 == bounds.end.0
                && let Some(s) = grid.sections().last()
            {
                projection.extend(
                    s,
                    bounds.end,
                    true,
                    numbering(grid.sections().len() - 1),
                    chapter.observations(),
                );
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

    fn extend(
        &mut self,
        s: &Section,
        edge: Frame,
        after: bool,
        n: Numbering,
        observations: &[analysis_core::musical::Detection],
    ) {
        let Some(meter) = s.meter() else { return };
        let b = s.beats();
        let k = if after { b.len() - 1 } else { 0 };
        let time = self.time(b[k]);
        let far = self.view.view.width as f64 + self.pad;
        let near = if after {
            time.min(self.time(edge))
        } else {
            time.max(self.time(edge))
        };
        if (after && near > far) || (!after && near < -self.pad) {
            return;
        }
        let terminal = k;
        let (k, period) = if let Some(period) = boundary_period(s, edge, after) {
            (terminal, period)
        } else if let Some(reference) = pickup_reference(s, edge, after) {
            reference
        } else {
            return;
        };
        let time = self.time(b[k]);
        // Presentation must stay bounded even with corrupt short intervals.
        if period < f64::from(self.view.view.rate) * 0.1 {
            return;
        }
        // An unsupported tail with repeated off-phase candidates is
        // different from a quiet fade. Never extend through a competing pulse.
        let outside = if after {
            &observations[observations.partition_point(|d| d.frame <= b[terminal])..]
        } else {
            &observations[..observations.partition_point(|d| d.frame < b[terminal])]
        };
        if conflicts(outside.iter().map(|d| d.frame), b[k], period) {
            return;
        }
        let step = period * self.view.view.pixels_per_frame();
        let spacing = (step / f64::from(self.scale)) as f32;
        let pulses = i64::from(meter.pulses);
        let bar = s.bar(k).unwrap();
        // Freeze a changing section for at most sixteen bars. Steady
        // sections keep their phase across the visible ruler.
        let limit = if terminal != k {
            128 * pulses
        } else if s.shape() == Shape::Changing {
            64 * pulses
        } else {
            i64::MAX
        };
        let lo = ((-self.pad - time) * 4. / step).ceil() as i64;
        let hi = ((far - time) * 4. / step).floor() as i64;
        // A clipped chapter can have one bracketing knot outside its
        // playable interval. Include that knot and its exterior fractions
        // in the guide, preserving the actual bracket's interpolation.
        let outside = if after { b[k] >= edge } else { b[k] < edge };
        let range = if after {
            lo.max(if outside { -3 } else { 1 })..=hi.min(limit)
        } else {
            lo.max(-limit)..=hi.min(if outside { 3 } else { -1 })
        };
        let stride = subdivision_step(spacing) as i64;
        let start = range
            .start()
            .saturating_add(range.start().saturating_neg().rem_euclid(stride));
        for q in (start..=*range.end()).step_by(stride as usize) {
            let t = if (after && q < 0) || (!after && q > 0) {
                let i = if after { k - 1 } else { k };
                let f = Frame(b[i].0 + ((b[i + 1].0 - b[i].0) * q.rem_euclid(4) as u64 + 2) / 4);
                if (f < edge) == after {
                    continue;
                }
                self.time(f)
            } else {
                time + q as f64 * step * 0.25
            };
            // Leave all pickup knots and their subdivisions untouched.
            // Exclude the guide's near-coincident pulse at the splice.
            if k != terminal {
                let distance = (t - self.time(b[terminal])) * if after { 1. } else { -1. };
                if distance < step * stride as f64 / 8. {
                    continue;
                }
            }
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

// A short irregular pickup can precede a very stable first downbeat.
// Mirror the same test for a partial last bar. Never search farther into
// a recording for a more convenient tempo or change an observed position.
fn pickup_reference(s: &Section, edge: Frame, after: bool) -> Option<(usize, f64)> {
    let beats = s.beats();
    let pulses = usize::from(s.meter()?.pulses);
    let at = |i| if after { beats.len() - 1 - i } else { i };
    let outer = beats[at(0)];
    if s.shape() != Shape::Changing || (outer >= edge) == after {
        return None;
    }
    let skip =
        (0..pulses.min(beats.len())).find(|&i| s.bar(at(i)).is_some_and(|b| b.pulse == 1))?;
    let count = (4 * pulses).max(16);
    if skip + count >= beats.len() {
        return None;
    }
    let anchor = beats[at(skip)];
    let period = anchor.0.abs_diff(beats[at(skip + count)].0) as f64 / count as f64;
    let pickup = outer.0.abs_diff(anchor.0) as f64 / period;
    if pickup >= pulses as f64
        || (pickup - pickup.round()).abs() > 0.125
        || edge.0.abs_diff(anchor.0) as f64 > period * pulses as f64 * 16.
    {
        return None;
    }
    (1..count)
        .all(|i| {
            let elapsed = beats[at(skip + i)].0.abs_diff(anchor.0) as f64;
            (elapsed - period * i as f64).abs() <= period / 16.
        })
        .then_some((at(skip), period))
}

fn conflicts(events: impl Iterator<Item = Frame>, anchor: Frame, period: f64) -> bool {
    events
        .filter(|event| {
            let beats = event.0.abs_diff(anchor.0) as f64 / period;
            (beats - beats.round()).abs() > 0.125
        })
        .nth(3)
        .is_some()
}

// Freeze a measured terminal rate. Never infer a slope, cross a gap or
// continue from a lone downbeat. Changing material needs eight stable intervals.
fn boundary_period(s: &Section, edge: Frame, after: bool) -> Option<f64> {
    let b = s.beats();
    let count = (b.len() - 1).min(8);
    if count < if s.shape() == Shape::Changing { 8 } else { 4 } {
        return None;
    }
    let pulses = f64::from(s.meter()?.pulses);
    let at = |i: usize| b[if after { b.len() - 1 - i } else { i }].0;
    let changing = s.shape() == Shape::Changing;
    // Test phase residuals, not single interval differences. A noisy
    // observation affects two successive differences in opposite directions.
    // Allow at most two noisy outer knots within an eighth of a pulse.
    // Never skip an interior outlier or substitute an earlier section.
    for skip in 0..=if changing { 2 } else { 0 } {
        if count + skip >= b.len() {
            break;
        }
        let period = at(skip).abs_diff(at(skip + count)) as f64 / count as f64;
        let distance = at(0).abs_diff(edge.0) as f64;
        if distance > period * pulses * if changing { 8. } else { 32. } {
            continue;
        }
        let stable = (0..=count + skip).all(|i| {
            let actual = at(i).abs_diff(at(skip)) as f64;
            let expected = i.abs_diff(skip) as f64 * period;
            (actual - expected).abs() <= period * if i < skip { 0.125 } else { 0.025 }
        });
        if stable {
            return Some(period);
        }
    }
    None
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
    fn vocal_pickup_keeps_the_first_downbeat_and_mirrors_at_the_outro() {
        let frames = vec![
            554778, 579180, 603288, 620928, 636980, 653738, 670320, 687078, 703836, 720594, 737352,
            754110, 770691, 787273, 803854, 820612, 837194, 853952, 870710,
        ];
        let s = section(Shape::Changing, 2, frames.clone());
        assert_eq!(boundary_period(&s, Frame(0), false), None);
        let period = 16713.875;
        assert_eq!(pickup_reference(&s, Frame(0), false), Some((2, period)));
        let mut p = projection(TimeAxis::Right, -240000., 1000000.);
        p.extend(&s, Frame(0), false, ABSOLUTE, &[]);
        assert!(p.lines.iter().any(|d| d.label == Some(-1)));
        assert!(
            p.lines
                .iter()
                .any(|d| d.label.is_some() && d.stem < p.time(Frame(0)) as f32)
        );
        assert!(
            p.lines
                .iter()
                .all(|d| d.stem < p.time(Frame(frames[0])) as f32 && d.label != Some(0))
        );
        let mut reverse = frames.iter().rev().map(|f| 1000000 - f).collect::<Vec<_>>();
        let s = section(Shape::Changing, 0, reverse.clone());
        assert_eq!(
            pickup_reference(&s, Frame(1000000), true),
            Some((16, period))
        );
        reverse[10] += 3000;
        let broken = section(Shape::Changing, 0, reverse);
        assert!(pickup_reference(&broken, Frame(1000000), true).is_none());
    }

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
            p.extend(&s, Frame(0), false, ABSOLUTE, &[]);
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
                &[],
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
        p.extend(&s, Frame(0), false, ABSOLUTE, &[]);
        assert_eq!(p.lines.len(), 1);
        assert_eq!(p.lines[0].stem, 512.);
        assert_eq!(p.lines[0].mark, Mark::Quarter);
        let mut p = projection(TimeAxis::Right, -96000., 192000.);
        p.extend(&s, Frame(0), false, ABSOLUTE, &[]);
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
        p.extend(&s, Frame(0), false, ABSOLUTE, &[]);
        let counts = [Mark::Beat, Mark::Half, Mark::Quarter].map(|mark| {
            p.lines
                .iter()
                .filter(|d| d.mark == mark && d.stem <= 1024.)
                .count()
        });
        assert_eq!(counts, [3, 4, 8]);
    }

    #[test]
    fn competing_terminal_evidence_vetoes_a_guide() {
        let beats = [0, 100, 200, 300, 400, 500];
        assert!(!conflicts(beats.into_iter().map(Frame), Frame(0), 100.));
        assert!(conflicts(
            beats.into_iter().map(|n| Frame(n + 42)),
            Frame(0),
            100.
        ));
    }

    #[test]
    fn noisy_terminal_pair_preserves_a_stable_rate_across_a_fade() {
        // Relative frame offsets of a 44.1 kHz changing section. The last
        // two intervals alone would suggest very different tempos.
        let frames = [
            0, 15699, 31223, 46746, 62622, 78145, 93668, 109721, 125067, 142355, 154703,
        ];
        let s = section(Shape::Changing, 0, frames.to_vec());
        let end = Frame(154703 + 83790);
        assert_eq!(boundary_period(&s, end, true), Some(15633.375));
        let mut p = projection(TimeAxis::Right, 150000., 240000.);
        p.extend(&s, end, true, ABSOLUTE, &[]);
        assert!(
            p.lines
                .iter()
                .any(|d| d.label == Some(4) && d.stem < p.time(end) as f32)
        );
        assert!(
            p.lines
                .iter()
                .any(|d| d.label == Some(5) && d.stem > p.time(end) as f32)
        );
        assert!(p.lines.iter().all(|d| d.alpha <= 0.67));
        let reverse = frames.into_iter().rev().map(|n| end.0 - n).collect();
        let s = section(Shape::Changing, 0, reverse);
        assert_eq!(boundary_period(&s, Frame(0), false), Some(15633.375));
    }

    #[test]
    fn clipped_bracket_continues_at_the_logical_edge_without_duplicate_marks() {
        let s = section(
            Shape::Steady,
            0,
            (0..=8).map(|i| 96000 + i * 24000).collect(),
        );
        for after in [false, true] {
            let edge = Frame(if after { 276000 } else { 108000 });
            let mut p = projection(TimeAxis::Right, edge.0 as f64 - 48000., 96000.);
            p.extend(&s, edge, after, ABSOLUTE, &[]);
            assert!(p.lines.iter().all(|l| (l.stem >= 512.) == after));
            assert!(
                p.lines
                    .iter()
                    .any(|l| l.stem == if after { 640. } else { 384. })
            );
            assert_eq!(
                p.lines.iter().filter(|l| l.stem == 512.).count(),
                usize::from(after)
            );
        }
    }

    #[test]
    fn unstable_and_short_edges_stay_unmarked() {
        let mut frames: Vec<_> = (0..=8).map(|i| i * 24000).collect();
        let s = section(Shape::Changing, 0, frames.clone());
        assert_eq!(boundary_period(&s, Frame(0), false), Some(24000.));
        assert_eq!(boundary_period(&s, Frame(230000), true), Some(24000.));
        assert_eq!(boundary_period(&s, Frame(1200000), true), None);
        let mut p = projection(TimeAxis::Right, -960000., 1920000.);
        p.extend(&s, Frame(0), false, ABSOLUTE, &[]);
        assert_eq!(p.lines.iter().filter(|d| d.label.is_some()).count(), 11);
        frames[4] += 1000;
        let s = section(Shape::Changing, 0, frames.clone());
        assert_eq!(boundary_period(&s, Frame(0), false), None);
        let s = section(Shape::Steady, 0, frames[..4].to_vec());
        assert_eq!(boundary_period(&s, Frame(0), false), None);
    }
}
