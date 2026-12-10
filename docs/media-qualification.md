# Media Core qualification

The [independent correction report](media-correction-qualification.md) records the current PR qualification. The measurements below are the original integration baseline used for that comparison.

Windows 11 x64 build 26300, Ryzen 7 8845HS, Rust 1.99.1 and FFmpeg 8.1.1. Baseline production main was `01d609dc`. The private Waveform Native dependency and its Windows presentation patch remained pinned to `c0c765e4`. Release and qualification players used separate output directories. All Windows application journeys used new profiles, silent audio and private desktops.

## Compatibility and independent reuse

The Windows runner passed **45 cases**. Thirty-seven compared complete PCM with FFmpeg and also checked six reads against uninterrupted PCM. Six exercised expected rejections. The remaining two checked FLAC text plus embedded artwork, and a known final sample in a sparse RF64 larger than 4 GiB. The two-second generated source contains distinct left and right signals. ADPCM, raw MPEG and ADTS have format-specific coded lengths. The ISO BMFF reference comparison clips the reference decoder to the authored end. The 45 cases cover distributions of containers, streams and error cases, not 45 distinct formats. [Per-case results](evidence/media-core/corpus.json) · [Matrix](media-compatibility.md)

The independent consumer and three same-reader API tests built in Ubuntu 26.04 under WSL from a separate copy of the package, the public dependency lock entries and the pinned Rust toolchain. These tests included replacing an opened pathname, preserving independent cursors, repeated backward and forward seeks, endpoint handling, channel weights, explicit versus automatic admission and cancellation. The Linux executable passed the 44-case corpus preceding WavPack checksum enforcement. On the final decoder it passed the complete positive WavPack comparison and rejected a deliberately damaged checksum. The WSL runs used the same Windows FFmpeg executable as their reference through interop.

The original product's additional AAC stress signal produces larger history-dependent differences on fast seeks. On both main and the candidate the maximum absolute difference at frame 20,000 was 0.147037. On the candidate the 1,024-frame comparison had RMS error 0.01635 at the requested coordinate versus at least 0.06440 for either adjacent coordinate. Complete sequential decoding of that signal differed from FFmpeg by at most 0.000011. Sample-for-sample analysis of AAC should decode from the origin. These signal-dependent results qualify the smaller error observed in the normal corpus.

The locked workspace suite passed **258 Dekzer tests and three core contract tests**. Nineteen opt-in product workloads are outside the default suite. Separate runs covered encoded-format playback/seeking, source-worker performance, long-file waveform analysis and the six-figure catalog. Tests for queue occurrences, identity, CUE chapter joins, mixed source rates, saved state, stale source evidence and waveform agreement remained part of the product suite.

## Native Windows

| Explicit asset | Saved position | Decoded packets over first three trace intervals | Detected format |
| --- | ---: | ---: | --- |
| FLAC | 3.012 s | 31 | FLAC |
| MP4 with video | 3.112 s | 140 | AAC |
| Extensionless FLAC | 3.112 s | 32 | FLAC |
| 5.1 WAV | 3.112 s | 126 | WAV |
| WavPack | 3.090 s | 6 | WAVPACK |

Each player opened the requested asset at 144 DPI, registered both decoder activity and render callbacks, and saved a positive position on that same asset. All five traces had zero device and decode errors. The initial MP4 trial exposed a second folder scan dropping the explicit item. A focused projection test and the successful native repeat cover the correction. [Native data](evidence/media-core/native-final.json) · [Rendered MP4 playback](evidence/media-core/explicit-mp4.png)

The private waveform journey crossed CUE boundaries in both directions, checked held and canceled gestures, changed zoom, and restored after minimization. It observed 391 rendered movements and one scrub reader open. Pointer-to-render latency was 2.715 ms at p95. Maximum pointer-to-audio-callback observation was 10.015 ms. The catalog journey navigated 40,960 tracks and 4,400 folders during CUE playback. [Scrub measurements](evidence/media-core/scrub.json) · [Catalog measurements](evidence/media-core/catalog.json)

## Release comparison

The 10-minute FLAC workload contains 57.6 million stereo frames at 96 kHz and 24-bit precision. The full-CD image contains 74 minutes of 44.1 kHz PCM and 15 CUE chapters. The table uses the median of the three trial medians for worker operations, with 31 opens and 101 nonmonotonic seek/read pairs per trial. Waveform rows are single cold/warm pairs.

| Workload | Production main | Media Core |
| --- | ---: | ---: |
| Open selected reader | 53 µs | 79 µs |
| Open through first decoded stereo block | 74 µs | 99 µs |
| Read track metadata | 38 µs | 125 µs |
| Random seek through next PCM block | 98 µs | 98 µs |
| Decode entire 10-minute mix | 343 ms | 341 ms |
| Four independent concurrent decodes | 412 ms | 368 ms |
| Worker test process CPU / wall time | 1,969 / 800 ms | 1,812 / 757 ms |
| Kira output vectors and aggregate capacity per full decode | 25,000 / 460,800,000 bytes | 25,000 / 460,800,000 bytes |
| Mix complete waveform, cold / warm | 1,799 / 1.71 ms | 1,830 / 1.61 ms |
| Disc complete waveform, cold / warm | 4,301 / 14.76 ms | 4,072 / 15.68 ms |

