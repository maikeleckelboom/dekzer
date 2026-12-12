use super::*;
use crate::instruments::stereo_field::{Analysis, Signal};
use media_core::StereoFrame;
use std::time::Duration;

const RATE: u32 = 48000;

fn surface() -> Surface {
    Surface {
        width: 201,
        height: 201,
        origin: (100.5, 100.5),
        radius: 100.,
        scale: 1.,
    }
}

fn renderer(feed: &Arc<Feed>) -> FieldRenderer {
    let settings = Settings {
        color: field::Color::Phosphor,
        ink: field::Ink::Density,
        ..Default::default()
    };
    let mut r = FieldRenderer::new(settings);
    r.set_surface(surface());
    r.feed = Some(feed.clone());
    r
}

fn push(feed: &Feed, analysis: &mut Analysis, frames: &[StereoFrame], heard: Instant, epoch: u64) {
    feed.push(analysis.process(frames, heard, RATE, epoch, 0));
}

fn points(r: &FieldRenderer) -> Vec<Point> {
    r.uploaded
        .iter()
        .copied()
        .filter(|p| p.flags & SKIP == 0)
        .collect()
}

fn plain() -> Analysis {
    Analysis::new(Signal {
        bands: false,
        reconstruct: false,
    })
}

#[test]
fn points_arrive_when_heard_at_their_place_and_time() {
    let feed = Arc::new(Feed::default());
    let mut analysis = plain();
    let start = Instant::now() + Duration::from_secs(1);
    let mono = [StereoFrame::new(0.5, 0.5); 128];
    push(&feed, &mut analysis, &mono, start, 1);
    let mut r = renderer(&feed);
    // Nothing is heard yet.
    r.collect(start - Duration::from_millis(1));
    assert!(points(&r).is_empty());
    // Half the block is heard: the first 64 points, the first a dot.
    let half = start + Duration::from_secs_f64(63.5 / f64::from(RATE));
    r.collect(half);
    let first = points(&r);
    assert_eq!(first.len(), 64);
    assert_eq!(first[0].flags & START, START);
    assert!(first[1..].iter().all(|p| p.flags & START == 0));
    // Mono at half scale lies straight up, half way to the edge.
    assert_eq!(first[0].position, [100.5, 50.5]);
    // Times follow the sample clock relative to the mass epoch.
    let spacing = 1. / f64::from(RATE);
    let offset = signed_seconds(start, r.epoch.unwrap());
    assert!((f64::from(first[10].time) - (offset + 10. * spacing)).abs() < 1e-6);
    // The rest continues the same run, anchored at the last point.
    r.collect(start + Duration::from_millis(10));
    assert_eq!(r.uploaded[0].flags, SKIP);
    assert_eq!(r.uploaded[0].position, first[63].position);
    let rest = points(&r);
    assert_eq!(rest.len(), 64);
    assert_eq!(rest[0].flags & START, 0);
}

#[test]
fn silence_and_gaps_lift_the_pen() {
    let feed = Arc::new(Feed::default());
    let mut analysis = plain();
    let start = Instant::now();
    let mut frames = [StereoFrame::new(0.25, -0.25); 128];
    frames[40..50].fill(StereoFrame::ZERO);
    push(&feed, &mut analysis, &frames, start, 1);
    let mut r = renderer(&feed);
    r.collect(start + Duration::from_secs(1));
    let drawn = points(&r);
    assert_eq!(drawn.len(), 118);
    let starts: Vec<usize> = drawn
        .iter()
        .enumerate()
        .filter(|(_, p)| p.flags & START != 0)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(starts, vec![0, 40]);
    // Antiphase lies on the horizontal, left of center for a positive left.
    assert_eq!(drawn[0].position, [75.5, 100.5]);
}

#[test]
fn new_playback_clears_light_and_readings() {
    let feed = Arc::new(Feed::default());
    let mut analysis = plain();
    let start = Instant::now();
    let tone: Vec<StereoFrame> = (0..128)
        .map(|i| {
            let v = (i as f32 * 0.3).sin() * 0.5;
            StereoFrame::new(v, v)
        })
        .collect();
    push(&feed, &mut analysis, &tone, start, 1);
    let mut r = renderer(&feed);
    r.collect(start + Duration::from_secs(1));
    r.clear = false;
    assert!(r.readings.correlation[0].is_some_and(|c| c > 0.99));
    push(
        &feed,
        &mut analysis,
        &tone,
        start + Duration::from_millis(3),
        2,
    );
    r.collect(start + Duration::from_secs(1));
    assert!(r.clear, "a seek starts from a clear field");
    assert_eq!(points(&r)[0].flags & START, START);
}

