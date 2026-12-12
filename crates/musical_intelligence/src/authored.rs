//! Personal data is separate from detector output. A timing edit freezes the
//! chosen grid, including its unsupported gaps, independent of producer versions.
use crate::{Frame, Key, Meter, Section, Shape, Timeline, timeline::rounded};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Corrections {
    pub key: Option<Key>,
    pub grid: Option<Timeline>,
}

/// All operations refer to absolute source frames. Tempo is in thousandths
/// of a beat per minute. Rescaling holds the nearest pulse fixed.
#[derive(Clone, Copy, Debug)]
pub enum Edit {
    Anchor,
    Shift(i64),
    Tempo(u32),
    /// Keep the nearest beat and its parity. Retain bar starts only when
    /// every downbeat survives on that parity.
    Half,
    /// Insert the midpoint of each pair. Keep the existing bar duration
    /// where its doubled pulse count is representable.
    Double,
    Downbeat(u8),
}

impl Corrections {
    /// A valid authored interval has a rate even in a chapter too short
    /// to support an automatic tempo estimate.
    pub fn tempo(&self) -> Option<f64> {
        self.grid.as_ref()?.median_tempo()
    }

    pub fn validate(&self, rate: u32, range: Range<Frame>) -> Result<()> {
        ensure!(self.key.is_none_or(|k| k.tonic() < 12), "Invalid tonic");
        if let Some(t) = &self.grid {
            ensure!(
                t.rate == rate && !t.sections.is_empty(),
                "Incorrect timing basis"
            );
            t.validate_authored(range)?;
        }
        Ok(())
    }
}

impl Timeline {
    fn validate_authored(&self, range: Range<Frame>) -> Result<()> {
        self.validate(range.clone())?;
        let mut end = range.start;
        for s in &self.sections {
            let span = s.edit_range.as_ref().context("Missing edit range")?;
            ensure!(
                end <= span.start
                    && span.start <= s.frames[0]
                    && *s.frames.last().unwrap() < span.end
                    && span.end <= range.end,
                "Overlapping or invalid edit range"
            );
            end = span.end;
        }
        Ok(())
    }

    /// Apply an edit to the closest supported section within the chapter.
    /// On unmetered audio only an explicit tempo can establish a new grid.
    pub fn edited(&self, range: Range<Frame>, at: Frame, edit: Edit) -> Result<Self> {
        ensure!(
            range.contains(&at) && crate::supports(self.rate),
            "Outside the recording"
        );
        let mut next = self.clip(&range);
        for s in &mut next.sections {
            // Save the original support before trimming interpolation knots.
            // Successive tempo edits must neither shrink it nor bridge gaps.
            let span = s.edit_range.get_or_insert_with(|| {
                s.frames[0]..Frame(s.frames.last().unwrap().0.saturating_add(1))
            });
            span.start = span.start.max(range.start);
            span.end = span.end.min(range.end);
            let skip = s.frames[0] < range.start;
            s.frames.retain(|f| range.contains(f));
            if skip && let Some(m) = &mut s.meter {
                if m.phase == 0 {
                    s.first_bar += 1;
                }
                m.phase = (m.phase + m.pulses - 1) % m.pulses;
            }
        }
        next.sections.retain(|s| s.frames.len() >= 2);
        if next.sections.is_empty()
            && let Edit::Tempo(bpm) = edit
        {
            ensure!(
                self.sections.is_empty(),
                "No editable beat interval in this chapter"
            );
            next.sections.push(regular(&range, at, bpm, self.rate)?);
        } else {
            let (idx, beat, anchor) = next
                .sections
                .iter()
                .enumerate()
                .flat_map(|(i, s)| s.frames.iter().enumerate().map(move |(j, &f)| (i, j, f)))
                .min_by_key(|(_, _, f)| f.0.abs_diff(at.0))
                .context("Set a tempo first")?;
            let s = &mut next.sections[idx];
            match edit {
                Edit::Downbeat(n) => {
                    ensure!((2..=12).contains(&n), "Invalid meter");
                    s.meter = Some(Meter {
                        pulses: n,
                        phase: (beat % n as usize) as u8,
                    });
                }
                Edit::Shift(_) | Edit::Anchor => {
                    let shift = if let Edit::Shift(amount) = edit {
                        amount as i128
                    } else {
                        at.0 as i128 - anchor.0 as i128
                    };
                    let mut skip = 0;
                    let span = s.edit_range.as_mut().unwrap();
                    let shifted_edge = |f: Frame| {
                        Frame(
                            (f.0 as i128 + shift).clamp(range.start.0 as i128, range.end.0 as i128)
                                as u64,
                        )
                    };
                    *span = shifted_edge(span.start)..shifted_edge(span.end);
                    s.frames.retain_mut(|f| {
                        let shifted = f.0 as i128 + shift;
                        if shifted < range.start.0 as i128 {
                            skip += 1;
                            return false;
                        }
                        if shifted >= range.end.0 as i128 {
                            return false;
                        }
                        f.0 = shifted as u64;
                        true
                    });
                    if let Some(m) = &mut s.meter {
                        let n = m.pulses as usize;
                        s.first_bar += ((skip + n - m.phase as usize - 1) / n) as u64;
                        m.phase = ((m.phase as usize + n - skip % n) % n) as u8;
                    }
                }
                Edit::Half => {
                    s.frames = s.frames.iter().skip(beat % 2).step_by(2).copied().collect();
                    s.meter = s.meter.and_then(|m| {
                        (m.pulses >= 4 && m.pulses % 2 == 0 && usize::from(m.phase) % 2 == beat % 2)
                            .then_some(Meter {
                                pulses: m.pulses / 2,
                                phase: m.phase / 2,
                            })
                    });
                }
                Edit::Double => {
                    let mut frames = Vec::with_capacity(s.frames.len() * 2);
                    for pair in s.frames.windows(2) {
                        let [a, b] = [pair[0], pair[1]];
                        ensure!(
                            b.0 - a.0 >= u64::from(self.rate) / 5,
                            "Tempo is too fast to double"
                        );
                        frames.extend([a, Frame(a.0 + (b.0 - a.0).div_ceil(2))]);
                    }
                    frames.push(*s.frames.last().unwrap());
                    s.frames = frames;
                    s.meter = s.meter.and_then(|m| {
                        (m.pulses <= 6).then_some(Meter {
                            pulses: m.pulses * 2,
                            phase: m.phase * 2,
                        })
                    });
                }
                Edit::Tempo(bpm) => {
                    let extent = s.edit_range.as_ref().unwrap();
                    let mut replacement = regular(extent, anchor, bpm, self.rate)?;
                    if let Some(m) = s.meter {
                        let i = replacement.frames.binary_search(&anchor).unwrap();
                        let n = m.pulses as usize;
                        replacement.meter = Some(Meter {
                            pulses: m.pulses,
                            phase: ((m.phase as usize + i + n - beat % n) % n) as u8,
                        });
                        replacement.first_bar = s.first_bar;
                    }
                    *s = replacement;
                }
            }
        }
        next.validate_authored(range)?;
        Ok(next)
    }
}

