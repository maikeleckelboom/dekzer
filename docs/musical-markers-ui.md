# Cue points in the native player

A saved cue point belongs to one catalog track. Its playlist and queue occurrences share those points. The active occurrence owns playback. CUE chapter boundaries describe the authored program. [Storage and evidence](musical-markers.md)

## Native controls

Open **Cue Points** from the workspace panel picker or choose **Show Cue Points** in Now Playing or either waveform menu. The panel opens beside the content and can be moved, hidden and restored like other workspace panels. It follows the player's current scope. Track shows elapsed time from the track start. Full CD shows disc time and the chapter that owns each point.

Choose **Add cue** to mark the playhead, or **Add Cue Point Here** from a waveform menu to mark a position without seeking. Each new cue gets a numbered name and palette color within its track. Activate a row or either colored wedge to jump in the current play or pause state. Hover a wedge for its name and time. The previous and next buttons navigate in chronological order within the displayed scope.

The playhead has a fine neutral stem and solid inward-pointing wedges at the waveform edges. A saved cue uses smaller outlined wedges just inside those edges. Both stems register to the same frame at coincidence. The geometry rotates with the time axis. A chapter join has a plain separator. Dragging the overview adds a separate seek preview. The middle of the waveform remains available for transport gestures. Where several cue targets overlap, the nearest stem wins and the chronological list exposes every cue.

The row’s trailing action and **Edit Cue Point…** on a waveform wedge open the inline editor. **Track time** accepts minutes, seconds and up to three decimal places. The adjacent Full CD or program readout includes earlier chapters. Expand **Absolute source frame** to enter an integer directly. A time edit rounds to the nearest frame in the owning track. Opening the editor or changing a name or color preserves the original integer exactly. **Use playhead** samples the current frame within that same track. Six swatches and a custom RGB field set the saved color. Save or press Enter to apply. Escape or Cancel closes the draft. Remove deletes the point. A failed verification keeps the draft and explains the failure.

The waveform menu also offers **Move Cue to Playhead** when the playhead is in the cue’s owning track. Repositioning always begins with an explicit command so grabbing the waveform near a cue keeps the transport gesture predictable.

The fitted overview stays stationary. Zooming in follows playback and centers the playhead up to the source edges. Horizontal scrolling or Shift-scroll pans independently. Further zooms hold the pointer’s musical position. **Follow** beside the player controls or **Follow Playback** in the waveform menu recenters the view. Cue activation and seeking preserve the camera mode. A scrub keeps its starting mapping until release. **Fit Overview** restores the whole source.

Playhead creation samples the shared presentation clock at activation and rounds to the nearest source frame. The final displayed sample can be marked at EOF. The compact strip resolves a pointer through its current camera and the program's integer-nanosecond lookup, assigning a join to the following chapter and the final edge to the last frame. Detail decks capture the last displayed physical viewport and orientation when their menu opens. A click over blank space beyond a reachable interval has no marker action. Moving a marker accepts whole frames within its original track's half-open interval.

## Bind a frontend

| Need | Entry point |
| --- | --- |
| Observe the playing program | Subscribe to `PlayerEvent::MarkersChanged` for personal data and `WaveChanged` for transport/program changes. Read `Player::program_markers()` for an immutable snapshot. `segments` contains per-segment bindings, `markers` contains projected rows in program order and `unavailable` gives segment-specific reasons. |
| Capture a command | Take `Player::marker_context()` when the action begins. Use `marker_playhead()` for a clock sample or use the selected segment and absolute source frame. Capture a right-click position before the viewport advances. |
| Create, move, rename, recolor or remove | Call `submit_marker_edit(context, segment, edit, callback, cx)`. An update or removal supplies the original `SavedMarker` with its row revision. Await the callback before confirming success. Successful writes refresh all active views. |
| Jump | Pass a projected row and the captured context to `go_to_marker`. Previous and Next use strictly earlier or later program time within the displayed scope. Coincident points remain individually accessible in the list. Seeking preserves the transport's current play or pause intent. |
| Draw a waveform layer | `marker_overlay(Some(i))` selects one compact-strip segment. `marker_overlay(None)` selects the contiguous source run around the detail deck. Use the same oriented projection, exact viewport origin and snapped target bounds as the waveform. `Overlay::visible` and `paint` use Waveform Native's frame projection. |

