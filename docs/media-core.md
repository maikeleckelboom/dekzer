# Media Core

The `media-core` workspace crate opens local files, enumerates audio streams and delivers interleaved source-rate PCM. A consumer needs a file and a worker thread. The crate has no dependency on Dekzer, Kira, GPUI, Waveform Native, SQLite, or an output device. The lockfile pins the same decoder implementations for the player and the headless qualification program. Keeping the crate here lets a single change qualify both contracts before extracting a separate repository.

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

Run the independent consumer with `cargo run --locked -p media-core --release --example inspect -- FILE --seek 48000 --frames 128`. `--from-origin` reconstructs the requested seek window from the beginning. Add `--stream ID` to select a track, `--tags` to inspect optional metadata, or `--pcm` to emit little-endian f32 on stdout. Diagnostics go to stderr. Use a binary-safe pipe or a subprocess for sample comparisons. The consumer also builds from the package alone with its public dependencies.

## Ownership and errors

`MediaSource::open` probes bytes. `from_file` takes ownership of an already open file and starts at offset zero. Stream IDs have meaning within that asset. The container, provider, registered decoder, profile, rate, source precision, language, layout and duration estimate are available where the provider supplies them. An absent property stays unknown. `AudioStream::codec` identifies a known encoding even if its decoder is absent. `decoder` names the registered implementation. A raw profile code, named profile, coded and source precision, speaker mask or discrete channel count, rational timebase and starting timestamp describe the source independently where available. Selection validates the container and codec combination. For example, Matroska AC-3 exposes its properties without a decoder. Matroska AAC has a registered decoder but lacks a qualified presentation policy. The compatibility matrix records the profiles and workloads actually exercised. Each independent cursor needs an independently opened file. A cloned OS file handle may share a physical cursor.

`SourceRevision` reports the opened object's length and modification time. Dekzer adds native file identity and its library evidence where appropriate. The MP4 timing inspection and selected reader share the opened object, including after pathname replacement. A caller that permits in-place changes must check its revision before publishing the result.

`AudioReader::next_block` borrows reusable PCM storage until the next mutable access. End of stream is `Ok(None)`. File access errors retain their I/O category. Unsupported encodings and timing policies report `Unsupported`, malformed geometry reports `InvalidData`, and a source ending before a declared extent reports an error. MP4 edit-parser diagnostics currently share the invalid-data category. A failed optional tag or artwork read has its own result.

Open, probe, indexing, seeking, decoding and tag reads belong on workers. Pass the same validity predicate to `from_file_while`, `select_with_cache`, `require_length_while`, `seek_while` and `next_block_while` for a supersedable request. `read_tags_while` takes the same predicate. The core checks it at provider I/O boundaries, between packets and while traversing container headers. Cancellation returns `Interrupted`. Discard the interrupted reader. A single OS call or an in-progress codec computation can still delay a worker.

A worker group can own a `PreparationCache`. It retains the most recent two streams needing an elementary-stream count or Matroska Opus packet index. A cloned file handle supplies native identity, size and modification time bind the revision, and the selected stream ID distinguishes streams. A canceled builder leaves no partial result. Other workers can cancel while waiting for an active builder. Each playback, waveform or scrub reader still owns its cursor and decoded buffers. Dekzer shares one cache across these workers. Accepted transport commands invalidate superseded preparation while their queue mutations retain FIFO order. A paused queue can preserve a saved position beyond its catalog estimate. Resume resolves the actual chapter or file endpoint before seeking. `same-file` supplies cross-platform handle identity and scoped thread-local storage carries each synchronous call’s borrowed predicate into the provider-owned input. Registered provider selection is deterministic and has no runtime plug-in search or transcoding fallback.

## Coordinates and signal

| Boundary | Contract |
| --- | --- |
| Encoded packets | Demuxer timestamps and durations use each stream's rational timebase. Trims and container edits are interpreted before exposing a frame. |
| Source presentation | Frame zero is the first presented frame of the selected audio stream. Reads and seeks use half-open frame ranges. Seeking to a known end produces EOF. |
| Duration | `Declared` represents a source sample count or edit, `Estimated` represents an advisory value, and `Unknown` permits a sequential read. `Measured` records a completed count. Fixed-size consumers can request an exact frame count on a worker. A packet count gives the coded timeline length. Individual packets can still fail to decode. ADTS and MPEG without encoder trim information may need a packet scan. |
| CUE | Authored INDEX 01 ticks use 75 ticks/s. Dekzer converts each boundary independently at the source rate using nearest-frame rounding. A contiguous group can retain one physical reader and one voice. Mixed-rate source spans keep their original rates. |
| Musical and transport time | Dekzer maps source spans into its program timeline. Kira performs output-rate interpolation and applies the voice controls. The existing transport clock drives presentation and scrubbing. The core does not infer a tempo, beat grid or endpoint latency. |
| Source channels | Each block carries a positioned speaker mask in ascending bit order or an explicitly discrete channel count. Read up to 32 channels at 8–384 kHz where the provider can represent them. Input integer PCM and float PCM become normalized f32. Large integer values or f64 samples may lose precision. |
| Application stereo | Ordinary stereo passes through. Mono is duplicated. Conventional positioned surrounds and center use a −3 dB coefficient, LFE contributes zero, and both matrix rows share a normalization factor. Unknown multichannel assignments and unsupported speaker positions produce an error. Playback and waveform analysis use this same adapter. |