#[test]
fn the_epoch_renormalizes_before_weights_grow_large() {
    let feed = Arc::new(Feed::default());
    let mut r = renderer(&feed);
    r.configure(Settings {
        persistence: field::Persistence::Normal,
        ..r.settings
    });
    let (_, slow) = mass_half_lives(r.settings);
    let t0 = Instant::now();
    r.collect(t0);
    assert_eq!(r.epoch, Some(t0));
    r.collect(t0 + Duration::from_secs_f32(slow * 10.));
    assert!(r.rescale.is_none());
    let later = t0 + Duration::from_secs_f32(slow * 17.);
    r.collect(later);
    assert_eq!(r.epoch, Some(later));
    let [fast, slow_factor] = r.rescale.unwrap();
    assert_eq!(fast, 0., "a single persistence has no fast layer");
    assert!((slow_factor - 2f32.powf(-17.)).abs() < 1e-9);
}

#[test]
fn persistence_names_the_half_life_of_brightness() {
    let s = Settings::default();
    let (fast, slow) = s.half_lives();
    let (mass_fast, mass_slow) = mass_half_lives(s);
    // Brightness follows mass to the power COMPRESSION.
    assert_eq!(mass_fast, fast.map(|h| h * COMPRESSION));
    assert_eq!(mass_slow, slow * COMPRESSION);
    let brightness = |t: f32| (-t / mass_slow).exp2().powf(COMPRESSION);
    assert!((brightness(slow) - 0.5).abs() < 1e-6);
}

#[test]
fn light_fades_out_after_the_feed_detaches() {
    let feed = Arc::new(Feed::default());
    let mut r = renderer(&feed);
    let t0 = Instant::now();
    assert!(r.active(t0), "an attached feed may bring light");
    r.feed = None;
    assert!(!r.active(t0), "nothing was drawn");
    r.lit = Some(t0);
    let (_, slow) = r.settings.half_lives();
    assert!(r.active(t0 + Duration::from_secs_f32(slow * 13.)));
    assert!(!r.active(t0 + Duration::from_secs_f32(slow * 14.5)));
}

#[test]
fn settings_change_the_meaning_of_light() {
    let feed = Arc::new(Feed::default());
    let mut r = renderer(&feed);
    r.clear = false;
    r.configure(r.settings);
    assert!(!r.clear);
    let mut s = r.settings;
    s.axes = field::Axes::XY;
    r.configure(s);
    assert!(r.clear);
}

#[test]
fn matched_levels_are_bounded() {
    let quiet = Balance {
        ll: 1e-4,
        rr: 1e-4,
        lr: 0.,
    };
    assert_eq!(matched_gain(&quiet), 16.);
    let loud = Balance {
        ll: 0.09,
        rr: 0.09,
        lr: 0.,
    };
    assert!((matched_gain(&loud) - 1.).abs() < 1e-6);
    assert_eq!(matched_gain(&Balance::default()), 1.);
}

#[test]
fn readings_read_as_text() {
    assert_eq!(Readings::default().text(), None);
    let r = Readings {
        correlation: [Some(-0.256), None, None, None],
        bands: 1,
        width: Some(0.62),
        balance_db: Some(-1.24),
        fold_down_db: Some(-4.04),
    };
    assert_eq!(
        r.text().unwrap().as_ref(),
        "Correlation \u{2212}0.26  \u{b7}  Width 62%  \u{b7}  Balance R 1.2 dB  \u{b7}  Mono \u{2212}4.0 dB"
    );
    let mono = Readings {
        correlation: [Some(1.), None, None, None],
        bands: 1,
        width: Some(0.),
        balance_db: Some(0.),
        fold_down_db: Some(0.),
    };
    assert_eq!(
        mono.text().unwrap().as_ref(),
        "Correlation +1.00  \u{b7}  Width 0%  \u{b7}  Balance centered  \u{b7}  Mono 0.0 dB"
    );
    let rounded = Readings {
        correlation: [Some(-0.001), None, None, None],
        fold_down_db: Some(-0.01),
        ..mono
    };
    assert_eq!(
        rounded.text().unwrap().as_ref(),
        "Correlation 0.00  \u{b7}  Width 0%  \u{b7}  Balance centered  \u{b7}  Mono 0.0 dB"
    );
}

#[test]
fn bands_share_light_by_power_unless_matched() {
    let level = |p: f64| Balance {
        ll: p,
        rr: p,
        lr: 0.,
    };
    let bands = [level(0.09), level(0.009), level(0.0009)];
    let s = Settings::default();
    let [low, mid, high] = shares(s, &bands, true);
    assert!((low + mid + high - 1.).abs() < 1e-6);
    assert!((low / mid - 10.).abs() < 1e-4 && (mid / high - 10.).abs() < 1e-3);
    let matched = Settings {
        levels: field::Levels::Matched,
        ..s
    };
    assert_eq!(shares(matched, &bands, true), [1. / 3.; 3]);
    let phosphor = Settings {
        color: field::Color::Phosphor,
        ..s
    };
    assert_eq!(shares(phosphor, &bands, false), [1., 0., 0.]);
    assert_eq!(shares(s, &[Balance::default(); 3], true), [0.; 3]);
}
