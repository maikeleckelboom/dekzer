use super::*;
use kira::{AudioManager, AudioManagerSettings, Frame, sound::static_sound::StaticSoundData};

fn endpoint(id: &str) -> Endpoint {
    Endpoint {
        id: id.into(),
        name: "Identical display name".into(),
    }
}

#[test]
fn candidate_failure_and_retirement_before_first_use_preserve_the_same_voice() {
    let mut manager = AudioManager::<OutputBackend>::new(AudioManagerSettings::default()).unwrap();
    let voice = manager
        .play(StaticSoundData {
            sample_rate: 48_000,
            frames: (0..48_000)
                .map(|i| Frame::new(i as f32 / 48_000., 0.))
                .collect(),
            settings: Default::default(),
            slice: None,
        })
        .unwrap();
    let backend = manager.backend_mut();
    let mut first = Candidate::simulated(endpoint("a"), 48_000, 2);
    let mut stereo = vec![1.; 960];
    first.simulated.as_mut().unwrap().render(&mut stereo, None);
    assert!(stereo.iter().all(|sample| *sample == 0.));
    backend.commit(first).unwrap();
    backend.render_test_buffer(&mut stereo);
    let last_left = stereo[958];
    assert!(last_left > 0.009 && stereo[959] == 0.);

    let (refused, _callback, mut errors) =
        Candidate::new(endpoint("b"), backend.mix().unwrap(), None);
    for _ in 0..32 {
        errors.report(cpal::Error::new(ErrorKind::Xrun));
    }
    errors.report(cpal::Error::new(ErrorKind::DeviceNotAvailable));
    assert!(backend.commit(refused).is_err());
    assert_eq!(backend.active().unwrap().endpoint.id, "a");

    // Assign, lose the candidate before its next callback, then restore at
    // a different device rate and channel count without replacing the voice.
    let fence = std::cell::Cell::new(true);
    let obsolete = Candidate::simulated(endpoint("superseded"), 96_000, 6);
    assert!(
        !backend
            .commit_if(obsolete, || fence.replace(false))
            .unwrap()
    );
    assert!(backend.active().is_none());
    backend
        .commit(Candidate::simulated(endpoint("b"), 96_000, 6))
        .unwrap();
    backend.disconnect();
    assert!(backend.active().is_none());
    let (mut restored, callback, mut errors) = Candidate::new(
        endpoint("c"),
        MixConfig {
            sample_rate: 24_000,
            channels: 1,
            sample_format: SampleFormat::F32,
        },
        None,
    );
    restored.simulated = Some(callback);
    backend.commit(restored).unwrap();
    let mut mono = vec![0.; 240];
    backend.render_test_buffer(&mut mono);
    let step = mono[239] - mono[238];
    assert!((mono[0] - last_left / 2.).abs() < 0.00005);
    assert!((step - 1. / 48_000.).abs() < 0.000001);
    backend.render_test_buffer(&mut mono);
    assert!((voice.position() - 0.02).abs() < 0.001);
    assert_eq!(backend.diagnostics().rendered_frames, 480);
    assert!(backend.diagnostics().switch_gap_us.is_some());
    // A fatal error cuts off advancement at the next callback boundary, even
    // before the control thread has a chance to poll the error and disconnect.
    errors.report(cpal::Error::new(ErrorKind::StreamInvalidated));
    backend.render_test_buffer(&mut mono);
    assert!(mono.iter().all(|sample| *sample == 0.));
    assert_eq!(backend.diagnostics().rendered_frames, 480);
    assert_eq!(
        backend.pop_error().unwrap().kind(),
        ErrorKind::StreamInvalidated
    );
}

/// Run explicitly with Windows audio hardware. The test drives a muted voice
/// through every enumerated endpoint and returns to the default. Only zeros
/// reach the device. Timing describes callback handoff, not physical silence.
#[test]
#[ignore = "silent Windows hardware qualification"]
fn silent_wasapi_handoff() {
    let inventory = discover().unwrap();
    let default = inventory
        .default_id
        .as_ref()
        .and_then(|id| inventory.endpoints.iter().find(|e| &e.id == id))
        .expect("No default endpoint");
    let mut manager = AudioManager::<OutputBackend>::new(AudioManagerSettings {
        backend_settings: OutputSettings {
            silent: true,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let voice = manager
        .play(
            StaticSoundData {
                sample_rate: 48_000,
                frames: vec![Frame::ZERO; 48_000].into(),
                settings: Default::default(),
                slice: None,
            }
            .loop_region(..),
        )
        .unwrap();
    let backend = manager.backend_mut();
    let endpoints = std::iter::once(default)
        .chain(inventory.endpoints.iter().filter(|e| e.id != default.id))
        .chain(std::iter::once(default));
    let mut refused = Vec::new();
    for endpoint in endpoints {
        let start = Instant::now();
        let candidate = match Candidate::open(endpoint) {
            Ok(candidate) => candidate,
            Err(error) => {
                refused.push(format!("{}: {error:#}", endpoint.name));
                continue;
            }
        };
        let open = start.elapsed();
        let replacing = backend.active().is_some();
        backend.commit(candidate).unwrap();
        let deadline = Instant::now() + READY_TIMEOUT;
        let rate = backend.active().unwrap().sample_rate;
        while backend.diagnostics().rendered_frames < u64::from(rate / 20) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let config = backend.active().unwrap();
        let result = backend.diagnostics();
        println!(
            "endpoint {}, {} Hz, {} channels, CPAL period {:?}, silent prepare {:.1} ms, voice {:.4} s, diagnostics {result:?}",
            config.endpoint.name,
            config.sample_rate,
            config.channels,
            config.buffer_frames,
            open.as_secs_f64() * 1000.,
            voice.position()
        );
        if replacing {
            assert!(result.switch_gap_us.is_some());
        }
    }
    assert!(
        refused.is_empty(),
        "Could not exercise endpoints: {refused:?}"
    );
}