ISO BMFF applies a single normal-speed edit for the selected track, with media start and movie timescale converted separately. Multiple or empty edits and discontinuities cannot be flattened into a continuous source with this policy. MPEG encoder trim metadata, Ogg granules, Vorbis delay and Opus pre-skip have distinct rules. Raw ADTS and headerless MPEG expose the coded presentation, which can include encoder lead-in and padding. Matroska FLAC uses frame ordinals checked against container ticks. Matroska Opus indexes the selected packet locations, validates the time progression, and trims codec delay and terminal discard padding.

The fast seek path reestablishes codec state with preroll. Lossless fixture windows match uninterrupted PCM exactly. A history-dependent lossy decoder can reconstruct different sample values at the same frame coordinate. The matrix records the independent and seek errors separately. The separate AAC stress signal reached a normalized peak difference of 0.147037. For editing or reference analysis, call `MediaSource::reconstruct_while` on a freshly opened source and read with `next_block_while`. The first read reconstructs the prefix up to the requested frame. WavPack can start at the corresponding independently coded block. This reproduces the sequential output of the same decoder and source in the qualified fixtures. Cost grows with the prefix for history-dependent codecs. Fast seeking uses up to 16,384 frames of codec preroll where configured. Increasing a fixed preroll does not establish equivalence for all signals. Decoder-state snapshots would need a provider-specific restore contract.

Playback, scrub audition and viewport waveform detail use fast positioning. Sequential waveform runs preserve history across adjacent reads, and a page reached by random access may reflect the codec’s fast-seek differences. Cached waveform pages are display evidence. Sample comparisons and edit renders that require sequential reconstruction must choose the origin path and identify the decoder, revision, stream and reconstruction policy in any independent cache.

## Product integration and persisted data

Automatic folder discovery uses audio-oriented extensions and defers header work to workers. Explicit command-line, address-bar, CUE and single-file drops can select audio in general video containers or under an unrelated filename. The product selects the default audio track. The headless API accepts an explicit track ID. The physical folder visit remembers its explicitly admitted source. Refresh, Back/Forward, workspace restore and Show in Locations resolve that same path. A CUE can name an unusual backing filename. Automatic folder scans retain their music-oriented admission policy. Existing in-app drops still carry track or folder identities. The integration installs no Windows file associations.

The existing Format column distinguishes AAC and ALAC under the same M4A suffix. Conventional WAV and AIFF retain their familiar labels. The library schema, logical identity keys, Favorites, ratings, history, playlists, duplicate occurrences and queue IDs are preserved. On ordinary rescans the changed tag-revision marker refreshes derived format and duration. Tag cache hits require the same native file object, size and modification time. Older cache records are reprobed. Interrupted, failed and incomplete reads are eligible for the next rescan. A definitively unsupported source can finish the attempted revision. Native FLAC properties and Vorbis comments reuse the successful probe. Other available tag readers can supply descriptive fields separately. The disposable disc-source cache gains one nullable stream column under a transaction. Old entries still supply offline lengths. No personal database conversion is part of this change.

Waveform evidence retains the previous key for existing single-stream PCM WAV/AIFF, native FLAC and ALAC-in-MP4. Other interpretations append a mix-policy version and stream ID. Native identity, size, modification time and the Waveform Native request remain part of the evidence check. The selected stream is also checked when reusing a live waveform reader. [Compatibility and qualification](media-compatibility.md)
## Verified inputs for durable work

Use `media_core::VerifiedSource::open_while` on a worker when accepting an explicit analysis input or pinning artwork. It streams SHA-256 over the entire container. Use `reader()` for an independent cursor or `media_source()` for a demuxer. Keep the lease until publication, check `revalidate_while` immediately before committing, and fence the application transaction against its current catalog binding and attempt. On Windows the handle denies concurrent writes and deletion. An incompatible open returns an I/O error that the caller can retry. On Unix readers use a private snapshot capped at 8 GiB and compare the current original against the snapshot digest. A missing file or changed locator fails verification.

The Windows process memoizes up to 1,024 completed revisions. Reuse requires a matching file reference, volume, journal epoch, positive version-2 USN and length observed under a deny-write/delete handle. A filesystem unable to supply these observations takes the full-read path. Routine listing, sorting and playback use their existing inexpensive probes. The catalog's sampled relocation evidence supports logical identity reconciliation. Size, time, samples and open-object identity alone cannot validate a durable artifact.

An audio engine stores the audio revision scheme and digest together with its selected stream, decoder and channel interpretation, exact presentation timeline, frame interval and algorithm version. Native FLAC with recognizable framing excludes PICTURE and PADDING blocks from its audio digest. Small Vorbis comment blocks containing only recognized descriptive fields can change as well. Unknown comments, STREAMINFO, other metadata blocks and every encoded frame remain part of the audio digest. This permits audio reuse after replacing an embedded image. A single ordinary RIFF/WAVE PCM or IEEE-float format and data chunk can also reuse audio after a LIST/INFO, ID3 or padding edit. Unknown chunks, multiple data sections and other layouts use the full container SHA-256. Embedded artwork continues to bind its selector to the full container and its own exact payload. Neither revision is a logical recording, release or disc ID.

Simple MPEG Layer III streams use a complete frame-chain digest. Each audio frame, including encoder delay and padding information, contributes. Qualified ID3v2.3 and ID3v2.4 pictures and descriptive fields, zero tag padding and an ID3v1 tag at the final frame boundary can change. Unknown ID3 frames remain part of the digest. Unsupported tag flags, unrecognized trailers and damaged framing use full-container verification.
