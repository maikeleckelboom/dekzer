//! Opt-in phase measurements on the long elementary and interleaved streams.
use media_core::{MediaSource, PreparationCache};
use std::{
    cell::Cell,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

fn prepare(path: &Path, cache: &PreparationCache) -> io::Result<u64> {
    MediaSource::open(path)?
        .select_with_cache(None, Some(cache), &|| true)?
        .require_length()
}

#[test]
#[ignore = "one-hour elementary streams and a ten-minute interleaved WebM on DEKZER_CANCEL_CORPUS"]
fn preparation_phases() -> io::Result<()> {
    let root = PathBuf::from(std::env::var_os("DEKZER_CANCEL_CORPUS").unwrap());
    for name in ["long.aac", "long.mp3", "long.webm"] {
        let path = root.join(name);
        // Install the cancellation barrier after probe, inside the expensive phase.
        let index = name.ends_with(".webm");
        let mut latencies = Vec::new();
        for _ in 0..9 {
            let source = MediaSource::open(&path)?;
            let active = AtomicBool::new(true);
            let (ready, wait) = mpsc::sync_channel(1);
            std::thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let calls = Cell::new(0);
                    let alive = || {
                        calls.set(calls.get() + 1);
                        if calls.get() == 512 {
                            ready.send(()).unwrap();
                        }
                        active.load(Ordering::Acquire)
                    };
                    if index {
                        source.select_while(None, &alive).map(drop)
                    } else {
                        source.select(None)?.require_length_while(&alive).map(drop)
                    }
                });
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                let start = Instant::now();
                active.store(false, Ordering::Release);
                let error = worker.join().unwrap().unwrap_err();
                latencies.push(start.elapsed().as_micros());
                assert_eq!(error.kind(), io::ErrorKind::Interrupted);
            });
        }
        latencies.sort_unstable();
        let cache = PreparationCache::default();
        let start = Instant::now();
        let frames = prepare(&path, &cache)?;
        let cold = start.elapsed().as_micros();
        let start = Instant::now();
        assert_eq!(prepare(&path, &cache)?, frames);
        let reused = start.elapsed().as_micros();
        let target = frames * 9 / 10;
        if !index {
            let mut reader = MediaSource::open(&path)?.select(None)?;
            let calls = Cell::new(0);
            let error = reader
                .seek_while(target, &|| {
                    calls.set(calls.get() + 1);
                    calls.get() < 8
                })
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        }
        let mut reader =
            MediaSource::open(&path)?.select_with_cache(None, Some(&cache), &|| true)?;
        let start = Instant::now();
        reader.seek(target)?;
        assert_eq!(reader.next_block()?.unwrap().first_frame, target);
        println!(
            "{name} deep_seek_first_block_us={}",
            start.elapsed().as_micros()
        );
        println!(
            "{name} frames={frames} first_us={cold} reuse_us={reused} interrupted_us={latencies:?}"
        );
    }
    Ok(())
}
