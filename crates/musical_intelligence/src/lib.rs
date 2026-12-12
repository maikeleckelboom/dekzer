//! Offline music analysis for a host-supplied, presentation-aligned PCM stream.
//!
//! Feed [Analyzer] one physical recording in order. Query [Recording::interval]
//! for a chapter or the entire recording. Never run this on a real-time thread.
//! All intervals are half-open in source frames. A [Timeline] is immutable and
//! section-local, with no interpolation across an unsupported gap.
mod authored;
pub use authored::{Corrections, Edit};
mod harmony;
mod network;
mod rhythm;
mod timeline;

use anyhow::{Result, ensure};
pub use harmony::{Harmony, Key, Mode};
use network::{RATE, Student};
pub use rhythm::Detection;
use serde::{Deserialize, Serialize};
use std::{ops::Range, sync::OnceLock};
pub use timeline::{Bar, Frame, Meter, Position, Section, Shape, Timeline};

/// Bump when changing signal interpretation, model or estimator.
pub const REVISION: &str = "student4-5c8efab9-t24c8-peak8192-ks2-grid4";
/// Includes the embedded image, expanded weights and allocation overhead. Shared across jobs.
pub const MODEL_BYTES: usize = 5 * 1024 * 1024;
/// Attribution shipped with the embedded model and adapted inference implementation.
pub const NOTICES: &str = concat!(
    include_str!("../models/LICENSE-MIT"),
    "\n",
    include_str!("../models/NOTICE")
);
const TILE: usize = 24;
const CONTEXT: usize = 8;

/// Supported sample rates keep resampler dimensions bounded.
pub fn supports(rate: u32) -> bool {
    matches!(
        rate,
        8000 | 11025
            | 12000
            | 16000
            | 22050
            | 24000
            | 32000
            | 44100
            | 48000
            | 88200
            | 96000
            | 176400
            | 192000
    )
}

/// Bounded PCM buffer and compact evidence. At most 40 seconds of native PCM,
/// plus per-event and feature summaries. Analysis is capped at six hours.
pub struct Analyzer {
    rate: u32,
    buffer: Vec<f32>,
    origin: u64,
    next: u64,
    rhythm: rhythm::Evidence,
    pitch: Vec<harmony::Evidence>,
}

impl Analyzer {
    pub fn new(rate: u32) -> Result<Self> {
        ensure!(supports(rate), "Unsupported sample rate {rate}");
        Ok(Self {
            rate,
            buffer: vec![],
            origin: 0,
            next: 0,
            rhythm: Default::default(),
            pitch: vec![],
        })
    }
    /// Push finite mono samples. Supply nominal full scale ±1 with headroom for downmix.
    /// After cancellation or another error discard this analyzer.
    pub fn push(&mut self, pcm: &[f32], alive: &dyn Fn() -> bool) -> Result<()> {
        self.feed(pcm.iter().copied(), alive)
    }
    /// Equal-power stereo sum. Hosts map other layouts to stereo before calling.
    pub fn push_stereo(&mut self, pcm: &[[f32; 2]], alive: &dyn Fn() -> bool) -> Result<()> {
        self.feed(
            pcm.iter()
                .map(|[l, r]| (l + r) * std::f32::consts::FRAC_1_SQRT_2),
            alive,
        )
    }
    fn feed(&mut self, pcm: impl Iterator<Item = f32>, alive: &dyn Fn() -> bool) -> Result<()> {
        ensure!(alive(), "Analysis canceled");
        let rate = self.rate as usize;
        for (i, x) in pcm.enumerate() {
            if i > 0 && i % 16384 == 0 {
                ensure!(alive(), "Analysis canceled");
            }
            ensure!(x.is_finite() && x.abs() <= 32., "Invalid PCM sample");
            self.buffer.push(x);
            if self.buffer.len() == (self.next - self.origin) as usize + (TILE + CONTEXT) * rate {
                self.tile(alive)?;
                let keep = self.next - (CONTEXT * rate) as u64;
                self.buffer.drain(..(keep - self.origin) as usize);
                self.origin = keep;
                ensure!(
                    self.next <= 6 * 3600 * u64::from(self.rate),
                    "Recording exceeds six hours"
                );
            }
        }
        Ok(())
    }
    fn tile(&mut self, alive: &dyn Fn() -> bool) -> Result<()> {
        ensure!(alive(), "Analysis canceled");
        static MODEL: OnceLock<Result<Student, String>> = OnceLock::new();
        let model = MODEL
            .get_or_init(|| Student::embedded().map_err(|e| e.to_string()))
            .as_ref()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let pcm = network::resample(&self.buffer, self.rate)?;
        let offset = ((self.next - self.origin) / u64::from(self.rate)) as usize;
        let start = (offset * RATE as usize).min(pcm.len());
        let end = (start + TILE * RATE as usize).min(pcm.len());
        self.rhythm.collect(&pcm[start..end]);
        harmony::collect(&pcm, start, end, self.origin, self.rate, &mut self.pitch);
        ensure!(alive(), "Analysis canceled");
        let mel = network::log_mel(&pcm);
        let (beats, down) = model.run(&mel, alive)?;
        let from = (offset * 50).min(beats.len());
        let to = (from + TILE * 50).min(beats.len());
        self.rhythm.beats.extend_from_slice(&beats[from..to]);
        self.rhythm.down.extend_from_slice(&down[from..to]);
        self.next += (TILE as u64) * u64::from(self.rate);
        Ok(())
    }
    /// Flush the last partial tile, without extrapolating past the final frame.
    pub fn finish(mut self, alive: &dyn Fn() -> bool) -> Result<Recording> {
        let frames = self.origin + self.buffer.len() as u64;
        ensure!(
            frames > 0 && frames <= 6 * 3600 * u64::from(self.rate),
            "Invalid recording duration"
        );
        while self.next < frames {
            self.tile(alive)?;
        }
        ensure!(alive(), "Analysis canceled");
        let (timeline, detections) =
            rhythm::interpret(&self.rhythm, &self.pitch, self.rate, frames, alive)?;
        timeline.validate(Frame(0)..Frame(frames))?;
        Ok(Recording {
            frames,
            timeline,
            detections,
            pitch: self.pitch,
        })
    }
}

