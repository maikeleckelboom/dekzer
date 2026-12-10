# Prepared cue navigation and waveform response

PR #84 keeps two distinct gestures. A deck holds and auditions the recording under the hand. The overview previews an absolute destination and commits the exact release coordinate. Cue activation is a third operation. A saved destination can be ready for the mixer before the listener presses it.

## Where the old time went

On the accepted PR executable, repeated activation on the 59-minute MP3 took 165.75 ms paused and 193.83 ms playing at the median from posted click to transport commit. A separately instrumented run of the same revision was faster. Its playing medians were 0.02 ms waiting for the marker worker, 0.89 ms opening and verifying media, 0.30 ms checking catalog ownership and the saved row, and 8.48 ms opening and positioning the replacement decoder. Queue reconciliation rounded to 0.00 ms. The total in that run was 15.45 ms, with a 28.09 ms maximum. These were transport commits. Earlier scrub-release callback results describe a different operation.

The cost changed with the workload. On standalone FLAC the old playing path spent 28.11 ms at the median in media verification and reached commit in 31.29 ms. Windows can reuse verification while another live handle pins the same stream. Without that pin it must qualify the bytes again. The baseline trace does not apportion the slowest uninstrumented run across those stages. [Baseline instrumentation](evidence/waveform/cue-baseline.patch)

## From a saved frame to the mixer

1. The player reads the playing program's marker snapshot. A separate bounded worker verifies the physical stream, catalog owner, saved row revision and authored interval. On Windows the prepared region retains read leases for the source and sheet. It decodes the first 32,768 stereo frames beginning at the exact physical frame and retains the positioned decoder. Edits prioritize the new destination. A moved or removed row revokes its previous region. Replacing the program invalidates its generation.
2. Up to 16 destinations are resident, with at most 4 MiB of initial stereo PCM in the bank. Recently used regions retain priority. A cue outside the bank takes the asynchronous verification path and can displace the least recently used region. The recording length does not set the PCM budget. Each decoder, its codec buffers, the active session and the worker also occupy memory. The ordinary stream and the detailed audition cache keep their existing responsibilities.
3. For a ready destination the control path checks the captured playback identity and submits to the bounded transport FIFO. Contended control admission can return a busy notice. The transport checks the source, sheet and active occurrence, reconciles the intended CUE chapter and publishes the latest session to a single persistent Kira sound. Superseded, unpublished sessions are reclaimed off the output thread. The mixer can take the latest publication on its next processing block. Requests arriving inside one block share one audible switching opportunity.
4. The callback reads only resident PCM, uses the native source rate and Kira's interpolator, and publishes completed source-frame progress to the existing presentation clock and listening-history accounting. A worker fills a 16,384-frame continuation ring in batches of at most 2,048 frames. Interpolation retains its previous sample across the join. The old voice's final history accounting follows publication. The output callback performs no allocation, decoder work, database access, file I/O or blocking synchronization on this path.
5. The same source-frame representation works for standalone audio, image chapters and different sample rates in a multi-file program. A paused switch selects the exact frame and emits silence until playback resumes. A live region can finish playing after its saved cue is moved. If cancellation interrupts a decoder after it consumes a packet, the worker discards that cursor and reopens the same pinned stream before the next refill. Its next activation must qualify against the new revision. A source pinned for playback can be released when the session and its cached region retire.

Kira's ordinary streaming sound couples one decoder to one stream. The custom sound interface lets Dekzer keep the device, mixer, output routing and shared clock while switching qualified PCM regions. Mixxx likewise separates requests for resident samples, asynchronous cache filling and read-ahead policy. Dekzer borrows that division of responsibility and retains its own queue and CUE ownership model. [EngineBuffer](https://github.com/mixxxdj/mixxx/blob/main/src/engine/enginebuffer.h) · [CachingReader](https://github.com/mixxxdj/mixxx/blob/main/src/engine/cachingreader/cachingreader.h) · [CachingReaderWorker](https://github.com/mixxxdj/mixxx/blob/main/src/engine/cachingreader/cachingreaderworker.h) · [ReadAheadManager](https://github.com/mixxxdj/mixxx/blob/main/src/engine/readaheadmanager.h)

During ordinary playback the streaming decoder already supplies the active neighborhood. Detailed scrubbing owns a separate bounded audition cache. Duplicating the entire recording into a shared PCM cache would add preparation time and memory without improving the measured prepared attack. A stopped or uninitialized output device still needs its normal setup. The cold path coalesces superseded destinations before publication. Queue reconciliation, logical session allocation and chapter grouping run on the transport thread. Their cost can grow with the number of authored chapters and queue entries, outside the real-time callback.

## Waveform interaction