fn regular(range: &Range<Frame>, anchor: Frame, bpm: u32, rate: u32) -> Result<Section> {
    ensure!(
        (20_000..=400_000).contains(&bpm),
        "Tempo must be between 20 and 400 BPM"
    );
    ensure!(
        range.end.0 - range.start.0 <= u64::from(rate) * 21600,
        "Grid exceeds six hours"
    );
    let offset = |i: u128| rounded(i, 60000 * u128::from(rate), bpm.into()).unwrap();
    let mut frames = Vec::new();
    for i in 1.. {
        let Some(f) = anchor
            .0
            .checked_sub(
                ((i * 60000 * u128::from(rate) + (u128::from(bpm) - 1) / 2) / u128::from(bpm))
                    as u64,
            )
            .map(Frame)
            .filter(|f| range.contains(f))
        else {
            break;
        };
        frames.push(f);
    }
    frames.reverse();
    for i in 0.. {
        let Some(f) = anchor
            .0
            .checked_add(offset(i))
            .map(Frame)
            .filter(|f| range.contains(f))
        else {
            break;
        };
        frames.push(f);
    }
    Ok(Section {
        frames,
        edit_range: Some(range.clone()),
        shape: Shape::Steady,
        meter: None,
        first_bar: 0,
    })
}

#[test]
fn slower_tempo_reuses_authored_space_without_moving_the_anchor() {
    let range = Frame(48000)..Frame(94000);
    for anchor in [Frame(49000), Frame(92000)] {
        let initial = Timeline::empty(48000)
            .unwrap()
            .edited(range.clone(), anchor, Edit::Tempo(120000))
            .unwrap();
        assert_eq!(initial.sections[0].beats().len(), 2);
        let saved = serde_json::to_string(&initial).unwrap();
        let restored: Timeline = serde_json::from_str(&saved).unwrap();
        let slower = restored
            .edited(range.clone(), anchor, Edit::Tempo(80000))
            .unwrap();
        assert_eq!(slower.position(anchor).unwrap().numerator, 0);
        assert_eq!(slower.local_bpm(anchor), Some(80.));
        assert!(
            slower
                .edited(range.clone(), anchor, Edit::Tempo(60000))
                .is_err()
        );
        assert_eq!(
            slower
                .edited(range.clone(), anchor, Edit::Tempo(120000))
                .unwrap(),
            initial
        );
    }
}

