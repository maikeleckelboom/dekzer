# Releases and Locations

**Library** holds the indexed collections, Artists, Releases, Favorites, Recently Played and playlists. **Locations** holds the Places. Each Place expands to show its own folders. A multi-disc album appears as one release with its discs beneath it. **Play Release** plays them in order.

[Locations revealing a CD opened from the address bar](https://github.com/maikeleckelboom/dekzer/blob/06c7dcdf5d2db576a4307016bb9599b6be65a062/docs/evidence/locations-reveal.png)

## Locations

C:, Downloads, Music, other available drives and your own Places are roots of one tree. The arrow opens a branch and the name opens its folder. The address bar and Parent reveal the ancestors of the destination. Back and Forward preserve the tree's manual expansion. Library and Locations share a tab group by default and can stack vertically in the same sidebar. [Controls and menus](listening-workspace.md#library-and-locations)

**Add Music Folder** is available from the Library menu, the collection menus and the empty Tracks view. **Tracks** shows the complete index. Each registered collection has its own row.

## What counts as a release

A **disc** is a CUE program or a tagged album in one folder. Global **Releases** includes single-disc albums, singles and EPs, CUE programs, and authored groups of multiple discs. Dekzer groups discs when one of these rules applies.

- **Disc folders.** A folder whose music lives entirely in subfolders named as discs, such as `CD1`, `CD 2`, `Disc 3` or `CD1 - Electronic Overdrive`. Each disc folder holds exactly one disc, the numbers run from 1 without gaps, and a disc tag, if present, agrees with its folder.
- **Disc tags.** Tagged discs in one folder that share an album and are numbered 1 to n by their disc tags, with no untagged disc of that album beside them.

In both cases the discs' titles must agree once their disc markers are removed: `Thunderdome I - F*ck Mellow… (CD1)` and `Thunderdome I - F ck Mellow… (CD2)` agree, while a title that names a different disc number than its folder does not. A subtitle that only one disc carries, such as `(CD2) - Hardcore - Evil Activities` or the `Filthy Kicks` of `CD2 - Filthy Kicks`, is shown beside that CD. Discs can belong to the same release even when their years differ or a year is missing. A release shows a year only when every disc supplies the same year. Filtering to one disc keeps that rule. Individual CDs and tracks retain their source years.

Everything else stays a set of independent CDs. Volumes and editions in neighboring folders never merge, nor do compilations credited to the same artist, a remaster in its own folder, a folder with a gap such as CD1 and CD3, a disc folder holding two programs, or a release folder that also holds other music. A missed release is better than a wrong one.

In the Thunderdome archive this finds 48 releases of two to four CDs and keeps three single CDs apart: 108 discs, 2,123 tracks, as before. The *Chapter XXI* sheets give CD 1 the year 1998 and CD 2 the year 1988. Its release heading shows two CDs and 40 tracks and leaves the year blank.

In the default collection order, each release occupies the position of its first authored CD. Grouped Tracks keeps the matching tracks together under one release heading, in disc and track order. Searching can hide CD 1 without moving the release. The Releases shelf and **Play Collection** follow the same order for the matching music.

## Browsing

**Releases** lists each release once: its cover, its title with the album artist and number of CDs beneath, and its year, tracks and time. Single CDs keep their own row. Double-click a release to open its page, where its CDs are divided as `CD 1`, `CD 2` and so on. Tree offers expandable branches in applicable destinations. [Musical hierarchy](musical-hierarchy.md)

The release introduction scrolls with the tracks beneath the navigation toolbar. Click **Play** or the artwork to play the complete release. The playlist-add icon opens the playlist destinations. Each CD in a multi-disc release has a compact divider. Hover over a track or focus its Favorite control to see its current state. A CD of a release goes up to its release, and the release up to the collection. The address bar names the path: `Collection › Thunderdome I – F*ck Mellow… › CD 2`. Back and Forward restore each page with its search, selection and scroll position.

[A collection's releases with their CDs](https://github.com/maikeleckelboom/dekzer/blob/06c7dcdf5d2db576a4307016bb9599b6be65a062/docs/evidence/release-overview.png)

## Release page comparisons

Windows captures at 144 DPI (150% scaling) show the same seeded single-disc compilation and two-CD CUE release before and after the refinement. Each image includes the full browser width at its captured scale. The widths below are the measured track viewport in logical pixels, rounded to the nearest pixel.

| Track viewport | Night Transmissions · single disc | Live Set · two CDs |
| --- | --- | --- |
| 317 px | [Before](evidence/release-page/before-album-compilation-narrow.webp) · [After](evidence/release-page/after-album-compilation-narrow.webp) | [Before](evidence/release-page/before-release-cue-narrow.webp) · [After](evidence/release-page/after-release-cue-narrow.webp) |
| 633 px | [Before](evidence/release-page/before-album-compilation-medium.webp) · [After](evidence/release-page/after-album-compilation-medium.webp) | [Before](evidence/release-page/before-release-cue-medium.webp) · [After](evidence/release-page/after-release-cue-medium.webp) |
| 1160 px | [Before](evidence/release-page/before-album-compilation-wide.webp) · [After](evidence/release-page/after-album-compilation-wide.webp) | [Before](evidence/release-page/before-release-cue-wide.webp) · [After](evidence/release-page/after-release-cue-wide.webp) |

At the minimum 294-pixel browser width, the title, artist credit and CD subtitle wrap above the actions. The native keyboard and pointer checks also cover noncontiguous selection and artwork playback. [Minimum-width CD](evidence/release-page/minimum-disc.webp) · [Additive selection](evidence/release-page/additive-selection.webp) · [Paused artwork](evidence/release-page/paused-artwork.webp) · [Playing artwork with keyboard focus](evidence/release-page/keyboard-artwork.webp)

## Listening

| Action | Result |
| --- | --- |
| Double-click a chapter | On a CD page the queue follows that CD. On a release page it continues across discs. In a track list it follows the displayed order. |
| **Play CD** | Play the CD from its recorded lead-in, in authored order. |
| **Play Release** | Play CD 1, then CD 2 and any further CDs, each in authored order with its own lead-in, then stop. Offered on a release, its CDs, their section headers and the release page, and only where a release of several CDs exists. |
| **Play Collection** | Play the whole collection as displayed: several releases and loose recordings. Liked Tracks, playlists and single folders call it **Play All**. |
| **Continue This CD** | Unchanged: the rest of the playing CD follows the current occurrence. A release page offers it while one of its CDs plays. |

Play CD and Play Release replace the queue, turn shuffle off and repeat-one off, and give every chapter its own queue occurrence. Repeat All still repeats the whole queue. Opening a release, a CD, the collection or a folder, Back, Forward and expanding folders never change the queue or what plays.

[Play Release on the release page: CD 2 follows CD 1 in the table and the queue](https://github.com/maikeleckelboom/dekzer/blob/06c7dcdf5d2db576a4307016bb9599b6be65a062/docs/evidence/release-playback.png)

## Ownership and storage

Release detection uses the same rules for physical and registered collections. The index records each disc's membership when a collection scan finishes. Artists and global Releases use those published memberships. Play Release reads the CDs' track keys in disc order through the same SQLite worker as Play CD.

Regrouping the 206 discs under the listener's Music folder takes about 0.33 ms in an optimized build, and building the release rows 0.08 ms. Release detection allocates one key per disc and reads titles only of discs that could form a release.

Locations lists folders off the interface thread, one listing task per Place, so a sleeping network drive holds up only its own branch. Each tree entry is identified by its Place and path, so a folder reachable from two Places opens and closes separately under each. Open folders and the Playlists state are saved with the workspace; the dock layout keeps the panel's earlier name, so saved layouts still load.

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
