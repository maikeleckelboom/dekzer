use crate::{Frame, Meter, Section, Shape, Timeline, harmony, network::RATE, timeline::rounded};
use serde::{Deserialize, Serialize};

/// A local maximum on the detector clock. Strengths are scores on a 0..=1000 scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Detection {
    pub frame: Frame,
    pub strength: u16,
    pub downbeat: u16,
}

#[derive(Default)]
pub(crate) struct Evidence {
    pub beats: Vec<f32>,
    pub down: Vec<f32>,
    // Four observations per network frame. Positive broadband energy changes.
    attacks: Vec<f32>,
    previous: f32,
}
impl Evidence {
    pub fn collect(&mut self, pcm: &[f32]) {
        for i in 0..(pcm.len() * 200).div_ceil(RATE as usize) {
            let start = i * RATE as usize / 200;
            let end = ((i + 1) * RATE as usize / 200).min(pcm.len());
            let e =
                (pcm[start..end].iter().map(|x| x * x).sum::<f32>() / (end - start) as f32).sqrt();
            self.attacks.push((e - self.previous).max(0.));
            self.previous = e;
        }
    }
}

#[derive(Clone, Copy)]
struct Peak {
    event: Detection,
    attack: Frame,
    accent: f32,
}

fn peaks(e: &Evidence, rate: u32, frames: u64) -> Vec<Peak> {
    let mut peaks = Vec::<Peak>::new();
    for (i, &v) in e.beats.iter().enumerate() {
        if v < 0.32
            || i > 0 && v <= e.beats[i - 1]
            || e.beats.get(i + 1).is_some_and(|&next| v < next)
        {
            continue;
        }
        let start = i.saturating_sub(2);
        let end = (i + 3).min(e.beats.len());
        let down = e.down[start..end].iter().copied().fold(0., f32::max);
        let first = (i * 4).saturating_sub(6);
        let last = (i * 4 + 7).min(e.attacks.len());
        let Some((j, &accent)) = e.attacks[first..last]
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
        else {
            continue;
        };
        let frame = Frame((i as u64 * u64::from(rate) + 25) / 50);
        if frame.0 >= frames {
            continue;
        }
        let event = Detection {
            frame,
            strength: (1000. * v).round() as u16,
            downbeat: (1000. * down).round() as u16,
        };
        if let Some(last) = peaks.last()
            && frame.0 - last.event.frame.0 < u64::from(rate) / 5
        {
            if last.event.strength >= event.strength {
                continue;
            }
            peaks.pop();
        }
        let attack = Frame(((first + j) as u64 * u64::from(rate) + 100) / 200);
        peaks.push(Peak {
            event,
            attack,
            accent,
        });
    }
    peaks
}

/// Compete three- and four-pulse hypotheses. A strong attack shared by all
/// beats is not evidence for a bar. Require multiple cycles and separation.
fn meter(peaks: &[Peak], changes: &[f32]) -> Option<Meter> {
    if peaks.len() < 12 {
        return None;
    }
    let mean = peaks.iter().map(|p| p.accent).sum::<f32>() / peaks.len() as f32;
    let avg_change = changes.iter().sum::<f32>() / peaks.len() as f32;
    let context = if avg_change > 0.001 {
        ((peaks.len() - 12) as f32 / 24.).min(1.)
    } else {
        0.
    };
    let mut options = Vec::new();
    for n in [3, 4] {
        let mut scores = [0.; 4];
        let mut counts = [0; 4];
        let mut accents = [0.; 4];
        let mut novelty = [0.; 4];
        for (i, p) in peaks.iter().enumerate() {
            scores[i % n] += f32::from(p.event.downbeat) / 1000.;
            accents[i % n] += (p.accent / mean.max(1e-6)).min(3.);
            if let Some(&v) = changes.get(i) {
                novelty[i % n] += v;
            }
            counts[i % n] += 1;
        }
        for i in 0..n {
            let accent = accents[i] / counts[i] as f32;
            let contrast = scores[i] / counts[i] as f32
                - (scores.iter().sum::<f32>() - scores[i]) / (peaks.len() - counts[i]) as f32;
            // Harmonic rhythm is a bounded vote, gated by repeated model
            // support. A loud backbeat alone is weak evidence of a bar start.
            let support = (4. * scores[i] / counts[i] as f32).min(1.) * context;
            let change = novelty[i] / counts[i] as f32 / avg_change.max(0.001) - 1.;
            let accent_weight = if changes.is_empty() { 0.38 } else { 0.08 };
            options.push((
                contrast + accent_weight * (accent - 1.) + 4. * support * change.clamp(-0.18, 0.18),
                Meter {
                    pulses: n as u8,
                    phase: i as u8,
                },
            ));
        }
    }
    options.sort_by(|a, b| b.0.total_cmp(&a.0));
    (options[0].0 >= 0.105 && options[0].0 - options[1].0 >= 0.07).then_some(options[0].1)
}