The player prepares saved destinations on a separate worker. Each prepared cue carries a verified catalog owner, source and sheet leases, its saved revision and decoded audio at the exact source frame. A cold activation verifies and prepares its destination asynchronously. Admission checks the captured playback identity. The transport reconciles the queue occurrence and switches the persistent cue sound at an output block boundary. A moved browser selection has no role in a command captured on the playing program. A future selection-based panel needs its own view-generation check before publishing. [Preparation, execution and latency](prepared-navigation.md)

The model releases the previous program snapshot when the source changes. Views can share snapshots through `Arc` and release them when dismissed. The inline editor retains its captured context and original row until accepted or closed. The detailed waveform and compact strip retain their cue textures across pointer movement. A change in the scene layout can rebuild the affected surface. Marker edits operate independently of audio analysis and cached waveform evidence.

## Qualification

`python -B tools/qualify_markers.py <qualification-exe> <new-output-folder>` runs the 48, 44.1 and 32 kHz CUE fixture on a private Windows desktop. It exercises playhead and pointer creation, editing, exact paused cross-file navigation, a playing seek, restart, nested keyboard controls and removal. Screenshots check that a colored line moves during following playback and changes position with a vertical, reversed or independently panned deck.

Run with `--standalone` for waveform-to-panel creation, chronological ordering, button accessibility and repositioning to the sampled playhead frame. The standalone journey also drags Cue Points into the Waveform tab group and verifies that the panel ID, tab order and active tab survive restart. The mixed-rate journey checks both scopes, persisted panel placement, inline editing, panel-to-waveform color changes, keyboard activation and cross-file seeks.

The mixed-rate regression creates a point at disc time 0:24.000, frame 264,600 of file two. Editing its frame to 264,750 shows 0:24.003. The native keyboard checks close the editor and reopen the same row with Enter, activate a cue while zoomed and resume following with Space.

The visual review used The Blaster’s *War Is Coming Man* and a three-file preparation CUE assembled from local Thunderdome Die Hard III FLACs. In the Full CD editor, entering 0:12.345 on the second track resolved to absolute frame 544,415 and displayed 1:45.878 on the disc. The native journey activated the saved row immediately and verified the new frame. It also checked the mapping during a held scrub, following during playback, independent panning, pointer-anchored zoom, recentering, pause and fitting.

| Native capture | What to inspect |
| --- | --- |
| [Track](evidence/cue-points/standalone.webp) and [Full CD](evidence/cue-points/full-cd.webp) with a [native-scale detail](evidence/cue-points/coincident.webp) | Coincident solid and outlined wedges, row timestamps, owning chapters and the fitted strip |
| [Cue hover](evidence/cue-points/hover.webp) | Name and time at the pointer in the compact strip |
| [Editor](evidence/cue-points/editor.webp) | Track-relative time, disc time and the exact frame for the same draft |
| [Zoomed overview](evidence/cue-points/zoomed.webp) | The centered playhead after releasing a scrub |
| [Vertical](evidence/cue-points/vertical.webp), [vertical reversed](evidence/cue-points/vertical-reversed.png) and [horizontal reversed](evidence/cue-points/horizontal-reversed.webp) | The same saved position on either side of the playhead as time reverses |
| [Minimum panel](evidence/cue-points/minimum-list.webp) and [96 DPI rendering](evidence/cue-points/standalone-96.webp) | A long cue name at the 244 × 192 logical-pixel dock minimum and the smaller locator raster |

The native monitor measured 144 DPI. Windows DPI compatibility mode provided the 96 DPI render on that display. The overview reuses the chapter texture while a zoomed viewport stays inside one chapter with no visible cue. Cues and chapter joins that move within the viewport use a scene redraw. The minimum-size editor keeps Save and Cancel in view while its fields scroll.

Run the same command with `--partial-cd` to remove one neighboring source before the first scan. With Full CD unavailable, the current chapter keeps its verified sheet revision. At 144 DPI both a paused Next and a playing Previous landed at 12 seconds, frame 384,000 of the available 32 kHz recording. A changed chapter boundary invalidates the original chapter's sheet evidence.

Run with `--quit-during-save` to hold an accepted cue point edit behind a SQLite writer lock while closing the native window. It checks that Quit rejects a later edit, waits for the accepted edit, and restores the saved cue point after reopening.
