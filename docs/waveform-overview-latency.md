# Overview interaction latency

The overview previews a seek from the first press and sends one destination on release. The neutral locator and elapsed time show the confirmed transport. The detailed waveform auditions source audio during a hold. These two interactions share native capture and keep independent transport semantics.

## Reproduction and diagnosis

The integrated implementation and PR #84 both used GPUI drag-and-drop for the overview. Its movement threshold consumed the first qualifying move, and an active drag refreshed the entire window on subsequent moves. On the original optimized player, a 1.5-second paused drag on *War Is Coming Man* with three saved cues rendered the player 193 times. Median GPUI draw time was 5.61 ms. The host refresh period was 4.17 ms.

Each move also constructed a candidate transport seek, including an authored track list, to determine whether a visual preview was allowed. No seek needed to run until release. A cold decoder binding or a natural CD chapter change could revoke a valid held gesture. Another race dropped the later of two cross-chapter releases when the preceding release had changed the queue occurrence before the UI saw its acknowledgement.

A foreground measurement after correcting those paths isolated the remaining cue cost. Zoomed playback near a saved cue rebuilt the detailed waveform scene on 343 frames during one overview drag. Both surfaces had explicitly fallen back to scene painting when cue ink moved. Application-stage timing, the input log, and composed-pixel timing identified separate costs in input dispatch, scene construction and desktop composition.

## Implementation

- Windows captures the pointer on press. The gesture retains its bounds, scale, camera and verified playback context. Movement updates one latest projected position and requests a single pending presentation through the existing waveform frame scheduler. The neutral playhead and the temporary seek stem share a resident GPU layer.
- Only a release constructs a transport seek. The pointer coordinate from that release wins even when there was no corresponding move. The preview stays in place until the transport processes its preparation ticket. Successive overview releases can follow their own acknowledged occurrence across chapters. Verified marker operations retain their original admission rules.
- Evidence arrivals invalidate the affected waveform surface. Cue ink uses the same physical projection, colors and triangle or flag geometry as hit testing and the GPUI fallback. Each visible surface can update its cue texture on GPUI's D3D11 device. An authored join that changes the scene layout still uses GPUI. An absent, resized or lost texture has an explicit rebuild path.
- The detailed audition worker can finish one bounded page already in flight when a gesture ends on an idle source. A competing gesture, source replacement or shutdown cancels it. Only the original gesture can publish its result. This preserves the reusable decoder between holds.

## Measurement

The host drove a 2560 × 1600 display at 240 Hz and the native client reported 144 DPI. Each sustained run posted 360 timestamped moves over 1.5 seconds, independently of the player. The path reverses twice, crosses the lane edge while captured, then releases at a coordinate never submitted as a move. One detailed waveform and the Music Browser remained open. Optimized qualification builds used silent output and isolated profiles.

The foreground observer reads an eleven-pixel-high strip through DXGI Desktop Duplication. It identifies the amber line in three rows and matches its physical column to an input coordinate. The timestamps come from the compositor's desktop update. Probe accumulation is recorded separately. This covers Windows message posting through desktop composition. Physical mouse polling, panel scanout, pixel response and speaker latency require external hardware. The observer itself can influence composition.

Private-desktop runs use QPC to match a rendered preview, its native frame and that frame's DXGI Present return. Windows reported DXGI_STATUS_OCCLUDED on that desktop. A separate PrintWindow experiment checked that an isolated press and each single move produced the expected pixels. PrintWindow sampling was excluded from frame-pacing distributions.

## Foreground results

Both builds used the same saved cues and copied waveform cache for The Blaster’s *War Is Coming Man*. The zoomed run began in the neighborhood of a saved cue with playback active. The observed DXGI refresh period was 4.167 ms. Each count covers 360 posted moves.

| Composed desktop measurement | Fitted, paused before | Fitted, paused after | Zoomed, playing before | Zoomed, playing after |
| --- | ---: | ---: | ---: | ---: |
| Press to first visible seek line, ms | 10.14 | 9.44 | 15.51 | 14.49 |
| Move to visible position, median, ms | 14.09 | 6.35 | 18.85 | 7.98 |
| Move to visible position, p95, ms | 18.91 | 13.89 | 20.94 | 16.85 |
| Interval between distinct positions, median, ms | 7.16 | 4.74 | 7.11 | 5.00 |
| Interval between distinct positions, p95, ms | 11.13 | 9.06 | 11.06 | 9.46 |
| Distinct observed moved positions | 205 | 308 | 204 | 296 |
| Intervals over 8.5 ms | 46 | 18 | 48 | 23 |

Six additional paused regrabs took 5.01–14.95 ms to reach composed pixels, with a median of 9.81 ms. The two sustained first-press values are individual observations. The matched runs retained foreground focus throughout the gestures. Desktop Duplication accumulated 3 and 2 additional desktop updates in the baseline phases and 4 and 12 in the final phases. A missed probe sample can lengthen an observed interval.

