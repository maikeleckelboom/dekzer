//! Worker timings on an explicitly supplied, generated local fixture.
use crate::{library::Track, playback_reader::PlaybackReader};
use kira::sound::streaming::Decoder;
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
        pass.returned_pcm_bytes += block.capacity() * size_of::<kira::Frame>();
        black_box(&block);
    }
    assert_eq!(pass.frames, reader.num_frames());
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
#[ignore = "optimized worker comparison on DISQRO_MEDIA_BENCH_SOURCE"]
fn media_worker_costs() {
    let path = PathBuf::from(std::env::var_os("DISQRO_MEDIA_BENCH_SOURCE").unwrap());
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
        let target = reader.num_frames() / 101 * ((i * 37) % 101);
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
