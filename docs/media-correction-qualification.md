# Independent Media Core qualification

PR #49 continues on `integrate/media-core`. The comparison baseline is production main `01d609dc`. The first PR qualification is preserved in the [original measurements](media-qualification.md). Windows native tests used disposable profiles on private desktops with silent audio. The standalone Linux consumer ran under WSL with the same FFmpeg reference through interop.

## Preparation and ordering

The review found unconditional selection and exact-length resolution on the transport worker. A long initial probe, an elementary packet scan or indexing interleaved video could hold up a newer command. Dekzer now propagates request ownership through classification, discovery, program resolution, source description, analysis, scrub and transport preparation. Stop, Next, Play, pause and shutdown interrupt superseded work. An accepted adjacent seek to the same occurrence or program also cancels preparation of its running predecessor. A queue action between seeks seals that ordering boundary. A full command channel preserves the current request when rejecting a new command. Queue changes retain their FIFO positions. Workers check ownership before publishing or starting a voice. The renderer continues to consume prepared audio.

A shared two-entry cache reuses completed packet indexes or exact counts for the same open-file identity, revision and selected stream. Decoders retain independent cursors. The phase test interrupts each packet walk after at least 512 predicate checks and records the time until the worker joins. The product test interrupts preparation through `PlaybackReader`, then exercises Next, eight rapid Play commands followed by Stop, and a shutdown snapshot during another preparation. It also replaces a deep seek with a seek to 12 seconds and waits for the new voice there.

| Source | First / reused preparation | Packet walk cancel, median / max | Next to playing | Eight Plays then Stop receipt | Shutdown receipt |
| --- | ---: | ---: | ---: | ---: | ---: |
| One-hour ADTS | 31.72 / 0.57 ms | 76 / 107 µs | 67 ms | 51 µs | 79 µs |
| One-hour headerless VBR MPEG | 23.01 / 0.17 ms | 60 / 87 µs | 48 ms | 147 µs | 79 µs |
| Ten-minute interleaved WebM | 17.18 / 0.26 ms | 53 / 83 µs | 49 ms | 36 µs | 54 µs |

A deep seek plus the first PCM block took 17.33 ms, 12.12 ms, 1.15 ms for the three sources in table order. The two elementary-stream seeks also returned Interrupted when canceled inside provider I/O. The superseding seek reached 12 seconds with a new playing voice in 1.52 ms, 1.03 ms, 1.55 ms, respectively.

These are local worker and command receipt timings. Next includes opening the silent endpoint and waiting for the selected track to report playing. The timings do not bound an operating-system read or an indivisible codec call. An independent Linux run reading the same files through WSL’s Windows filesystem mount also passed. Its nine cancellation trials per source took 0.64–1.36 ms, illustrating how the filesystem path affects responsiveness. The normal suite also rejected obsolete navigation generations, changed waveform sources and late detail pages. A private native test superseded a delayed reveal, switched browsers and closed its originating browser.

## Explicit admission and personal data

Explicit admission previously traveled with an activation or reveal. An ordinary return to the folder could lose the row even when playback and the logical track identity still worked. A physical folder visit now stores the admitted source. Its tree, list and rows resolve the same path on refresh, Back/Forward, Show in Files and workspace restore. Automatic collection scans keep the existing extension policy. The current data model retains Ratings, Favorites, playlists, queue entries, listening history and existing CUE identities.

Six CLI launches and twelve drop/restart processes passed at 144 DPI. The CLI traces showed decode and render callbacks on all six assets, zero device or decode errors and saved transport progress of 3.04–3.12 seconds. The assets were audio-bearing MP4, extensionless FLAC, native FLAC, 5.1 WAV, WavPack and FLAC with a misleading .txt suffix. The separate scrub journey recorded 388 movements, 1 reader open, 4.18 ms p95 pointer-to-deck time and 9.42 ms maximum pointer-to-audio callback time. The catalog journey navigated 40,960 tracks and 4,400 folders during playback.

Each native asset was opened by the Windows player with its real command-line argument. A separate real-window test submitted file-drop events at GPUI’s platform input boundary, visited Favorites, exercised the Show in Locations command, navigated Back and Forward, refreshed and reopened the persisted workspace in a second process. Those runs verified the selected source, playback progress and paused queue restoration. Explorer’s OLE drag source and shell associations remain unexercised. The rendered player shows the misleadingly named source selected and identified as FLAC. [Windows playback capture](evidence/media-core/explicit-flac-txt.png)

