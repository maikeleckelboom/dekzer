# Cue points in the native player

A saved cue point belongs to one catalog track. Its playlist and queue occurrences share those points. The active occurrence owns playback. CUE chapter boundaries describe the authored program. [Storage and evidence](musical-markers.md)

## Native controls

Open **Cue Points** from the workspace panel picker or choose **Show Cue Points** in Now Playing or either waveform menu. The panel opens beside the content and can be moved, hidden and restored like other workspace panels. It follows the player's current scope. Track shows elapsed time from the track start. Full CD shows disc time and groups cues under the chapter that owns them.

The panel opens on cue pads: compact colored pads in chronological order that wrap to the panel's width. A pad shows the cue's number, name and time. Pressing a pad plays its cue at once in the current play or pause state, with no menu or editor in the way. Enter or Space plays a focused pad. The pad for the section playback is in stays lit. **Show cue list** switches to a chronological list with an edit action on each row for preparation and long names. The panel remembers the choice.

A cue's number is its position in time within its track. Pads, list badges and detailed waveform flags share it. It is not a slot. A track holds up to 256 cues, the pads scroll when they exceed the panel, and a cue added before others renumbers the later ones. Saved cues keep their identity, name and exact source frame. A cue keeps the numbered name it received when it was created, so a renumbered cue can show a badge that differs from its default name until it is renamed.

Choose **Add cue** or the dashed **+** pad after the last cue to mark the playhead. Alt-click either waveform, or choose **Add Cue Point Here** from its menu, to mark the position under the pointer without seeking. Each new cue gets a numbered name and palette color within its track. The previous and next buttons navigate in chronological order within the displayed scope.

Accepted writes appear immediately. A new cue shows as **Adding…** until storage allocates its name and color. An edited cue shows its new values while it saves, and a removed cue fades until the write commits. These provisional pads do not play. A failed write restores the saved cue and reports the reason in a notification. A press on a cue whose destination is not yet prepared keeps the pad pressed while the player verifies and prepares it. The status line counts saved cues. A chapter without its source explains why its cues are unavailable.

Right-click a pad, a row or a waveform cue, or use the menu button that appears on a hovered pad, for **Edit Cue Point…**, a **Color** submenu that recolors at once, **Move Cue to Playhead** when the playhead is in the cue's track, and **Remove Cue Point**. F2 opens the editor for the focused pad or row. Repositioning always begins with an explicit command so grabbing the waveform near a cue keeps the transport gesture predictable.

The two waveforms share a cue's color and number but not its geometry. The compact overview is a seekable map, so a cue there is a small triangle in its saved color hanging from the strip's upper edge. A dark keyline separates it from bright evidence and close neighbors. Hover a triangle for the cue's name and time, and press it to play the cue. The rest of the strip stays a seek surface, and the overview playhead is a plain neutral line. The detailed waveform draws the saved frame as a rimmed line across the lane, and a numbered flag at the leading amplitude edge points into the passage the cue starts. Flags that would overlap stack in up to three lanes. Where pointer targets coincide, the later cue wins and the panel exposes every cue. The detailed playhead keeps its inward wedges. The geometry rotates and reverses with the time axis. A chapter join has a plain separator. Dragging the overview adds a separate seek preview.

**Edit Cue Point…** opens the editor as a sheet below the cues in the same panel, so the cues stay in view and the edited cue is outlined. **Track time** accepts minutes, seconds and up to three decimal places. The adjacent Full CD or program readout includes earlier chapters. Expand **Exact source frame** to enter an integer directly. A time edit rounds to the nearest frame in the owning track. Opening the editor or changing a name or color preserves the original integer exactly. **Use playhead** samples the current frame within that same track. Six swatches and a custom RGB field set the saved color. Save or press Enter to apply. Escape or Cancel closes the draft and returns focus to the cue. Remove deletes the point. Another cue's editor opens only after a save in progress finishes. A failed verification keeps the draft and explains the failure.

The fitted overview stays stationary. Zooming in follows playback and centers the playhead up to the source edges. Horizontal scrolling or Shift-scroll pans independently. Further zooms hold the pointer’s musical position. **Follow** beside the player controls or **Follow Playback** in the waveform menu recenters the view. Cue activation and seeking preserve the camera mode. A scrub keeps its starting mapping until release. **Fit Overview** restores the whole source.

Playhead creation samples the shared presentation clock at activation and rounds to the nearest source frame. The final displayed sample can be marked at EOF. The compact strip resolves a pointer through its current camera and the program's integer-nanosecond lookup, assigning a join to the following chapter and the final edge to the last frame. Detail decks capture the last displayed physical viewport and orientation when their menu opens. A click over blank space beyond a reachable interval has no marker action. Moving a marker accepts whole frames within its original track's half-open interval.

## Bind a frontend