/// Source context. Time and bar phase are shared across all its intervals.
pub struct Recording {
    frames: u64,
    timeline: Timeline,
    detections: Vec<Detection>,
    pitch: Vec<harmony::Evidence>,
}

/// Immutable machine evidence. Validate after deserialization. The timeline
/// includes up to one bracketing anchor on each side of the requested interval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Analysis {
    pub range: Range<Frame>,
    pub timeline: Timeline,
    pub detections: Vec<Detection>,
    pub harmony: Harmony,
    pub tuning_cents: Option<i8>,
}

impl Recording {
    pub fn frames(&self) -> u64 {
        self.frames
    }
    pub fn interval(&self, range: Range<Frame>) -> Result<Analysis> {
        ensure!(
            range.start < range.end && range.end.0 <= self.frames,
            "Invalid musical interval"
        );
        let first = self.detections.partition_point(|p| p.frame < range.start);
        let last = self.detections.partition_point(|p| p.frame < range.end);
        let (harmony, tuning_cents) = harmony::estimate(&self.pitch, &range);
        let timeline = self.timeline.clip(&range);
        Ok(Analysis {
            range,
            timeline,
            detections: self.detections[first..last].to_vec(),
            harmony,
            tuning_cents,
        })
    }
}
/// Pulse rate used by the timeline and a competing octave supported by
/// sustained intervals in the same chapter. Neither is a calibrated probability.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PulseRates {
    pub bpm: f64,
    pub alternative: Option<f64>,
}

impl Analysis {
    pub fn pulse_rates(&self) -> Option<PulseRates> {
        let bpm = self.tempo()?;
        let alternative = self.timeline.other_pulse(bpm, &self.range);
        Some(PulseRates { bpm, alternative })
    }

