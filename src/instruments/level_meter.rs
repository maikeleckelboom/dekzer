//! The player bar's stereo output meter. The player samples it on its
//! existing visible transport updates (~25 Hz); it owns no timer, audio
//! buffers or playback commands.
//!
//! It reads the rendered master program after gain, clamp and output mapping.
use crate::ui::theme::{Materials, materials};
use audio_core::levels::{Levels, dbfs};
use audio_core::signal::{LevelReader, SignalMonitor};
use gpui_kit::{component::v_flex, prelude::*, *};
use std::time::Instant;

const FLOOR: f32 = -60.;
const RELEASE_DB_PER_SECOND: f32 = 36.;

#[derive(Clone, Copy, PartialEq)]
struct Lane {
    rms: f32,
    peak: f32,
    held: f32,
    full_scale: bool,
}

impl Default for Lane {
    fn default() -> Self {
        Self {
            rms: FLOOR,
            peak: FLOOR,
            held: FLOOR,
            full_scale: false,
        }
    }
}

impl Lane {
    fn update(&mut self, levels: Levels, ch: usize, release: f32) {
        let fall = |last: f32, value: f32| dbfs(value).max(last - release).clamp(FLOOR, 0.);
        self.rms = fall(self.rms, levels.rms[ch]);
        self.peak = fall(self.peak, levels.sample_peak[ch]);
        self.held = fall(self.held, levels.held_sample_peak[ch]);
        self.full_scale = levels.held_sample_peak[ch] >= 1.;
    }
}

/// The level at which each output segment lights, in dBFS. Resolution
/// gathers toward full scale, where listening decisions are made.
const SEGMENTS: [f32; 32] = [
    -54., -48., -44., -40., -37., -34., -31., -29., -27., -25., -23., -21., -19., -18., -17., -16.,
    -15., -14., -13., -12., -11., -10., -9., -8., -7., -6., -5., -4., -3., -2., -1., -0.5,
];
const SEGMENT_HEIGHT: f32 = 3.;
const ROW_GAP: f32 = 2.;

fn lit(db: f32) -> usize {
    SEGMENTS.partition_point(|&threshold| threshold <= db)
}

pub(crate) struct LevelMeter {
    monitor: SignalMonitor,
    reader: Option<LevelReader>,
    epoch: u64,
    lanes: [Lane; 2],
    last: Instant,
    measured: Levels,
}

impl LevelMeter {
    pub fn new(monitor: SignalMonitor) -> Self {
        Self {
            monitor,
            reader: None,
            epoch: 0,
            lanes: Default::default(),
            last: Instant::now(),
            measured: Levels::default(),
        }
    }

    /// Stereo sample peaks in dBFS from the last observed measurement window.
    pub fn sample_peaks(&self) -> [f32; 2] {
        self.measured.sample_peak.map(dbfs)
    }

    /// What the display shows, at the precision it can show it. Movement
    /// below this precision never repaints.
    fn appearance(&self) -> [[i32; 4]; 2] {
        self.lanes.map(|lane| {
            [
                lit(lane.rms) as i32,
                lit(lane.peak) as i32,
                lit(lane.held) as i32,
                lane.full_scale as i32,
            ]
        })
    }

    pub fn sample(&mut self, active: bool, cx: &mut Context<Self>) {
        let before = self.appearance();
        let now = Instant::now();
        if active {
            let reader = self.reader.get_or_insert_with(|| self.monitor.subscribe());
            let epoch = reader.epoch();
            if self.epoch != epoch {
                self.lanes = Default::default();
                self.measured = Levels::default();
                self.epoch = epoch;
            }
            if let Some(levels) = reader.latest() {
                let release = (now - self.last).as_secs_f32() * RELEASE_DB_PER_SECOND;
                self.measured = levels;
                for (ch, lane) in self.lanes.iter_mut().enumerate() {
                    lane.update(levels, ch, release);
                }
            }
        } else {
            self.reader = None;
            self.measured = Levels::default();
            self.lanes = Default::default();
        }
        self.last = now;
        if self.appearance() != before {
            cx.notify();
        }
    }
}

/// One row of the output meter. The signal lights segments up to its RMS
/// level, a dimmer run continues to the sample peak, and the one-second
/// peak hold keeps a single segment lit above them.
fn paint_segments(bounds: Bounds<Pixels>, lane: Lane, m: Materials, w: &mut Window) {
    let (body, peak, held) = (lit(lane.rms), lit(lane.peak), lit(lane.held));
    let step = bounds.size.width / SEGMENTS.len() as f32;
    let width = step * 0.78;
    for (ix, &threshold) in SEGMENTS.iter().enumerate() {
        let tone = if threshold >= -1. {
            m.danger
        } else if threshold >= -6. {
            m.warning
        } else {
            m.accent
        };
        let color = if lane.full_scale && ix + 1 == SEGMENTS.len() {
            m.danger
        } else if ix < body {
            tone
        } else if ix < peak {
            tone.opacity(0.55)
        } else if ix + 1 == held && held > peak {
            tone.opacity(0.7)
        } else {
            // At rest the meter is a faint row of segments.
            m.text.opacity(0.1)
        };
        let origin = point(bounds.left() + step * ix as f32, bounds.top());
        w.paint_quad(
            fill(Bounds::new(origin, size(width, px(SEGMENT_HEIGHT))), color).corner_radii(px(1.)),
        );
    }
}

impl Render for LevelMeter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let levels = self.measured;
        let row = |ch: usize, name: &'static str| {
            let lane = self.lanes[ch];
            div()
                .id(name)
                .role(Role::Meter)
                .aria_label(name)
                .aria_value(format!(
                    "{:.1} dBFS sample peak, {:.1} dBFS RMS",
                    dbfs(levels.sample_peak[ch]),
                    dbfs(levels.rms[ch])
                ))
                .w_full()
                .h(px(SEGMENT_HEIGHT))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |b, _, w, _| paint_segments(b, lane, m, w),
                    )
                    .size_full(),
                )
        };
        v_flex()
            .id("output-levels")
            .role(Role::Group)
            .aria_label("Master output")
            .w_full()
            .gap(px(ROW_GAP))
            .child(row(0, "Master output left"))
            .child(row(1, "Master output right"))
    }
}