The store regression separately verifies the same track IDs, playlist membership, Favorite, rating and physical availability after collection rescan and database reopen. A CUE referencing an explicitly named file opened through the same reader.

## Public API and seek guarantees

Known encoding, registered decoder, selectable container timing and reference-qualified playback are distinct. The offline tests identify Matroska AC-3 without a decoder and Matroska AAC with a registered decoder. Selection returns `Unsupported` for both combinations. Stream properties describe the provider’s timebase, starting timestamp, structured channel layout, coded precision and available profile independently. See the [consumer contracts](media-core.md) and [qualified matrix](media-compatibility.md).

The 48 kHz headerless VBR fixture reports 39,168 estimated frames and produces 40,320 frames. The resume test also exposed a cold packet count of 41,472. The pinned demuxer included its estimated tail trim in the packet’s reported block duration. The core now counts coded samples from the MPEG layer and version. Cold length resolution, subsequent full decode and uninterrupted decode agree on both MPEG-1 and a 24 kHz MPEG-2 fixture. A paused queue restored at frame 39,700 keeps that position through resume. At the measured endpoint the selected track replays from its origin. Matroska FLAC with an unspecified source sample count remains open-ended until measured.

At frame 20,000 of the AAC stress signal the fast 1,024-frame window differed from sequential output by 0.147037 peak and 0.016349 RMS. Moving the comparison one frame in either direction raised RMS to at least 0.064402. Production main already exhibited the same peak error. Reading the window with `reconstruct_while` reproduced the sequential PCM exactly. Fast seeking uses bounded codec preroll. Reconstructing decoder history from the origin trades prefix decoding time for reproducibility with the same decoder. State checkpoints would need a provider-supported way to save and restore codec history, such as filter state or an MPEG bit reservoir. The display waveform and scrub paths retain fast positioning. Editing and sample-based analysis can select origin reconstruction explicitly.

## Compatibility and parser checks

The default Rust gate reads twelve versioned fixtures totaling 90,136 bytes and requires no FFmpeg installation. Seven encoded fixtures check full lengths, seek errors against format-specific tolerances, endpoints, repeated same-reader seeks and exact reconstruction from the origin. Extended WAV fixtures check integer samples. Other tests cover cancellation, invalidation on revision changes, identification and truncated input. The existing source contracts exercise opened-object identity, independent cursors and multichannel mixing.

Both independent consumers passed all 45 extended cases, including the sparse RF64 over 4 GiB. A separate ten-minute VP8/Opus WebM decoded 28,800,000 frames. Its maximum absolute difference from FFmpeg on normalized PCM was 0.000167. The worst difference between six fast seek windows and uninterrupted output was below 0.000001.

RF64 and BW64 check declared extents and the presence of ancillary size tables. Unsupported tables return an error. Wave64 validates chunk sizes and alignment. AU checks offset, encoding, declared data length and frame alignment. WavPack validates source precision and block bounds, checks the decoded checksum and polls while seeking through headers. Its ceiling is 8 MiB for the declared WavPack chunk size and 524,288 frames per block. Matroska Opus validates element widths and parent extents, caps selected packets at one million and polls throughout the index walk. A malformed-input test suite and bounded reads cover these supported paths. The recorded matrix identifies unqualified combinations.

## Metadata and optimized comparison

The original 125 µs metadata path opened the source for technical properties and independently parsed descriptive tags. Native FLAC now reuses stream properties and the Vorbis comments collected by the first probe. Other containers still use the selected presentation information where needed. Catalog durations remain advisory. Tag records validate file identity, size and modification time. A failed, canceled or incomplete metadata read leaves the revision eligible for a later rescan. A regression temporarily removes the source between indexing and tag reads, restores the same revision, and verifies successful enrichment on the next scan.