#[test]
fn chapter_context_sets_limits_but_is_never_an_edit_anchor() {
    let mut timeline = Timeline::empty(48000).unwrap();
    let whole = Frame(0)..Frame(120000);
    let mut section = regular(&whole, Frame(0), 120000, 48000).unwrap();
    section.edit_range = None;
    timeline.sections.push(section);
    let chapter = Frame(23000)..Frame(70000);
    let clip = timeline.clip(&chapter);
    let retimed = clip
        .edited(chapter.clone(), Frame(23000), Edit::Tempo(80000))
        .unwrap();
    assert_eq!(retimed.sections[0].beats(), &[Frame(24000), Frame(60000)]);
    assert!(
        retimed
            .edited(chapter, Frame(24000), Edit::Tempo(60000))
            .is_err()
    );
}

#[test]
fn retiming_preserves_detected_support_and_gaps() {
    let range = Frame(0)..Frame(200000);
    let mut timeline = Timeline::empty(48000).unwrap();
    for start in [24000, 120000] {
        let mut section = regular(
            &(Frame(start)..Frame(start + 48001)),
            Frame(start),
            120000,
            48000,
        )
        .unwrap();
        section.edit_range = None;
        timeline.sections.push(section);
    }
    let anchor = Frame(24000);
    let first = timeline
        .edited(range.clone(), anchor, Edit::Tempo(90000))
        .unwrap();
    assert_eq!(first.sections[0].beats(), &[anchor, Frame(56000)]);
    let second = first
        .edited(range.clone(), anchor, Edit::Tempo(60000))
        .unwrap();
    assert_eq!(second.sections[0].beats(), &[anchor, Frame(72000)]);
    assert!(second.position(Frame(90000)).is_none());
    assert_eq!(second.sections[1].beats(), timeline.sections[1].beats());
    assert!(second.edited(range, anchor, Edit::Tempo(59000)).is_err());
}

#[test]
fn short_authored_chapters_keep_tempo_without_relaxing_automatic_support() {
    let mut edits = Corrections::default();
    assert_eq!(edits.tempo(), None);
    for pulses in 2..=3 {
        let extent = Frame(0)..Frame(22050 * pulses);
        let grid = Timeline::empty(44100)
            .unwrap()
            .edited(extent.clone(), Frame(0), Edit::Tempo(120000))
            .unwrap();
        assert_eq!(grid.tempo(), None);
        edits.grid = Some(grid);
        edits.validate(44100, extent).unwrap();
        assert_eq!(edits.tempo(), Some(120.));
    }
}

#[test]
fn anchor_is_exact_after_an_hour_and_octaves_keep_the_selected_beat() {
    let range = Frame(0)..Frame(44100 * 3600);
    let at = Frame(44100 * 1200);
    let t = Timeline {
        sections: vec![],
        rate: 44100,
    }
    .edited(range.clone(), at, Edit::Tempo(190_700))
    .unwrap();
    let section = &t.sections[0];
    let last = *section.frames.last().unwrap();
    let steps = section.frames.len() - 1 - section.frames.binary_search(&at).unwrap();
    assert!(((last.0 - at.0) as f64 - steps as f64 * 44100. * 60. / 190.7).abs() <= 0.5);
    for edit in [Edit::Half, Edit::Double, Edit::Downbeat(4)] {
        let adjusted = t.edited(range.clone(), at, edit).unwrap();
        assert_eq!(adjusted.position(at).unwrap().numerator, 0);
    }
}

#[test]
fn pulse_level_edits_preserve_exact_bar_frames_when_possible() {
    let extent = Frame(0)..Frame(48000 * 16);
    let at = Frame(24000);
    let t = Timeline::empty(48000)
        .unwrap()
        .edited(extent.clone(), at, Edit::Tempo(120000))
        .unwrap()
        .edited(extent.clone(), at, Edit::Downbeat(4))
        .unwrap();
    let starts = |g: &Timeline| {
        let s = &g.sections[0];
        s.frames
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let b = s.bar(i)?;
                (b.pulse == 1).then_some((*f, b.number))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(starts(&t).len(), 8);
    for edit in [Edit::Half, Edit::Double] {
        let shifted = t.edited(extent.clone(), at, edit).unwrap();
        assert_eq!(starts(&t), starts(&shifted));
    }
    let off = t.edited(extent, Frame(48000), Edit::Half).unwrap();
    assert!(off.sections[0].meter().is_none());
    assert_eq!(off.position(Frame(48000)).unwrap().numerator, 0);
}
