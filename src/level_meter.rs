//! Native level displays. The player samples them on its existing visible
//! transport updates (~25 Hz); they own no timer, audio buffers or playback
//! commands.
//!
//! Both presentations read the same tap on Kira's main track: after
//! Disqro's volume and mute, before the output clamp and anything Windows
//! does downstream. That makes them master output meters.
use crate::{
    levels::{Levels, dbfs},
    signal::{LevelReader, SignalMonitor},
    theme::{Materials, materials},
};
use gpui_kit::{
    component::{h_flex, tooltip::Tooltip, v_flex},
    prelude::*,
    *,
};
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
        self.peak = fall(self.peak, levels.peak[ch]);
        self.held = fall(self.held, levels.held[ch]);
        self.full_scale = levels.held[ch] >= 1.;
    }

    // About one display pixel on the compact meter. Retain full precision for
    // the next decay step and suppress repaints for sub-pixel movement.
    fn appearance(self) -> ([i32; 3], bool) {
        (
            [self.rms, self.peak, self.held].map(|v| (v * 2.).round() as i32),
            self.full_scale,
        )
    }
}

/// How a meter presents the same measurement.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Presentation {
    /// Continuous RMS bars with peak and hold markers and a dBFS scale, for
    /// listeners who want technical readings.
    Detailed(Axis),
    /// Two short rows of segments in the title bar: quiet at rest, lit by
    /// the signal while playing.
    Segments,
}

/// The level at which each output segment lights, in dBFS. Resolution
/// gathers toward full scale, where listening decisions are made.
const SEGMENTS: [f32; 16] = [
    -48., -42., -36., -31., -27., -23., -20., -17., -14., -12., -10., -8., -6., -4., -2., -0.5,
];
/// The first segment drawn in the warning color.
const HOT_SEGMENT: usize = 14;
const SEGMENT_WIDTH: f32 = 4.;
const SEGMENT_HEIGHT: f32 = 3.;
const SEGMENT_GAP: f32 = 2.;
const ROW_GAP: f32 = 3.;

/// How many segments `db` lights.
fn lit(db: f32) -> usize {
    SEGMENTS.iter().take_while(|&&at| db >= at).count()
}

/// The output meter's width, so the title bar can reserve it.
pub(crate) const SEGMENTS_WIDTH: f32 =
    SEGMENTS.len() as f32 * (SEGMENT_WIDTH + SEGMENT_GAP) - SEGMENT_GAP;

pub(crate) struct LevelMeter {
    monitor: SignalMonitor,
    reader: Option<LevelReader>,
    epoch: u64,
    lanes: [Lane; 2],
    last: Instant,
    presentation: Presentation,
    measured: Levels,
}

impl LevelMeter {
    pub fn new(monitor: SignalMonitor, presentation: Presentation) -> Self {
        Self {
            monitor,
            reader: None,
            epoch: 0,
            lanes: Default::default(),
            last: Instant::now(),
            presentation,
            measured: Levels::default(),
        }
    }