fn fit(run: &[Peak], rate: u32, end: u64, meter: Option<Meter>) -> Section {
    let n = run.len() as f64;
    let mid = (n - 1.) / 2.;
    let mean = run.iter().map(|p| p.event.frame.0 as f64).sum::<f64>() / n;
    let slope = run
        .iter()
        .enumerate()
        .map(|(i, p)| (i as f64 - mid) * (p.event.frame.0 as f64 - mean))
        .sum::<f64>()
        * 12.
        / (n * (n * n - 1.));
    let prediction = |i: usize| mean + (i as f64 - mid) * slope;
    let error = |i: usize, p: &Peak| p.event.frame.0 as f64 - prediction(i);
    let r = f64::from(rate);
    let steady = run
        .iter()
        .enumerate()
        .filter(|(i, p)| error(*i, p).abs() > 0.021 * r)
        .count()
        * 10
        <= run.len()
        && run
            .iter()
            .enumerate()
            .all(|(i, p)| error(i, p).abs() < 0.05 * r);
    let mut frames = Vec::with_capacity(run.len());
    if steady {
        // Only move the phase if a majority of attacks support the same offset.
        let mut offsets: Vec<_> = run
            .iter()
            .enumerate()
            .filter(|(_, p)| p.accent > 0.005)
            .map(|(i, p)| p.attack.0 as f64 - prediction(i))
            .collect();
        offsets.sort_by(f64::total_cmp);
        let mut phase = 0.;
        if let Some(&offset) = offsets.get(offsets.len() / 2)
            && offset.abs() <= 0.018 * r
            && offsets
                .iter()
                .filter(|&&d| (d - offset).abs() < 0.0075 * r)
                .count()
                * 2
                > run.len()
        {
            phase = offset;
        }
        let first = (prediction(0) + phase).round().max(0.) as u64;
        let last = ((prediction(run.len() - 1) + phase).round() as u64).min(end - 1);
        for i in 0..run.len() {
            frames.push(Frame(
                first + rounded((last - first).into(), i as u128, (run.len() - 1) as u128).unwrap(),
            ));
        }
    } else {
        for (i, p) in run.iter().enumerate() {
            // Centered local linear fit, preserving ramps without integrating rounded periods.
            let k = i.min(run.len() - 1 - i).min(2);
            let f = run[i - k..=i + k]
                .iter()
                .map(|x| x.event.frame.0)
                .sum::<u64>()
                / (2 * k + 1) as u64;
            frames.push(if f.abs_diff(p.event.frame.0) < u64::from(rate) / 40 {
                Frame(f)
            } else {
                p.event.frame
            });
        }
    }
    Section {
        edit_range: None,
        first_bar: 0,
        frames,
        meter,
        shape: if steady {
            Shape::Steady
        } else {
            Shape::Changing
        },
    }
}