| Need | Entry point |
| --- | --- |
| Observe the playing program | Subscribe to `PlayerEvent::MarkersChanged` for personal data and `WaveChanged` for transport/program changes. Read `Player::program_markers()` for an immutable snapshot. `segments` contains per-segment bindings, `markers` contains projected rows in program order and `unavailable` gives segment-specific reasons. |
| Show writes and preparation in progress | Subscribe to `PlayerEvent::CueActivity`. `pending_cues()` yields accepted but unconfirmed creates, updates and removals on the current program with their segment. `arming_cue()` names the cue whose cold destination is being verified and prepared. Both settle with the write or jump. |
| Number a cue | `cue_number(snapshot, index)` gives the cue's 1-based chronological position within its owning track. |
| Capture a command | Take `Player::marker_context()` when the action begins. Use `marker_playhead()` for a clock sample or use the selected segment and absolute source frame. Capture a right-click position before the viewport advances. |
| Create, move, rename, recolor or remove | Call `submit_marker_edit(context, segment, edit, callback, cx)`. An update or removal supplies the original `SavedMarker` with its row revision. Await the callback before confirming success. Successful writes refresh all active views. |
| Jump | Pass a projected row and the captured context to `go_to_marker`. Previous and Next use strictly earlier or later program time within the displayed scope. Coincident points remain individually accessible in the list. Seeking preserves the transport's current play or pause intent. |
| Draw a waveform layer | `marker_overlay(Some(i))` selects one compact-strip segment. `marker_overlay(None)` selects the contiguous source run around the detail deck. Use the same oriented projection, exact viewport origin and snapped target bounds as the waveform. `Overlay::placed` and `paint` use Waveform Native's frame projection with a `CueStyle`: `Overview` triangles or `Detail` lines and stacked flags. `cue_at` resolves the pointer from the same geometry. |

The player prepares saved destinations on a separate worker. Each prepared cue carries a verified catalog owner, source and sheet leases, its saved revision and decoded audio at the exact source frame. A cold activation verifies and prepares its destination asynchronously. Admission checks the captured playback identity. The transport reconciles the queue occurrence and switches the persistent cue sound at an output block boundary. A moved browser selection has no role in a command captured on the playing program. A future selection-based panel needs its own view-generation check before publishing. [Preparation, execution and latency](prepared-navigation.md)

The model releases the previous program snapshot when the source changes. Views can share snapshots through `Arc` and release them when dismissed. The editor sheet retains its captured context and original row until accepted or closed. The detailed waveform and compact strip retain their cue textures across pointer movement. A change in the scene layout can rebuild the affected surface. Marker edits operate independently of audio analysis and cached waveform evidence.

## Qualification

`python -B tools/qualify_markers.py <qualification-exe> <new-output-folder>` runs the 48, 44.1 and 32 kHz CUE fixture on a private Windows desktop. It exercises playhead and pointer creation, editing from a focused pad with F2, exact paused cross-file navigation, a playing seek, restart, Space on a focused pad and removal from a pad's menu. Screenshots check that a colored line moves during following playback and changes position with a vertical, reversed or independently panned deck.

Run with `--standalone` for waveform-to-panel creation, chronological ordering in the list view, button accessibility and repositioning to the sampled playhead frame. The standalone journey also drags Cue Points into the Waveform tab group and verifies that the panel ID, the list choice, tab order and active tab survive restart. The mixed-rate journey checks both scopes in the pad view, chapter groups, persisted panel placement, the editor sheet, panel-to-waveform color changes, keyboard activation and cross-file seeks.

The mixed-rate regression creates a point at disc time 0:24.000, frame 264,600 of file two. Editing its frame to 264,750 shows 0:24.003. The native keyboard checks close the editor and reopen the same row with Enter, activate a cue while zoomed and resume following with Space.

The design review used The Blaster’s *War Is Coming Man* and a three-file preparation CUE assembled from local Thunderdome Die Hard III FLACs on the release qualification build at 144 DPI. It created seven Track and nine Full CD cues from the waveform, renamed and recolored four through the pad menu and editor sheet, and verified the seeks from a pressed pad and an overview triangle. It then added three cues 9 and 12 device pixels apart on the detailed waveform and turned and reversed its time axis.

| Native capture | What to inspect |
| --- | --- |
| [Track pads](evidence/cue-points/track-pads.webp) and a [pressed pad](evidence/cue-points/pad-pressed.webp) | Pads in time order, the lit section, numbered flags on the detailed waveform and triangles on the overview |
| [Full CD pads](evidence/cue-points/full-cd-pads.webp) and [list](evidence/cue-points/full-cd-list.webp) | Chapter groups, per-track numbers and owning chapters |
| [Editor sheet](evidence/cue-points/editor.webp) | The outlined cue above the sheet, track time with program time, the palette and the exact frame disclosure |
| [Overview hover](evidence/cue-points/overview-hover.webp) | Triangles along the upper edge, the plain overview playhead and the hover label |
| [Crowded cues](evidence/cue-points/coincident.webp) | Three nearby flags stacked in lanes beside the playhead at native scale |
| [Vertical](evidence/cue-points/vertical.webp), [vertical reversed](evidence/cue-points/vertical-reversed.webp) and [horizontal reversed](evidence/cue-points/horizontal-reversed.webp) | Flags at the leading amplitude edge pointing into the passage as the axis turns and reverses |
| [Dock minimum](evidence/cue-points/minimum.webp) | Pads, list and the compact editor at 244 × 192 logical pixels |

The overview reuses the chapter texture while a zoomed viewport stays inside one chapter with no visible cue. Cues and chapter joins that move within the viewport use a scene redraw. With less than 280 logical pixels of content, an open editor takes the place of the status line and cues. Name, Time, Save and Cancel stay visible and the remaining fields scroll.

Run the same command with `--partial-cd` to remove one neighboring source before the first scan. With Full CD unavailable, the current chapter keeps its verified sheet revision. At 144 DPI both a paused Next and a playing Previous landed at 12 seconds, frame 384,000 of the available 32 kHz recording. A changed chapter boundary invalidates the original chapter's sheet evidence.

Run with `--quit-during-save` to hold an accepted cue point edit behind a SQLite writer lock while closing the native window. It checks that Quit rejects a later edit, waits for the accepted edit, and restores the saved cue point after reopening.
