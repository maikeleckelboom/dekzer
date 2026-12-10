# Releases and Files

**Library** holds the indexed collections, Artists, Releases, Favorites, Recently Played and playlists. **Files** holds the Places. Each Place expands to show its own folders. A multi-disc album appears as one release with its discs beneath it. **Play Release** plays them in order.

[Locations revealing a CD opened from the address bar](https://github.com/maikeleckelboom/dekzer/blob/06c7dcdf5d2db576a4307016bb9599b6be65a062/docs/evidence/locations-reveal.png)

## Files

C:, Downloads, Music, other available drives and your own Places are roots of one tree. The arrow opens a branch and the name opens its folder. The address bar and Parent reveal the ancestors of the destination. Back and Forward preserve the tree's manual expansion. Library and Files share a tab group by default and can stack vertically in the same sidebar. [Controls and menus](listening-workspace.md#library-and-files)

**Add Music Folder** is available from the Library menu, the collection menus and the empty Tracks view. **Tracks** shows the complete index. Each registered collection has its own row.

## What counts as a release

A **disc** is a CUE program or a tagged album in one folder. Global **Releases** includes single-disc albums, singles and EPs, CUE programs, and authored groups of multiple discs. Dekzer groups discs when one of these rules applies.

- **Disc folders.** A folder whose music lives entirely in subfolders named as discs, such as `CD1`, `CD 2`, `Disc 3` or `CD1 - Electronic Overdrive`. Each disc folder holds exactly one disc, the numbers run from 1 without gaps, and a disc tag, if present, agrees with its folder.
- **Disc tags.** Tagged discs in one folder that share an album and are numbered 1 to n by their disc tags, with no untagged disc of that album beside them.

In both cases the discs' titles must agree once their disc markers are removed: `Thunderdome I - F*ck Mellow… (CD1)` and `Thunderdome I - F ck Mellow… (CD2)` agree, while a title that names a different disc number than its folder does not. A subtitle that only one disc carries, such as `(CD2) - Hardcore - Evil Activities` or the `Filthy Kicks` of `CD2 - Filthy Kicks`, is shown beside that CD. Discs can belong to the same release even when their years differ or a year is missing. A release shows a year only when every disc supplies the same year. Filtering to one disc keeps that rule. Individual CDs and tracks retain their source years.

Everything else stays a set of independent discs. Volumes and editions in neighboring folders never merge, nor do compilations credited to the same artist, a remaster in its own folder, a folder with a gap such as CD1 and CD3, a disc folder holding two programs, or a release folder that also holds other music. A missed release is better than a wrong one.

In the Thunderdome archive this finds 48 releases of two to four CDs and keeps three single CDs apart: 108 discs, 2,123 tracks, as before. The *Chapter XXI* sheets give CD 1 the year 1998 and CD 2 the year 1988. Its release heading shows two CDs and 40 tracks and leaves the year blank.

In the default collection order, each release occupies the position of its first authored disc. Grouped Tracks keeps the matching tracks together under one release heading, in disc and track order. Searching can hide Disc 1 without moving the release. The Releases shelf and **Play Collection** follow the same order for the matching music.

## Browsing

**Releases** lists each release once: its cover, its title with the album artist and number of discs beneath, and its year, tracks and time. The time column leaves room for releases that last hours, such as `2:26:51`, as every Time column does. Single discs keep their own row. Double-click a release to open its page. Tree offers expandable branches in applicable destinations. [Musical hierarchy](musical-hierarchy.md)

A release and its discs are one place with a scope. Every page names the release with its artwork, title, album artist and year, and what it holds, then **Play**, **Shuffle** and the playlist-add icon. A release of several discs adds a disc navigator beneath what it holds: **All Discs**, **Disc 1**, **Disc 2** and so on, each disc drawn with its printed face when the release's artwork has one, and otherwise as a neutral disc. **All Discs** lists every disc under its own divider. A disc lists only its own tracks, shows its own artwork, names itself in its extent line and offers **Play Disc**. Choosing a scope opens it as the breadcrumb does. Back and Forward restore each scope with its search, selection and scroll position, and **All Discs** from a disc selects that disc's divider in the release. The scope choices, the breadcrumb's disc menu and **Next disc** read one projection of the collection, so they offer the same discs in the same order. When discs have authored titles, or too many discs for one line, the navigator lists each disc in a compact row with its title and duration; the title also appears in the extent line while the disc is shown. Choosing a disc changes what the page lists and never interrupts playback; the playing disc keeps its playback marker wherever the scope is.

When both columns fit, the identity sits beside the tracks. Its default width is 320 logical pixels at standard type size. Drag its edge to set a width for this browser, or double-click to restore the default. The artwork gives way on a short page so the actions stay in view. In a narrower pane the identity leads the track list and scrolls with it. Beside the tracks the disc choices end the identity column, so they stay in view while the tracks scroll; above them they form one strip before the tracks. Beside the identity, the first track or disc heading starts level with the artwork. The indexed page counts each source file once across the displayed discs, including shared CUE images.

Tracks keep to one line. A compilation's artists take a column of their own beside the titles once the list is 520 pixels wide; a narrower list names them beneath the titles. Each disc's divider names it where the titles start, with its extent at the trailing edge, and the space above it separates it from the disc before. Hover over a track or focus its Favorite control to see its current state. A disc of a release goes up to its release, and the release up to the collection. The address bar names the path: `Collection › Thunderdome I – F*ck Mellow… › disc 2`.

[A collection's releases with their CDs](https://github.com/maikeleckelboom/dekzer/blob/06c7dcdf5d2db576a4307016bb9599b6be65a062/docs/evidence/release-overview.png)

## Reading artwork

Click the cover or choose **Artwork** on a release or disc page. A release opens at its front and a disc opens at its disc section when available. Choose a section or thumbnail, or use the arrow keys to turn pages. A two-page scan stays together. Use **1** for actual size, **0** to fit, and Escape to return to fit or close the reader. **Play** and **Play Disc** start playback from the track page.

Choose **Show in Artwork Panel** to keep a release beside the music. The panel can follow the playing release, including changes between its discs. Turning a page, zooming or opening **Full Window** protects the current release until you choose **Return to Playing**. Select **Following** to pin it explicitly. The playing cover reveals the release in a docked Artwork panel. A panel already showing the release keeps its page and association. The cover’s **Show Artwork in Full Window** command opens the temporary reader. The player’s release name opens the associated music page. The panel menu leads to the music, the release’s artwork and the wider Artwork library. Folder releases lead back to their folder.

At Fit, drag along the sequence or select a visible neighbor. Scroll down to advance and up to return. A wheel notch steps one image, and a touchpad moves the sequence continuously. Ctrl+wheel and pinch zoom around the pointer. When magnified, scroll or drag to pan. Double-click toggles Fit and Actual Size. Choose horizontal, vertical or automatic orientation and show or hide the filmstrip from the menu. Escape or a click on the backdrop returns from Full Window to the originating viewer. Slideshow advances along the same sequence, waits through inspection and pauses while hidden.

For a Library release, choose **Embedded Artwork** in the reader menu and select a FLAC file to see its pictures alongside the external scans. Each file opens on demand. Right-click an image to set it as the cover or correct its role. Choose **Arrange Booklet** from the reader menu to drag pages into reading order. Each row also has controls to move the page earlier or later. **Save** applies the whole sequence. **Cancel** returns to the reader. Choose **Printed Order** and save to restore the inferred sequence.

## Release surface comparisons

Windows captures at 150 % on a private desktop with silent output and an isolated profile show *Thunderdome – Hardcore Will Never Die 'The Best Of'* from the listener's collection: three CUE-backed CDs, 85 tracks, a disc label per CD and a booklet. The music was only read. Widths are the browser's logical pixels.

| Page | Before | After |
| --- | --- | --- |
| Release, 1,190 px | [Before](evidence/release-sheet/before-release-wide.webp) | [After](evidence/release-sheet/after-release-wide.webp) |
| CD 2, 1,190 px | [Before](evidence/release-sheet/before-cd-wide.webp) | [After](evidence/release-sheet/after-cd-wide.webp) |
| Release, 710 px | [Before](evidence/release-sheet/before-release-medium.webp) | [After](evidence/release-sheet/after-release-medium.webp) |
| Release, 395 px | [Before](evidence/release-sheet/before-release-narrow.webp) | [After](evidence/release-sheet/after-release-narrow.webp) |
| Releases time column | [Before](evidence/release-sheet/before-releases-time.webp) | [After](evidence/release-sheet/after-releases-time.webp) |

The wide release page shows 15 tracks where it showed 8, and each of its three CDs is one choice away. Before, CD 3 began about 2,400 pixels down the page. [CD 2 in a short page](evidence/release-sheet/after-cd-short.webp) · [Release at 100 %](evidence/release-sheet/after-release-wide-100.webp) · [All CDs selects CD 2 in the release](evidence/release-sheet/all-cds-reveals-cd2.webp) · [Keyboard focus on CD 2 above the tracks](evidence/release-sheet/keyboard-cd2-stacked.webp) · [Indexed fixture CD 2](evidence/release-sheet/indexed-cd2.webp)

### Native checks, 2 December 2026

On the folder release above, at 1,440 × 900 logical pixels, clicking **CD 2** opened the CD with the artwork at the same position and size. The mouse's Back button returned to the release and Forward to CD 2. **All CDs** returned to the release with the CD 2 divider selected. Enter on a focused **CD 3** and Space on a focused **CD 1** opened them. At 760 × 820 the choices formed a row above the tracks, where Space and Enter chose a scope without starting or pausing playback.

`tools/qualify_release_page.py` passed on the seeded indexed fixture at 1,240 × 670. It kept its selection, keyboard, artwork playback, Favorite and restart checks and adds the disc navigator. The tracks scrolled beside a stationary identity. **CD 2** listed only its own rows, and Back restored the scrolled release. Space on **All 2 CDs** selected CD 2 without changing playback. The 294-pixel CD page kept its title, actions and CD choices above its tracks.

## Listening

| Action | Result |
| --- | --- |
| Double-click a chapter | On a disc page the queue follows that disc. On a release page it continues across discs. In a track list it follows the displayed order. |
| **Play Disc** | Play the disc from the start, including any pre-track audio, in authored order. |
| **Play Release** | Play Disc 1, then Disc 2 and any further discs, each in authored order including its pre-track audio, then stop. Offered on a release, its discs, their section headers and the release page, and only where a release of several discs exists. |
| **Play Collection** | Play the whole collection as displayed: several releases and loose recordings. Liked Tracks, playlists and single folders call it **Play All**. |
| **Continue This Disc** | Unchanged: the rest of the playing disc follows the current occurrence. A release page offers it while one of its discs plays. |

Play Disc and Play Release replace the queue, turn shuffle off and repeat-one off, and give every chapter its own queue occurrence. Repeat All still repeats the whole queue. Opening a release, a disc, the collection or a folder, Back, Forward and expanding folders never change the queue or what plays.

[Play Release on the release page: CD 2 follows CD 1 in the table and the queue](https://github.com/maikeleckelboom/dekzer/blob/06c7dcdf5d2db576a4307016bb9599b6be65a062/docs/evidence/release-playback.png)

## Ownership and storage

Release detection uses the same rules for physical and registered collections. The index records each disc's membership when a collection scan finishes. Artists and global Releases use those published memberships. Play Release reads the CDs' track keys in disc order through the same SQLite worker as Play CD.

Regrouping the 206 discs under the listener's Music folder takes about 0.33 ms in an optimized build, and building the release rows 0.08 ms. Release detection allocates one key per disc and reads titles only of discs that could form a release.

Files lists folders off the interface thread, one listing task per Place, so a sleeping network drive holds up only its own branch. Each tree entry is identified by its Place and path, so a folder reachable from two Places opens and closes separately under each. Open folders and the Playlists state are saved with the workspace; older layouts restore the Files panel in its original group.

## Windows qualification, 21 November 2026

An optimized build ran on Windows 11 Pro build 26300 at 150% scaling with isolated profiles and application volume zero, driven through the window. The listener's music files and sheets were only read.

- **Locations.** Music expanded in place, without a second Music entry. The arrow opened the Thunderdome archive without leaving Music; its name opened the archive with the tree, its scroll position and the breadcrumbs in agreement. A path typed into the address bar four levels down opened `# 1-22`, `[9]` and `CD2` and nothing beside them, with CD2 highlighted. Liked Tracks kept the tree without a highlight and Back restored it. Renaming, dragging a Place to the top and back to the end, removing and restoring a default all worked, and a folder outside every Place appeared under a dimmed `C:` until Music was opened again. After a restart the Places, the open folders, the folder and the paused queue returned. With 15 playlists the Library stopped at half the sidebar and scrolled on its own under its heading; closing Playlists gave the space back to Locations, and the closed state was saved.
- **Folder releases.** The archive as Albums / CDs showed 108 discs and 2,123 tracks under 48 releases and 3 single CDs. *Thunderdome I* opened as a page of 2 discs and 33 tracks. **Play CD** on its CD 1 queued 19 entries. **Play Release** queued 33: CD 1's lead-in and 18 chapters, then CD 2's lead-in and 13 chapters, shuffle and repeat off. Seeking to the end of the last chapter of CD 1 led directly into CD 2's lead-in and first chapter with CD 2's artwork. At the end of CD 2 playback stopped with nothing up next; *Thunderdome II* did not start.
- **Navigation during playback.** Returning to the collection, opening *Thunderdome II*'s CD 2, going up to its release, Back, Forward, opening a deep folder and Liked Tracks left the saved queue at the same 33 entries and current chapter.
- **Indexed releases.** After **Add to Library** on the archive, the collection showed the same 108 discs and 2,123 tracks under the same releases. The indexed *Thunderdome II* page offered Play CD and Play Release without a redundant Open Release; Play Release queued 39 entries from exactly two sheets, CD 1 then CD 2.

Formatting, warnings-denied Clippy and all 69 default tests passed. New tests cover the release rules and the cases that must stay apart, the order of release rows, the indexed release listing, search within a release page, likes surviving a rescan, and the queue boundary between two discs.

[A CD of a release, with the release in the address bar](https://github.com/maikeleckelboom/dekzer/blob/06c7dcdf5d2db576a4307016bb9599b6be65a062/docs/evidence/release-cd-page.png)

## Not covered

- A disc folder opened on its own, without its parent's subfolders, does not know its siblings, so it offers Play CD only.
- Discs of one release that are separate CUE sheets in one folder, distinguished only by their sheets' titles, are not grouped; `REM DISCNUMBER` is not read.
- Grouping uses folder, title and disc number. The displayed album artist comes from explicit release credits, and conflicting credits leave the display blank.
- Moving from one CD's file to the next opens a new decoder. The sequence was verified; audible continuity and gapless output between discs remain unqualified, as for any two files.