    pub fn validate(&self, rate: u32, frames: u64, range: Range<Frame>) -> Result<()> {
        ensure!(
            self.range == range
                && range.end.0 <= frames
                && range.start < range.end
                && self.timeline.rate == rate
                && supports(rate),
            "Wrong musical interval"
        );
        self.timeline.validate(Frame(0)..Frame(frames))?;
        for s in self.timeline.sections() {
            let b = s.beats();
            ensure!(
                s.edit_range.is_none() && b[1] >= range.start && b[b.len() - 2] < range.end,
                "Invalid musical context"
            );
        }
        ensure!(
            self.harmony.valid() && self.tuning_cents.is_none_or(|v| (-50..=50).contains(&v)),
            "Invalid harmony"
        );
        ensure!(
            self.detections
                .iter()
                .all(|d| range.contains(&d.frame) && d.strength <= 1000 && d.downbeat <= 1000)
                && self.detections.windows(2).all(|p| p[0].frame < p[1].frame),
            "Invalid detected events"
        );
        Ok(())
    }
    /// Fraction of chapter frames bracketed by automatic beat anchors.
    /// This describes coverage, not the probability of correct alignment.
    pub fn coverage(&self) -> f64 {
        let covered: u64 = self
            .timeline
            .sections()
            .iter()
            .map(|s| {
                let b = s.beats();
                let start = b[0].max(self.range.start);
                let end = b[b.len() - 1].min(self.range.end);
                end.0.saturating_sub(start.0)
            })
            .sum();
        covered as f64 / (self.range.end.0 - self.range.start.0) as f64
    }
    /// Median observed period over supported intervals. No folding into a preferred BPM band.
    pub fn tempo(&self) -> Option<f64> {
        self.timeline.tempo()
    }
}

impl Timeline {
    /// Count time, not events, so the faster interpretation doesn't get two
    /// votes for the same duration. Ignore isolated missing or extra pulses.
    fn other_pulse(&self, bpm: f64, range: &Range<Frame>) -> Option<f64> {
        let support = |rate: f64| {
            let mut duration = 0;
            let mut count = 0;
            let period = 60. * self.rate as f64 / rate;
            for s in &self.sections {
                let mut run = 0;
                let mut span = 0;
                for pair in s.frames.windows(2) {
                    let dt = pair[1].0 - pair[0].0;
                    if (dt as f64 / period - 1.).abs() > 0.1
                        || !range.contains(&pair[0])
                        || !range.contains(&pair[1])
                    {
                        run = 0;
                        span = 0;
                        continue;
                    }
                    run += 1;
                    span += dt;
                    if run == 3 {
                        duration += span;
                        count += 3;
                    } else if run > 3 {
                        duration += dt;
                        count += 1;
                    }
                }
            }
            if count >= 8 && duration * 5 >= range.end.0 - range.start.0 {
                duration
            } else {
                0
            }
        };
        let slow = support(bpm * 0.5);
        let fast = support(bpm * 2.);
        (slow != fast).then_some(if slow > fast { bpm * 0.5 } else { bpm * 2. })
    }

    /// Take the median over short spans. A single quantized interval at
    /// 50 Hz can move an estimate by almost ten BPM in fast music.
    pub fn tempo(&self) -> Option<f64> {
        if self.sections.iter().all(|s| s.frames.len() < 4) {
            return None;
        }
        self.median_tempo()
    }

    fn median_tempo(&self) -> Option<f64> {
        let mut gaps: Vec<_> = self
            .sections
            .iter()
            .flat_map(|s| {
                let n = (s.frames.len() - 1).min(8);
                s.frames
                    .windows(n + 1)
                    .map(move |p| (p[n].0 - p[0].0) as f64 / n as f64)
            })
            .collect();
        if gaps.is_empty() {
            return None;
        }
        let i = gaps.len() / 2;
        let period = *gaps.select_nth_unstable_by(i, f64::total_cmp).1;
        Some(60. * f64::from(self.rate) / period)
    }
}

#[test]
fn pulse_ambiguity_needs_repeated_octave_support_inside_the_chapter() {
    let section = |origin, period, count| Section {
        edit_range: None,
        frames: (0..=count).map(|i| Frame(origin + period * i)).collect(),
        meter: None,
        first_bar: 0,
        shape: Shape::Steady,
    };
    let t = Timeline {
        rate: 48000,
        sections: vec![section(0u64, 16000u64, 36u64), section(600000, 32000, 10)],
    };
    assert_eq!(t.tempo(), Some(180.));
    assert_eq!(t.other_pulse(180., &(Frame(0)..Frame(930000))), Some(90.));
    assert_eq!(t.other_pulse(90., &(Frame(0)..Frame(930000))), Some(180.));
    assert_eq!(t.other_pulse(180., &(Frame(0)..Frame(790000))), None);
    assert_eq!(t.other_pulse(180., &(Frame(0)..Frame(2000000))), None);
}
