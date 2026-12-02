# Cue points in the native player

A saved cue point belongs to one catalog track. Its playlist and queue occurrences share those points. The active occurrence owns playback. CUE chapter boundaries describe the authored program. [Storage and evidence](musical-markers.md)

## Native controls

Open **Cue Points** from the workspace panel picker or choose **Show Cue Points** in Now Playing or either waveform menu. The panel opens beside the content and can be moved, hidden and restored like other workspace panels. It follows the player's current scope. Track shows elapsed time from the track start. Full CD shows disc time and the chapter that owns each point.

Choose **Add cue** to mark the playhead, or **Add Cue Point Here** from a waveform menu to mark a position without seeking. Each new cue gets a numbered name and a palette color within its track. The chronological list shows minutes, seconds and milliseconds. Activate a row to jump while preserving play or pause. Previous and Next remain available in the waveform and Now Playing menus.

**Edit** opens a form in the panel. Edit the name, choose a color swatch or enter six RGB digits, and enter an absolute source frame or choose **Use playhead** while the playhead is in the same track. Save or press Enter in a field to apply the draft. Cancel returns to the list. Remove deletes that point. A failed verification keeps the draft and displays the reason. Compact and detailed waveforms draw the saved color with a short cap at the lane edge. Personal cues and authored joins remain distinct in either orientation.

Playhead creation samples the shared presentation clock at activation and rounds to the nearest source frame. The final displayed sample can be marked at EOF. The compact strip resolves a pointer through its current camera and the program's integer-nanosecond lookup, assigning a join to the following chapter and the final edge to the last frame. Detail decks capture the last displayed physical viewport and orientation when their menu opens. A click over blank space beyond a reachable interval has no marker action. Moving a marker accepts whole frames within its original track's half-open interval.

## Bind a frontend

| Need | Entry point |
| --- | --- |
| Observe the playing program | Subscribe to `PlayerEvent::MarkersChanged` for personal data and `WaveChanged` for transport/program changes. Read `Player::program_markers()` for an immutable snapshot. `segments` contains per-segment bindings, `markers` contains projected rows in program order and `unavailable` gives segment-specific reasons. |
| Capture a command | Take `Player::marker_context()` when the action begins. Use `marker_playhead()` for a clock sample or use the selected segment and absolute source frame. Capture a right-click position before the viewport advances. |
| Create, move, rename, recolor or remove | Call `submit_marker_edit(context, segment, edit, callback, cx)`. An update or removal supplies the original `SavedMarker` with its row revision. Await the callback before confirming success. Successful writes refresh all active views. |
| Jump | Pass a projected row and the captured context to `go_to_marker`. Previous and Next use strictly earlier or later program time within the displayed scope. Coincident points remain individually accessible in the list. Seeking preserves the transport's current play or pause intent. |
| Draw a waveform layer | `marker_overlay(Some(i))` selects one compact-strip segment. `marker_overlay(None)` selects the contiguous source run around the detail deck. Use the same oriented projection, exact viewport origin and snapped target bounds as the waveform. `Overlay::visible` and `paint` use Waveform Native's frame projection. |

The player owns one bounded serial marker worker and coalesces program reads and pending navigation. The worker verifies the logical owner, source, CUE interval and saved row. Navigation carries open media leases through the existing program seek. Admission checks the capture against the command queue, and the transport checks the active occurrence, seek revision, queue and source before reconciling the destination. A moved browser selection has no role in a command captured on the playing program. A future selection-based panel needs its own view-generation check before publishing.

The model releases the previous program snapshot when the source changes. Views can share snapshots through `Arc` and release them when dismissed. The inline editor retains its captured context and original row until accepted or closed. The detailed waveform uses normal scene paints while a marker moves through view, and retained texture updates on stretches without visible markers. Marker edits operate independently of audio analysis and cached waveform evidence.

## Qualification

`python -B tools/qualify_markers.py <qualification-exe> <new-output-folder>` runs the 48, 44.1 and 32 kHz CUE fixture on a private Windows desktop. It exercises playhead and pointer creation, editing, exact paused cross-file navigation, a playing seek, restart, nested keyboard controls and removal. Screenshots check that a colored line moves during following playback and changes position with a vertical, reversed or independently panned deck.

Run with `--standalone` for waveform-to-panel creation, chronological ordering, button accessibility and repositioning to the sampled playhead frame. The standalone journey also drags Cue Points into the Waveform tab group and verifies that the panel ID, tab order and active tab survive restart. The mixed-rate journey checks both scopes, persisted panel placement, inline editing, panel-to-waveform color changes, keyboard activation and cross-file seeks.

At 144 DPI the 40-second stereo arrangement showed the cues at 8, 16 and 32 seconds in chronological order after they were created out of order. Seeking with the editor open and choosing **Use playhead** moved the first one to frame 1,587,600 at 36 seconds. Its ID, name and color survived the move. On the mixed-rate CD, a pointer cue at 24 seconds mapped to frame 264,600 of file two. Editing it to frame 264,750 displayed 0:24.003 in Full CD. The reversed vertical deck drew the edited marker at rows 665–666, across the playhead from rows 470–471 in the forward orientation. [Track](evidence/cue-points/standalone.webp) · [Full CD](evidence/cue-points/full-cd.webp) · [Editor](evidence/cue-points/editor.webp) · [Reversed vertical waveform](evidence/cue-points/vertical-reversed.png)

Run the same command with `--partial-cd` to remove one neighboring source before the first scan. With Full CD unavailable, the current chapter keeps its verified sheet revision. At 144 DPI both a paused Next and a playing Previous landed at 12 seconds, frame 384,000 of the available 32 kHz recording. A changed chapter boundary invalidates the original chapter's sheet evidence.

Run with `--quit-during-save` to hold an accepted cue point edit behind a SQLite writer lock while closing the native window. It checks that Quit rejects a later edit, waits for the accepted edit, and restores the saved cue point after reopening.
