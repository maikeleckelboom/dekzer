//! Musical ink for the existing oriented waveform layer. Positions always
//! come from source frames, including when a viewport spans CUE chapters.
use analysis_core::musical::{Frame, Position, Timeline};
use std::ops::Range;

pub(crate) struct Grid {
    pub tracks: Vec<(Range<Frame>, Timeline)>,
}

pub(super) struct Division {
    pub stem: f32,
    pub alpha: f32,
    pub bar: bool,
    pub label: Option<i64>,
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
        let mut previous = None;
        let mut last_label = None;
        let mut place = |frame: Frame, bar: bool, alpha: f32, label: Option<i64>| {
            if !visible.contains(&frame.0) || alpha <= 0. {
                return;
            }
            let [x, y] = view.marker_point(first, frame.0, 0.);
            let stem = if view.axis.vertical() { y } else { x } as f32;
            if previous.is_some_and(|p: f32| (p - stem).abs() < 4. * scale) {
                return;
            }
            previous = Some(stem);
            let label =
                label.filter(|_| last_label.is_none_or(|p: f32| (p - stem).abs() > 58. * scale));
            if label.is_some() {
                last_label = Some(stem);
            }
            lines.push(Division {
                stem,
                bar,
                alpha,
                label,
            });
        };
        for (bounds, grid) in &self.grid.tracks {
            let left = Frame(visible.start.max(bounds.start.0));
            let right = Frame(visible.end.min(bounds.end.0));
            if left >= right {
                continue;
            }
            // Include the predecessor for subdivisions at close zoom.
            let from = grid.neighbor(left, false, false).unwrap_or(left);
            for (section, s, r) in grid.visible(from..right) {
                let beats = s.beats();
                let spacing =
                    (view.view.pixels_per_second * 60. / s.bpm(grid.sample_rate())) as f32 / scale;
                let pulses = s.meter().map_or(1, |m| m.pulses as usize);
                let mut stride = 1;
                if spacing < 11. {
                    if s.meter().is_none() {
                        continue;
                    }
                    stride = pulses;
                    while spacing * (stride as f32) < 12. && stride < 4096 {
                        stride *= 2;
                    }
                }
                let mut start = r.start;
                if stride > 1 {
                    let m = s.meter().unwrap();
                    start += (m.phase as usize + pulses - start % pulses) % pulses;
                    if let Some(b) = s.bar(start) {
                        let every = stride / pulses;
                        start += (every - (b.number.saturating_sub(1) as usize % every)) % every
                            * pulses;
                    }
                }
                let reference = self
                    .reference
                    .filter(|f| bounds.contains(f))
                    .and_then(|f| grid.position(f))
                    .filter(|p| p.section == section)
                    .and_then(|p| s.bar(p.beat));
                for beat in (start..r.end).step_by(stride) {
                    let f = beats[beat];
                    let bar = s.bar(beat).filter(|b| b.pulse == 1);
                    if bounds.contains(&f) {
                        let label = bar
                            .filter(|_| self.reference.is_none() || reference.is_some())
                            .filter(|b| {
                                let mut step = 1u64;
                                while spacing * pulses as f32 * (step as f32) < 64. && step < 4096 {
                                    step *= 2;
                                }
                                b.number.saturating_sub(1) % step == 0
                            })
                            .map(|b| b.number as i64 - reference.map_or(0, |r| r.number as i64));
                        let alpha = if bar.is_some() {
                            0.72
                        } else {
                            0.36 * fade(spacing, 11.)
                        };
                        place(f, bar.is_some(), alpha, label);
                    }
                    if spacing > 45. {
                        for i in 1..4 {
                            let alpha = 0.20 * fade(spacing, if i == 2 { 45. } else { 96. });
                            if alpha > 0.
                                && let Some(sub) = grid.frame(Position {
                                    section,
                                    beat,
                                    numerator: i,
                                    denominator: 4,
                                })
                                && bounds.contains(&sub)
                            {
                                place(sub, false, alpha, None);
                            }
                        }
                    }
                }
            }
        }
        lines
    }
}

fn fade(spacing: f32, start: f32) -> f32 {
    ((spacing - start) / (0.4 * start)).clamp(0., 1.)
}
