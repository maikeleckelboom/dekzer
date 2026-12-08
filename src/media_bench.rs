//! Worker timings on an explicitly supplied, generated local fixture.
use library_core::library::Track;
use library_core::playback_reader::PlaybackReader;
use std::{hint::black_box, path::PathBuf, time::Instant};

#[derive(Default, Debug)]
struct Pass {
    frames: usize,
    packets: usize,
    returned_pcm_bytes: usize,
}

fn decode(track: &Track) -> Pass {
    let mut reader = PlaybackReader::open(track, None).unwrap();
    let mut pass = Pass::default();
    loop {
        let block = reader.decode().unwrap();
        if block.is_empty() {
            break;
        }
        pass.frames += block.len();
        pass.packets += 1;
        pass.returned_pcm_bytes += block.capacity() * size_of::<media_core::StereoFrame>();
        black_box(&block);
    }
    assert_eq!(pass.frames, reader.frames());
    pass
}

fn distribution(mut values: Vec<u128>) -> [u128; 3] {
    values.sort_unstable();
    [
        values[values.len() / 2],
        values[(values.len() - 1) * 95 / 100],
        *values.last().unwrap(),
    ]
}

#[test]
#[ignore = "optimized worker comparison on DEKZER_MEDIA_BENCH_SOURCE"]
fn media_worker_costs() {
    let path = PathBuf::from(std::env::var_os("DEKZER_MEDIA_BENCH_SOURCE").unwrap());
    let track = Track::file(path);
    let mut opens = Vec::new();
    let mut tags = Vec::new();
    let mut first = Vec::new();
    for _ in 0..31 {
        let start = Instant::now();
        let mut reader = PlaybackReader::open(&track, None).unwrap();
        opens.push(start.elapsed().as_micros());
        assert!(!reader.decode().unwrap().is_empty());
        first.push(start.elapsed().as_micros());
        let start = Instant::now();
        assert!(track.clone().read_tags());
        tags.push(start.elapsed().as_micros());
    }
    let mut reader = PlaybackReader::open(&track, None).unwrap();
    let mut seeks = Vec::new();
    for i in 0..101 {
        let target = reader.frames() / 101 * ((i * 37) % 101);
        let start = Instant::now();
        reader.seek(target).unwrap();
        assert!(!reader.decode().unwrap().is_empty());
        seeks.push(start.elapsed().as_micros());
    }
    let start = Instant::now();
    let pass = decode(&track);
    let solo = start.elapsed();
    let start = Instant::now();
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4).map(|_| scope.spawn(|| decode(&track))).collect();
        for worker in workers {
            assert_eq!(worker.join().unwrap().frames, pass.frames);
        }
    });
    println!(
        "open_us {:?} first_pcm_us {:?} metadata_us {:?} seek_pcm_us {:?} solo_ms {} four_ms {} {pass:?}",
        distribution(opens),
        distribution(first),
        distribution(tags),
        distribution(seeks),
        solo.as_millis(),
        start.elapsed().as_millis()
    );
}

