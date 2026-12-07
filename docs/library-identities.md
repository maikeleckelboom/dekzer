# Playlist and collection identities

Every playlist and collection carries an identity, drawn from its own music unless the listener chooses another, so it is recognizable before its name is read. The identity belongs to the playlist or collection, not to a surface: the sidebar, the Playlists and Collections lists, a playlist's page, search results and the Appearance editor all draw it from one authority, and a change appears everywhere at once. [Design specification](design-foundations.md#sidebar)

## Decisions

### Sidebar

- **Destinations.** Tracks, Releases and Artists come first; Favorites and Recently Played follow after a small gap rather than a heading. Tracks replaces All Music everywhere the view is named, because Releases and Artists browse the same whole library. Releases keeps its name for compilations, singles, multi-disc sets and CUE programs. Artists uses a person rather than a microphone, which misdescribed producers and instrumentalists. Recently Played uses a fading clock. The Releases view picker and search results use the same release glyph.
- **One label edge.** Destination glyphs are centered in a column as wide as an identity, so glyph rows and artwork rows start their labels on one edge. The leading column still starts on the sheet labels' 14 px edge.
- **Selection.** The selected row keeps the browser's surface; its glyph and label brighten. The accent color left the selected glyph: color now comes from artwork and from symbols the listener tints.
- **Identity size.** Natively compared at 24, 28 and 32 logical pixels in 36, 40 and 44 px rows. At 24 a four-cover mosaic stops reading as four covers; at 32 the list loosens without showing more. 28 px in 40 px rows was kept. Destination rows stay 32 px. [Comparison](evidence/sidebar-identities/identity-sizes.webp)
- **Section headings.** While a section is open, its disclosure and add button appear with the pointer or keyboard focus; a collapsed section keeps its disclosure. Space stays reserved, so nothing shifts. Focused, they are operated by Space and Enter without the pointer.
- **Tabs.** Library and Files were evaluated and left unchanged.

### Playlists and Collections lists

- **A list of identities, not a table.** Each row shows the identity at 44 px, the Releases list's artwork size, with the name above what it holds: track count and length, Empty, Not available for a collection that cannot be reached, or a collection's scan progress. The single Playlist or Collection column heading is gone: the tab and the breadcrumb already name the list, and there are no columns to sort or size.
- **Component.** Kit 0.10's `List` was evaluated from its source: it virtualizes rows, exposes list and list item roles with position and selection, binds Up, Down, Enter and Escape, records the right-clicked row and brings its own search field. The browser's table already gives these rows the same, plus what the Releases list relies on: the browser's filter row instead of a second search field, its focus outline, the shared row menus and scroll restoration across history. Moving to `List` would reconnect all of that for no change the listener sees, so the lists keep the table without its heading row and present each row as an identity.
- **Actions.** A playlist row offers Open, Open in New Tab, Play, Play Next, Add to Queue, Appearance, Duplicate and Delete Playlist; a collection row offers Appearance. These are the sidebar's own commands; Rename stays in the sidebar, where the name is edited in place.

### Playlist page

- **Header.** A playlist page leads with its identity at 104 px, its name in the release page's display size, its track count and length, and **Play Playlist**. A release page's artwork is 136 px; a playlist page is first a table to work in, so its header is 40 px lower. Below 460 px of height for header and tracks together, the header compacts to one 56 px line, as a release page's does. Under it the track table keeps its configurable columns, waveform previews, sorting, filtering, ordering, selection, ratings and playback.
- **Two ways to play.** Play Playlist plays the whole playlist in its own order from its first entry, whatever the table's sort or filter shows. Activating a row plays from that row in the order the table shows. An empty playlist disables Play Playlist.
- **Editing.** The header's identity is a button that opens the Appearance editor, with a tooltip and keyboard focus.

### Collections

- **No persistent header.** A collection is usually a large source browsed by its tracks, releases or folder tree, often many levels deep. A header would take space from that browsing on every visit and repeat the breadcrumb, so collection pages keep their toolbar and breadcrumb. The identity appears in the sidebar, the Collections list and search results. Collections keep a folder by default; an unreachable collection shows a crossed-out folder whatever its identity.

### Search

- Playlist and collection results show their identity at 28 px. Other results center their glyph in the same column, so every title starts on one edge. Breadcrumbs, menus and tabs carry no artwork.

### Release Covers

