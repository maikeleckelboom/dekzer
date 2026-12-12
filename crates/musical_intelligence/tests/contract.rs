use musical_intelligence::*;
fn analyze(rate: u32, pcm: &[f32], chunk: usize) -> Recording {
    let mut a = Analyzer::new(rate).unwrap();
    for block in pcm.chunks(chunk) {
        a.push(block, &|| true).unwrap();
    }
    a.finish(&|| true).unwrap()
}
fn clicks(rate: u32, bpm: f64, seconds: u32) -> Vec<f32> {
    let mut x = vec![0.; (seconds * rate) as usize];
    for i in 0.. {
        let start = ((0.37 + i as f64 * 60. / bpm) * rate as f64).round() as usize;
        if start >= x.len() {
            break;
        }
        let accent = if i % 4 == 0 { 0.85 } else { 0.5 };
        for (j, s) in x[start..].iter_mut().take((rate / 4) as usize).enumerate() {
            let t = j as f32 / rate as f32;
            *s = accent
                * (9.
                    * (-12. * t).exp()
                    * (std::f32::consts::TAU * (56. * t + 4. * (1. - (-26. * t).exp()))).sin())
                .tanh();
        }
    }
    x
}
#[test]
fn short_invalid_silent_and_interrupted() {
    assert!(Analyzer::new(0).is_err());
    let mut a = Analyzer::new(44100).unwrap();
    assert!(a.push(&[f32::NAN], &|| true).is_err());
    assert!(a.push_stereo(&[[0., 0.]], &|| false).is_err());
    assert!(a.finish(&|| false).is_err());
    for (rate, n) in [
        (8000, 1),
        (44100, 1),
        (48000, 17),
        (96000, 700),
        (22050, 22050 * 10),
    ] {
        let data = analyze(rate, &vec![0.; n], 177)
            .interval(Frame(0)..Frame(n as u64))
            .unwrap();
        assert_eq!(data.tempo(), None);
        assert_eq!(data.harmony, Harmony::Unknown);
    }
}
#[test]
fn fast_beats_hold_at_native_rate_through_tile_and_chapter_boundaries() {
    for rate in [44100, 48000, 96000] {
        let x = clicks(rate, 190., 39);
        let rec = analyze(rate, &x, 441);
        let whole = rec.interval(Frame(0)..Frame(rec.frames())).unwrap();
        let other = analyze(rate, &x, 16381)
            .interval(whole.range.clone())
            .unwrap();
        assert_eq!(whole, other);
        assert!(
            (whole.tempo().unwrap() - 190.).abs() < 1.,
            "{rate}: {:?}",
            whole.tempo()
        );
        let cut = Frame(u64::from(rate) * 17 + 415);
        let chapter = rec.interval(cut..whole.range.end).unwrap();
        let beats: Vec<_> = chapter
            .timeline
            .visible(chapter.range.clone())
            .flat_map(|(_, s, r)| r.map(move |i| (s.beats()[i], s.bar(i))))
            .collect();
        assert!(beats.len() > 45);
        for (f, bar) in beats {
            let p = whole.timeline.position(f).unwrap();
            assert_eq!(p.numerator, 0);
            assert_eq!(whole.timeline.sections()[p.section].bar(p.beat), bar);
            let seconds = f.0 as f64 / rate as f64 - 0.37;
            let phase = seconds * 190. / 60.;
            assert!(
                (phase - phase.round()).abs() * 60. / 190. < 0.020,
                "{rate}: {seconds}"
            );
        }
    }
}

#[test]
fn no_tonal_claim_on_noise_or_swept_kicks_and_tuning_tracks_a_detuned_chord() {
    let rate = 22050;
    let mut seed = 27u32;
    let noise: Vec<_> = (0..rate * 10)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed as i32 as f32) / (i32::MAX as f32) * 0.25
        })
        .collect();
    for x in [noise, clicks(rate, 120., 14)] {
        let rec = analyze(rate, &x, 4096);
        let a = rec.interval(Frame(0)..Frame(rec.frames())).unwrap();
        assert_eq!(a.harmony, Harmony::Unknown);
    }
    let chord: Vec<_> = (0..rate * 10)
        .map(|i| {
            [48., 60., 64., 67.]
                .map(|m| {
                    let f = 440. * 2f64.powf((m + 0.27 - 69.) / 12.);
                    (std::f64::consts::TAU * f * i as f64 / rate as f64).sin() as f32 * 0.23
                })
                .into_iter()
                .sum::<f32>()
        })
        .collect();
    let rec = analyze(rate, &chord, 333);
    let a = rec.interval(Frame(0)..Frame(rec.frames())).unwrap();
    assert_eq!(a.harmony.key(), Key::new(0, Mode::Major));
    assert!(a.tuning_cents.unwrap().abs_diff(27) <= 2);
    assert_eq!(a.tempo(), None);
    assert_eq!(a.coverage(), 0.);
}

#[test]
fn cancellation_inside_a_tile_abandons_inference() {
    let mut a = Analyzer::new(22050).unwrap();
    let count = std::cell::Cell::new(0);
    a.push(&vec![0.; 22050 * 10], &|| true).unwrap();
    assert!(
        a.finish(&|| {
            count.set(count.get() + 1);
            count.get() < 6
        })
        .is_err()
    );
    assert_eq!(count.get(), 6);
}
