# Waveform Native

Dekzer owns playback, source verification, the catalog and durable evidence. Waveform Native owns multiresolution waveform analysis, projection and D3D11 rendering. A host gives a view a verified source, an interval and the shared playback clock. Several views can use the same evidence with different zoom, orientation and follow settings.

Retained textures live on the device that owns the GPUI window. New audio, geometry, scene or device state invalidates the appropriate work. Hidden decks release targets and stop scheduling frames. A recreated device rebuilds its resources from retained evidence. Qualification checks retained motion, texture recovery and the frame budget with the real Windows compositor.

## Dependency and presentation contract

GPUI Kit and Base are 0.13.0. Dekzer selects the Fast backend, with Fast, Windows and D3D11 at 0.1.22 and windows-rs at 0.62.2. The Windows platform crate and its sibling renderer come from the same Git revision as Waveform Native. Keep only one resolved copy of each. The executable supplies the Windows application manifest with PerMonitorV2 and Common Controls v6.

- **Upstream** owns session attachment, headless operation, device monitoring, idle wake and the software partial redraw path. Dynamic texture refresh invalidates the scene after a write.
- **The engine bridge** lends the windowâ€™s own D3D11 device and registers render-target textures for composition. The retained-present request marks a frame before callback dispatch. GPU buffer reuse, host timing and recovery diagnostics live with their resource owners.
- **Dekzer** owns workspace policy, presentation settings, and binding the correct playback occurrence and source revision to each panel.

The applicationâ€™s dock extensions are recorded separately. CI grants engine access through the protected trusted job. [Dock patch inventory](../vendor/README.md) Â· [Engine patch provenance](https://github.com/maikeleckelboom/waveform-native/blob/fd2aeeed219b5833b90f59d0d3f391c6a1dafac5/docs/gpui-platform.md) Â· [Windows build workflow](development-builds.md)

## Progressive reads

A playing program has a single interactive waveform worker. Its overview and detail readers have independent cursors. Both participate in the Analysis coordinator's admission policy. Each burst requests one reader, one execution lane and a 32 MiB working set estimate. Resident tiles and render targets retain their own limits. Playback preparation interrupts the burst at the next cancellation check. The worker releases its reservation before publishing, waiting on a durable lease or retrying under pressure. A background pause permits interactive waveform and Grid leases. A complete pause blocks durable work. The waveform then uses retained products and the existing in-memory reader for missing geometry and color.

For registered Tracks, acquire normal playback leases for verified intervals within both the active chapter window and worker limit. Prioritize a ready current chapter during the geometry pass. Drop speculative leases when a new focus needs a slot. The coordinator owns all parallel jobs and persistent publication. Quiet, Balanced, Maximum Performance and the worker limit apply there. The engine never starts a nested pool.

A pending registered overview checks for coordinator changes between detail requests. A quiet lease does not need repeated database queries. If the coordinator suspends all durable lanes, drop pending leases and source bindings. Keep the accepted geometry visible, continue serving admitted detail requests and rebind the focused chapter after capacity returns. If available memory falls below the interactive requirement (288 MiB for a 32 MiB request), cancel the active read at a cooperative checkpoint. Drop the decoder, pins, reservations and speculative leases before retrying. Keep accepted pages and exact tiles. The worker rechecks every 250 ms while suspended and wakes earlier for new demand or shutdown. Playback contention alone can pause a burst without discarding the partial computation.

For an external file without a compatible artifact, publish temporary measurements in memory. On Windows a cold prefix can use a read handle that excludes writes and deletion after checking the program's file identity and change time. Begin audio verification after one eighth of the interval or a 32 ms burst, whichever comes first at a chunk boundary. Overlap the two handles. Otherwise verify before reading. Recheck the audio revision for later chapters, passes and detail work, even after tile eviction. A different program always starts with a new binding.

Transient waveform readers use the same verified audio revision as durable analysis. When Windows can positively identify the pinned stream, a recognized FLAC payload or final PCM WAVE data chunk needs only the audio digest. Keep hashing the container until the audio scheme is certain. Named streams, unsupported layouts and platforms without an immutable stream identity keep full verification. A live full lease can serve a waveform reader. A container request never accepts a lease without its raw digest.

Keep the strongest accepted coverage when a hidden waveform resumes. Whole-bin partial color is provisional. It can replace neutral ink and support pending detail but cannot count as a completed overview. The stored product format is unchanged. Plan each view outside the shared lock, recheck its generation before submission and return emptied vectors after synchronous draws. Withdraw hidden demand and join the worker off the UI thread on final exit.

## Playback headroom

The transport uses the same foreground pressure signal for startup and low decoded headroom. It samples existing source counters on commands and ticks. At high sample rates it checks between ticks without publishing more UI updates. While a refill holds pressure, recheck after at most 2 ms of requested sleep so analysis can resume promptly. A playing voice with a pending refill holds pressure below 80 ms of decoded audio and releases at 160 ms. Cap those thresholds at 4,096 and 8,192 source frames for the 16,384-frame streaming rings. Pause, retirement and a fully decoded tail also release the hold. The driver does not guarantee these source margins. A stalled I/O operation or a late callback can still interrupt playback.

On a conventional seek, let the decoder transfer a first block before handing the new sound to the renderer. A subsequent decoder request confirms the scheduler consumed at least 12.5 ms of source frames, capped at 8,192. The transport waits up to 5 ms for that notification. A terminal block can end the decoder without confirmation. Prepared cues already have attack PCM and skip this wait. No pressure lock, wait or channel send runs in the audio callback.

## Qualification observations

With presentation tracing enabled, `wave_strip_geometry` reports measured and playable frames for the strip page. `wave_strip_color` reports source frames with available color and a completion flag. Both require a successful nonempty surface submission. They measure whole-page support. Individual pixels may be outside the viewport. `wave_detail_exact` reports a successful submission with exact required coverage. The stage timestamp is the end of the operation.

The qualification stage `audio_prime` measures the transport wait. A value of one means a subsequent decoder request confirmed the initial transfer. Zero includes a timeout or decoder exit. Check the first committed PCM separately.

During active rendering, `audio_demand` records fractional source frames as f64 bits and `audio_decoded_ahead` reports decoded frames beyond the committed cursor. Pair these with `audio_commit` by voice and timestamp. Discard incomplete series and runs with `audio_trace_dropped` or `dropped` records. The qualification writer buffers up to 65,536 stage events without blocking producers. The two additional records use the existing bounded callback ring and timestamp only in Windows qualification builds. Compare committed movement, callback spacing, decode margin and backend errors together. This cannot establish hardware buffer occupancy, physical output or scanout.