Content probing and metadata are measurably more expensive. The candidate metadata path identifies the decoder and independently reads optional descriptive fields. The shared PCM buffer adds a conversion stage before Kira's existing vector boundary. Both executables retained the same waveform geometry digests, overview memory and SQLite evidence sizes on both workloads. FFmpeg's three decode-to-f32-null comparisons on the mix took 296–312 ms and approximately 25 MiB peak working set. That CLI comparison includes different threading and output plumbing. [Trial measurements](evidence/media-core/benchmark.json)

On the 100,089-track synthetic CUE collection, discovery took 739 ms on main and 761 ms on the candidate in the serial qualification runs, about 135,400 versus 131,600 tracks/s. Grouping took 34.7 and 33.9 ms. The fixture intentionally represents 1,011 albums with 99 chapters each and empty backing WAV files. It measures directory/CUE projection and catalog scaling. It does not measure throughput for 100,089 distinct healthy audio sources. The worker benchmark's separate single-file metadata measurements cover that additional cost. [Catalog and encoded workload output](evidence/media-core/catalog-and-encoded.json)

The baseline and candidate worker tests use the same test body and generated source. The baseline build uses the original reader type in that instrumentation. The production comparison excludes qualification features. Executable size increased from 50,215,936 to 50,698,752 bytes, or 482,816 bytes (0.96%). The candidate production SHA-256 is `dab52131e5f9654d1dc2f89f72dbdbbc13dbe97f399d171ebe1e4e73885c2d9b`. No codec DLL, FFmpeg executable or optional component is installed by the change.

One native FLAC launch reached its first window in 406 ms on main and 328 ms on the candidate. Peak working sets in those short sessions were 109.5 and 101.3 MiB, respectively. Both had an active silent render callback and decoder activity in the first one-second trace interval. A single launch cannot establish a startup speedup. Physical time to audible output, listening quality at an actual endpoint, whole-process allocator call counts and an installer package were not measured. The worker benchmark reports allocated Kira output-vector capacity. Decoder internals and allocator overhead are additional. [Baseline launch](evidence/media-core/baseline-journey.json) · [Candidate launches](evidence/media-core/native-final.json)

## Reproduction

```powershell
cargo test --workspace --locked
cargo clippy --workspace --locked --all-targets --all-features -- -D warnings
cargo fmt --all -- --check
python tools/check_names.py
typos .
cargo build --locked --release
cargo build --locked --release -p media-core --example inspect
python -B tools/qualify_media.py target/release/examples/inspect.exe NEW_CORPUS
cargo test --release --locked -p audio-core --lib tests::encoded_formats_open_decode_and_seek -- --exact --ignored --nocapture
cargo test --release --locked six_figure_collection_projection -- --ignored --nocapture
cargo build --locked --release --features qualification --target-dir .local/native
python -B tools/qualify_media_playback.py .local/native/release/dekzer-qualification.exe NEW_PROFILE_ROOT AUDIO_FILES
python -B tools/qualify_waveform_scrub.py .local/native/release/dekzer-qualification.exe NEW_SCRUB_RUN
python -B tools/qualify_catalog_playback.py .local/native/release/dekzer-qualification.exe TEST_EXECUTABLE NEW_CATALOG_RUN
```

Use a new output directory per run. The corpus tool retains inputs and a JSON result for each case. The Windows large-file case uses NTFS sparse-file control. The native tools require the existing Python image and accessibility tooling. Supply files of at least ten seconds for the three-interval native observer. The standalone package also builds outside the Dekzer workspace with CMake and a C/C++ compiler for the pinned libopus dependency.

To repeat the worker and waveform comparison use `python -B tools/benchmark_media.py BASELINE_TEST CANDIDATE_TEST FIXTURE_DIRECTORY NEW_RESULTS`. The tool generates matching FLAC and CUE workloads if the fixture directory does not exist. In a disposable baseline checkout, add the opt-in `src/playback/media_bench.rs` test module and map its `PlaybackReader` import to `recording::Recording`. Both executables come from `cargo test --locked --release --no-run`. The three worker trials alternate execution order. Each waveform run uses its own initially empty cache and then reads it warm.

Remaining coverage gaps include installation and shell associations, a real shell drag gesture, installed third-party player timing, protected media, unqualified profiles in the matrix, large-file variants other than RF64, and long or heavily interleaved WebM startup economics. Metadata and artwork coverage varies by container. FFmpeg and the two operating systems provide independent evidence about decoding and portability, but the native libopus path shares upstream codec technology with the reference build.
