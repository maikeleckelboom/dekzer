use super::*;
use std::f64::consts::TAU;

fn settings(axes: Axes) -> Settings {
    Settings {
        axes,
        ..Default::default()
    }
}
fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

#[test]
fn goniometer_puts_left_upper_left_and_lissajous_is_its_unrotated_form() {
    let at = |axes, l, r| project(settings(axes), StereoFrame::new(l, r)).unwrap();
    // Mono is vertical, one channel alone leans to its own side and a
    // polarity-inverted pair lies on the horizontal.
    assert_eq!(at(Axes::MidSide, 0.5, 0.5), (0., 0.5));
    assert_eq!(at(Axes::MidSide, 1., 0.), (-0.5, 0.5));
    assert_eq!(at(Axes::MidSide, 0., 1.), (0.5, 0.5));
    assert_eq!(at(Axes::MidSide, 0.5, -0.5), (-0.5, 0.));
    assert_eq!(at(Axes::XY, 1., 0.), (0., 1.));
    assert_eq!(at(Axes::XY, 0., 1.), (1., 0.));
    // Rotating Lissajous 45° counterclockwise and scaling by 1/√2 gives the
    // goniometer.
    for (l, r) in [(0.3, -0.7), (0.9, 0.2), (-0.4, -0.1)] {
        let (x, y) = at(Axes::XY, l, r);
        let c = std::f32::consts::FRAC_1_SQRT_2;
        let rotated = ((x - y) * c * c, (x + y) * c * c);
        let g = at(Axes::MidSide, l, r);
        assert!(near(rotated.0, g.0) && near(rotated.1, g.1));
    }
    // Display gain scales without clamping: off-scale pairs lift the pen.
    let double = Settings {
        gain: Gain::Double,
        ..settings(Axes::MidSide)
    };
    assert_eq!(
        project(double, StereoFrame::new(0.25, 0.25)),
        Some((0., 0.5))
    );
    assert_eq!(project(double, StereoFrame::new(0.75, 0.75)), None);
    assert_eq!(project(double, PEN_UP), None);
}

#[test]
fn polar_level_folds_polarity_and_maps_decibels_from_floor_to_rim() {
    let p = |l, r| polar(StereoFrame::new(l, r), 48.);
    let angle = |(x, y): (f32, f32)| x.atan2(y).to_degrees();
    let radius = |(x, y): (f32, f32)| (x * x + y * y).sqrt();
    // Full-scale mono reaches the rim at 0°.
    let mono = p(1., 1.).unwrap();
    assert!(near(angle(mono), 0.) && near(radius(mono), 1.));
    // One channel alone sits at ±45° and −3 dB.
    let left = p(1., 0.).unwrap();
    assert!(near(angle(left), -45.));
    assert!((radius(left) - (48. - 3.0103) / 48.).abs() < 1e-4);
    assert!(near(angle(p(0., 0.5).unwrap()), 45.));
    // A pair and its polarity inverse coincide; antiphase lies at ±90°.
    assert_eq!(p(-0.3, -0.1), p(0.3, 0.1));
    assert!(near(angle(p(0.5, -0.5).unwrap()).abs(), 90.));
    assert_eq!(p(0.5, -0.5), p(-0.5, 0.5));
    // −24 dB mono lies halfway; the floor and silence lift the pen.
    assert!((radius(p(0.0631, 0.0631).unwrap()) - 0.5).abs() < 1e-3);
    assert_eq!(p(0.003, 0.003), None);
    assert_eq!(p(0., 0.), None);
    assert_eq!(polar(PEN_UP, 48.), None);
}

fn sine(rate: u32, hz: f64, n: usize, l: f64, r: f64) -> Vec<StereoFrame> {
    (0..n)
        .map(|i| {
            let s = (TAU * hz * i as f64 / f64::from(rate)).sin();
            StereoFrame::new((s * l) as f32, (s * r) as f32)
        })
        .collect()
}
fn run(signal: Signal, frames: &[StereoFrame], rate: u32) -> Vec<Chunk> {
    let mut a = Analysis::new(signal);
    let start = Instant::now();
    frames
        .chunks(BLOCK)
        .enumerate()
        .map(|(i, block)| {
            let heard = start + Duration::from_secs_f64((i * BLOCK) as f64 / f64::from(rate));
            a.process(block, heard, rate, 1, 1).clone()
        })
        .collect()
}

