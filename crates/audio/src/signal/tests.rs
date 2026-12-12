use super::*;
use crate::levels::dbfs;

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-4, "{a} vs {b}");
}

#[test]
fn silence_constants_sine_and_over_level_are_channel_independent() {
    let measure = |frames: &[StereoFrame]| {
        let mut meter = Measurement::new(48_000);
        let mut last = None;
        for part in frames.chunks(137) {
            meter.observe(part, |levels| last = Some(levels));
        }
        last.unwrap()
    };
    let silent = measure(&[StereoFrame::ZERO; 4800]);
    assert_eq!(dbfs(silent.rms[0]), f32::NEG_INFINITY);
    assert_eq!(dbfs(silent.sample_peak[1]), f32::NEG_INFINITY);
    let dc = measure(&[StereoFrame::new(-0.5, 1.25); 4800]);
    close(dbfs(dc.rms[0]), -6.0206);
    close(dbfs(dc.sample_peak[0]), -6.0206);
    close(dbfs(dc.rms[1]), 1.9382);
    assert_eq!(dc.held_sample_peak, [0.5, 1.25]);
    // An integer number of cycles, with the extrema on sample positions.
    let sine: Vec<_> = (0..4800)
        .map(|i| {
            let phase = std::f64::consts::TAU * (i % 48) as f64 / 48.;
            StereoFrame::new(phase.sin() as f32, 0.)
        })
        .collect();
    let tone = measure(&sine);
    close(dbfs(tone.rms[0]), -3.0103);
    close(dbfs(tone.sample_peak[0]), 0.);
    assert_eq!(tone.rms[1], 0.);
}

#[test]
fn rolling_window_and_hold_use_rendered_frames_including_startup() {
    // At 400 Hz each publication covers ten new frames.
    let mut meter = Measurement::new(400);
    let mut snapshots = vec![];
    meter.observe(&[StereoFrame::new(1., 0.); 7], |_| {
        panic!("incomplete bucket")
    });
    meter.observe(&[StereoFrame::ZERO; 3], |v| snapshots.push(v));
    close(snapshots[0].rms[0], 0.7f32.sqrt());
    meter.observe(&[StereoFrame::ZERO; 400], |v| snapshots.push(v));
    close(snapshots[3].rms[0], (7f32 / 40.).sqrt());
    assert_eq!(snapshots[4].sample_peak[0], 0.);
    assert_eq!(snapshots[39].held_sample_peak[0], 1.);
    assert_eq!(snapshots[40].held_sample_peak[0], 0.);

    let data: Vec<_> = (0..11025)
        .map(|i| StereoFrame::new((i % 11) as f32 * 0.1, (i % 17) as f32 * -0.03))
        .collect();
    let run = |size| {
        let mut meter = Measurement::new(44_100);
        let mut result = vec![];
        for block in data.chunks(size) {
            meter.observe(block, |v| result.push(v));
        }
        result
    };
    assert_eq!(run(1), run(480));
    assert_eq!(run(128), run(data.len()));
}

#[test]
fn output_observation_preserves_float_bits_and_resets_on_route_and_subscription_changes() {
    let monitor = SignalMonitor::default();
    let mut tap = monitor.output_tap(400);
    let reader = monitor.subscribe();
    let nan = f32::from_bits(0x7fc0_1234);
    let samples = [
        StereoFrame::new(nan, 0.5),
        StereoFrame::new(0.5, f32::NEG_INFINITY),
        StereoFrame::new(-0.0, f32::INFINITY),
        StereoFrame::new(-1.25, -0.5),
        StereoFrame::ZERO,
        StereoFrame::ZERO,
        StereoFrame::ZERO,
        StereoFrame::ZERO,
        StereoFrame::ZERO,
        StereoFrame::ZERO,
    ];
    let mut input = samples.map(|f| [f.left, f.right]);
    let original = input.map(|v| v.map(f32::to_bits));
    let pcm = monitor.pcm();
    let _pcm = pcm.subscribe();
    tap.finish_buffer(
        input.as_flattened_mut(),
        2,
        false,
        std::time::Instant::now(),
    );
    assert_eq!(original, input.map(|v| v.map(f32::to_bits)));
    let levels = reader.latest().unwrap();
    assert_eq!(levels.sample_peak, [1.25, 0.5]);
    close(levels.rms[0], ((0.25f32 + 1.5625) / 10.).sqrt());
    close(levels.rms[1], (0.5f32 / 10.).sqrt());
    let other = monitor.subscribe();
    assert_eq!(other.latest(), Some(levels));
    drop(reader);
    tap.finish_buffer(
        input[..5].as_flattened_mut(),
        2,
        false,
        std::time::Instant::now(),
    );
    let old_pcm_epoch = pcm.epoch();
    drop(tap);
    let mut tap = monitor.output_tap(800);
    assert_ne!(pcm.epoch(), old_pcm_epoch);
    tap.finish_buffer(&mut [0.; 38], 2, false, std::time::Instant::now());
    assert_eq!(other.latest(), None);
    tap.finish_buffer(&mut [0.5, 0.], 2, false, std::time::Instant::now());
    close(other.latest().unwrap().rms[0], (0.25f32 / 20.).sqrt());
    drop(other);
    tap.finish_buffer(
        input.as_flattened_mut(),
        2,
        false,
        std::time::Instant::now(),
    );
    assert_eq!(original, input.map(|v| v.map(f32::to_bits)));
    let pcm_epoch = pcm.epoch();
    let reopened = monitor.subscribe();
    assert_eq!(
        pcm.epoch(),
        pcm_epoch,
        "opening Levels preserves the spectrum window"
    );
    assert_eq!(reopened.latest(), None);
    tap.finish_buffer(&mut [0.; 40], 2, false, std::time::Instant::now());
    assert_eq!(reopened.latest(), Some(Levels::default()));
    monitor.reset();
    assert_eq!(reopened.latest(), None);
}

#[test]
#[ignore = "release-mode tap timing, printed for performance qualification"]
fn time_observation() {
    use std::{hint::black_box, time::Instant};
    let monitor = SignalMonitor::default();
    let mut tap = monitor.output_tap(48_000);
    let mut block = std::array::from_fn::<_, 256, _>(|i| (i as f32).sin());
    let pcm = monitor.pcm();
    for (levels, capture) in [(false, false), (true, false), (false, true), (true, true)].repeat(2)
    {
        let _reader = levels.then(|| monitor.subscribe());
        let _demand = capture.then(|| pcm.subscribe());
        let mut nanos = 0;
        for _ in 0..2000 {
            let start = Instant::now();
            for _ in 0..250 {
                tap.finish_buffer(black_box(&mut block), 2, false, std::time::Instant::now());
            }
            nanos += start.elapsed().as_nanos();
            pcm.drain(|block| {
                black_box(block);
            });
        }
        println!(
            "levels={levels} pcm={capture} mean {:.1} ns / 128 frames, tap {} B, shared {} B",
            nanos as f64 / 500_000.,
            size_of::<OutputTap>(),
            size_of::<Shared>()
        );
    }
}
