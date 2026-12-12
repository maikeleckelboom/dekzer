//! Tuning-aware pitch class evidence and spelling. Scores are heuristic, not probabilities.
use crate::{Frame, network::RATE};
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Major,
    Minor,
}

/// Pitch class C=0 through B=11. Enharmonic spelling is presentation only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    tonic: u8,
    pub mode: Mode,
}

impl Key {
    pub fn new(tonic: u8, mode: Mode) -> Option<Self> {
        (tonic < 12).then_some(Self { tonic, mode })
    }
    pub fn tonic(self) -> u8 {
        self.tonic
    }
    pub fn name(self, flats: bool) -> String {
        let scale = if flats {
            [
                "C", "D♭", "D", "E♭", "E", "F", "G♭", "G", "A♭", "A", "B♭", "B",
            ]
        } else {
            [
                "C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B",
            ]
        };
        format!(
            "{} {}",
            scale[self.tonic as usize],
            if self.mode == Mode::Minor {
                "minor"
            } else {
                "major"
            }
        )
    }
    pub fn camelot(self) -> String {
        let (offset, letter) = match self.mode {
            Mode::Major => (7, "B"),
            Mode::Minor => (4, "A"),
        };
        format!("{}{letter}", 1 + (offset + 7 * self.tonic) % 12)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Harmony {
    #[default]
    Unknown,
    Ambiguous(Key, Key),
    Estimated {
        key: Key,
        alternative: Key,
        margin: u16,
    },
}

impl Harmony {
    pub fn key(self) -> Option<Key> {
        if let Self::Estimated { key, .. } = self {
            Some(key)
        } else {
            None
        }
    }
    pub(crate) fn valid(self) -> bool {
        match self {
            Self::Unknown => true,
            Self::Estimated {
                key: a,
                alternative: b,
                ..
            }
            | Self::Ambiguous(a, b) => a != b && a.tonic < 12 && b.tonic < 12,
        }
    }
}

const SIZE: usize = 8192;

pub(crate) struct Evidence {
    frame: Frame,
    values: [f32; 12],
    tuning: f32,
    sustained: bool,
}

/// A 372 ms Hann window resolves low fundamentals. Reject broad peaks and use
/// parabolic interpolation in log magnitude before folding into octaves.
pub(crate) fn collect(
    pcm: &[f32],
    start: usize,
    end: usize,
    origin: u64,
    rate: u32,
    out: &mut Vec<Evidence>,
) {
    let fft = realfft::RealFftPlanner::<f32>::new().plan_fft_forward(SIZE);
    let mut input = fft.make_input_vec();
    let mut output = fft.make_output_vec();
    let mut scratch = fft.make_scratch_vec();
    let hann: Vec<_> = (0..SIZE)
        .map(|i| {
            (std::f32::consts::PI * i as f32 / SIZE as f32)
                .sin()
                .powi(2)
        })
        .collect();
    let mut peaks = Vec::new();
    for center in (start..end).step_by(SIZE / 4) {
        let Some(first) = center.checked_sub(SIZE / 2) else {
            continue;
        };
        let Some(block) = pcm.get(first..first + SIZE) else {
            break;
        };
        for ((x, w), s) in input.iter_mut().zip(&hann).zip(block) {
            *x = w * s;
        }
        fft.process_with_scratch(&mut input, &mut output, &mut scratch)
            .expect("fixed FFT dimensions");
        let mag: [f32; 600] = std::array::from_fn(|i| output[i].norm());
        let max = mag.iter().copied().fold(0., f32::max);
        if max < 0.01 {
            continue;
        }
        peaks.clear();
        // Swept kicks can look tonal after pitch-class folding. Seek pairs
        // of narrow, concurrent peaks above the sub-bass region.
        let mut narrow = 0;
        let (mut sin, mut cos, mut total) = (0., 0., 0.);
        for i in 15..599 {
            let (a, b, c) = (mag[i - 1], mag[i], mag[i + 1]);
            if b <= a || b <= c || b < 0.03 * max {
                continue;
            }
            if i > 27
                && i + 2 < mag.len()
                && b > 0.06 * max
                && mag[i - 2].max(mag[i + 2]) < 0.30 * b
            {
                narrow += 1;
            }
            let (a, b, c) = (a.max(1e-12).ln(), b.ln(), c.max(1e-12).ln());
            let hz = (i as f32 + 0.5 * (a - c) / (a - 2. * b + c)) * RATE as f32 / SIZE as f32;
            if !(40. ..1600.).contains(&hz) {
                continue;
            }
            let pitch = 69. + 12. * (hz / 440.).log2();
            peaks.push((pitch, mag[i].powf(0.7)));
            if (75. ..1500.).contains(&hz) {
                let (s, c) = (pitch * std::f32::consts::TAU).sin_cos();
                sin += s * mag[i];
                cos += c * mag[i];
                total += mag[i];
            }
        }
        if peaks.is_empty() || sin.hypot(cos) < 0.12 * total {
            continue;
        }
        let offset = sin.atan2(cos) / std::f32::consts::TAU;
        let mut values = [0.; 12];
        for &(pitch, w) in &peaks {
            values[(pitch - offset).round() as usize % 12] += w;
        }
        let sum = values.iter().sum::<f32>();
        for x in &mut values {
            *x /= sum;
        }
        out.push(Evidence {
            frame: Frame(origin + center as u64 * u64::from(rate) / u64::from(RATE)),
            values,
            tuning: offset,
            sustained: narrow >= 2,
        });
    }
}

pub(crate) fn tonal(frames: &[Evidence]) -> bool {
    frames.len() >= 48 && frames.iter().filter(|f| f.sustained).count() * 50 >= frames.len()
}

pub(crate) fn tonal_run(pitch: &[Evidence], first: Frame, last: Frame) -> bool {
    let a = pitch.partition_point(|x| x.frame < first);
    let b = pitch.partition_point(|x| x.frame <= last);
    tonal(&pitch[a..b])
}

/// Harmonic change around a supported pulse. Use two neighborhood sizes:
/// a short chord change and the longer context distinguish different phases
/// of the same recurring drum pattern. Missing context is not a transition.
pub(crate) fn change(pitch: &[Evidence], at: Frame, period: u64) -> f32 {
    let split = pitch.partition_point(|p| p.frame < at);
    let mut before = [0f32; 12];
    let mut after = [0f32; 12];
    let mut left = split;
    let mut right = split;
    let mut change = 0.;
    for width in [2 * period, 4 * period] {
        while left > 0 && pitch[left - 1].frame.0 >= at.0.saturating_sub(width) {
            left -= 1;
            for (s, x) in before.iter_mut().zip(pitch[left].values) {
                *s += x;
            }
        }
        while right < pitch.len() && pitch[right].frame.0 < at.0 + width {
            for (s, x) in after.iter_mut().zip(pitch[right].values) {
                *s += x;
            }
            right += 1;
        }
        if left < split && right > split {
            change += before
                .iter()
                .zip(after)
                .map(|(x, y)| (x / (split - left) as f32 - y / (right - split) as f32).powi(2))
                .sum::<f32>()
                .sqrt();
        }
    }
    change
}

// Krumhansl-Kessler probe tone profiles, C through B.
const PROFILES: [[f32; 12]; 2] = [
    [
        6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
    ],
    [
        6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
    ],
];

fn center(mut v: [f32; 12]) -> ([f32; 12], f32) {
    let mean = v.iter().sum::<f32>() / 12.;
    let mut energy = 0.;
    for x in &mut v {
        *x -= mean;
        energy += *x * *x;
    }
    (v, energy.sqrt())
}

pub(crate) fn estimate(evidence: &[Evidence], range: &Range<Frame>) -> (Harmony, Option<i8>) {
    let start = evidence.partition_point(|x| x.frame < range.start);
    let end = evidence.partition_point(|x| x.frame < range.end);
    let frames = &evidence[start..end];
    if !tonal(frames) {
        return (Harmony::Unknown, None);
    }
    let mut values = [0.; 12];
    let (mut sin, mut cos) = (0., 0.);
    for f in frames {
        for (total, w) in values.iter_mut().zip(f.values) {
            *total += w;
        }
        let (s, c) = (std::f32::consts::TAU * f.tuning).sin_cos();
        sin += s;
        cos += c;
    }
    let n = frames.len() as f32;
    let tuning = (sin.hypot(cos) > 0.25 * n)
        .then(|| (100. * sin.atan2(cos) / std::f32::consts::TAU).round() as i8);
    let (v, len) = center(values);
    if len < 0.045 * n || values.iter().filter(|&&v| v > 0.065 * n).count() < 3 {
        return (Harmony::Unknown, tuning);
    }
    let mut scores = Vec::with_capacity(24);
    for (mode, weights, bias) in [
        (Mode::Major, PROFILES[0], 0.),
        (Mode::Minor, PROFILES[1], 0.08),
    ] {
        let (p, norm) = center(weights);
        for tonic in 0..12 {
            let correlation =
                (0..12).map(|i| v[(i + tonic) % 12] * p[i]).sum::<f32>() / (len * norm);
            scores.push((
                correlation + bias,
                Key {
                    tonic: tonic as u8,
                    mode,
                },
            ));
        }
    }
    scores.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (best, key) = scores[0];
    let (second, alternative) = scores[1];
    let margin = ((best - second) * 1000.).round() as u16;
    (
        if best < 0.48 {
            Harmony::Unknown
        } else if margin < 18 {
            Harmony::Ambiguous(key, alternative)
        } else {
            Harmony::Estimated {
                key,
                alternative,
                margin,
            }
        },
        tuning,
    )
}

#[test]
fn circle_of_fifths() {
    for (mode, numbers, letter) in [
        (Mode::Major, [8, 3, 10, 5, 12, 7, 2, 9, 4, 11, 6, 1], "B"),
        (Mode::Minor, [5, 12, 7, 2, 9, 4, 11, 6, 1, 8, 3, 10], "A"),
    ] {
        for (i, n) in numbers.into_iter().enumerate() {
            let k = Key::new(i as u8, mode).unwrap();
            assert_eq!(k.camelot(), format!("{n}{letter}"));
            assert_eq!(
                k.name(true) != k.name(false),
                matches!(i, 1 | 3 | 6 | 8 | 10)
            );
        }
    }
}