#[test]
fn bands_follow_the_waveform_crossovers_with_matched_channels() {
    let rate = 48000;
    let bands = Signal {
        bands: true,
        reconstruct: false,
    };
    for (hz, band) in [(60., 0), (900., 1), (9000., 2)] {
        let chunks = run(bands, &sine(rate, hz, 48000, 0.5, 0.25), rate);
        // Skip the filters' settling and measure the steady state.
        let power = |b: usize| {
            chunks[100..]
                .iter()
                .map(|c| c.moments[b + 1].ll / f64::from(c.moments[b + 1].frames))
                .sum::<f64>()
        };
        let total: f64 = (0..BANDS).map(power).sum();
        assert!(power(band) / total > 0.97, "{hz} Hz");
        // The same filters on both channels keep each band's 2:1 balance
        // and its correlation.
        for c in &chunks[100..] {
            let m = c.moments[band + 1];
            assert!((m.ll / m.rr - 4.).abs() < 1e-6 && (m.lr / m.rr - 2.).abs() < 1e-6);
            for point in &c.points[band][..c.len] {
                assert!((point.left - 2. * point.right).abs() < 1e-5);
            }
        }
    }
}

#[test]
fn trace_reconstructs_the_band_limited_path_on_the_heard_clock() {
    let rate = 48000;
    let trace = Signal {
        bands: false,
        reconstruct: true,
    };
    let frames = sine(rate, 7000., BLOCK * 8, 0.8, -0.4);
    let start = Instant::now();
    let mut a = Analysis::new(trace);
    let mut points = Vec::new();
    for (i, block) in frames.chunks(BLOCK).enumerate() {
        let heard = start + Duration::from_secs_f64((i * BLOCK) as f64 / f64::from(rate));
        let c = a.process(block, heard, rate, 1, 1);
        assert_eq!(c.len, POINTS);
        assert!((c.spacing - 1. / (4. * f64::from(rate))).abs() < 1e-15);
        // Points are four frames behind the input, so each keeps its own
        // heard time.
        let lag = heard.duration_since(c.heard);
        assert!((lag.as_secs_f64() - 4. / f64::from(rate)).abs() < 1e-7);
        points.extend(c.points[0][..c.len].iter().map(|p| (c.heard, *p)));
    }
    // The reconstruction cannot support the first interval yet.
    assert!(points[..4 * 4].iter().all(|(_, p)| p.left.is_nan()));
    let mut worst = 0f64;
    for (k, (_, p)) in points.iter().enumerate().skip(64) {
        let t = (k as f64 / 4. - 4.) / f64::from(rate);
        let s = (TAU * 7000. * t).sin();
        worst = worst.max((f64::from(p.left) - 0.8 * s).abs());
        worst = worst.max((f64::from(p.right) + 0.4 * s).abs());
        if k % 4 == 0 {
            // Every fourth point is an input sample itself.
            let input = frames[k / 4 - 4];
            assert_eq!((p.left, p.right), (input.left, input.right));
        }
    }
    assert!(worst < 0.01, "{worst}");
}

#[test]
fn digital_silence_and_gaps_lift_the_pen_and_restart_the_filters() {
    let rate = 48000;
    let points = Signal {
        bands: false,
        reconstruct: false,
    };
    let mut frames = sine(rate, 440., BLOCK * 2, 0.5, 0.5);
    frames[BLOCK..].fill(StereoFrame::ZERO);
    let chunks = run(points, &frames, rate);
    assert!(
        chunks[0].points[0][1..BLOCK]
            .iter()
            .all(|p| p.left.is_finite())
    );
    assert!(chunks[1].points[0][..BLOCK].iter().all(|p| p.left.is_nan()));
    let mut a = Analysis::new(Signal {
        bands: true,
        reconstruct: true,
    });
    let now = Instant::now();
    a.process(&frames[..BLOCK], now, rate, 1, 1);
    let after_gap = a.process(&frames[..BLOCK], now, rate, 1, 2);
    assert_eq!(after_gap.continuity, 2);
    assert!(after_gap.points[0][..16].iter().all(|p| p.left.is_nan()));
}