A dedicated deck acquires capture against the displayed layout, viewport and playback anchor. It freezes frames per physical pixel, sends signed displacement to the audition gesture and schedules the affected decks through Motion. A paused grab leaves a stationary waveform visually unchanged until the first displacement. The overview acquires capture in the same window and freezes its screen bounds, scale, camera and playback context. It converts each pointer position to a program fraction and checks availability without constructing a transport command until release.

Both paths update D3D11 textures on the GPUI device and share one window presentation. The overview now writes its first preview directly into the resident locator texture during pointer dispatch, in time for a scene already queued for presentation. Subsequent movement stays coalesced by Motion. When the neutral playhead stays still, the preview updates its own columns, restoring the neutral geometry only when a cleared preview overlaps it. Dedicated waveforms continue to own their independent inspection state and the overview preserves its follow setting.

Motion visits the decks before the strip. Changing that order would move commands within a shared submission. On an idle fitted first press there can be zero decks in the callback. A separate experiment requesting a Windows paint on press yielded mixed results across fitted and playing trials and was discarded. [Earlier accepted overview measurements](waveform-overview-latency.md)

## Measurement method

The Windows host used optimized native executables and isolated library profiles. The cue driver posted native clicks, grouped repeated and alternating destinations by phase, and joined the renderer events by destination and voice. Actual stereo values from the first rendered sample were compared to a separate linear FFmpeg decode. A capture-backend regression compares every integer-phase sample of a known signal, checks the next block, pause and retrigger, and renders through the resident-to-streaming boundary and a ring wrap. Its saturation case submits 64 requests between output blocks.

The visual driver posted 240 Hz moves while two dedicated panels and the overview were visible. For both surfaces the endpoint was the corresponding screen column in a DXGI Desktop Duplication frame. It followed the moving saved cue on the deck and the preview stem on the overview. The probe checks three rows and rejects ambiguous matches. This excludes mouse polling, scanout and panel response. First-motion latency uses the first displacement on both surfaces. Only the overview has a separately identifiable paused press. The dedicated deck uses its normal follow zoom in the fitted-overview condition.

## Results on the Windows workstation

The table gives milliseconds from a posted Windows pointer event to the corresponding composed desktop pixel. The screen ran at 2560 × 1600 and 240 Hz with 144 DPI. Each condition had six gestures and 120 posted moves per gesture. The movement distributions include only displacements identifiable in captured frames. The original inputs and captured columns are archived so skipped intermediate positions remain visible.

| Surface and condition | Observed moves | Median | p95 | p99 | Worst | First displacement median |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Dedicated, fitted overview, paused | 542 | 9.03 | 14.25 | 17.76 | 21.37 | 9.19 |
| Overview, fitted, paused | 607 | 8.05 | 13.23 | 15.41 | 20.89 | 7.39 |
| Dedicated, zoomed overview, playing | 588 | 8.37 | 9.96 | 12.73 | 18.06 | 8.66 |
| Overview, zoomed, playing | 628 | 6.27 | 9.52 | 11.01 | 12.01 | 6.52 |

The overview met the dedicated waveform’s sustained movement reference in both conditions. Press-only results were less consistent. On the accepted build the fitted overview press measured 6.63 ms median and 10.53 ms worst. Direct texture updates measured 7.50 ms and 9.67 ms. The corresponding zoomed results changed from 7.25 ms and 9.52 ms to 7.77 ms and 15.78 ms. Six presses per condition give little precision in the tail. They do establish that individual refresh opportunities can still be missed. First displacement is the comparable initial response across both surfaces.

With two active decks the entire interval from entering the frame callback to reaching the strip stayed under 0.39 ms. All three textures shared the same Present. With an idle fitted overview that interval peaked at 0.006 ms on the new build. The deck-first order cannot account for the observed multi-refresh difference in these trials. Posted press to Present return took 3.22 ms median fitted and 3.69 ms zoomed on the new build. Present return and composed desktop visibility are separate observations. The residual includes frame admission, scene work, driver submission and compositor timing. The traces establish no single cause for the slowest press.

### Cue execution

Across five workloads, 180 playing clicks included repeated activation at the same position and alternation every 25 ms. All 180 first stereo frames matched the independently decoded destinations. Both channels matched exactly for the lossless sources. The largest MP3 difference was 0.00000024. The 60 paused clicks selected their exact frame at the mixer and produced silence. All numbers in the table are milliseconds.

| Measured interval | Median | p95 | p99 | Worst |
| --- | ---: | ---: | ---: | ---: |
| Posted click to cue handler | 0.341 | 1.501 | 5.512 | 8.039 |
| Handler to command admission | 0.011 | 0.018 | 0.023 | 0.060 |
| Admission to prepared session publication | 0.048 | 0.085 | 0.107 | 0.185 |
| Publication to mixer execution | 4.716 | 9.424 | 10.028 | 10.257 |
| Mixer execution to first correct stereo sample | 0.0035 | 0.0062 | 0.0098 | 0.0150 |
| Posted click to first correct stereo sample | **5.44** | **10.43** | **10.72** | **12.18** |

