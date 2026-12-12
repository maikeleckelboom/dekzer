//! Coordinates are local to a section. Gaps have no musical coordinate.
//! Integer arithmetic rounds fractions to the nearest frame, ties toward later audio.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// Absolute frame on one decoded stream, including when inspecting a chapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Frame(pub u64);

/// A location within a beat, in exact rational units. A whole beat has fraction 0/1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub section: usize,
    pub beat: usize,
    pub numerator: u64,
    pub denominator: u64,
}

/// Bar one is the first supported bar start in a section. A pickup is in bar zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bar {
    pub number: u64,
    /// One-based pulse within the bar.
    pub pulse: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meter {
    /// Supported pulses per measure, independent of note value.
    pub pulses: u8,
    /// Index of the first bar start, less than pulses.
    pub phase: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shape {
    Steady,
    Changing,
}

/// A connected run of beat anchors. Automatic sections never extrapolate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    pub(crate) frames: Vec<Frame>,
    /// Half-open support retained through edits. Automatic sections derive
    /// support from their measured knots, including chapter context.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) edit_range: Option<Range<Frame>>,
    pub(crate) first_bar: u64,
    pub(crate) meter: Option<Meter>,
    pub(crate) shape: Shape,
}
impl Section {
    pub fn beats(&self) -> &[Frame] {
        &self.frames
    }
    pub fn meter(&self) -> Option<Meter> {
        self.meter
    }
    pub fn shape(&self) -> Shape {
        self.shape
    }
    pub fn bar(&self, beat: usize) -> Option<Bar> {
        self.frames.get(beat)?;
        let Meter { pulses, phase } = self.meter?;
        let i = beat as u64 + u64::from(pulses - phase);
        Some(Bar {
            number: self.first_bar + i / u64::from(pulses),
            pulse: (i % u64::from(pulses)) as u8 + 1,
        })
    }
    pub fn beat_of(&self, bar: Bar) -> Option<usize> {
        let Meter { pulses, phase } = self.meter?;
        if !(1..=pulses).contains(&bar.pulse) {
            return None;
        }
        let beat = bar
            .number
            .checked_sub(self.first_bar)?
            .checked_mul(pulses.into())?
            .checked_add(u64::from(bar.pulse - 1))?
            .checked_sub((pulses - phase).into())?;
        usize::try_from(beat)
            .ok()
            .filter(|&i| i < self.frames.len())
    }
    pub fn bpm(&self, rate: u32) -> f64 {
        60. * f64::from(rate) * (self.frames.len() - 1) as f64
            / (self.frames.last().unwrap().0 - self.frames[0].0) as f64
    }
    fn within(&self, range: &Range<Frame>) -> Range<usize> {
        self.frames.partition_point(|&f| f < range.start)
            ..self.frames.partition_point(|&f| f < range.end)
    }
}

/// A prepared timeline supports logarithmic lookup without allocations.
/// Check deserialized data with [Timeline::validate] before use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timeline {
    pub(crate) rate: u32,
    pub(crate) sections: Vec<Section>,
}

