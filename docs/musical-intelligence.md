# Musical intelligence

Dekzer offers a **preparation and correction aid**. A grid is a hypothesis about a recording. Check its pulse, bar starts and key before relying on them. Automatic synchronization is outside this contract.

## Using it

Register the recording, request **Analyze Beats and Key** on the dedicated Waveform panel or choose the music product in preparation. Watch Activity for progress and failures. The CLI equivalent for a registered library in a selected profile is `dekzer-cli analysis submit inspection music library`, then `dekzer-cli analysis run <request-id>`. Showing the grid, columns or inspector never requests durable inference. Existing default preparation stays unchanged.

Choose **Grid** for the musical ruler and enable BPM and Key in the table. The header shows the selected Track's key, uncertainty or partial coverage. Paired edge marks identify bar starts. Zoom in to see full bar lines, individual beats, halves and quarters. Wider views omit crowded marks and numbers, leaving groups of bars at the edges. These groups describe display spacing only. Bar numbers travel on the forward side of their boundaries. Cue flags take priority.

Softer markings can continue before or after a recording when a metered section reaches that end with stable timing. They are visual guides only. They add no audio, analysis, editable beats or navigation destinations. A gap, an internal chapter boundary or an uncertain ending cannot start a continuation.

Absolute numbering starts at the first supported bar of each connected section. **Count This Bar as 1** anchors a panel-local reference to the clicked frame in the verified chapter. The preceding bars read −2, −1, then 1, 2. Playback, seeking, zoom and grid visibility leave that choice alone. In relative mode only the connected section containing the reference has numbers. Neighboring chapters continue it only if both interpolation knots, pulse counts and bar coordinates agree. Another source uses its own absolute numbers. Choose **Use Absolute Bar Numbers** to clear the reference. The reference does not edit the grid and is not saved across launches.

Right-click for previous or next beat or bar, corrections and restoration. Navigation starts at the playhead. Track mode stays in the active Track. Full-program mode searches prepared chapters in order, even across physical sources. Only in-range knots are destinations. Correction commands use the captured frame and chapter under the pointer. An unavailable or out-of-scope click has no correction commands. A drag or entry in the tempo control holds the beat nearest the playhead. Start with **Set 120 BPM** if there is no automatic grid. **Set Beat Here** shifts a connected section so its nearest beat lands at the selected frame. Half and double show the local alternative BPM, hold the nearest pulse and preserve existing bar starts when their pulse count and alignment allow. Otherwise the grid becomes unmetered until you choose beat one. A key correction replaces only the key. Undo and redo go through the normal editor. Restoring automatic beats and key removes both overrides for this binding.

Tempo edits hold the nearest in-range pulse. A manually established grid can use the full chapter. For detected sections, support ends at the original outer beats or the chapter boundary, whichever comes first. Exterior beats can establish support up to a boundary but cannot become anchors. The saved interval survives repeated changes and reopening. A slower tempo needs room for at least one more pulse within that interval. It cannot fill a gap, borrow time from the next chapter or silently move the anchor.

## Boundaries

| Owner | Contract |
| --- | --- |
| Media Core | Verified source and stream, decoded presentation frames, channel mapping and interval access. |
| [musical-intelligence](../crates/musical_intelligence/src/lib.rs) | Host PCM to detections, automatic sections, harmony and musical coordinates. Deterministic edits on prepared timelines. No decoder, database, player, scheduler or window. |
| [Analysis Core](../crates/analysis/src/music.rs) | Explicit product 5, one verified physical pass when shared, interval projection, worker budgets, progress, retention, validation and publication. |
| [Library Core](../crates/library/src/store/markers/music.rs) | Verified marker lease and Track ownership, authored data, conflict checks and replay. |
| Dekzer | Inspection, editing intents, effective timeline selection, navigation and visible projection. Waveform Native owns audio geometry and display coordinates. |

A small independent host needs a path dependency on `crates/musical_intelligence` and no Dekzer types.