| Optimized workload | Main | Corrected PR |
| --- | ---: | ---: |
| Open selected reader | 51 µs | 72 µs |
| First decoded stereo block | 70 µs | 90 µs |
| FLAC metadata | 37 µs | 67 µs |
| Random seek plus decoded block | 99 µs | 93 µs |
| Decode ten-minute 96 kHz mix | 321 ms | 296 ms |
| Four concurrent decodes | 366 ms | 347 ms |
| mix.flac waveform cold / warm | 1,749.2 / 1.50 ms | 1,683.7 / 1.64 ms |
| disc.cue waveform cold / warm | 4,344.2 / 21.02 ms | 4,518.3 / 18.42 ms |

Three alternating worker trials used the same source and baseline instrumentation as the original comparison. Both waveform geometry digests, geometry byte counts and SQLite evidence sizes matched. Both builds returned 25,000 Kira vectors with 460,800,000 bytes of total capacity per full decode. The first pass reading headers and tags from all 240 independent files took 2.413 seconds. Populating the empty application cache took 172.7 ms and the 240 warm hits took 16.0 ms.

The independent-file workload uses 20 copies of each of 12 healthy formats. All 240 are distinct physical files. The cold application pass followed the raw header pass and includes SQLite writes. The warm pass requires 240 validated hits. The filesystem cache was uncontrolled and the generated files had recently been written. On the synthetic 100,089-track CUE workload, discovery took 796 ms, grouping took 33.1 ms and the in-memory query took 24.8 ms. This workload measures catalog projection. The fresh main run measured 37 µs for FLAC metadata, close to the original 38 µs. The corrected path takes 67 µs, down from the original PR’s 125 µs. Content probing still costs more than main’s extension-directed metadata lookup.

The opt-in encoded playback run initially stopped when FFmpeg failed to generate the Vorbis input. Its log contained no encoder diagnostic. Two focused repeats passed with the same executable, including the Vorbis decode and seek. The complete reference corpora independently passed their Vorbis cases.

## Reproduction

Run the [workspace, reference corpus, release comparison and native commands](media-qualification.md#reproduction). Regenerate the versioned offline inputs in a new directory with `python -B tools/qualify_media.py --smoke-fixtures NEW_DIRECTORY`. The header workload consumes the generated extended corpus. Supply `--navigation-test TEST_EXECUTABLE` to the explicit-file runner to exercise the drop and persisted restart.

```powershell
$env:DEKZER_MEDIA_CORPUS = (Resolve-Path NEW_CORPUS).Path
cargo test --release --locked mixed_file_metadata -- --ignored --nocapture
$env:DEKZER_CANCEL_CORPUS = (Resolve-Path LONG_FIXTURES).Path
cargo test --release --locked preparation_responsiveness -- --ignored --nocapture
cargo test --release --locked -p media-core --test preparation -- --ignored --nocapture
cargo test --release --locked -p audio-core --lib tests::resuming_a_saved_position_uses_the_measured_endpoint -- --exact --ignored --nocapture
```

For the long-input runs, create a new directory and use the reference corpus as input. Keep ADTS and MPEG elementary, with the MPEG Xing header disabled. The reference WebM contains VP8 at 64 × 48 and 5 fps alongside 48 kHz stereo Opus.

```powershell
ffmpeg -stream_loop -1 -i NEW_CORPUS/audio.aac -t 3600 -c copy LONG_FIXTURES/long.aac
ffmpeg -stream_loop -1 -i NEW_CORPUS/vbr.mp3 -t 3600 -c copy -write_xing 0 -id3v2_version 0 LONG_FIXTURES/long.mp3
ffmpeg -f lavfi -i testsrc2=size=64x48:rate=5 -stream_loop -1 -i NEW_CORPUS/input.wav -t 600 -c:v libvpx -c:a libopus LONG_FIXTURES/long.webm
Copy-Item NEW_CORPUS/pcm.wave LONG_FIXTURES/next.wav
```

The final locked Windows suite passed 261 product tests and nine Media Core contract tests. The standalone Linux package passed its nine default tests. Formatting, warnings-denied all-target/all-feature Clippy, source naming, American English and the native comparator passed locally. The separate production executable measured 50,576,896 bytes and SHA-256 5e6842f0c50d0a771d6d5fe3870eba45b2af4b0982f9650ec60d79f715917a9f. The qualification executable includes the silent observation features. [Raw local measurements](evidence/media-core/correction.json) · [PR and hosted Windows checks](https://github.com/maikeleckelboom/dekzer/pull/49/checks)
