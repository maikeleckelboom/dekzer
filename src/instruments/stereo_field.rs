//! The stereo field: its settings, the worker's band split and band-limited
//! reconstruction, the bounded feed to each presented panel, and the
//! projections and measures that panel draws from the feed.
//!
//! The worker never rasterizes. It forwards paired samples stamped with the
//! time they are heard, on the clock the playhead uses. Each panel deposits
//! them into its own accumulation at its display refresh, so persistence
//! follows elapsed time rather than a publication rate.
use crate::instruments::spectrum::{choices, lenient};
use audio_core::capture::BLOCK;
use media_core::StereoFrame;
use serde::{Deserialize, Serialize};
use std::{
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

choices!(Axes {
    #[default] MidSide => "Goniometer · mid / side",
    XY => "Lissajous · left / right",
    Polar => "Polar level · folded"
});
choices!(Ink { #[default] Trace => "Trace", Density => "Points" });
choices!(Color { Phosphor => "Phosphor", #[default] Bands => "Frequency bands" });
choices!(Levels { #[default] True => "True level", Matched => "Matched · enhanced" });
choices!(Persistence {
    Fast => "40 ms",
    Short => "80 ms",
    Normal => "240 ms",
    Long => "720 ms",
    #[default] Layered => "Layered · 30 ms and 300 ms"
});
choices!(Gain { #[default] Unity => "1×", Double => "2×", Quad => "4×", Eight => "8×" });
choices!(Range { Db36 => "36 dB", #[default] Db48 => "48 dB", Db60 => "60 dB" });
choices!(Glow { Precise => "Precise", #[default] Soft => "Soft", Luminous => "Luminous" });
choices!(FrameRate { Hz60 => "60 Hz", #[default] Hz120 => "120 Hz", Display => "Display rate" });

/// One Stereo Field's configuration. Only [`Signal`] reaches the worker:
/// panels that differ in anything else share one analysis.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub axes: Axes,
    pub ink: Ink,
    pub color: Color,
    pub levels: Levels,
    pub persistence: Persistence,
    pub gain: Gain,
    pub range: Range,
    pub glow: Glow,
    pub frame_rate: FrameRate,
    /// The correlation meter and the readings beneath the plot.
    #[serde(deserialize_with = "lenient")]
    pub measures: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            axes: Axes::default(),
            ink: Ink::default(),
            color: Color::default(),
            levels: Levels::default(),
            persistence: Persistence::default(),
            gain: Gain::default(),
            range: Range::default(),
            glow: Glow::default(),
            frame_rate: FrameRate::default(),
            measures: true,
        }
    }
}
impl Settings {
    pub fn signal(self) -> Signal {
        Signal {
            bands: self.color == Color::Bands,
            reconstruct: self.drawing() == Ink::Trace,
        }
    }
    /// Polar level always plots points: a straight segment between two
    /// samples has no meaning on a logarithmic radius.
    pub fn drawing(self) -> Ink {
        if self.axes == Axes::Polar {
            Ink::Density
        } else {
            self.ink
        }
    }
    /// The persistence half-lives of the fast and slow layers, in seconds.
    /// A single persistence draws only the slow layer.
    pub fn half_lives(self) -> (Option<f32>, f32) {
        match self.persistence {
            Persistence::Fast => (None, 0.04),
            Persistence::Short => (None, 0.08),
            Persistence::Normal => (None, 0.24),
            Persistence::Long => (None, 0.72),
            Persistence::Layered => (Some(0.03), 0.3),
        }
    }
    pub fn gain(self) -> f32 {
        match self.gain {
            Gain::Unity => 1.,
            Gain::Double => 2.,
            Gain::Quad => 4.,
            Gain::Eight => 8.,
        }
    }
    /// Seconds between drawn frames, or `None` to draw every display frame.
    /// Persistence runs in elapsed time, so the rate changes smoothness and
    /// cost, never how long light lasts.
    pub fn frame_interval(self) -> Option<f32> {
        match self.frame_rate {
            FrameRate::Hz60 => Some(1. / 60.),
            FrameRate::Hz120 => Some(1. / 120.),
            FrameRate::Display => None,
        }
    }
    pub fn range_db(self) -> f32 {
        match self.range {
            Range::Db36 => 36.,
            Range::Db48 => 48.,
            Range::Db60 => 60.,
        }
    }
}

/// What the worker computes for a field.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Signal {
    /// Split into the spectral waveform's three bands.
    pub bands: bool,
    /// Reconstruct the band-limited trajectory between samples.
    pub reconstruct: bool,
}

/// Band edges shared with the spectral waveform: low below 200 Hz, mid to
/// 2.5 kHz, high above. The same filters run on both channels, so each band
/// keeps its own inter-channel amplitude and phase relationship.
pub const CROSSOVERS: [f64; 2] = [200., 2500.];
pub const BANDS: usize = 3;
/// Reconstruction factor of Trace. At 4× the drawn path stays within one
/// beam width of the band-limited trajectory on dense masters; see
/// docs/engineering/stereo-field.md.
pub const FACTOR: usize = 4;
pub const POINTS: usize = BLOCK * FACTOR;
const TAPS: usize = 8;

/// A second-order section run on both channels with shared coefficients.
#[derive(Clone, Copy, Default)]
struct Section {
    b: [f64; 3],
    a: [f64; 2],
    state: [[f64; 2]; 2],
}
impl Section {
    fn butterworth(rate: u32, hz: f64, high: bool) -> Self {
        let w = std::f64::consts::TAU * hz / f64::from(rate);
        let (sin, cos) = w.sin_cos();
        let alpha = sin * std::f64::consts::FRAC_1_SQRT_2;
        let a0 = 1. + alpha;
        let b = if high {
            [(1. + cos) / 2., -(1. + cos), (1. + cos) / 2.]
        } else {
            [(1. - cos) / 2., 1. - cos, (1. - cos) / 2.]
        };
        Self {
            b: b.map(|v| v / a0),
            a: [-2. * cos / a0, (1. - alpha) / a0],
            state: [[0.; 2]; 2],
        }
    }
    fn run(&mut self, x: [f64; 2]) -> [f64; 2] {
        std::array::from_fn(|c| {
            let s = &mut self.state[c];
            let y = self.b[0] * x[c] + s[0];
            s[0] = self.b[1] * x[c] - self.a[0] * y + s[1];
            s[1] = self.b[2] * x[c] - self.a[1] * y;
            y
        })
    }
}
/// Fourth-order Linkwitz–Riley: two equal Butterworth sections.
#[derive(Clone, Copy, Default)]
struct Crossover([Section; 2]);
impl Crossover {
    fn new(rate: u32, hz: f64, high: bool) -> Self {
        let s = Section::butterworth(rate, hz, high);
        Self([s, s])
    }
    fn run(&mut self, x: [f64; 2]) -> [f64; 2] {
        let [first, second] = &mut self.0;
        second.run(first.run(x))
    }
}
#[derive(Clone, Copy, Default)]
struct Split {
    low: Crossover,
    rest: Crossover,
    mid: Crossover,
    high: Crossover,
}
impl Split {
    fn new(rate: u32) -> Self {
        let [a, b] = CROSSOVERS;
        Self {
            low: Crossover::new(rate, a, false),
            rest: Crossover::new(rate, a, true),
            mid: Crossover::new(rate, b, false),
            high: Crossover::new(rate, b, true),
        }
    }
    fn run(&mut self, x: [f64; 2]) -> [[f64; 2]; BANDS] {
        let rest = self.rest.run(x);
        [self.low.run(x), self.mid.run(rest), self.high.run(rest)]
    }
}

/// Kaiser-windowed sinc weights for positions `p / FACTOR` past a sample,
/// over the eight neighbors from three before to four after. Position zero
/// reproduces the sample itself.
fn weights() -> &'static [[f32; TAPS]; FACTOR] {
    static WEIGHTS: LazyLock<[[f32; TAPS]; FACTOR]> = LazyLock::new(|| {
        fn bessel(x: f64) -> f64 {
            let (mut sum, mut term) = (1., 1.);
            for k in 1..32 {
                term *= (x / (2. * k as f64)).powi(2);
                sum += term;
            }
            sum
        }
        let beta = 8.;
        std::array::from_fn(|p| {
            let f = p as f64 / FACTOR as f64;
            let raw: [f64; TAPS] = std::array::from_fn(|j| {
                let t = j as f64 - 3. - f;
                // Exact at the samples themselves, where sin(πt) rounds.
                let sinc = if t == 0. {
                    1.
                } else if t.fract() == 0. {
                    0.
                } else {
                    (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t)
                };
                let edge = (1. - (t / 4.).powi(2)).max(0.);
                sinc * bessel(beta * edge.sqrt()) / bessel(beta)
            });
            let sum: f64 = raw.iter().sum();
            raw.map(|w| (w / sum) as f32)
        })
    });
    &WEIGHTS
}

/// Sums of products of one band's samples since the previous chunk.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Moments {
    pub ll: f64,
    pub rr: f64,
    pub lr: f64,
    pub frames: u32,
}
impl Moments {
    fn add(&mut self, [l, r]: [f64; 2]) {
        self.ll += l * l;
        self.rr += r * r;
        self.lr += l * r;
        self.frames += 1;
    }
}

/// Up to one capture block of points for each band, in time order.
#[derive(Clone)]
pub struct Chunk {
    /// When the first point is heard.
    pub heard: Instant,
    /// Seconds between consecutive points.
    pub spacing: f64,
    /// Changes when playback starts elsewhere: a seek, a new source or a
    /// different output.
    pub epoch: u64,
    /// Changes at every gap in the captured signal.
    pub continuity: u64,
    pub len: usize,
    pub bands: usize,
    /// Left and right per point. Non-finite pairs lift the pen: digital
    /// silence, and positions the reconstruction cannot support yet.
    pub points: [[StereoFrame; POINTS]; BANDS],
    /// The whole signal first, then each band when split.
    pub moments: [Moments; BANDS + 1],
}
impl Default for Chunk {
    fn default() -> Self {
        Self {
            heard: Instant::now(),
            spacing: 0.,
            epoch: 0,
            continuity: 0,
            len: 0,
            bands: 1,
            points: [[StereoFrame::ZERO; POINTS]; BANDS],
            moments: [Moments::default(); BANDS + 1],
        }
    }
}
impl Chunk {
    pub fn heard(&self, point: usize) -> Instant {
        self.heard + Duration::from_secs_f64(self.spacing * point as f64)
    }
}
pub const PEN_UP: StereoFrame = StereoFrame::new(f32::NAN, f32::NAN);

/// The worker's analysis for one [`Signal`]: continuous filter and
/// reconstruction state across capture blocks.
pub struct Analysis {
    signal: Signal,
    rate: u32,
    split: Split,
    /// The last eight input frames of every band, oldest first, with
    /// whether each one was digital silence.
    history: [[StereoFrame; TAPS]; BANDS],
    silent: [bool; TAPS],
    primed: usize,
    continuity: u64,
    chunk: Box<Chunk>,
}
impl Analysis {
    pub fn new(signal: Signal) -> Self {
        Self {
            signal,
            rate: 0,
            split: Split::default(),
            history: [[StereoFrame::ZERO; TAPS]; BANDS],
            silent: [true; TAPS],
            primed: 0,
            continuity: u64::MAX,
            chunk: Box::default(),
        }
    }
    /// Analyzes one capture block heard from `heard`. A changed continuity
    /// restarts the filters, so no state crosses a gap.
    pub fn process(
        &mut self,
        frames: &[StereoFrame],
        heard: Instant,
        rate: u32,
        epoch: u64,
        continuity: u64,
    ) -> &Chunk {
        if continuity != self.continuity || rate != self.rate {
            self.continuity = continuity;
            self.rate = rate;
            self.split = Split::new(rate);
            self.primed = 0;
        }
        let bands = if self.signal.bands { BANDS } else { 1 };
        let factor = if self.signal.reconstruct { FACTOR } else { 1 };
        let c = &mut *self.chunk;
        c.epoch = epoch;
        c.continuity = continuity;
        c.bands = bands;
        c.spacing = 1. / (f64::from(rate) * factor as f64);
        // Reconstruction emits the interval after the sample four frames back.
        let delay = if factor > 1 { TAPS / 2 } else { 0 };
        c.heard = heard
            .checked_sub(Duration::from_secs_f64(delay as f64 / f64::from(rate)))
            .unwrap_or(heard);
        c.moments = [Moments::default(); BANDS + 1];
        c.len = frames.len() * factor;
        let w = weights();
        for (i, f) in frames.iter().enumerate() {
            let x = [f64::from(f.left), f64::from(f.right)];
            c.moments[0].add(x);
            let split = if bands > 1 {
                let split = self.split.run(x);
                for (m, band) in c.moments[1..].iter_mut().zip(split) {
                    m.add(band);
                }
                split
            } else {
                [x; BANDS]
            };
            self.silent.rotate_left(1);
            self.silent[TAPS - 1] = *f == StereoFrame::ZERO;
            self.primed = (self.primed + 1).min(TAPS);
            for (b, history) in self.history.iter_mut().enumerate().take(bands) {
                history.rotate_left(1);
                history[TAPS - 1] = StereoFrame::new(split[b][0] as f32, split[b][1] as f32);
                let out = &mut c.points[b][i * factor..(i + 1) * factor];
                if factor == 1 {
                    out[0] = if self.silent[TAPS - 1] {
                        PEN_UP
                    } else {
                        history[TAPS - 1]
                    };
                    continue;
                }
                // The interval starts at the fourth frame of the window.
                if self.primed < TAPS || self.silent[3] {
                    out.fill(PEN_UP);
                    continue;
                }
                for (p, point) in out.iter_mut().enumerate() {
                    let (mut l, mut r) = (0., 0.);
                    for (weight, frame) in w[p].iter().zip(history.iter()) {
                        l += weight * frame.left;
                        r += weight * frame.right;
                    }
                    *point = StereoFrame::new(l, r);
                }
            }
        }
        if bands == 1 {
            c.moments[1] = c.moments[0];
        }
        &self.chunk
    }
}

/// The bounded queue from the worker to one panel. Neither side waits on
/// the other for longer than a copy: the worker overwrites the oldest chunk
/// when the panel falls behind, and the panel consumes only points that are
/// due.
pub struct Feed {
    ring: Mutex<Ring>,
}
struct Ring {
    chunks: Vec<Box<Chunk>>,
    head: usize,
    len: usize,
    /// Points of the head chunk already consumed.
    cursor: usize,
    dropped: u64,
}
pub const FEED_CHUNKS: usize = 48;
impl Default for Feed {
    fn default() -> Self {
        Self {
            ring: Mutex::new(Ring {
                chunks: (0..FEED_CHUNKS).map(|_| Box::default()).collect(),
                head: 0,
                len: 0,
                cursor: 0,
                dropped: 0,
            }),
        }
    }
}
impl Feed {
    pub fn push(&self, chunk: &Chunk) {
        let mut guard = self.ring.lock().unwrap();
        let ring = &mut *guard;
        if ring.len == FEED_CHUNKS {
            ring.head = (ring.head + 1) % FEED_CHUNKS;
            ring.len -= 1;
            ring.cursor = 0;
            ring.dropped += 1;
        }
        let slot = (ring.head + ring.len) % FEED_CHUNKS;
        Chunk::clone_from(&mut ring.chunks[slot], chunk);
        ring.len += 1;
    }
    /// Visits the points heard by `until`, in order. The flag marks a
    /// chunk's last visit, once all its points are consumed. Returns how many
    /// chunks were overwritten since the previous call.
    pub fn consume(
        &self,
        until: Instant,
        mut visit: impl FnMut(&Chunk, std::ops::Range<usize>, bool),
    ) -> u64 {
        let mut guard = self.ring.lock().unwrap();
        let ring = &mut *guard;
        while ring.len > 0 {
            let chunk = &ring.chunks[ring.head];
            let due = if chunk.spacing > 0. && until >= chunk.heard {
                ((until - chunk.heard).as_secs_f64() / chunk.spacing).floor() as usize + 1
            } else {
                0
            };
            let end = due.min(chunk.len);
            let finished = end == chunk.len;
            if end > ring.cursor || finished {
                visit(chunk, ring.cursor..end.max(ring.cursor), finished);
            }
            if !finished {
                ring.cursor = ring.cursor.max(end);
                break;
            }
            ring.head = (ring.head + 1) % FEED_CHUNKS;
            ring.len -= 1;
            ring.cursor = 0;
        }
        std::mem::take(&mut ring.dropped)
    }
}

/// Where a pair lands, in plot units. Goniometer and Lissajous fill the unit
/// square around the origin with full scale on its edge. Polar fills the
/// upper half of the unit disc. `None` lifts the pen: silence, off-scale or
/// below the polar floor.
pub fn project(s: Settings, f: StereoFrame) -> Option<(f32, f32)> {
    let (l, r) = (f.left, f.right);
    let (x, y) = match s.axes {
        // Left leans up and left, right up and right; polarity-inverted
        // pairs lie on the horizontal.
        Axes::MidSide => ((r - l) * 0.5 * s.gain(), (l + r) * 0.5 * s.gain()),
        // The goniometer, unrotated: right across, left up.
        Axes::XY => (r * s.gain(), l * s.gain()),
        Axes::Polar => return polar(f, s.range_db()),
    };
    (x.abs() <= 1. && y.abs() <= 1.).then_some((x, y))
}

/// Folded polar level. The angle is the direction of the pair in the
/// goniometer plane, folded so a pair and its polarity inverse coincide:
/// 0° is mid (L = R), ±45° one channel alone, ±90° antiphase (L = −R). The
/// radius is the pair's level `√(M² + S²)` in decibels, from the floor at
/// the center to full-scale mono on the rim, so one channel alone at full
/// scale sits at −3 dB. Angle describes the channel relationship of each
/// sample, not a perceived position.
pub fn polar(f: StereoFrame, range: f32) -> Option<(f32, f32)> {
    let (mut x, mut y) = ((f.right - f.left) * 0.5, (f.left + f.right) * 0.5);
    if y < 0. || (y == 0. && x < 0.) {
        (x, y) = (-x, -y);
    }
    let level = (x * x + y * y).sqrt();
    if !level.is_finite() || level == 0. {
        return None;
    }
    let radius = (20. * level.log10() + range) / range;
    if !(0. ..=1.05).contains(&radius) {
        return None;
    }
    Some((radius * x / level, radius * y / level))
}

/// Exponentially weighted moments of the recent signal, and the measures
/// derived from them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Balance {
    pub ll: f64,
    pub rr: f64,
    pub lr: f64,
}
/// Below about −60 dBFS RMS a correlation is not shown.
const QUIET: f64 = 1e-6;
impl Balance {
    /// Decays by `decay` and adds the moments of one chunk.
    pub fn add(&mut self, m: &Moments, decay: f64) {
        let n = f64::from(m.frames.max(1));
        let keep = decay;
        let take = 1. - decay;
        self.ll = self.ll * keep + take * m.ll / n;
        self.rr = self.rr * keep + take * m.rr / n;
        self.lr = self.lr * keep + take * m.lr / n;
    }
    /// Signed correlation, −1 to +1: E[LR] / √(E[L²] E[R²]). Undefined in
    /// near silence and when one channel is silent.
    pub fn correlation(&self) -> Option<f64> {
        (self.ll > QUIET && self.rr > QUIET)
            .then(|| (self.lr / (self.ll * self.rr).sqrt()).clamp(-1., 1.))
    }
    /// Side energy as a share of mid plus side, 0 for mono, 1 for antiphase.
    pub fn width(&self) -> Option<f64> {
        let mid = (self.ll + self.rr + 2. * self.lr) / 4.;
        let side = (self.ll + self.rr - 2. * self.lr) / 4.;
        (mid + side > QUIET).then(|| side / (mid + side))
    }
    /// Left over right level in decibels.
    pub fn balance_db(&self) -> Option<f64> {
        (self.ll > QUIET && self.rr > QUIET).then(|| 10. * (self.ll / self.rr).log10())
    }
    /// Level change when the channels are summed to mono, `(L + R) / 2`,
    /// relative to their average power: 0 dB for mono, −3 dB for
    /// uncorrelated, −∞ for antiphase.
    pub fn fold_down_db(&self) -> Option<f64> {
        let mean = (self.ll + self.rr) / 2.;
        let mid = (self.ll + self.rr + 2. * self.lr) / 4.;
        (mean > QUIET).then(|| 10. * (mid.max(1e-30) / mean).log10())
    }
    pub fn level(&self) -> f64 {
        (self.ll + self.rr) / 2.
    }
}

#[cfg(test)]
mod tests;