impl Timeline {
    /// An unmetered source. An author may establish a tempo without a detector.
    pub fn empty(rate: u32) -> Result<Self> {
        ensure!(crate::supports(rate), "Unsupported sample rate");
        Ok(Self {
            rate,
            sections: Vec::new(),
        })
    }
    pub(crate) fn clip(&self, range: &Range<Frame>) -> Self {
        let mut sections = Vec::new();
        for s in &self.sections[self.first_section(range.start)..] {
            if s.frames[0] >= range.end {
                break;
            }
            let r = s.within(range);
            let start = r.start.saturating_sub(1);
            let end = (r.end + 1).min(s.frames.len());
            let mut first_bar = 0;
            let meter = s.meter.map(|m| {
                let pulses = m.pulses as usize;
                let phase = (m.phase as usize + pulses - start % pulses) % pulses;
                first_bar = s.bar(start).unwrap().number - u64::from(phase == 0);
                Meter {
                    pulses: m.pulses,
                    phase: phase as u8,
                }
            });
            sections.push(Section {
                frames: s.frames[start..end].to_vec(),
                edit_range: s.edit_range.clone(),
                first_bar,
                meter,
                shape: s.shape,
            });
        }
        Self {
            rate: self.rate,
            sections,
        }
    }
    pub fn sample_rate(&self) -> u32 {
        self.rate
    }
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }
    pub fn validate(&self, bounds: Range<Frame>) -> Result<()> {
        ensure!(
            self.rate > 0 && bounds.start < bounds.end,
            "Invalid timeline extent"
        );
        let mut previous = None;
        for s in &self.sections {
            ensure!(
                s.frames.len() >= 2 && s.first_bar <= u32::MAX as u64,
                "Missing beat interval"
            );
            if let Some(m) = s.meter {
                ensure!(
                    (2..=12).contains(&m.pulses) && m.phase < m.pulses,
                    "Invalid meter"
                );
            }
            for &f in &s.frames {
                ensure!(
                    bounds.contains(&f) && previous.is_none_or(|p| f > p),
                    "Disordered or out-of-range beat"
                );
                previous = Some(f);
            }
        }
        Ok(())
    }
    fn first_section(&self, f: Frame) -> usize {
        self.sections
            .partition_point(|s| s.frames.last().is_some_and(|&last| last < f))
    }
    pub fn position(&self, f: Frame) -> Option<Position> {
        let section = self.first_section(f);
        let b = &self.sections.get(section)?.frames;
        let beat = b.partition_point(|&j| j <= f).checked_sub(1)?;
        let numerator = f.0 - b[beat].0;
        let denominator = if numerator == 0 {
            1
        } else {
            b.get(beat + 1)?.0 - b[beat].0
        };
        Some(Position {
            section,
            beat,
            numerator,
            denominator,
        })
    }
    pub fn frame(&self, p: Position) -> Option<Frame> {
        if p.numerator >= p.denominator {
            return None;
        }
        let b = &self.sections.get(p.section)?.frames;
        let first = b.get(p.beat)?.0;
        if p.numerator == 0 {
            return Some(Frame(first));
        }
        let len = b.get(p.beat + 1)?.0 - first;
        Some(Frame(
            first + rounded(len.into(), p.numerator.into(), p.denominator.into())?,
        ))
    }
    /// At the last beat use the last supported interval.
    pub fn local_bpm(&self, f: Frame) -> Option<f64> {
        let p = self.position(f)?;
        let b = &self.sections[p.section].frames;
        let i = p.beat.min(b.len() - 2);
        Some(60. * f64::from(self.rate) / (b[i + 1].0 - b[i].0) as f64)
    }
    /// Visible sections and half-open index ranges. A consumer can stride directly to bar lines.
    pub fn visible(
        &self,
        range: Range<Frame>,
    ) -> impl Iterator<Item = (usize, &Section, Range<usize>)> {
        let start = self.first_section(range.start);
        self.sections[start..]
            .iter()
            .enumerate()
            .take_while({
                let end = range.end;
                move |(_, s)| s.frames[0] < end
            })
            .filter_map(move |(i, s)| {
                let r = s.within(&range);
                (!r.is_empty()).then_some((start + i, s, r))
            })
    }
    /// Strictly previous/next anchor. Navigation can cross a gap, interpolation cannot.
    pub fn neighbor(&self, f: Frame, forward: bool, bars: bool) -> Option<Frame> {
        let edge = if forward {
            Frame(f.0.checked_add(1)?)
        } else {
            f
        };
        let k = self.first_section(edge);
        let mut i = if forward {
            k
        } else {
            k.min(self.sections.len().checked_sub(1)?)
        };
        loop {
            let s = self.sections.get(i)?;
            let cut = s.frames.partition_point(|&x| x < edge);
            let index = match (bars, s.meter) {
                (false, _) => {
                    if forward {
                        Some(cut)
                    } else {
                        cut.checked_sub(1)
                    }
                }
                (true, None) => None,
                (true, Some(m)) => {
                    let (p, n) = (m.phase as usize, m.pulses as usize);
                    let next = p + cut.saturating_sub(p).div_ceil(n) * n;
                    if forward {
                        Some(next)
                    } else {
                        next.checked_sub(n)
                    }
                }
            };
            if let Some(&v) = index.and_then(|j| s.frames.get(j)) {
                return Some(v);
            }
            i = if forward { i + 1 } else { i.checked_sub(1)? };
        }
    }
}

pub(crate) fn rounded(a: u128, b: u128, d: u128) -> Option<u64> {
    u64::try_from(a.checked_mul(b)?.checked_add(d / 2)?.checked_div(d)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_inverse_including_pickup_and_gap() {
        let t = Timeline {
            rate: 44100,
            sections: [100, 10000]
                .map(|start| Section {
                    edit_range: None,
                    first_bar: 0,
                    frames: (0..9).map(|i| Frame(start + i * 101)).collect(),
                    meter: Some(Meter {
                        pulses: 3,
                        phase: 2,
                    }),
                    shape: Shape::Steady,
                })
                .to_vec(),
        };
        for f in (100..=908).map(Frame) {
            let p = t.position(f).unwrap();
            assert_eq!(t.frame(p), Some(f));
            let s = &t.sections[p.section];
            assert_eq!(s.beat_of(s.bar(p.beat).unwrap()), Some(p.beat));
        }
        for f in [0, 99, 909, 9999, 10809, u64::MAX] {
            assert!(t.position(Frame(f)).is_none());
        }
        assert_eq!(t.neighbor(Frame(302), true, true), Some(Frame(605)));
        assert_eq!(t.neighbor(Frame(9999), false, true), Some(Frame(908)));
        assert_eq!(t.neighbor(Frame(10000), false, false), Some(Frame(908)));
        assert_eq!(t.visible(Frame(201)..Frame(403)).next().unwrap().2, 1..3);
        assert_eq!(
            t.frame(Position {
                section: 0,
                beat: 0,
                numerator: 1,
                denominator: 2
            }),
            Some(Frame(151))
        );
        assert!(
            t.frame(Position {
                section: 1,
                beat: 8,
                numerator: 1,
                denominator: 2
            })
            .is_none()
        );
    }
}
