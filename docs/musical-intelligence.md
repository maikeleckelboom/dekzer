# Musical intelligence

Dekzer offers a **preparation and correction aid**. A grid is a hypothesis about a recording. Check its pulse, bar starts and key before relying on them. Automatic synchronization is outside this contract.

## Using it

Register the recording, request **Analyze Beats and Key** on the dedicated Waveform panel or choose the music product in preparation. Watch Activity for progress and failures. The CLI equivalent for a registered library in a selected profile is `dekzer-cli analysis submit inspection music library`, then `dekzer-cli analysis run <request-id>`. Showing the grid, columns or inspector never requests durable inference. Existing default preparation stays unchanged.

Choose **Grid** for the optional overlay and enable BPM and Key in the table. The header shows key, uncertainty or a partial grid. A strong numbered line starts a bar. Zoom in for beats, halves and quarters. Larger views stride over bars relative to the same origin. On Windows the label layer shares the waveform's surface and clock with cue markers. The fallback draws lines only. The playhead follows the existing view settings. **Count Bars from Here** makes the selected bar zero in that connected section for the current view, with signed offsets on either side. It changes no beat. A change of Track or hiding the grid clears the reference.

Right-click for previous or next beat or bar, corrections and restoration. Navigation starts at the playhead. Timing corrections in the menu use the clicked position when it belongs to the current segment. A drag or entry in the tempo control holds the beat nearest the playhead. Start with **Set 120 BPM** if there is no automatic grid. **Set Beat Here** shifts a connected section so its nearest beat lands at the selected frame. Half and double retain the nearest pulse and clear meter. Set beat one separately. A key correction replaces only the key. Undo and redo go through the normal editor. Restoring automatic beats and key removes both overrides for this binding.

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
- Keep 24 seconds per tile with up to 8 seconds of left and right context. The first and last tiles have real context only where available. Rubato FFT resampling trims delay via `process_all`. Centered 1,024-point Hann windows with zero padding feed 128 Slaney mel bands every 441 samples at 22,050 Hz. Emit the central 50 Hz observations once. Flush a partial tail and reject observations past its end. The student is noncausal. Eight seconds is shorter than its theoretical receptive field, so tiling can change evidence near edges. It makes memory independent of full-length PCM. Event and harmonic summaries still scale with duration.
- Detector peaks are rounded onto the source clock. An event carries beat and nearby downbeat strengths in thousandths. These scores are uncalibrated. A supported run needs five peaks with compatible intervals, mean strength at least 0.5 and some attack evidence. The 200 ms suppression interval constrains the fastest observable pulse. A break can end a section. No interpolation spans a gap. A false regular pulse can survive these tests.
- A steady fit requires at least 90% of residuals within 21 ms and all below 50 ms. Shift phase only for majority attack agreement within 7.5 ms and at most 18 ms displacement. Changing sections use a centered local fit when the displacement stays below 25 ms. Estimate tempo by the median period over spans up to eight intervals. Never fold to a preferred tempo range. Half and double are possible edits, without automatic rankings. Compete three and four pulses using downbeat contrast and repeated accents over at least twelve beats. Withhold an unresolved meter. No phrase semantics.
- Detections, grid anchors and subdivisions are separate. A lookup returns a section, a zero-based beat and a rational fraction. `frame` requires a proper fraction, uses checked u128 intermediates and rounds nearest, exact ties later. Steady anchors interpolate fitted endpoints directly. The last anchor has no following fraction. The first supported downbeat in a section is bar one, pickups are bar zero. Bar pulses start at one. Projecting a chapter retains phase and a bracketing anchor on either side where possible. Clip rendering and navigation to the intended interval. A gap allows strict neighbor navigation but has no position. Lookup uses binary searches. Bar navigation can pass over unmetered sections. Validate deserialized data before querying.
- Key uses its own 8,192-point Hann analysis at 2,048-sample hops. Interpolated narrow spectral peaks and circular tuning estimates feed pitch-class evidence. Weight windows equally, reject inadequate simultaneous narrow peaks, then compare centered major and minor profiles with a 0.08 minor preference. A weak score yields unknown. A score gap below 0.018 yields two ambiguous keys. The gap is a ranking heuristic. A key is a tonic with C = 0 and a mode. Spelling and Camelot are display conversions. Regional windows support chapter-specific estimates. Modulation and single-key summaries of mixed material remain difficult.

### Durability

The recipe includes producer, decoder revision, verified stream, physical context policy and interval. Progress counts physical frames. Interrupted inference restarts from zero. A bounded coordinator cache hands compact recording evidence across adjacent chapter batches. Every batch still verifies the source. The pool drops completed sources and can evict under competition. A later request can require another pass. Compatible preview and residual products lack the required resolution, phase or spectral bands. Rhythm and key share decode and resampling. Their FFTs serve different purposes.

The effective interpretation prefers a personal timing snapshot and a personal key independently over the current automatic product. The timing snapshot includes all in-range supported sections after the edit. Edits act on one section and drop exterior context. Overlapping or invalid sections fail validation. The existing personal store serializes writes against expected state. Bind by Track plus a digest of source identity and exact frame bounds, independent of model version. A different source or interval leaves the old row on hold. Reanalysis never overwrites it. A matching source with unchanged bounds can reuse it after a producer update or program reorder. The overlay reads current and immediately adjacent chapters of the same stream. A table summary needs an available automatic product before applying overrides. If it is evicted, the edit remains in the library. Source tags are read separately and never rewritten.

This changes the unreleased library's initial schema. Incompatible stores are refused unchanged. Use a fresh isolated review profile. Do not point the build at an existing personal library.

### Resources

One coordinator owns persistent lane admission. On Windows, intersect OS process parallelism with physical cores, leave one core where possible, then apply profile, power, CPU ceiling, reader ceiling and available memory. Quiet asks for one, Balanced for half rounded up, Maximum Performance for the machine budget. Battery halves that request, energy saving reduces it to one. The memory estimate reserves 1 GiB and uses 256 MiB per lane with a one-worker floor. Missing memory telemetry falls back to one. These are admission estimates. They do not cap process RSS. Active workers refresh conditions every two seconds. Under a smaller budget excess work returns to the journal. **Worker Limit → Automatic** removes the optional persistent override.

Work runs below normal priority on Windows. The coordinator admits one CPU lane per engine invocation, 5 MiB for the shared embedded model and zero GPU bytes. A waveform caller can reserve one CPU and reader with up to 256 MiB through `try_reserve_waveform` even during a user pause. Check permission cooperatively, release before waiting on a durable result, retry temporary denial and stop on error. The companion mission owns that caller. Playback preparation suspends background work and invalidates interactive permission. No locks, inference or file operations were added to the callback. OS scheduling and cooperative checks cannot guarantee a device deadline.

Independent recordings are the parallel unit. No nested model pool, affinity mask or GPU dispatch. Live storage-throughput feedback, GPU enumeration and admission, heterogeneous scheduling, single-recording scaling, deeper pressure recovery and shared temporary evidence with interactive decoding require separate measurements and integration. The current model needs no dedicated GPU.

See the [evaluation and dependency record](musical-evaluation.md).
