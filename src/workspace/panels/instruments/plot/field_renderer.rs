//! The Stereo Field's presentation. At every display refresh the panel takes
//! the points heard by the frame's sample time from its feed, projects them
//! and deposits them on the GPU (see `stereo_field.hlsl`). Persistence is
//! exact in elapsed time at any refresh rate: each point's mass carries its
//! own heard time, so a late point lands with the weight it would have had.
use crate::instruments::stereo_field::{self as field, BANDS, Balance, Chunk, Feed, Settings};
use std::{sync::Arc, time::Instant};

/// The accumulation surface in device pixels: the plot plus a margin the
/// glow may reach.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Surface {
    pub width: u32,
    pub height: u32,
    /// The plot's origin: its center, or the center of the polar baseline.
    pub origin: (f32, f32),
    /// Full scale.
    pub radius: f32,
    /// Device pixels per logical pixel.
    pub scale: f32,
}

/// One deposited point, as the vertex shader reads it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Point {
    pub position: [f32; 2],
    /// Seconds after the mass epoch.
    pub time: f32,
    pub flags: u32,
}
/// The pen was up before this point: draw it as a dot.
pub(super) const START: u32 = 4;
/// Draw nothing on arrival at this point: it joins two bands' runs.
pub(super) const SKIP: u32 = 8;

/// Half-life of the correlation and balance readings. About the integration
/// of a conventional correlation meter.
const READING_HALF_LIFE: f64 = 0.3;
/// Half-life of the band levels that Matched levels equalizes.
const LEVEL_HALF_LIFE: f64 = 1.5;
/// The Matched levels target: a band's RMS pair at this share of full scale.
const MATCHED_RMS: f64 = 0.3;
/// The epoch moves forward once the fastest layer's weights reach 2^16.
const RENORMALIZE_HALF_LIVES: f32 = 16.;
/// Light is gone once its brightness has halved this many times.
const FADE_HALF_LIVES: f32 = 14.;
/// Occupancy spans five decades between a diffuse cloud and a parked beam;
/// brightness follows its square root so both stay legible.
pub(super) const COMPRESSION: f32 = 0.5;

/// Half-lives of the deposited mass in each layer, fast first. A setting
/// names how fast the light's brightness halves; brightness follows the
/// mass to the power [`COMPRESSION`], so the mass decays faster by that
/// factor.
pub(super) fn mass_half_lives(settings: Settings) -> (Option<f32>, f32) {
    let (fast, slow) = settings.half_lives();
    (fast.map(|h| h * COMPRESSION), slow * COMPRESSION)
}

/// Each band's share of the light. A beam's light is the time it spends at
/// each place, so a band that only leaks a trace of the signal would pile
/// a whole share of light at the origin. True levels give each band its
/// share of the signal's power instead; Matched levels shares equally.
fn shares(settings: Settings, bands: &[Balance; BANDS], split: bool) -> [f32; BANDS] {
    if !split || settings.color != field::Color::Bands {
        return [1., 0., 0.];
    }
    if settings.levels == field::Levels::Matched {
        return [1. / BANDS as f32; BANDS];
    }
    let total: f64 = bands.iter().map(Balance::level).sum();
    if total <= 0. {
        return [0.; BANDS];
    }
    bands.map(|b| (b.level() / total) as f32)
}

/// The live readings beneath the plot.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Readings {
    /// The whole signal, then each band when split.
    pub correlation: [Option<f64>; BANDS + 1],
    pub bands: usize,
    pub width: Option<f64>,
    pub balance_db: Option<f64>,
    pub fold_down_db: Option<f64>,
}
/// Between the parts of the readings line.
pub(super) const SEPARATOR: &str = "  \u{b7}  ";
impl Readings {
    /// The readings line: correlation, width, balance and the level change
    /// of a mono fold-down, each omitted while undefined.
    pub(super) fn text(&self) -> Option<gpui_kit::SharedString> {
        let signed = |v: f64, digits: usize| {
            // Values that round to zero read as zero, without a sign.
            let text = format!("{v:+.digits$}");
            if text[1..].bytes().all(|b| b == b'0' || b == b'.') {
                text[1..].to_owned()
            } else {
                text.replacen('-', "\u{2212}", 1)
            }
        };
        let mut parts = Vec::with_capacity(4);
        if let Some(c) = self.correlation[0] {
            parts.push(format!("Correlation {}", signed(c, 2)));
        }
        if let Some(width) = self.width {
            parts.push(format!("Width {:.0}%", width * 100.));
        }
        if let Some(db) = self.balance_db {
            parts.push(if db.abs() < 0.05 {
                "Balance centered".to_owned()
            } else {
                let side = if db > 0. { "L" } else { "R" };
                format!("Balance {side} {:.1} dB", db.abs())
            });
        }
        if let Some(db) = self.fold_down_db {
            parts.push(if db < -60. {
                "Mono cancels".to_owned()
            } else {
                format!("Mono {} dB", signed(db, 1).replacen('+', "", 1))
            });
        }
        (!parts.is_empty()).then(|| parts.join(SEPARATOR).into())
    }
}