    /// What the display shows, at the precision it can show it. Movement
    /// below this precision never repaints.
    fn appearance(&self) -> [[i32; 4]; 2] {
        self.lanes.map(|lane| match self.presentation {
            Presentation::Detailed(_) => {
                let ([rms, peak, held], over) = lane.appearance();
                [rms, peak, held, over as i32]
            }
            Presentation::Segments => [
                lit(lane.rms) as i32,
                lit(lane.peak) as i32,
                lit(lane.held) as i32,
                lane.full_scale as i32,
            ],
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

fn paint_lane(bounds: Bounds<Pixels>, axis: Axis, lane: Lane, m: Materials, w: &mut Window) {
    let length = match axis {
        Axis::Horizontal => bounds.size.width,
        Axis::Vertical => bounds.size.height,
    };
    let offset = |db: f32| length * ((db - FLOOR) / -FLOOR);
    let mut segment = |start: Pixels, end: Pixels, color| {
        let bounds = match axis {
            Axis::Horizontal => Bounds::new(
                point(bounds.left() + start, bounds.top()),
                size(end - start, bounds.size.height),
            ),
            Axis::Vertical => Bounds::new(
                point(bounds.left(), bounds.bottom() - end),
                size(bounds.size.width, end - start),
            ),
        };
        w.paint_quad(fill(bounds, color));
    };
    segment(px(0.), length, m.control);
    if lane.rms > FLOOR {
        segment(px(0.), offset(lane.rms), m.accent);
    }
    for db in [-45., -30., -15., -6.] {
        let at = offset(db);
        segment(at, (at + px(1.)).min(length), m.raised);
    }
    for (db, color) in [(lane.held, m.text_muted), (lane.peak, m.text)] {
        if db > FLOOR {
            let end = offset(db).max(px(1.)).min(length);
            segment((end - px(1.5)).max(px(0.)), end, color);
        }
    }
    if lane.full_scale {
        segment((length - px(3.)).max(px(0.)), length, m.danger);
    }
}

/// One row of the output meter. The signal lights segments up to its RMS
/// level, a dimmer run continues to the sample peak, and the one-second
/// peak hold keeps a single segment lit above them.
fn paint_segments(bounds: Bounds<Pixels>, lane: Lane, m: Materials, w: &mut Window) {
    let (body, peak, held) = (lit(lane.rms), lit(lane.peak), lit(lane.held));
    let step = px(SEGMENT_WIDTH + SEGMENT_GAP);
    for ix in 0..SEGMENTS.len() {
        let tone = if ix >= HOT_SEGMENT {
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
            fill(
                Bounds::new(origin, size(px(SEGMENT_WIDTH), px(SEGMENT_HEIGHT))),
                color,
            )
            .corner_radii(px(1.)),
        );
    }
}

impl LevelMeter {
    /// The title bar's master output meter.
    fn render_segments(&self, m: Materials) -> Stateful<Div> {
        let levels = self.measured;
        let row = |ch: usize, name: &'static str| {
            let lane = self.lanes[ch];
            div()
                .id(name)
                .role(Role::Meter)
                .aria_label(name)
                .aria_value(format!(
                    "{:.1} dBFS sample peak, {:.1} dBFS RMS",
                    dbfs(levels.peak[ch]),
                    dbfs(levels.rms[ch])
                ))
                .w(px(SEGMENTS_WIDTH))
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
            .py(px(6.))
            .gap(px(ROW_GAP))
            .child(row(0, "Master output left"))
            .child(row(1, "Master output right"))
            .tooltip(move |w, cx| {
                let reading = |ch: usize| {
                    let peak = dbfs(levels.peak[ch]);
                    if peak.is_finite() {
                        format!("{peak:.1} dB")
                    } else {
                        "silent".into()
                    }
                };
                Tooltip::new(format!(
                    "Master output · sample peak\nL {}   R {}",
                    reading(0),
                    reading(1)
                ))
                .build(w, cx)
            })
    }
}

impl Render for LevelMeter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let axis = match self.presentation {
            Presentation::Segments => return self.render_segments(m).into_any_element(),
            Presentation::Detailed(axis) => axis,
        };
        let levels = self.measured;
        let lane = |ch: usize, name: &'static str, label: &'static str| {
            let state = self.lanes[ch];
            let bar = canvas(
                |_, _, _| (),
                move |b, _, w, _| paint_lane(b, axis, state, m, w),
            )
            .flex_1()
            .when(axis == Axis::Horizontal, |d| d.h(px(4.)))
            .when(axis == Axis::Vertical, |d| d.w(px(4.)));
            let text = div()
                .text_size(px(9.))
                .line_height(px(10.))
                .text_color(m.text_muted)
                .child(label);
            let row = match axis {
                Axis::Horizontal => h_flex()
                    .h(px(10.))
                    .items_center()
                    .gap(px(3.))
                    .child(text.w(px(8.)))
                    .child(bar),
                Axis::Vertical => v_flex()
                    .h_full()
                    .items_center()
                    .gap(px(3.))
                    .child(bar)
                    .child(text),
            };
            row.id(name)
                .role(Role::Meter)
                .aria_label(name)
                .aria_value(format!(
                    "{:.1} dBFS RMS, {:.1} dBFS sample peak",
                    dbfs(levels.rms[ch]),
                    dbfs(levels.peak[ch])
                ))
        };
        let meter = match axis {
            Axis::Horizontal => v_flex().w_full(),
            Axis::Vertical => h_flex().h_full(),
        };
        meter
            .id("stereo-levels")
            .child(lane(0, "Left level", "L"))
            .child(lane(1, "Right level", "R"))
            .when(axis == Axis::Horizontal, |meter| {
                meter.child(
                    h_flex()
                        .ml(px(11.))
                        .justify_between()
                        .text_size(px(8.5))
                        .line_height(px(10.))
                        .text_color(m.text_muted)
                        .child("−60")
                        .child("−30")
                        .child("0"),
                )
            })
            .tooltip(move |w, cx| {
                Tooltip::new(format!(
                "Master output · RMS / sample peak (dBFS) · 1 s peak hold\nL  {:.1} / {:.1}     R  {:.1} / {:.1}",
                dbfs(levels.rms[0]), dbfs(levels.peak[0]), dbfs(levels.rms[1]), dbfs(levels.peak[1])
            )).build(w, cx)
            })
            .into_any_element()
    }
}
