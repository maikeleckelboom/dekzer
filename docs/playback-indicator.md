# Playback indicator

The active recording gets five rounded strokes in its leading number or icon slot. In tables without numbers, the glyph appears immediately before the active title. Inactive titles align with the column header. Pausing eases into two stationary pillars. Owning CD and release titles pick up a quiet tint. When the track leaves the visible hierarchy, the closest visible ancestor shows a small solid triangle or pair of pillars. Tree items and grouped CD headings use their existing icon slot. Release-page CD headings use the number gutter, and artwork-based release rows and headings place the cue inside the cover’s bottom-right corner. Each browser panel uses its own table range, so another panel can surface the recording or an ancestor independently. Finishing restores the track number or type icon and clears the headings. Playback follows the playlist entry identity when a recording appears more than once. The cells and headings expose “Now playing” or “Paused” through their accessible names.

## Rendering

Text-adjacent glyphs use the current interface font’s capital-letter center within the row’s centered line box. The cover cue centers within its backing. Inline cues leave a small gap before the title.

The player's existing 40 ms status pulse selects a pose in a shared 2.4-second loop. Windows creates one immutable D3D11 atlas from the authored geometry and one drawable sprite for all visible track indicators. The atlas has 60 playing poses and one paused pose. Selecting a different pose copies one tile on the GPU. The ordinary GPUI scene orders and clips the sprite in each pane. Visible track rows keep the shared sprite alive through retained paints. The GPU resources are released when the rows leave the scene. The ancestor cue is derived from the table's existing render range and resident rows during ordinary view draws.

When a waveform frame is pending, the indicator uses that presentation. Otherwise a changed pose requests one retained presentation on the transport's existing pulse. The waveform keeps its own sampling clock and frame loop. A 180 ms transition uses a reusable raster buffer for its intermediate poses. A short-lived task finishes the pause transition because transport updates can stop immediately when playback pauses. Stopped, minimized, fully clipped, and settled paused indicators have no recurring frames of their own. Reduced motion uses stationary GPUI quads and follows the Windows animation preference.

The earlier implementation rasterized and uploaded a tile on every shared display frame. An ordinary element animation would also invalidate table views. GPUI exposes the finished scene read-only and the pinned Windows renderer samples dynamic textures through its existing sprite pipeline. Selecting an atlas tile directly in the shader would require extending that pipeline or patching GPUI. The shared atlas uses its existing same-device bridge. At 144 DPI the 27 × 27 tile and its 216 × 216 atlas occupy 185 KiB of unpadded BGRA storage. Driver allocation and alignment can differ. [D3D11 copy contract](https://learn.microsoft.com/en-us/windows/win32/api/d3d11/nf-d3d11-id3d11devicecontext-copysubresourceregion)

## Qualification

Use the integrated baseline and an optimized qualification build of the candidate. Keep a separate Cargo build and output directory for each revision and verify each executable digest. The archived live-upload comparison applies the original indicator to the same integrated baseline.

```powershell
python -B tools/qualify_playback_indicator.py $player $fixtureTests $journeyOutput
python -B tools/qualify_playback_indicator.py $player $fixtureTests $reducedOutput --reduced-motion
python -B tools/qualify_playback_indicator.py $player $fixtureTests $cpuOutput --benchmark --sustained
python -B tools/qualify_playback_indicator.py $player $fixtureTests $timingOutput --benchmark --sustained --stages
```

Build qualification players with `cargo build --locked --release --features qualification` and the fixture with `cargo test --locked --features qualification --lib --no-run`. Build the production executable separately with `build.ps1 -Release`. The journey verifies the private desktop and fixture containment before launching any player. In both motion modes it also plays a Track below a short grouped table: audio continues, the hidden indicator requests no frames, the Disc heading carries the marker and the release slot stays empty until the Track scrolls back into view. `--phases grouped,below_viewport` repeats selected journey phases; `result.json` then records `complete: false`, and only a run of every phase qualifies. Each phase records its seconds and player launches. Keep samples serial and interleave revisions after builds have completed. Collect CPU and GPU utilization without the presentation trace, then use separate traced samples for present cadence. The sustained run warms up for 30 active intervals and measures approximately 30 seconds. The short run samples cold analysis separately.