pub(super) struct FieldRenderer {
    pub(super) settings: Settings,
    pub(super) feed: Option<Arc<Feed>>,
    surface: Option<Surface>,
    /// The mass epoch: each point's weight is relative to it.
    epoch: Option<Instant>,
    /// Pending in-place rescale of both layers, applied before deposits.
    rescale: Option<[f32; 2]>,
    clear: bool,
    playback: Option<u64>,
    continuity: Option<u64>,
    pens: [Option<Point>; BANDS],
    runs: [Vec<Point>; BANDS],
    uploaded: Vec<Point>,
    lit: Option<Instant>,
    /// Seconds between the points the feed delivers.
    spacing: f64,
    measured: Option<Instant>,
    balance: [Balance; BANDS + 1],
    levels: [Balance; BANDS],
    pub(super) readings: Readings,
    /// The meter's size in device pixels, when shown.
    meter: Option<(u32, u32)>,
    /// Device pixels per logical pixel of the window.
    ui_scale: f32,
    #[cfg(windows)]
    gpu: Option<d3d::Gpu>,
}

impl FieldRenderer {
    pub(super) fn new(settings: Settings) -> Self {
        Self {
            settings,
            feed: None,
            surface: None,
            epoch: None,
            rescale: None,
            clear: true,
            playback: None,
            continuity: None,
            pens: [None; BANDS],
            runs: Default::default(),
            uploaded: Vec::new(),
            lit: None,
            spacing: 1. / (48000. * field::FACTOR as f64),
            measured: None,
            balance: Default::default(),
            levels: Default::default(),
            readings: Readings::default(),
            meter: None,
            ui_scale: 1.,
            #[cfg(windows)]
            gpu: None,
        }
    }

    /// Forgets all light and readings, and releases the GPU resources.
    pub(super) fn release(&mut self) {
        self.reset();
        #[cfg(windows)]
        {
            self.gpu = None;
        }
    }

    fn reset(&mut self) {
        self.epoch = None;
        self.rescale = None;
        self.clear = true;
        self.pens = [None; BANDS];
        self.lit = None;
        self.measured = None;
        self.balance = Default::default();
        self.levels = Default::default();
        self.readings = Readings::default();
    }

    pub(super) fn configure(&mut self, settings: Settings) {
        if settings != self.settings {
            // Projection, persistence and color all change the meaning of
            // the light already deposited.
            self.settings = settings;
            self.reset();
        }
    }

    pub(super) fn set_surface(&mut self, surface: Surface) {
        if self.surface != Some(surface) {
            self.surface = Some(surface);
            self.clear = true;
            self.pens = [None; BANDS];
        }
    }

    /// Whether light remains or a feed may bring more.
    pub(super) fn active(&self, now: Instant) -> bool {
        self.feed.is_some()
            || self.lit.is_some_and(|lit| {
                now.saturating_duration_since(lit).as_secs_f32()
                    < FADE_HALF_LIVES * self.settings.half_lives().1
            })
    }

