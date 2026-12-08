//! The transport is real; only the inventory, driver-open results and device
//! callbacks are supplied by the test. No test changes Windows audio policy.
use super::*;
use crate::audio::Command;
use library_core::library::Track;

struct Devices {
    jobs: mpsc::Receiver<(u64, Job)>,
    replies: mpsc::SyncSender<(u64, Reply)>,
}

impl Devices {
    fn install(engine: &mut Engine) -> Self {
        let (jobs, receive) = mpsc::sync_channel(1);
        let (send, results) = mpsc::sync_channel(1);
        engine.routes = Some(Routing::new(jobs, results, Default::default(), None));
        Self {
            jobs: receive,
            replies: send,
        }
    }

    fn survey(&self, engine: &mut Engine, devices: &[&str], default: &str) {
        engine.routes.as_mut().unwrap().next_survey = Instant::now();
        engine.poll_routes().unwrap();
        let (generation, Job::Survey(active)) = self.jobs.try_recv().unwrap() else {
            panic!("expected survey")
        };
        let mix = active.and_then(|_| engine.device.as_mut().unwrap().backend_mut().mix());
        self.replies
            .send((
                generation,
                Reply::Survey(Ok((
                    output::Inventory {
                        endpoints: devices.iter().map(|id| endpoint(id)).collect(),
                        default_id: Some(default.into()),
                    },
                    mix,
                ))),
            ))
            .unwrap();
        engine.poll_routes().unwrap();
    }

    fn opening(&self, expected: &str) -> u64 {
        let (generation, Job::Open { endpoint: e, .. }) = self.jobs.try_recv().unwrap() else {
            panic!("expected device open")
        };
        assert_eq!(e.id, expected);
        generation
    }

    fn opened(&self, engine: &mut Engine, generation: u64, id: &str, rate: u32, channels: u16) {
        let candidate = output::Candidate::simulated(endpoint(id), rate, channels);
        self.replies
            .send((generation, Reply::Open(Ok(Box::new(candidate)))))
            .unwrap();
        engine.poll_routes().unwrap();
    }
}

fn endpoint(id: &str) -> Endpoint {
    Endpoint {
        id: id.into(),
        name: "USB Audio".into(),
    }
}

fn explicit(id: &str) -> OutputPolicy {
    OutputPolicy::Device {
        id: id.into(),
        name: endpoint(id).name,
    }
}

fn active(engine: &Engine) -> Option<&str> {
    engine
        .status
        .output
        .active
        .as_ref()
        .map(|a| a.endpoint.id.as_str())
}

#[test]
fn unavailable_selection_refusal_and_stale_open_never_redirect_the_session() {
    let mut engine = Engine::default();
    let devices = Devices::install(&mut engine);
    engine
        .command(Command::SelectOutput(explicit("absent")))
        .unwrap();
    devices.survey(&mut engine, &["a", "b"], "a");
    assert_eq!(active(&engine), None);
    assert_eq!(engine.status.output.phase, OutputPhase::Unavailable);
    assert!(devices.jobs.try_recv().is_err());

    engine
        .command(Command::SelectOutput(OutputPolicy::SystemDefault))
        .unwrap();
    devices.survey(&mut engine, &["a", "b"], "a");
    devices.opened(&mut engine, devices.opening("a"), "a", 48_000, 2);
    devices.survey(&mut engine, &["a", "b"], "b");
    let late = devices.opening("b");
    engine
        .command(Command::SelectOutput(explicit("c")))
        .unwrap();
    devices.opened(&mut engine, late, "b", 48_000, 2);
    assert_eq!(active(&engine), Some("a"));
    // The superseding request issued a fresh survey on receipt of the stale open.
    let (generation, Job::Survey(_)) = devices.jobs.try_recv().unwrap() else {
        panic!("expected replacement survey")
    };
    devices
        .replies
        .send((
            generation,
            Reply::Survey(Ok((
                output::Inventory {
                    endpoints: ["a", "b", "c"].map(endpoint).into(),
                    default_id: Some("b".into()),
                },
                None,
            ))),
        ))
        .unwrap();
    engine.poll_routes().unwrap();
    let attempt = devices.opening("c");
    devices
        .replies
        .send((attempt, Reply::Open(Err(anyhow::anyhow!("driver refused")))))
        .unwrap();
    engine.poll_routes().unwrap();
    assert_eq!(active(&engine), Some("a"));
    assert_eq!(engine.status.output.phase, OutputPhase::Failed);
    assert_eq!(engine.status.output.policy, explicit("c"));
    engine.command(Command::RetryOutput).unwrap();
    devices.survey(&mut engine, &["a", "b", "c"], "b");
    devices.opened(&mut engine, devices.opening("c"), "c", 44_100, 1);
    assert_eq!(active(&engine), Some("c"));
    devices.survey(&mut engine, &["a", "b"], "b");
    assert_eq!(active(&engine), None);
    assert!(devices.jobs.try_recv().is_err());
    devices.survey(&mut engine, &["b", "c"], "b");
    devices.opened(&mut engine, devices.opening("c"), "c", 96_000, 6);
    let restored = engine.status.output.active.as_ref().unwrap();
    assert_eq!((restored.sample_rate, restored.channels), (96_000, 6));
    // Windows can change the mix on the same live ID without first
    // reporting a stream error. Drive the survey and admission separately.
    engine.routes.as_mut().unwrap().next_survey = Instant::now();
    engine.poll_routes().unwrap();
    let (generation, Job::Survey(Some(_))) = devices.jobs.try_recv().unwrap() else {
        panic!("expected active survey")
    };
    let mut mix = engine.device.as_mut().unwrap().backend_mut().mix().unwrap();
    mix.sample_rate = 48_000;
    devices
        .replies
        .send((
            generation,
            Reply::Survey(Ok((
                output::Inventory {
                    endpoints: vec![endpoint("c")],
                    default_id: None,
                },
                Some(mix),
            ))),
        ))
        .unwrap();
    engine.poll_routes().unwrap();
    devices.opened(&mut engine, devices.opening("c"), "c", 48_000, 6);
    assert_eq!(
        engine.status.output.active.as_ref().unwrap().sample_rate,
        48_000
    );
}

