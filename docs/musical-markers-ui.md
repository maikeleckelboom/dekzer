# Cue points in the native player

A saved cue point belongs to one catalog recording. Every playlist or queue occurrence can display that recording's points. The active occurrence still owns playback. A CUE chapter boundary describes the authored program, while a saved cue point describes a position the listener chose within a recording. [Storage and evidence](musical-markers.md)

## Native controls

Open **Now Playing actions** to add a cue point at the playhead, seek to the previous or next point, or open **Saved Cue Points**. The waveform context menus also offer **Add Cue Point Here**. Track lists points on the active recording. Full CD lists the program in authored order and includes chapter titles and disc time. The list supports direct navigation and opens a small editor for the name, opaque RGB color and absolute source frame. **Remove** deletes that one point. Requests that fail verification preserve the edit fields and report the error.

Playhead creation samples the shared presentation clock at activation and rounds to the nearest source frame. The final displayed sample can be marked at EOF. The compact strip resolves a pointer through its current camera and the program's integer-nanosecond lookup, assigning a join to the following chapter and the final edge to the last frame. Detail decks capture the last displayed physical viewport and orientation when their menu opens. A click over blank space beyond a reachable interval has no marker action. Moving a marker accepts whole frames within its original recording's half-open interval.

## Bind a frontend

| Need | Entry point |
| --- | --- |
| Observe the playing program | Subscribe to `PlayerEvent::MarkersChanged` for personal data and `WaveChanged` for transport/program changes. Read `Player::program_markers()` for an immutable snapshot. `segments` contains per-segment bindings, `markers` contains projected rows in program order and `unavailable` gives segment-specific reasons. |
| Capture a command | Take `Player::marker_context()` when the action begins. Use `marker_playhead()` for a clock sample or use the selected segment and absolute source frame. Capture a right-click position before the viewport advances. |
| Create, move, rename, recolor or remove | Call `submit_marker_edit(context, segment, edit, callback, cx)`. An update or removal supplies the original `SavedMarker` with its row revision. Await the callback before confirming success. Successful writes refresh all active views. |
| Jump | Pass a projected row and the captured context to `go_to_marker`. Previous and Next use strictly earlier or later program time within the displayed scope. Coincident points remain individually accessible in the list. Seeking preserves the transport's current play or pause intent. |
| Draw a waveform layer | `marker_overlay(Some(i))` selects one compact-strip segment. `marker_overlay(None)` selects the contiguous source run around the detail deck. Use the same oriented projection, exact viewport origin and snapped target bounds as the waveform. `Overlay::visible` and `paint` use Waveform Native's frame projection. |

The player owns one bounded serial marker worker and coalesces program reads and pending navigation. The worker verifies the logical owner, source, CUE interval and saved row. Navigation carries open media leases through the existing program seek. Admission checks the capture against the command queue, and the transport checks the active occurrence, seek revision, queue and source before reconciling the destination. A moved browser selection has no role in a command captured on the playing program. A future selection-based panel needs its own view-generation check before publishing.

The model releases the previous program snapshot when the source changes. Views can share snapshots through `Arc` and release them when dismissed. Forms retain their captured context and original row until accepted or closed. The detailed waveform uses normal scene paints while a marker moves through view, and retained texture updates on stretches without visible markers. Marker edits operate independently of audio analysis and cached waveform evidence.

## Qualification

`python -B tools/qualify_markers.py <qualification-exe> <new-output-folder>` runs the 48, 44.1 and 32 kHz CUE fixture on a private Windows desktop. It exercises playhead and pointer creation, editing, exact paused cross-file navigation, a playing seek, restart, nested keyboard controls and removal. Screenshots check that a colored line moves during following playback and changes position with a vertical, reversed or independently panned deck.

On the 144 DPI run, selecting 24 seconds on the 60-second program stored frame 264,600 in its second source. The editor moved the point to 264,750 and changed its color to `#E159AA`. A 350 ms interval between captures moved the visible cue line left during playback. Reversing the vertical deck reflected the same cue around the playhead. The native controls cover the player and its waveforms. The comprehensive Cue Points panel, custom shortcuts and performance controls remain frontend work.

Run the same command with `--partial-cd` to remove one neighboring source before the first scan. With Full CD unavailable, the current chapter keeps its verified sheet revision. At 144 DPI both a paused Next and a playing Previous landed at 12 seconds, frame 384,000 of the available 32 kHz recording. A changed chapter boundary invalidates the original chapter's sheet evidence.

Run with `--quit-during-save` to hold an accepted cue point edit behind a SQLite writer lock while closing the native window. It checks that Quit rejects a later edit, waits for the accepted edit, and restores the saved cue point after reopening.