    /// Collects the points heard by `now` into one upload: each band's run
    /// starts with the band's previous point, so its first segment joins the
    /// last frame's.
    fn collect(&mut self, now: Instant) -> u64 {
        let Some(surface) = self.surface else {
            return 0;
        };
        let (fast, slow) = mass_half_lives(self.settings);
        let shortest = fast.unwrap_or(slow);
        let epoch = *self.epoch.get_or_insert(now);
        let age = seconds(now, epoch) as f32;
        if age > RENORMALIZE_HALF_LIVES * shortest {
            let factor = |h: Option<f32>| h.map_or(0., |h| (-age / h).exp2());
            let previous = self.rescale.unwrap_or([1., 1.]);
            let next = [factor(fast), factor(Some(slow))];
            self.rescale = Some([previous[0] * next[0], previous[1] * next[1]]);
            self.epoch = Some(now);
        }
        let epoch = self.epoch.unwrap_or(now);
        for (run, pen) in self.runs.iter_mut().zip(&self.pens) {
            run.clear();
            run.push(Point {
                flags: SKIP,
                ..pen.unwrap_or_default()
            });
        }
        let mut dropped = 0;
        if let Some(feed) = self.feed.clone() {
            dropped = feed.consume(now, |chunk, range, finished| {
                self.take(chunk, range, epoch, surface);
                if finished {
                    self.measure(chunk);
                }
            });
        }
        self.uploaded.clear();
        let bands = if self.settings.color == field::Color::Bands {
            BANDS
        } else {
            1
        };
        for run in &self.runs[..bands] {
            self.uploaded.extend_from_slice(run);
        }
        dropped
    }

    fn take(&mut self, chunk: &Chunk, range: std::ops::Range<usize>, epoch: Instant, s: Surface) {
        if self.playback != Some(chunk.epoch) {
            // Playback starts elsewhere: its earlier light no longer applies.
            if self.playback.is_some() {
                self.clear = true;
                self.balance = Default::default();
                self.levels = Default::default();
            }
            self.playback = Some(chunk.epoch);
            self.pens = [None; BANDS];
        }
        if self.continuity != Some(chunk.continuity) {
            self.continuity = Some(chunk.continuity);
            self.pens = [None; BANDS];
        }
        let start = signed_seconds(chunk.heard, epoch);
        self.spacing = chunk.spacing;
        let matched = self.settings.levels == field::Levels::Matched && chunk.bands > 1;
        for b in 0..chunk.bands {
            let gain = if matched {
                matched_gain(&self.levels[b])
            } else {
                1.
            };
            let run = &mut self.runs[b];
            let pen = &mut self.pens[b];
            for k in range.clone() {
                let mut pair = chunk.points[b][k];
                pair.left *= gain;
                pair.right *= gain;
                let Some((x, y)) = field::project(self.settings, pair) else {
                    *pen = None;
                    continue;
                };
                let point = Point {
                    position: [s.origin.0 + x * s.radius, s.origin.1 - y * s.radius],
                    time: (start + k as f64 * chunk.spacing) as f32,
                    flags: b as u32 | if pen.is_some() { 0 } else { START },
                };
                run.push(point);
                *pen = Some(point);
            }
        }
    }

    fn measure(&mut self, chunk: &Chunk) {
        let end = chunk.heard(chunk.len);
        let elapsed = self
            .measured
            .map_or(0., |at| end.saturating_duration_since(at).as_secs_f64());
        self.measured = Some(end);
        let decay = |h: f64| {
            if elapsed > 0. {
                (-elapsed / h).exp2()
            } else {
                1.
            }
        };
        let first = self.balance[0] == Balance::default();
        for (i, b) in self
            .balance
            .iter_mut()
            .enumerate()
            .take(chunk.bands.max(1) + 1)
        {
            b.add(
                &chunk.moments[i],
                if first { 0. } else { decay(READING_HALF_LIFE) },
            );
        }
        if chunk.bands > 1 {
            for (b, level) in self.levels.iter_mut().enumerate() {
                let fresh = *level == Balance::default();
                level.add(
                    &chunk.moments[b + 1],
                    if fresh { 0. } else { decay(LEVEL_HALF_LIFE) },
                );
            }
        }
        let whole = &self.balance[0];
        self.readings = Readings {
            correlation: std::array::from_fn(|i| {
                (i == 0 || chunk.bands > 1)
                    .then(|| self.balance[i].correlation())
                    .flatten()
            }),
            bands: chunk.bands,
            width: whole.width(),
            balance_db: whole.balance_db(),
            fold_down_db: whole.fold_down_db(),
        };
    }