#[test]
fn a_feed_releases_points_when_heard_and_overwrites_the_oldest() {
    let feed = Feed::default();
    let start = Instant::now();
    let mut chunk = Chunk {
        heard: start,
        spacing: 1e-3,
        len: 10,
        ..Default::default()
    };
    chunk.moments[0].frames = 10;
    feed.push(&chunk);
    let mut seen = Vec::new();
    let at = |ms: u64| start + Duration::from_millis(ms);
    // Nothing is heard before the chunk starts.
    feed.consume(start - Duration::from_millis(1), |_, r, _| panic!("{r:?}"));
    for ms in [3, 3, 20] {
        feed.consume(at(ms), |_, r, done| seen.push((r, done)));
    }
    assert_eq!(seen, [(0..4, false), (4..10, true)]);
    for i in 0..FEED_CHUNKS as u32 + 3 {
        chunk.continuity = u64::from(i);
        feed.push(&chunk);
    }
    let mut first = None;
    let dropped = feed.consume(at(1000), |c, _, _| {
        first.get_or_insert(c.continuity);
    });
    assert_eq!((dropped, first), (3, Some(3)));
}

#[test]
fn correlation_width_balance_and_fold_down_follow_their_definitions() {
    let measure = |frames: &[StereoFrame]| {
        let mut m = Moments::default();
        for f in frames {
            m.add([f64::from(f.left), f64::from(f.right)]);
        }
        let mut b = Balance::default();
        b.add(&m, 0.);
        b
    };
    let rate = 48000;
    let mono = measure(&sine(rate, 440., 4800, 0.5, 0.5));
    assert!((mono.correlation().unwrap() - 1.).abs() < 1e-9);
    assert!(mono.width().unwrap().abs() < 1e-9);
    assert!(mono.fold_down_db().unwrap().abs() < 1e-9);
    let inverted = measure(&sine(rate, 440., 4800, 0.5, -0.5));
    assert!((inverted.correlation().unwrap() + 1.).abs() < 1e-9);
    assert!((inverted.width().unwrap() - 1.).abs() < 1e-9);
    assert!(inverted.fold_down_db().unwrap() < -100.);
    let quadrature: Vec<_> = (0..4800)
        .map(|i| {
            let p = TAU * 440. * i as f64 / 48000.;
            StereoFrame::new(p.sin() as f32 * 0.5, p.cos() as f32 * 0.5)
        })
        .collect();
    let q = measure(&quadrature);
    assert!(q.correlation().unwrap().abs() < 1e-3);
    assert!((q.fold_down_db().unwrap() + 3.0103).abs() < 1e-2);
    let unequal = measure(&sine(rate, 440., 4800, 0.5, 0.25));
    assert!((unequal.balance_db().unwrap() - 6.0206).abs() < 1e-3);
    assert!((unequal.correlation().unwrap() - 1.).abs() < 1e-9);
    // One silent channel or near silence leaves correlation undefined.
    assert_eq!(
        measure(&sine(rate, 440., 4800, 0.5, 0.)).correlation(),
        None
    );
    assert_eq!(
        measure(&sine(rate, 440., 4800, 1e-4, 1e-4)).correlation(),
        None
    );
}

#[test]
fn menus_list_durations_and_levels_in_order_with_explicit_defaults() {
    assert_eq!(
        Persistence::ALL
            .iter()
            .map(|p| p.label())
            .collect::<Vec<_>>(),
        [
            "40 ms",
            "80 ms",
            "240 ms",
            "720 ms",
            "Layered · 30 ms and 300 ms"
        ]
    );
    assert_eq!(Gain::ALL[0], Gain::default());
    assert_eq!(Range::default(), Range::Db48);
    let s = Settings::default();
    assert_eq!(s.half_lives(), (Some(0.03), 0.3));
    assert!(s.measures);
    // Polar level always plots points.
    let polar = Settings {
        axes: Axes::Polar,
        ink: Ink::Trace,
        ..s
    };
    assert_eq!(polar.drawing(), Ink::Density);
    assert!(!polar.signal().reconstruct);
}