- **Composition.** One to four distinct covers: full, side by side, a half and two quarters, or a two-by-two grid, each cropped from its center.
- **Representative covers.** The first distinct releases in playlist order, or folder order for a collection. Reordering the playlist can change which releases appear. They use the same cover precedence as the release shelf. [Cover resolution](release-artwork.md#cover-resolution)
- **A bounded window.** The library offers each playlist and collection its first eight distinct releases. A composition takes their covers in that order until it has four different pictures. When most of those eight have no artwork or share one picture, the composition shows fewer covers rather than looking further into a large playlist. Candidates after the fourth cover are never decoded.
- **The same picture once.** Covers are told apart by what they show, not by file. Each decoded thumbnail carries a fingerprint of its brightness gradients on a 9 by 8 grid and its average color, computed from the thumbnail already being decoded. The same artwork embedded in several recordings, or saved at different sizes or locations, matches within four of 64 gradient cells and one of 32 color steps, and appears once. Two different, nearly flat covers of the same color can match, and the mosaic then shows one cover fewer.
- **Duplication.** A duplicated playlist starts with its original's identity, sharing any chosen image.

## Ownership and lifecycle

- **One authority.** `artwork::identity::Identities` is the application's identity authority, installed once by the workspace and read by every surface. Its modules separate the identity model (`model`), the durable store (`store`), automatic composition (`compose`), presentation at any size (`tile`) and the editor (`editor`). The subject's identity is its representation. The *Release Covers* choice uses representative covers from the subject's music. An *authored image* is a listener-supplied picture owned by the identity store.
- **Store beside the library.** Identities belong to the library's playlists and collections, not to one workspace, so they are kept in `identities.sqlite3` beside `library.sqlite3`, shared by the primary workspace and any recovery session. Adding a table to the library would change its schema, which this build refuses to open unchanged, so the store has its own versioned schema and refuses another version without altering it.
- **Earlier choices.** Adoption records the source workspace and its choices in one transaction. A workspace keeps its recoverable choices until adoption succeeds. An explicit reset stores the subject's default in the existing schema, so an unopened recovery workspace can fill an unconfigured identity and cannot undo a reset. Legacy image registrations have an empty digest. Releasing one keeps the original file for other workspace snapshots.
- **Publication.** The worker prepares an authored image under the shared decoder budget, bounds it to 512 px and encodes it as PNG. It reuses an active image only after comparing its bytes. For a new asset it writes and flushes a temporary file, renames it into the Artwork folder, then commits the registration and subject reference together. The filename combines a 128-bit SHA-256 prefix and a SQLite row number. Failed publication can leave unregistered bytes, which cleanup conservatively retains.
- **Reclamation.** Session history pins the earlier and later imported images for each recoverable choice. After a reference or history pin is released, the last active workspace may mark unreferenced images for reclamation. Before each unlink, the reclaimer takes the SQLite writer lock and rechecks both the current mark and the absence of references. It holds that lock until it has removed the file and retired the registration. This permits safe filename reuse even when another session is still processing an older list of marked files. An interrupted deletion is retried on load. Cleanup failure leaves the committed choice successful.
- **Ordering and shutdown.** File selection, symbol choices, resets and duplication enter the same worker queue. Duplication reserves its place before the library assigns the new playlist ID, so a later source edit and the shutdown barrier follow the copy. Selecting a file queues its preparation and publication immediately, so Quit's queue barrier includes that work. A newer choice cancels superseded image preparation. Store acknowledgements reach the authority through one ordered receiver. While an edit is pending, surfaces keep the last displayed choice. If the latest write fails, the authority reports the failure and displays the most recent successful commit, including a previously superseded write that had already committed. A reset is always submitted, including when the default is already visible. Rapid symbol and tint clicks compose from the latest requested choice.
- **Deleted subjects.** Deleting a playlist or removing a collection retains its choice for session undo. Restoring the original subject ID recovers the choice across surfaces. On startup the catalog reads live playlists, collections and their highest issued IDs in one SQLite read transaction. The identity worker receives that snapshot and prunes missing subjects within its bounds when no peer workspace can still restore them. A subject created during or after the read has a higher ID and keeps its identity and image.
- **Derived artwork.** Artwork candidates are presentation, not library state. They are read after, and apart from, the library listing and every playlist edit, so a failure to read them leaves the previous candidates, and never blocks navigation, playback or a committed edit. A playlist edit, creation or duplication reads only that playlist's candidates; a scan or collection removal reads every subject's once, coalescing a burst of scans.
- **Resources.** Sidebar identities, artwork strips, headers and table rows share thumbnail renditions. Each visible consumer holds its rendition through GPUI element state. The final release drops its atlas entry and places a completed raster in a pool of up to 256 idle results and 16 MiB. Cover locations have a separate 1,024-entry budget. [Artwork delivery](release-artwork.md#thumbnail-residency)

## Evidence

Evidence for this revision is recorded in the pull request. Earlier sidebar captures: [before and after](evidence/sidebar-identities/before-after.webp), [heading hover, collapsed section and restart](evidence/sidebar-identities/heading-collapse-restart.webp), [hover and keyboard focus at a 176 px sidebar](evidence/sidebar-identities/narrow-hover-focus.webp), [playlist menu](evidence/sidebar-identities/playlist-menu.webp), [artwork editor](evidence/sidebar-identities/editor-artwork.webp) and [symbol editor](evidence/sidebar-identities/editor-symbol.webp).

`tools/qualify_identities.py` drives the Appearance editor with the real Windows file dialog in a private desktop, on a copy of a prepared library: cancellation, an unreadable file, replacement, an import overtaken by a newer choice, a reset during an import, keyboard choices while music plays, duplication, deletion and a restart, and checks the store and the `Artwork` folder after each. `tools/qualify_library_sidebar.py` also operates the hover-revealed disclosures with Space and Enter after focusing them through UI Automation, with the pointer away. That focus is not keyboard modality, so the focus-visible reveal itself was not captured.

## Limitations

- Physical 96 and 120 DPI displays remain unverified.
- Dragging tracks onto a playlist row in the Playlists list is not offered; the sidebar's playlist rows and the playlist page accept dropped tracks.
- The unreadable-image notice is drawn but not exposed to UI Automation by name.
