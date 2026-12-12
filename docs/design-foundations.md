# Native workspace and interaction

Each browser, queue and instrument is a panel with a stable instance identity. Its state and focus survive moves, splits and restoration. Browsing or rearranging panels preserves the playback occurrence.

## Layout

- The topmost panels share their header row with the Windows caption. Empty caption space drags the window. Tabs and explicit grips move panels. Preserve maximize, Snap, system controls and a continuous top edge.
- Each panel supplies its minimum operating width and height, including its chrome. A horizontal split sums child widths and takes their maximum height. A vertical split applies the reverse. Tab groups reserve enough space for their members. Below the center’s operating size, scroll the workspace and keep the player accessible.
- A divider press captures geometry and preferred sizes. Transfer available space across neighboring slots subject to their limits. Clamp movement at the limit. Once the pointer returns to the available range, the divider follows it without accumulating drift. Store preferences independently of constrained geometry. One release commits one gesture to undo history.
- Give the center room to operate. When the side docks compete, the dock touched least recently gives way first. Folding temporarily hides a dock while preserving its open state and preferred width. A fold during a drag reanchors the gesture at the visible seam and retains its original undo point.
- An explicit show or hide is a user edit. Restore split axes, child order, selected tabs, identities, browser states and preferences on launch. Opening a new browser uses the central workspace. A local panel picker targets its own group.

## Appearance

Graphite is the default. Porcelain uses a light neutral palette, and Follow Windows responds to the system appearance. Canvas holds panel content, chrome frames the window, transport holds the player and raised surfaces hold menus. Use artwork and audio to carry color. Use the shared typography, spacing and material tokens. Keep display geometry in logical pixels until the native rendering boundary.

Standard density uses 14 px body text, 13 px secondary text, 12 px labels, 40 px headers and 32 px list rows. Use a second line when the available width warrants it. Keep small text legible in resting, hover, selection and focus states. The resize grip follows its actual divider at each scale. Genuine native platform materials remain a future platform capability.

## Controls and focus

- Browser headers identify their own location. Multiple panels share a tab strip. Actions belong to the panel, tab, row or application whose state they change. Prefer inline editing, contextual menus and non-modal surfaces. Show work and state with the shared activity indicator, a name and a number. Words appear only for exceptions such as Paused or Storage full, and explanations belong in tooltips and accessible descriptions.
- Show a useful empty state and its relevant action. Keep controls reachable with a keyboard and expose names, roles, selection, expansion and disabled states through UI Automation. Enter and Space activate the focused control while global playback shortcuts are bound. Escape dismisses transient surfaces and restores focus.
- Ctrl+Z and redo replay session edits. A focused text editor handles its own undo. Mouse Back and Forward remain browser navigation.
- Make motion short, interruptible and responsive to reduced-motion settings. Use physical-pixel alignment for waveform markers and divider tracking. A seek preview, cue and actual playhead must remain distinguishable.

## Music surfaces

Library starts with Tracks, Releases, Artwork and Artists, followed by personal destinations. Files follows physical folders. Each browser preserves its own columns, filter, selection, expansion and navigation history. The track table follows the active view order. The musical tree uses verified relationships.

A release page keeps its identity, artwork, available actions and disc selector together. The introduction sits beside or above its Tracks as space permits. A listener can request a single column. Preserve authored disc and CUE order. A playlist has its own identity and ordered occurrences. Collections and playlists can draw their visual identity from their music. Playlist folders, manual library order and pinned destinations belong to the catalog. Section order, disclosure and scroll belong to the panel. A pin keeps its target through a disconnected drive or a playlist undo. A removed target remains identifiable and can be unpinned.

The window keeps one player bar below the workspace. Its Track, transport and master output stay in the same order as the window narrows. Keep the controls reachable by tightening spacing and truncating long titles. Reserve the same space for the cover while artwork loads or when it is missing. Panel changes leave playback and the queue uninterrupted.

The seek slider is the default. The optional overview uses the same position, scope and seek command. A fitted overview stays still while the playhead moves. Panning interrupts follow. Independent Waveform panels can inspect detail while the player shows the whole program. Indicate the playing Track in its visible context and keep cue pads distinct from navigation.

## Frontend verification

Follow [native visual qualification](../AGENTS.md#native-visual-qualification) before editing and through review. Check constrained sizes, independent panels, keyboard operation, silent playback and restoration in the real window. [Product roadmap](engineering/roadmap.md) · [Dock mechanics](../vendor/README.md)
