# Media Core

The `media-core` workspace crate opens local files, enumerates audio streams and delivers interleaved source-rate PCM. A consumer needs a file and a worker thread. The crate has no dependency on Disqro, Kira, GPUI, Waveform Native, SQLite, or an output device. The lockfile pins the same decoder implementations for the player and the headless qualification program. Keeping the crate here lets a single change qualify both contracts before extracting a separate repository.

```rust
use media_core::MediaSource;
use std::{io, path::Path};

fn read_at(path: &Path, frame: u64) -> io::Result<()> {
    let source = MediaSource::open(path)?;
    for stream in source.streams() {
        eprintln!("{} {:?} {:?}", stream.id, stream.codec, stream.channel_layout);
    }
    let mut audio = source.select(None)?;
    audio.seek(frame)?;
    if let Some(block) = audio.next_block()? {
        assert_eq!(block.first_frame, frame);
        eprintln!("{} frames at {} channels", block.frames(), block.layout.count());
    }
    Ok(())
}
```

Run the independent consumer with `cargo run --locked -p media-core --release --example inspect -- FILE --seek 48000 --frames 128`. Add `--stream ID` to select a track, `--tags` to inspect optional metadata, or `--pcm` to emit little-endian f32 on stdout. Diagnostics go to stderr. Use a binary-safe pipe or a subprocess for sample comparisons. The consumer also builds from the package alone with its public dependencies.

## Ownership and errors

`MediaSource::open` probes bytes. `from_file` takes ownership of an already open file and starts at offset zero. Stream IDs have meaning within that asset. The container, provider, registered decoder, profile, rate, source precision, language, layout and duration estimate are available where the provider supplies them. An absent property stays unknown. Selection validates the container and codec combination. Each independent cursor needs an independently opened file. A cloned OS file handle may share a physical cursor.

`SourceRevision` reports the opened object's length and modification time. Disqro adds native file identity and its library evidence where appropriate. The MP4 timing inspection and selected reader share the opened object, including after pathname replacement. A caller that permits in-place changes must check its revision before publishing the result.

`AudioReader::next_block` borrows reusable PCM storage until the next mutable access. End of stream is `Ok(None)`. File access errors retain their I/O category. Unsupported encodings and timing policies report `Unsupported`, malformed geometry reports `InvalidData`, and a source ending before a declared extent reports an error. MP4 edit-parser diagnostics currently share the invalid-data category. A failed optional tag or artwork read has its own result.

Open, probe, indexing, seeking, decoding and tag reads belong on workers. `select_while` polls during WebM indexing. `require_length_while` polls during packet or PCM counting. A false predicate interrupts the operation. Discard the interrupted reader. Consumers can stop ordinary decoding at any block. OS file access can still block a worker. Registered provider selection is deterministic and has no runtime plug-in search or transcoding fallback.

## Coordinates and signal

| Boundary | Contract |
| --- | --- |
| Encoded packets | Demuxer timestamps and durations use each stream's rational timebase. Trims and container edits are interpreted before exposing a frame. |
| Source presentation | Frame zero is the first presented frame of the selected audio stream. Reads and seeks use half-open frame ranges. Seeking to a known end produces EOF. |
| Duration | `Declared` represents a source sample count or edit, `Estimated` represents an advisory value, and `Unknown` permits a sequential read. `Measured` records a completed count. Fixed-size consumers can request an exact length on a worker. ADTS and MPEG without encoder trim information may need a packet scan. |
| CUE | Authored INDEX 01 ticks use 75 ticks/s. Disqro converts each boundary independently at the source rate using nearest-frame rounding. A contiguous group can retain one physical reader and one voice. Mixed-rate source spans keep their original rates. |
| Musical and transport time | Disqro maps source spans into its program timeline. Kira performs output-rate interpolation and applies the voice controls. The existing transport clock drives presentation and scrubbing. The core does not infer a tempo, beat grid or endpoint latency. |
| Source channels | Each block carries a positioned speaker mask in ascending bit order or an explicitly discrete channel count. Read up to 32 channels at 8–384 kHz where the provider can represent them. Input integer PCM and float PCM become normalized f32. Large integer values or f64 samples may lose precision. |
| Application stereo | Ordinary stereo passes through. Mono is duplicated. Conventional positioned surrounds and center use a −3 dB coefficient, LFE contributes zero, and both matrix rows share a normalization factor. Unknown multichannel assignments and unsupported speaker positions produce an error. Playback and waveform analysis use this same adapter. |

ISO BMFF applies a single normal-speed edit for the selected track, with media start and movie timescale converted separately. Multiple or empty edits and discontinuities cannot be flattened into a continuous source with this policy. MPEG encoder trim metadata, Ogg granules, Vorbis delay and Opus pre-skip have distinct rules. Raw ADTS and headerless MPEG expose the coded presentation, which can include encoder lead-in and padding. Matroska FLAC uses frame ordinals checked against container ticks. Matroska Opus indexes the selected packet locations, validates the time progression, and trims codec delay and terminal discard padding.

The fast seek path reestablishes codec state with preroll. Lossless fixture windows match uninterrupted PCM exactly. A history-dependent lossy decoder can reconstruct different sample values at the same frame coordinate. The matrix records the independent and seek errors separately. The separate AAC stress signal reached a normalized peak difference of 0.147037. Applications requiring deterministic sample-for-sample reconstruction of such a stream can open a fresh reader and decode forward from its origin.

## Product integration and persisted data

Automatic folder discovery uses audio-oriented extensions and defers header work to workers. Explicit command-line, address-bar, CUE and single-file drops can select audio in general video containers or under an unrelated filename. The product selects the default audio track. The headless API accepts an explicit track ID. Existing in-app drops still carry track or folder identities. The integration installs no Windows file associations.

The existing Format column distinguishes AAC and ALAC under the same M4A suffix. Conventional WAV and AIFF retain their familiar labels. The library schema, logical identity keys, Favorites, ratings, history, playlists, duplicate occurrences and queue IDs are preserved. On ordinary rescans the changed tag-revision marker refreshes derived format and duration. Cached track JSON without a detected format is reprobed. The disposable disc-source cache gains one nullable stream column under a transaction. Old entries still supply offline lengths. No personal database conversion is part of this change.

Waveform evidence retains the previous key for existing single-stream PCM WAV/AIFF, native FLAC and ALAC-in-MP4. Other interpretations append a mix-policy version and stream ID. Native identity, size, modification time and the Waveform Native request remain part of the evidence check. The selected stream is also checked when reusing a live waveform reader. [Compatibility and qualification](media-compatibility.md)