    /// Draws the frame shown at `now`.
    #[cfg(windows)]
    pub(super) fn frame(&mut self, now: Instant, window: &mut gpui_kit::Window) -> Step {
        use std::sync::atomic::Ordering::Relaxed;
        let (Some(surface), Some(gpu)) = (self.surface, self.gpu.as_ref()) else {
            return Step::Paint;
        };
        if !gpu.fits(&surface, self.meter) {
            return Step::Paint;
        }
        let started = Instant::now();
        let dropped = self.collect(now);
        let deposited = self.uploaded.iter().filter(|p| p.flags & SKIP == 0).count();
        if deposited > 0 {
            self.lit = Some(now);
        }
        let epoch = self.epoch.unwrap_or(now);
        let half_lives = mass_half_lives(self.settings);
        let age = seconds(now, epoch) as f32;
        let scale = |h: f32| (-age / h).exp2();
        let active = self.active(now);
        let frame = d3d::Frame {
            surface,
            settings: self.settings,
            points: &self.uploaded,
            // The last frame of a fade clears, leaving no residue.
            clear: std::mem::take(&mut self.clear) || !active,
            rescale: self.rescale.take(),
            layers: [half_lives.0.map_or(0., scale), scale(half_lives.1)],
            half_lives,
            spacing: self.spacing,
            shares: shares(
                self.settings,
                &[self.balance[1], self.balance[2], self.balance[3]],
                self.readings.bands > 1,
            ),
            readings: self.readings,
            ui_scale: self.ui_scale,
            seed: (age * 61.7).fract() * 97.,
        };
        let gpu = self.gpu.as_mut().expect("checked above");
        let drawn = gpui_windows_gpu::with_d3d11(window, |window, device, context| {
            anyhow::ensure!(gpu.belongs_to(device), "Stereo Field device changed");
            gpu.draw(context, &frame)?;
            gpu.written(window)
        });
        if drawn.is_err() {
            self.release();
            return Step::Paint;
        }
        if let Some(d) = diagnostics::get() {
            d.field_frames.fetch_add(1, Relaxed);
            d.field_points.fetch_add(deposited as u64, Relaxed);
            d.field_dropped.fetch_add(dropped, Relaxed);
            d.texture_bytes
                .fetch_add((self.uploaded.len() * size_of::<Point>()) as u64, Relaxed);
            if let Some(oldest) = self
                .uploaded
                .iter()
                .filter(|p| p.flags & SKIP == 0)
                .map(|p| p.time)
                .reduce(f32::min)
            {
                d.field_lag_us
                    .fetch_max(((age - oldest).max(0.) * 1e6) as u64, Relaxed);
            }
            d.field_frame_us
                .fetch_max(started.elapsed().as_micros() as u64, Relaxed);
        }
        if active {
            Step::Continue
        } else {
            self.epoch = None;
            self.readings = Readings::default();
            Step::Stop
        }
    }

    /// Prepares the GPU surface at its current size and places it, and the
    /// meter, in the scene.
    #[cfg(windows)]
    pub(super) fn paint(
        &mut self,
        bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
        meter: Option<gpui_kit::Bounds<gpui_kit::Pixels>>,
        window: &mut gpui_kit::Window,
    ) {
        let Some(surface) = self.surface else {
            return;
        };
        let scale = window.scale_factor();
        self.ui_scale = scale;
        let device_size = |b: gpui_kit::Bounds<gpui_kit::Pixels>| {
            (
                (f32::from(b.size.width) * scale).round() as u32,
                (f32::from(b.size.height) * scale).round() as u32,
            )
        };
        self.meter = meter.map(device_size);
        let painted = gpui_windows_gpu::with_d3d11(window, |window, device, context| {
            if self.gpu.as_ref().is_none_or(|g| !g.belongs_to(device)) {
                self.gpu = Some(d3d::Gpu::new(device)?);
            }
            let gpu = self.gpu.as_mut().expect("created above");
            if !gpu.fits(&surface, self.meter) {
                gpu.prepare(context, &surface, self.meter)?;
                self.clear = true;
                self.pens = [None; BANDS];
            }
            gpu.paint(bounds, meter, window)
        });
        if painted.is_err() {
            self.release();
        }
    }
}

/// What a frame asks of its panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// Keep moving with the shared frame.
    Continue,
    /// The light is gone and no feed is attached.
    Stop,
    /// The surface must be placed in the scene first.
    Paint,
}

/// The gain Matched levels applies to a band, bounded to ±24 dB.
fn matched_gain(level: &Balance) -> f32 {
    let rms = level.level().sqrt();
    if rms <= 1e-6 {
        return 1.;
    }
    (MATCHED_RMS / rms).clamp(1. / 16., 16.) as f32
}

fn seconds(a: Instant, b: Instant) -> f64 {
    a.saturating_duration_since(b).as_secs_f64()
}
fn signed_seconds(a: Instant, b: Instant) -> f64 {
    seconds(a, b) - seconds(b, a)
}

#[cfg(windows)]
mod d3d;

#[cfg(test)]
mod tests;