```rust
use musical_intelligence::{Analyzer, Frame};

fn inspect(pcm: &[f32], rate: u32) -> Result<(), Box<dyn std::error::Error>> {
    let mut analyzer = Analyzer::new(rate)?;
    for block in pcm.chunks(4096) {
        analyzer.push(block, &|| true)?;
    }
    let recording = analyzer.finish(&|| true)?;
    let result = recording.interval(Frame(0)..Frame(recording.frames()))?;
    if let Some(position) = result.timeline.position(Frame(12345)) {
        assert_eq!(result.timeline.frame(position), Some(Frame(12345)));
    }
    Ok(())
}
```

Use a worker, pass a real cancellation check and discard on error. Use `push_stereo` for left and right pairs. The equal-power sum can cancel antiphase content. Other channel layouts require a host mix. Supply finite normalized f32, nominally ±1 with headroom, absolute mono value at most 32. `supports` lists the discrete rates from 8 through 192 kHz. A physical stream must contain at least one frame and at most six hours.

### Time, precision and gaps

- Frame zero is the first decoded presentation frame. All bounds are half-open in physical source frames. Analyze from source zero. A chapter only changes the projected range. Subtract the chapter's first frame to obtain its local position. Use Media Core's segment map for composite time. At file changes keep each source's rate and origin. There is no inferred musical connection across files.
- Keep 24 seconds per tile with 8 seconds of left and right context during streaming. A tail shorter than 8 seconds shares the preceding tile’s final buffer, so it can have up to 32 seconds of left context. The first and last tiles have real context only where available. Rubato FFT resampling trims delay via `process_all`. Centered 1,024-point Hann windows with zero padding feed 128 Slaney mel bands every 441 samples at 22,050 Hz. Emit the central 50 Hz observations once. Flush a partial tail and reject observations past its end. The student is noncausal. Eight seconds is shorter than its theoretical receptive field, so tiling can change evidence near edges. It makes memory independent of full-length PCM. Event and harmonic summaries still scale with duration.
- Detector peaks are rounded onto the source clock. An event carries beat and nearby downbeat strengths in thousandths. These scores are uncalibrated. A supported run needs three peaks, intervals no longer than 1.5 seconds and within a third of the running period or 50 ms, whichever is larger, mean strength at least 0.55 for three or four peaks or 0.4 for longer runs and some attack evidence. A lone three-peak run cannot establish a Track tempo. The 200 ms suppression interval constrains the fastest observable pulse. A break can end a section. No interpolation spans a gap. A false regular pulse can survive these tests.
- A steady fit requires at least 90% of residuals within 21 ms and all below 50 ms. Shift phase only for majority attack agreement within 7.5 ms and at most 18 ms displacement. Changing sections use a centered local fit when the displacement stays below 25 ms. Estimate tempo by the median period over spans up to eight intervals. Never fold to a preferred tempo range. Show the competing octave when at least eight in-range intervals support it across a fifth of the Track or more. Count groups of three or more consecutive intervals within 10% of that period, by duration. This hint can reflect a genuine tempo change. It never silently folds the main estimate or changes an authored grid. Compare three and four pulses using downbeat contrast and repeated accents over at least twelve beats. Where sustained pitches support it, compare mean pitch-class vectors on either side of a pulse at two- and four-period scales. This bounded vote for bar phase requires model support and grows over additional cycles. Without sustained pitches use repeated accents. Withhold unresolved meter. The representation accepts two to twelve pulses per bar, including different meters in different sections. The detector makes one decision per supported run. It does not locate a meter change inside a continuous pulse train.
- Detections, grid anchors and subdivisions are separate. A lookup returns a section, a zero-based beat and a rational fraction. `frame` requires a proper fraction, uses checked u128 intermediates and rounds nearest, exact ties later. Steady anchors interpolate fitted endpoints directly. The last anchor has no following fraction. The first supported downbeat in a section is bar one, pickups are bar zero. Bar pulses start at one. Projecting a chapter retains phase and a bracketing anchor on either side where possible. Clip rendering and navigation to the intended interval. A gap allows strict neighbor navigation but has no position. Lookup uses binary searches. Bar navigation can pass over unmetered sections. Validate deserialized data before querying.
- Key uses its own 8,192-point Hann analysis at 2,048-sample hops. Interpolated narrow spectral peaks and circular tuning estimates feed pitch-class evidence. Weight windows equally, reject inadequate simultaneous narrow peaks, then compare centered major and minor profiles with a 0.08 minor preference. A weak score yields unknown. A score gap below 0.018 yields two ambiguous keys. The gap is a ranking heuristic. A key is a tonic with C = 0 and a mode. Spelling and Camelot are display conversions. Regional windows support chapter-specific estimates. Modulation and single-key summaries of mixed material remain difficult.

