//! The spectrum of the engine's real output over a long recording.

use super::Hub;
use crate::instruments::spectrum::FLOOR;
use audio_core::{Command, Transport};
use library_core::library::{Track, TrackList};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Run against a long recording with the qualification sink silenced after observation.
#[test]
#[ignore = "ten-minute CPAL soak; set DEKZER_SOAK_SOURCE to a long audio file or CUE"]
fn sustained_output_observation() {
    let source = std::path::PathBuf::from(
        std::env::var_os("DEKZER_SOAK_SOURCE").expect("set DEKZER_SOAK_SOURCE"),
    );
    let tracks: TrackList = if source
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("cue"))
    {
        library_core::cue::read(&source)
            .unwrap()
            .into_iter()
            .map(Arc::new)
            .collect()
    } else {
        vec![Arc::new(Track::file(source))].into()
    };
    let transport = Transport::new(1., None, None);
    let reader = transport.signal.subscribe();
    let analyzer = Hub::new(transport.signal.pcm());
    let (_spectrum, readings) = analyzer.subscribe(Default::default()).unwrap();
    diagnostics::start();
    transport
        .send(Command::Play(tracks.into(), 0), None)
        .unwrap();
    let started = Instant::now();
    while !transport.state().0.playing {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "playback did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let epoch = reader.epoch();
    let mut audible = 0;
    let mut spectra = 0;
    let mut last_spectrum = Instant::now();
    let mut peak = [0f32; 2];
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(600) {
        std::thread::sleep(Duration::from_millis(40));
        assert!(
            transport.state().0.playing,
            "the source must cover ten minutes"
        );
        assert_eq!(
            reader.epoch(),
            epoch,
            "the source must be one continuous voice"
        );
        if let Ok(Some(r)) = readings.try_recv() {
            assert_eq!(r.epoch, analyzer.capture.epoch());
            assert!(r.levels.iter().all(|level| level.is_finite()));
            if r.levels[..r.count].iter().any(|level| *level > FLOOR) {
                spectra += 1;
            }
            last_spectrum = Instant::now();
        }
        // Settled silence intentionally suppresses publication.
        if reader
            .latest()
            .is_some_and(|l| l.rms[0].max(l.rms[1]) > 0.001)
        {
            assert!(
                last_spectrum.elapsed() < Duration::from_secs(2),
                "stale spectrum during playback"
            );
        } else {
            last_spectrum = Instant::now();
        }
        if let Some(levels) = reader.latest() {
            audible += usize::from(levels.rms.iter().all(|v| *v > 0.));
            for (maximum, level) in peak.iter_mut().zip(levels.sample_peak) {
                *maximum = maximum.max(level);
            }
        }
    }
    assert!(audible > 0, "no stereo signal observed");
    assert!(spectra > 0, "no spectrum observed");
    let playing = transport.state().0.track.map(|t| t.title.clone());
    println!(
        "Elapsed {:.3}s, non-silent reads {audible}, spectra {spectra}, sample peaks {peak:?}, playing {playing:?}",
        started.elapsed().as_secs_f64(),
    );
}