pub(crate) fn interpret(
    e: &Evidence,
    pitch: &[harmony::Evidence],
    rate: u32,
    frames: u64,
    alive: &dyn Fn() -> bool,
) -> anyhow::Result<(Timeline, Vec<Detection>)> {
    let all = peaks(e, rate, frames);
    let mut sections = Vec::new();
    let mut start = 0;
    let mut changes = Vec::new();
    while start + 3 <= all.len() {
        anyhow::ensure!(alive(), "Analysis canceled");
        let gap = |i: usize| all[i].event.frame.0 - all[i - 1].event.frame.0;
        let mut period = gap(start + 1);
        if period > u64::from(rate) * 3 / 2 {
            start += 1;
            continue;
        }
        let mut end = start + 2;
        while end < all.len() {
            let d = gap(end);
            if d > u64::from(rate) * 3 / 2
                || d.abs_diff(period) > (period / 3).max(u64::from(rate) / 20)
            {
                break;
            }
            period = (period * 3 + d) / 4;
            end += 1;
        }
        let run = &all[start..end];
        if run.len() < 3 {
            start += 1;
            continue;
        }
        // Two or three intervals alone are weak periodicity evidence.
        // Demand stronger activations for a short isolated group.
        let required = if run.len() < 5 { 550 } else { 400 };
        if run.iter().map(|p| u64::from(p.event.strength)).sum::<u64>()
            >= required * run.len() as u64
            && run.iter().any(|p| p.accent > 0.0001)
        {
            changes.clear();
            if run.len() >= 12
                && harmony::tonal_run(pitch, run[0].event.frame, run[run.len() - 1].event.frame)
            {
                let period = (run[run.len() - 1].event.frame.0 - run[0].event.frame.0)
                    / (run.len() - 1) as u64;
                for (i, p) in run.iter().enumerate() {
                    if i % 256 == 0 {
                        anyhow::ensure!(alive(), "Analysis canceled");
                    }
                    changes.push(harmony::change(pitch, p.event.frame, period));
                }
            }
            sections.push(fit(run, rate, frames, meter(run, &changes)));
        }
        start = end;
    }
    Ok((
        Timeline { rate, sections },
        all.into_iter().map(|p| p.event).collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pulses(at: &mut Evidence, start: usize, count: usize, stride: usize, pulses: usize) {
        for j in 0..count {
            let frame = start + stride * j;
            at.beats[frame] = 0.95;
            at.down[frame] = if j % pulses == 0 { 0.92 } else { 0.03 };
            at.attacks[frame * 4] = 0.1;
        }
    }

    fn clock() -> Evidence {
        Evidence {
            beats: vec![0.; 2000],
            down: vec![0.; 2000],
            attacks: vec![0.; 8000],
            previous: 0.,
        }
    }

    #[test]
    fn supported_runs_can_have_different_meters_but_a_continuous_change_is_not_segmented() {
        let mut e = clock();
        pulses(&mut e, 10, 24, 20, 3);
        pulses(&mut e, 800, 24, 20, 4);
        let (t, _) = interpret(&e, &[], 22050, 22050 * 40, &|| true).unwrap();
        assert_eq!(
            t.sections()
                .iter()
                .map(|s| s.meter().unwrap().pulses)
                .collect::<Vec<_>>(),
            [3, 4]
        );
        assert!(t.position(Frame(22050 * 12)).is_none());
        let mut connected = clock();
        pulses(&mut connected, 10, 24, 20, 3);
        pulses(&mut connected, 490, 24, 20, 4);
        let (t, _) = interpret(&connected, &[], 22050, 22050 * 40, &|| true).unwrap();
        assert_eq!(t.sections().len(), 1);
    }

    #[test]
    fn no_bar_from_harmonic_change_alone_or_a_tied_drum_pattern() {
        let mut e = clock();
        pulses(&mut e, 10, 48, 20, 2);
        let mut p = peaks(&e, 22050, 22050 * 40);
        assert!(meter(&p, &[]).is_none());
        let changes: Vec<f32> = (0..48).map(|i| if i % 4 == 2 { 1.5 } else { 1. }).collect();
        assert_eq!(
            meter(&p, &changes),
            Some(Meter {
                pulses: 4,
                phase: 2
            })
        );
        for peak in &mut p {
            peak.event.downbeat = 0;
        }
        assert!(meter(&p, &changes).is_none());
    }

    #[test]
    fn three_attested_beats_survive_but_an_isolated_pair_and_empty_attacks_do_not() {
        let mut e = clock();
        pulses(&mut e, 10, 3, 12, 4);
        pulses(&mut e, 600, 2, 12, 4);
        let (t, events) = interpret(&e, &[], 22050, 22050 * 40, &|| true).unwrap();
        assert_eq!(events.len(), 5);
        assert_eq!(t.sections().len(), 1);
        assert_eq!(t.sections()[0].beats().len(), 3);
        assert!(t.tempo().is_none());
        assert!(t.sections()[0].meter().is_none());
        e.attacks.fill(0.);
        assert!(
            interpret(&e, &[], 22050, 22050 * 40, &|| true)
                .unwrap()
                .0
                .sections()
                .is_empty()
        );
    }
}