### Durability

The recipe includes producer, decoder revision, verified stream, physical context policy and interval. Progress counts physical frames. Interrupted inference restarts from zero. A bounded coordinator cache hands compact recording evidence across adjacent chapter batches. Every batch still verifies the source. The pool drops completed sources and can evict under competition. A later request can require another pass. Compatible preview and residual products lack the required resolution, phase or spectral bands. Rhythm and key share decode and resampling. Their FFTs serve different purposes.

The effective interpretation prefers a personal timing snapshot and a personal key independently over the current automatic product. The timing snapshot includes all in-range supported sections after the edit. Edits act on one section and drop exterior context. Overlapping or invalid sections fail validation. The existing personal store serializes writes against expected state. Bind by Track plus a digest of source identity and exact frame bounds, independent of model version. A different source or interval leaves the old row on hold. Reanalysis never overwrites it. A matching source with unchanged bounds can reuse it after a producer update or program reorder. The overlay reads registered chapters along the whole contiguous stream on a worker, with one shared media and sheet lease. Projection clips each interpretation to its exact visible interval. Saved corrections include the verified stream dimensions. The catalog can reconstruct and check the same binding without a retained job or product. Table reads never reopen audio to reconstruct missing dimensions. The initial schema requires those dimensions. Source tags are read separately and never rewritten.

This changes the unreleased library's initial schema. Incompatible stores are refused unchanged. Use a fresh isolated review profile. Do not point the build at an existing personal library.

### Resources

One coordinator owns persistent lane admission. On Windows, intersect OS process parallelism with physical cores, leave one core where possible, then apply profile, power, CPU ceiling, reader ceiling and available memory. Quiet asks for one, Balanced for half rounded up, Maximum Performance for the machine budget. Battery halves that request, energy saving reduces it to one. The memory estimate reserves 1 GiB and uses 256 MiB per lane. Known free memory below 1.25 GiB suspends durable admission. One existing lane rechecks conditions every two seconds for recovery. A reduced budget also trims cached recordings. Missing memory telemetry falls back to one. These are admission estimates. They do not cap process RSS. Active workers refresh conditions every two seconds. Under a smaller budget excess work returns to the journal. **Worker Limit → Automatic** removes the optional persistent override.

Work runs below normal priority on Windows. The coordinator admits one CPU lane per engine invocation, 5 MiB for the shared embedded model and zero GPU bytes. A waveform caller can reserve one CPU and reader with up to 256 MiB through `try_reserve_waveform` even during a user pause. Interactive reservations require the requested headroom plus 256 MiB. Check permission cooperatively. Memory is sampled at most every 250 ms on that path. Release before waiting on a durable result, retry temporary denial and stop on error. A decoder burst wakes other workers on release only when a worker or another reader encountered the reservation. Playback preparation suspends background work and invalidates interactive permission. No locks, inference or file operations were added to the callback. OS scheduling and cooperative checks cannot guarantee a device deadline.

Independent recordings are the parallel unit. No nested model pool, affinity mask or GPU dispatch. Live storage-throughput feedback, GPU enumeration and admission, heterogeneous scheduling, single-recording scaling, deeper pressure recovery and shared temporary evidence with interactive decoding require separate measurements and integration. The current model needs no dedicated GPU.

See the [initial evaluation and dependency record](musical-evaluation.md) and [matched grid comparison, reserved results and ruler decisions](musical-refinement.md).