On the final build median input-to-application time was 0.16 ms fitted and 0.23 ms zoomed. Median input-to-Present-return time was 1.72 and 2.59 ms, respectively. The zoomed run built 18 detailed scenes and retained the moving cue ink. Both phases still missed individual 240 Hz presentation opportunities. The improvement in the first press was smaller than the improvement during sustained movement. Hands-on acceptance remains open. [Full distributions](evidence/waveform/overview-latency.json) · [Paired inputs, composed pixel positions, DXGI frames and stage traces](evidence/waveform/overview-composition.zip)

## Private workloads and transport

All four runs covered cold playback, fitted pause, deep follow, independent inspection and repeated short gestures. The fitted pause comparison below measures input to a matching Present return. The audio column measures release to a callback on a new normal voice during cold playing, routed silently.

| Recording or program | Move p95 before → after, ms | Matched Present calls before → after | Player renders before → after | Cold release to commit / audio block after, ms |
| --- | ---: | ---: | ---: | ---: |
| The Blaster, *War Is Coming Man*, 3:41 FLAC, three cues | 10.58 → 8.16 | 223 → 341 | 226 → 4 | 1.43 / 4.35 |
| *Hardcore Will Never Die – The Best Of*, CD1, 77:19 FLAC image, 19 chapters | 9.56 → 8.26 | 263 → 340 | 268 → 25 | 1.15 / 2.81 |
| Faniac, *Ouwe Stijl is Botergeil Melkweg 2025*, 58:54 MP3 | 7.75 → 1.39 | 315 → 343 | 318 → 6 | 16.70 / 20.98 |
| *Die Hard III* excerpt, three FLAC files, 8:00 CUE program, three cues | 8.67 → 4.46 | 326 → 359 | 329 → 0 | 0.85 / 9.29 |

- The original CD run lost the cold gesture at a chapter transition, submitted 48 matching movement frames and never committed the release. The final run submitted 356 and committed. On all four baseline recordings the first isolated move after press failed the pixel check. All final recordings showed the press and both isolated moves.
- The 28 measured private gestures retained capture, emitted zero committed seeks while held and committed on release. The largest observed input lag was two posted events. The final release coordinate agreed with the frozen camera mapping within 0.00004 physical pixels. Exact fitted positions, outside releases, capture loss and the last of two back-to-back seeks have independent checks. The multi-file run also held through a natural decoder/voice change and released into a later authored chapter.
- Playing FLAC and CD releases reached a new rendered audio block in 1.81–9.29 ms. Playing MP3 releases took 20.88–21.85 ms. Silent output measures decoder and callback response. Paused seeks preserve pause.
- The detailed-waveform journey exercised two decks, 474 input moves, a chapter crossing, reverse movement, Escape, capture loss and both zoom limits. Pointer-to-retained-draw p95 was 4.10 ms before and 4.28 ms after. Maximum pointer-to-scrub-audio callback time was 9.73 ms before and 9.59 ms after. The final run used one scrub decoder and completed 29 waveform-analysis pages during audition intervals.
- Native marker checks verified moving cue ink against actual horizontal columns and vertical rows, verified seeks and persisted edits after reopening. Transport checks exercised replay, a single-image CUE, a multi-file CUE and a chapter absent from the queue. The locked workspace suite passed 394 tests with 34 ignored. Warnings-denied all-feature Clippy, formatting, source naming, American English, the comparator tests and both optimized builds passed.

## Reproduction commands

Build the production and qualification players into separate targets. Use a new destination directory for each run. The optional foreground probe requires an explicitly authorized interval on the physical desktop.

~~~powershell
cargo build --release --locked --target-dir target/production-review
cargo build --release --locked --features qualification --target-dir target/qualification
python -B tools/qualify_overview_latency.py target/qualification/release/dekzer-qualification.exe "$flac" "$results/flac" --cues
python -B tools/qualify_overview_latency.py target/qualification/release/dekzer-qualification.exe "$cdImageCue" "$results/cd" --disc
python -B tools/qualify_overview_latency.py target/qualification/release/dekzer-qualification.exe "$mp3" "$results/mp3"
python -B tools/qualify_overview_latency.py target/qualification/release/dekzer-qualification.exe "$multiFileCue" "$results/multi" --disc --cues
~~~

From a Visual Studio Developer Command Prompt, compile the independent observer with `cl /nologo /EHsc /std:c++17 /O2 tools\overviewPresentProbe.cpp d3d11.lib dxgi.lib user32.lib`. Pass `--warm-profile "$results/flac" --cues --foreground-probe PATH` to the latency driver for the foreground comparison. Instrument the original PR head with the supplied patch when reproducing the baseline. [Baseline instrumentation](evidence/waveform/overview-baseline.patch)