#[test]
fn cue_voice_cursor_history_and_paused_seek_survive_stream_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("disc.wav");
    media_core::fixtures::stereo_wav(&path, 8_000, 16_000);
    let sheet = dir.path().join("disc.cue");
    std::fs::write(&sheet, "FILE disc.wav WAVE\nTRACK 01 AUDIO\nTITLE First\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nTITLE Second\nINDEX 01 00:01:00").unwrap();
    let tracks: Vec<Arc<Track>> = library_core::cue::read(&sheet)
        .unwrap()
        .into_iter()
        .map(Arc::new)
        .collect();
    let database = dir.path().join("library.sqlite3");
    let (writer, _) = library_core::listening::Writer::spawn(database.clone());
    let mut engine = Engine {
        volume: 0.4,
        listening: Some(writer.clone()),
        ..Default::default()
    };
    let devices = Devices::install(&mut engine);
    engine
        .command(Command::SelectOutput(explicit("a")))
        .unwrap();
    engine
        .command(Command::Play(tracks.into_iter().collect(), 0))
        .unwrap();
    devices.survey(&mut engine, &["a", "b"], "b");
    devices.opened(&mut engine, devices.opening("a"), "a", 48_000, 2);
    let source = engine.voice.as_ref().unwrap().state.clone();
    crate::audio::tests::await_queued_fixture(engine.voice.as_ref().unwrap(), 16_000);
    let render = |e: &mut Engine, n| {
        e.device
            .as_mut()
            .unwrap()
            .backend_mut()
            .render_test_buffer(&mut vec![0.; n]);
        e.tick().unwrap();
    };
    render(&mut engine, 48_000);
    let held = engine.status.position;
    assert!((held - 0.5).abs() < 0.002);
    let identity = engine.status.playback_identity();
    let queue = engine.queue.revision;
    engine.output_error(kira::backend::cpal::cpal::Error::new(
        kira::backend::cpal::cpal::ErrorKind::DeviceNotAvailable,
    ));
    engine.tick().unwrap();
    assert!(engine.status.playing && !engine.status.output_advancing);
    assert_eq!(engine.status.position, held);
    assert_eq!(engine.status.playback_identity(), identity);
    let rows = || {
        writer.barrier().unwrap();
        library_core::store::Store::open(&database)
            .unwrap()
            .history_page((i64::MIN, i64::MAX), "", true, None)
            .unwrap()
    };
    engine.command(Command::Volume(0.)).unwrap();
    let capture = engine.signal.pcm();
    let _capture_demand = capture.subscribe();
    let before = rows();
    assert_eq!(before.len(), 1);
    assert!((before[0].credited_us as f64 / 1e6 - held).abs() < 0.000002);
    let (generation, Job::Survey(_)) = devices.jobs.try_recv().unwrap() else {
        panic!("expected loss survey")
    };
    devices
        .replies
        .send((
            generation,
            Reply::Survey(Ok((
                output::Inventory {
                    endpoints: vec![endpoint("a"), endpoint("b")],
                    default_id: Some("b".into()),
                },
                None,
            ))),
        ))
        .unwrap();
    engine.poll_routes().unwrap();
    devices.opened(&mut engine, devices.opening("a"), "a", 24_000, 1);
    assert!(Arc::ptr_eq(&source, &engine.voice.as_ref().unwrap().state));
    assert_eq!(rows()[0].credited_us, before[0].credited_us);
    render(&mut engine, 16_800);
    let mut muted_blocks = 0;
    capture.drain(|block| {
        assert!(
            block
                .frames
                .iter()
                .all(|frame| *frame == media_core::StereoFrame::ZERO),
            "a suspended pre-mute ramp reached the replacement endpoint"
        );
        muted_blocks += 1;
    });
    assert!(muted_blocks > 0);
    assert_eq!(engine.chapter, 1);
    assert!((engine.status.position - 0.2).abs() < 0.002);
    let chapter = engine.status.entry;
    engine.command(Command::SetPlaying(false)).unwrap();
    engine
        .command(Command::SelectOutput(explicit("b")))
        .unwrap();
    devices.survey(&mut engine, &["a", "b"], "a");
    devices.opened(&mut engine, devices.opening("b"), "b", 44_100, 2);
    render(&mut engine, 4_410);
    assert_eq!(engine.status.entry, chapter);
    assert_eq!(engine.queue.revision, queue + 1); // natural CUE chapter progression
    assert!(!engine.status.playing && engine.voice.is_none());
    let heard = rows();
    assert_eq!(heard.len(), 2);
    let credited: i64 = heard.iter().map(|row| row.credited_us).sum();
    assert!((credited - 1_200_000).abs() < 2_000);
    engine
        .command(Command::SeekTo(crate::audio::Seconds(0.35)))
        .unwrap();
    engine.command(Command::Volume(0.)).unwrap();
    devices.survey(&mut engine, &["a"], "a");
    devices.survey(&mut engine, &["a", "b"], "a");
    devices.opened(&mut engine, devices.opening("b"), "b", 48_000, 6);
    assert_eq!(engine.volume, 0.);
    assert_eq!(engine.status.position, 0.35);
    assert!(!engine.status.playing && engine.voice.is_none());
    assert_eq!(
        rows().iter().map(|row| row.credited_us).sum::<i64>(),
        credited
    );
}