The 59-minute MP3 also has a directly comparable renderer baseline. Twelve conventional playing cue seeks on the instrumented accepted source reached independently verified PCM in **23.20 / 33.24 / 35.94 / 35.94 ms**. The same 12-click phase on the prepared build took **4.56 / 8.09 / 10.43 / 10.43 ms**. The 193.83 ms transport-commit median on the unmodified accepted executable above is a separate run and endpoint.

The workloads covered the MP3, standalone music FLAC, a full-length FLAC CD image, separate files in an authored CD program, and a 48/32 kHz multi-file fixture. Two additional series covered a 20-cue bank and a requested 128-frame device buffer. Across all seven series, the renderer executed 336 switches. All 252 playing attacks matched the expected audio, including each 24-trigger burst in order. There were zero reported cue underruns, endpoint xruns and lost audio trace records. The 128-frame experiment reached 17.75 ms worst posted-to-PCM. In a separate concurrent compiler stress run, all 24 attacks landed in order but one reached 53.2 ms. Up to 43.7 ms elapsed before the UI cue handler while GPUI rebuilt scenes. Interactive input dispatch can still delay admission under heavy load.

| Resource or device observation | Result |
| --- | --- |
| Output configuration | Windows shared endpoint at 48 kHz, 480 callback frames, nominal 10 ms. Requesting 128 still yielded 480. Median endpoint latency reports ranged from 30.92 to 32.44 ms. |
| Preparation | Full image preparation reached 690.09 ms in the final series. During an earlier cold image activation admission took 718.68 ms. The evicted cue in the final 20-cue case took 2.01 ms to admit. Cold work runs asynchronously and has no next-block readiness guarantee. |
| Residency and CPU | Each measured attack occupied 256 KiB. Sixteen full regions occupy 4 MiB plus codec and lease state. An active continuation ring adds 128 KiB. Total process working sets after the trials were 196–228 MiB. Playing and burst phases used 0.46–2.23 CPU cores including analysis, presentation and instrumentation. The maximum measured audio callback workload was 1.5% of its period. |
| Cue visual feedback | For alternating confirmed destinations the five burst medians ranged from 8.02 to 9.92 ms through GPUI Present return. This private-desktop test could identify a changed locator. The foreground composed-pixel test above measures waveform gestures. |
| Audible latency | The qualification tap captured stereo rendered for the output and the endpoint reported its latency. Speaker output was silenced after rendering. No physical loopback or acoustic measurement was made. The 5–15 ms audible target remains open on low-latency wired hardware. |

The locked optimized workspace suite passed 395 tests with 34 ignored. Warnings-denied all-target, all-feature Clippy passed. Native journeys covered immediate activation after adding and moving a cue, cross-source CUE ownership, ordinary scrub release, capture loss, exact interval edges, playback following and independent inspection. The final mixer regression includes canceling an in-progress decoder read and checking 16,384 subsequent frames from the recovered reader. The display comparison and broad interaction journeys used the release candidate immediately before that worker-only recovery fix. The seven cue series and the two marker journeys ran on the final qualification executable. Executable fingerprints, per-phase sample counts and resource distributions are in the evidence. [Timing distributions](evidence/waveform/prepared-navigation.json) · [Input, renderer and desktop capture traces](evidence/waveform/prepared-navigation-traces.zip)

## Reproduction

Build production and qualification separately. Populate a disposable overview fixture with the existing overview driver and three saved cues. Use its closed profile as the seed for the paired comparison. The cue driver requires FFmpeg on PATH for sample verification. Each output directory must be new. For the before comparison, apply the linked instrumentation patch to a separate checkout of the accepted PR revision `0b103c0` and build it with the qualification feature. The trace bundle includes its first 24 stereo samples per voice, the posts and the saved input frame for each cue.

~~~powershell
cargo build --release --locked --target-dir target/production-review
cargo build --release --locked --features qualification --target-dir target/qualification
$player = "target/qualification/release/dekzer-qualification.exe"
python -B tools/qualify_cue_latency.py $player $music "$results/cues" --count 12 --burst
python -B tools/qualify_cue_latency.py $player $multiFileCue "$results/multi" --disc --cross-source --count 12 --burst
python -B tools/qualify_cue_latency.py $player $music "$results/dense" --dense --count 12 --burst
python -B tools/compare_waveform_latency.py $player $music $seed $probe detail "$results/detail" --repeats 6
python -B tools/compare_waveform_latency.py $player $music $seed $probe overview "$results/overview" --repeats 6
~~~