#[test]
#[ignore = "healthy independent files from the generated compatibility corpus"]
fn mixed_file_metadata() {
    let corpus = PathBuf::from(std::env::var_os("DEKZER_MEDIA_CORPUS").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Music");
    std::fs::create_dir(&folder).unwrap();
    let formats = [
        "audio.flac",
        "audio.mp3",
        "audio.opus",
        "apple.m4a",
        "aac.m4b",
        "pcm.wave",
        "audio.aiff",
        "audio.wv",
        "linear.caf",
        "audio.au",
        "audio.webm",
        "audio.aac",
    ];
    let mut files = Vec::new();
    for i in 0..20 {
        for name in formats {
            let path = folder.join(format!("{i}-{name}"));
            std::fs::copy(corpus.join(name), &path).unwrap();
            files.push(path);
        }
    }
    let headers = Instant::now();
    for path in &files {
        let mut track = Track::file(path.clone());
        assert!(matches!(
            track.read_tags_while(&|| true).unwrap(),
            library_core::library::TagRead::Complete
        ));
        assert!(track.duration.unwrap() > 1.);
        black_box(track);
    }
    println!(
        "independent_header_files={} elapsed_us={}",
        files.len(),
        headers.elapsed().as_micros()
    );
    let cache = library_core::cache::Cache::open(temp.path()).unwrap();
    for warm in [false, true] {
        let start = Instant::now();
        let mut hits = 0;
        for path in &files {
            let revision = library_core::cache::Revision::read(path).unwrap();
            let track = if let Some(track) = cache.tags(path, &revision.stamp) {
                hits += 1;
                track
            } else {
                let mut track = Track::file(path.clone());
                assert!(
                    matches!(
                        track.read_tags_while(&|| true).unwrap(),
                        library_core::library::TagRead::Complete
                    ),
                    "{}",
                    path.display()
                );
                cache.store_tags(&track, &revision).unwrap();
                track
            };
            assert!(track.duration.unwrap() > 1.0);
            black_box(track);
        }
        assert_eq!(hits, if warm { files.len() } else { 0 });
        println!(
            "mixed_files={} formats={} hits={hits} elapsed_us={}",
            files.len(),
            formats.len(),
            start.elapsed().as_micros()
        );
    }
}

#[test]
#[ignore = "long ADTS, headerless MPEG and interleaved WebM on DEKZER_CANCEL_CORPUS"]
fn preparation_responsiveness() {
    use crate::audio::{Command, Transport};
    use std::{
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::Duration,
    };
    let root = PathBuf::from(std::env::var_os("DEKZER_CANCEL_CORPUS").unwrap());
    crate::audio::qualify_silently();
    for name in ["long.aac", "long.mp3", "long.webm"] {
        let track = Track::file(root.join(name));
        let mut latencies = Vec::new();
        for _ in 0..9 {
            let active = AtomicBool::new(true);
            let (ready, wait) = mpsc::sync_channel(0);
            std::thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let calls = std::cell::Cell::new(0usize);
                    PlaybackReader::open_while(&track, None, &|| {
                        calls.set(calls.get() + 1);
                        if calls.get() == 32 {
                            ready.send(()).unwrap();
                        }
                        active.load(Ordering::Acquire)
                    })
                });
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                let at = Instant::now();
                active.store(false, Ordering::Release);
                let result = worker.join().unwrap();
                latencies.push(at.elapsed().as_micros());
                assert_eq!(
                    result
                        .err()
                        .unwrap()
                        .downcast_ref::<std::io::Error>()
                        .unwrap()
                        .kind(),
                    std::io::ErrorKind::Interrupted
                );
            });
        }
        let player = Transport::new(0., None, None);
        let control = player.sender();
        let play = || {
            Command::Play(
                [track.clone(), Track::file(root.join("next.wav"))]
                    .into_iter()
                    .collect(),
                0,
            )
        };
        control.send(play()).unwrap();
        std::thread::sleep(Duration::from_millis(3));
        let at = Instant::now();
        control.send(Command::Step(1)).unwrap();
        while player
            .state()
            .0
            .track
            .as_ref()
            .is_none_or(|t| !t.source.ends_with("next.wav"))
            || !player.state().0.playing
        {
            assert!(
                at.elapsed() < Duration::from_secs(5),
                "Next {:?}",
                player.state().0.error
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        let next_ms = at.elapsed().as_millis();
        for _ in 0..8 {
            control.send(play()).unwrap();
        }
        let at = Instant::now();
        control.send(Command::Stop).unwrap();
        let receipt = control.snapshot().unwrap().unwrap();
        assert_eq!(receipt.queue.current, Some(0));
        assert_eq!(receipt.position, 0.);
        assert!(!player.state().0.playing);
        let stop_us = at.elapsed().as_micros();
        control.send(play()).unwrap();
        std::thread::sleep(Duration::from_millis(3));
        let at = Instant::now();
        assert!(control.snapshot().unwrap().is_some());
        println!(
            "{name} preparation_cancel_us {:?} next_ms {next_ms} rapid_stop_receipt_us {stop_us} shutdown_receipt_us {}",
            distribution(latencies),
            at.elapsed().as_micros()
        );

        control.send(play()).unwrap();
        let started = Instant::now();
        let duration = loop {
            let status = player.state().0;
            if status.playing
                && status.presentation.is_some()
                && status
                    .track
                    .as_ref()
                    .is_some_and(|t| t.source == track.source)
            {
                break status.duration;
            }
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "Long source did not start"
            );
            std::thread::sleep(Duration::from_millis(1));
        };
        control
            .send(Command::SeekTo(crate::audio::Seconds(duration * 0.9)))
            .unwrap();
        std::thread::sleep(Duration::from_millis(3));
        let at = Instant::now();
        control
            .send(Command::SeekTo(crate::audio::Seconds(12.)))
            .unwrap();
        loop {
            let status = player.state().0;
            if status.playing
                && status.presentation.is_some()
                && (12.0..13.0).contains(&status.position)
            {
                break;
            }
            assert!(
                at.elapsed() < Duration::from_secs(5),
                "Superseding seek did not reach its position"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        println!(
            "{name} superseding_seek_to_playing_us={}",
            at.elapsed().as_micros()
        );
        control.send(Command::Stop).unwrap();
        control.snapshot().unwrap();
    }
}
