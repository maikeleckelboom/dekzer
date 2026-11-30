# Sidebar and playlist identities

Library's sidebar leads with ways to browse the whole library, then the listener's own destinations, collections and playlists. Playlists and collections carry an identity drawn from their own music, so they are recognizable before their names are read. [Design specification](design-foundations.md#sidebar)

## Decisions

- **Destinations.** Tracks, Releases and Artists come first; Favorites and Recently Played follow after a small gap rather than a heading. Tracks replaces All Music everywhere the view is named, because Releases and Artists browse the same whole library. Releases keeps its name for compilations, singles, multi-disc sets and CUE programs. Artists uses a person rather than a microphone, which misdescribed producers and instrumentalists. Recently Played uses a fading clock. The Releases view picker and search results use the same release glyph.
- **One label edge.** Destination glyphs are centered in a column as wide as an identity, so glyph rows and artwork rows start their labels on one edge. The leading column still starts on the sheet labels' 14 px edge.
- **Selection.** The selected row keeps the browser's surface; its glyph and label brighten. The accent color left the selected glyph: color now comes from artwork and from symbols the listener tints.
- **Identity size.** Natively compared at 24, 28 and 32 logical pixels in 36, 40 and 44 px rows. At 24 a four-cover mosaic stops reading as four covers; at 32 the list loosens without showing more. 28 px in 40 px rows was kept. Destination rows stay 32 px. [Comparison](evidence/sidebar-identities/identity-sizes.webp)
- **Composition.** One to four distinct covers: full, side by side, a half and two quarters, or a two-by-two grid, each cropped from its center. Native comparison showed no need for seams between covers at this size.
- **Representative artwork.** The first distinct releases in the playlist's own entry order, not a browser's sort or filter. A ranking by how many entries each release contributes was considered and rejected: it would change the cover when one track is added, and the listener could not predict or steer it. Entry order is stable when tracks are appended, and reordering the playlist is a visible way to choose its cover. The editor says so.
- **Collections** keep a folder by default, because they are folders on disk. Artwork, from the first releases in folder order, is one choice away. An unreachable collection shows a crossed-out folder whatever its identity.
- **Section headings.** While a section is open, its disclosure and add button appear with the pointer or keyboard focus; a collapsed section keeps its disclosure. Space stays reserved, so nothing shifts.
- **Tabs.** Library and Locations were evaluated and left unchanged: their labels already share the sidebar's leading edge, and the selected sheet already continues into the sidebar's surface as workspace tabs continue into their panels.

## Architecture

- `store::artwork` reads each playlist's and collection's first eight distinct releases with one SQL statement each. A release is grouped by its first disc, so a box set fills one cell; a track without a disc row counts as its own release. Only present recordings are offered, and each candidate names its audio source, its CUE sheet and its disc's cover file.
- `Catalog` keeps those candidates beside playlists and collections. Loading and scans replace all of them and advance an artwork revision so new cover files are found. A playlist edit recomputes only that playlist; renaming recomputes nothing; creating or duplicating recomputes every playlist.
- `artwork::identity` owns the identity model (`Subject`, `Identity`, `Symbol`, `Tint`), the listener's choices (`Identities`), the composition rule and rendering (`tile`), and the editor dialog. Any surface can show an identity at any size with `identity::tile`.
- Artwork resolves through the existing `TrackCover` and `CoverThumbnail` pipeline. Covers decode off the interface thread at the existing fixed edges and share the bounded thumbnail cache with tables and headers. A sidebar identity at 28 px uses the 64 px edge at 100 to 200 %. `TrackCover::lookup` distinguishes a cover that is still loading from one that does not exist, so a mosaic waits for earlier candidates instead of rearranging as they arrive, and candidates after the fourth cover are never decoded.
- The sidebar lays out every row, so only rows in view and eight on either side resolve artwork; the others hold a neutral tile and resolve as they scroll in. A long list of playlists therefore cannot push the covers a table shows out of the shared cache.
- Choices are saved with the workspace profile under `identities`, only where they differ from the default. Adding the field needs no library schema change, and older profiles load unchanged. A chosen PNG or JPEG is decoded off the interface thread, bounded to 512 px and stored once in the profile's `Artwork` folder, named by its content. Deleting a playlist or removing a collection forgets its choice, and a stored image no choice uses any more is deleted. A missing or unreadable image falls back to the default symbol.
- Inside the editor, Enter chooses the focused symbol, tint or command, as Space does; elsewhere in a dialog Enter still confirms.

## Evidence

Native captures at 150 % (144 DPI) on a private desktop with silent output and an isolated copy of an indexed library of 2,129 recordings: [before and after](evidence/sidebar-identities/before-after.webp), [heading hover, collapsed section and restart](evidence/sidebar-identities/heading-collapse-restart.webp), [hover and keyboard focus at a 176 px sidebar](evidence/sidebar-identities/narrow-hover-focus.webp), [playlist menu](evidence/sidebar-identities/playlist-menu.webp), [artwork editor](evidence/sidebar-identities/editor-artwork.webp) and [symbol editor](evidence/sidebar-identities/editor-symbol.webp). The test playlists covered an empty playlist, twelve tracks of one release, two and three releases, six releases under a long name, and a 36-entry playlist of many releases. A seeded image identity and a collection set to Artwork rendered and survived a restart.

`tools/qualify_library_sidebar.py` passed on the new build: heading geometry, hover, creating a playlist from the add button, collapsing without navigating, persisted disclosure and continued playback. Three expectations were stale since #50 and failed identically on `main`'s build; they now follow the current geometry, and the open disclosure is pressed after the pointer reveals it.

With playback running, Space on a focused symbol chose it, Tab and Enter chose the next one, Enter on a tint applied it, the dialog stayed open and playback continued.

With 88 playlists, scrolling the whole list resolved rows as they arrived, at most 35 cover decodes a second on the development build, and cover requests and decodes fell to zero within a second of the list coming to rest, from `DISQRO_PLAYBACK_TRACE`.

Query time on that library with two added playlists of 20,000 and 50,000 random entries (70,074 entries in all, SQLite 3.49, median of five): every playlist 58 ms, the 50,000-entry playlist alone 46 ms, a six-entry playlist under 0.1 ms, every collection 0.3 ms. All run on the library worker.

## Limitations

- The Windows file dialog that **Choose Image…** opens was not driven in the private desktop. Storing and bounding the image is covered by a unit test, and rendering and restoring a stored image was checked natively from a seeded profile.
- Duplicating a playlist does not copy a chosen identity; the copy starts with its own artwork, which is the same mosaic.
- Dragging tracks onto a playlist row keeps its existing drop highlight; it was not rerun natively.
- Physical 96 and 120 DPI displays remain unverified.
