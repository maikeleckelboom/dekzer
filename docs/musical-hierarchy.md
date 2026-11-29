# Musical hierarchy

The Music Browser presents music by what it is, not as one generic table. Tracks are a flat table, a release reads as a release, a disc as a disc, and Tree is a list of names. Each presentation uses the component its interaction needs. [Browsing direction](design-foundations.md#browsing-direction) · [Releases](releases.md)

## Presentations

| View | Composition | Why this component |
| --- | --- | --- |
| **Tracks** | A flat DataTable. **Group by Release** in the view menu groups a collection, or a folder shown with its subfolders. | Sorting, column layouts, pinning, multi-selection, ratings and favorites need columns. |
| **Grouped Tracks** | The same table. Each release is introduced by a heading two rows tall: 48 px artwork, title, album artist and year, and its CDs, tracks and time. A release of several discs adds a one-row divider per disc: a small disc glyph over the track numbers and `CD 1` over the titles. | Tracks keep every table capability; the release heading does not depend on the Cover or Title columns. |
| **Release and CD pages** | An album track list for listening, under a page header. The header shows 136 px artwork beside the title at 28 px, the artist and year, and what the release holds. A **Play** or **Play Release** button sits apart from that description, at the artwork's foot. Rows have no column headings: the number in a gutter, the title, the artist beneath it on a compilation, the heart and the time. They keep to an 880 px reading width, so the time stays with its title on a wide window. Each disc opens a section with `CD n` at 18 px, its extent beside it and a rule beneath; later discs have space above them. A single disc has no section heading. In a pane shorter than 460 px the header becomes one 56 px line. | Listening needs sequence and identity, not configurable columns. The same row engine keeps selection, multi-selection, keys, menus, drag and playback. Tracks remains the full table for preparation. |
| **Releases** | One 52 px row per release: 44 px artwork, the title, and the album artist and number of CDs beneath. Year, Tracks and Time stay sortable columns; Album Artist, Format and Folder can be shown. CD rows are no longer listed; a release's page divides its discs. | Sorting and paging over large libraries remain column and DataTable strengths. |
| **Tree** | The same virtualized DataTable with no heading row and one full-width name column. A release or disc closes its row with its CDs, tracks and time; a track with its length. | Lazy batches, released runs, messages, exact reveal and scroll restoration depend on the existing row engine. |

### Component evaluation

- **DataTable** is right wherever rows benefit from columns or the browser's selection model: Tracks, grouped tracks, pages and Releases. It virtualizes with uniform rows, so a heading taller than a track spans several rows. Each row draws the whole heading and shows its own slice, so the rows read as one block.
- **Multi-row headings** stay contained in the track table: `Sections` maps headings and tracks to rows, `render_tr` draws the slices, and `MusicTable::select_heading_as_one` keeps selection on a heading's first row, with arrow keys stepping over the rest. Unit tests cover the index mapping and keyboard steps; a heading is announced once per row with its full name. A variable-height list such as GPUI's `list` or Kit's VirtualList would draw headings natively, but would also have to replace the table's column layout, resizing, pinning, sorting, multi-selection, drag sources and context menus. That is a far larger and riskier change than this mapping, so it was not made.
- **Tree** is, candidly, a headerless one-column DataTable rather than a list component. It behaves as a list: names at full width, no headings, single selection, disclosure and contextual extents. Its lazy 4,096-item batches, released runs, inline messages, filter lenses, exact reveal and scroll restoration are built on that row engine. **Kit Tree** keeps every item and its children in memory and flattens them on change, so it would regress large libraries. Its remaining table machinery is a fixed one-column layout. Its sort support in the reader, history and reveal no longer has an entry point.
- **Kit List and ListItem** provide single selection without ranges, column sorting, drag sources or the browser's context menus. They fit simple pickers, not the music views.
- **VirtualList** measures variable heights and would suit a cover grid. A grid needs two-dimensional keyboard navigation, multi-selection and paging. It was considered and not built: release rows with artwork keep sorting and paging and serve the same identity.

## Context instead of repetition

- Release and CD pages list tracks in their musical order with no sorting or columns. A compilation, whose tracks credit artists other than the release's, gives every row a second line for its artist; a one-artist album keeps one line. The Album and Compilation column layouts of the previous iteration were retired with this list, and saved profiles never stored them on `main`.
- In grouped tracks, a track's Artist cell is empty when it matches the album artist the heading already names.
- In Tracks, track numbers use an 8 px inset in a 36 px column, so they sit close to the titles they count. On a release page they sit in a 28 px gutter. A CUE lead-in keeps its own row without a number.
- Titles are no longer indented beneath a heading. Numbers come only from tags or sheets; an unnumbered recording leaves its number cell empty, and loose files appear in Tracks without a number column.
- A disc folder such as `CD1` without artwork of its own uses its release folder's cover. Track rows already did; headings, pages and Releases now index and group by the same rule.
- Locations keeps the physical hierarchy: folders, then CUE programs and recordings, as on disk. The Library tree keeps its verified releases and discs.

## Saved configurations

- Saved column layouts are kept as they are. Previously one layout served both grouped tracks and release pages. A saved layout edited for grouped tracks, with Cover, Album, Year, Rating or listening statistics added, keeps applying to grouped tracks. Release pages now start from their own Album and Compilation layouts, and the listener's edits there are saved separately.
- Releases starts with Title, Year, Tracks and Time. A saved Releases layout that shows Album Artist keeps the column, and the credit then leaves the row's second line.
- Layouts stop saving a `tree` entry; an older one is ignored on load. A sort saved with a Tree visit is no longer restored.
- `grouped` is a new browser preference that defaults to off. A collection that was always grouped now opens as flat Tracks until **Group by Release** is chosen.
- The library schema is unchanged. Existing indexes adopt release-folder covers for disc folders on their next scan.

## Evidence

Native captures at 150 % on a private desktop with a seeded fixture: tagged albums, a compilation, an album without artwork, a release of two disc folders, a two-CD image-backed CUE compilation with lead-ins and per-track performers, and loose unnumbered recordings, all with generated artwork and silent audio. Both builds read the same seeded index. `tools/capture_music_presentation.py` repeats them.

| View | Before | After |
| --- | --- | --- |
| Collection Tracks | [before](evidence/musical-hierarchy/before-tracks.webp) | [after](evidence/musical-hierarchy/after-tracks.webp) |
| Grouped Tracks | [before](evidence/musical-hierarchy/before-tracks-grouped.webp) | [after](evidence/musical-hierarchy/after-tracks-grouped.webp) |
| Releases | [before](evidence/musical-hierarchy/before-releases.webp) | [after](evidence/musical-hierarchy/after-releases.webp) |
| Release of disc folders | [before](evidence/musical-hierarchy/before-release-folders.webp) | [after](evidence/musical-hierarchy/after-release-folders.webp) |
| Two-CD CUE release | [before](evidence/musical-hierarchy/before-release-cue.webp) | [after](evidence/musical-hierarchy/after-release-cue.webp) |
| Album | [before](evidence/musical-hierarchy/before-album.webp) | [after](evidence/musical-hierarchy/after-album.webp) |
| Compilation | [before](evidence/musical-hierarchy/before-album-compilation.webp) | [after](evidence/musical-hierarchy/after-album-compilation.webp) |
| Album without artwork | [before](evidence/musical-hierarchy/before-album-no-artwork.webp) | [after](evidence/musical-hierarchy/after-album-no-artwork.webp) |
| Library tree | [before](evidence/musical-hierarchy/before-tree-library.webp) | [after](evidence/musical-hierarchy/after-tree-library.webp) |
| Locations tree | [before](evidence/musical-hierarchy/before-tree-locations.webp) | [after](evidence/musical-hierarchy/after-tree-locations.webp) |

The player's play button renders the turned silver transport from Player Assets 01: a machined cap in a dark mount, with separate hover, pressed and pause states. The pause state carries the lit ring that shows playback ([at rest](evidence/musical-hierarchy/after-transport-rest.webp), [playing](evidence/musical-hierarchy/after-transport-playing.webp)). It replaces the hand-drawn gradient disc and its grain rings.

### Table or list for a release page

A release page was compared in both forms on the same fixture: the earlier table ([compilation](evidence/musical-hierarchy/table-release-cue.webp), [Night Transmissions](evidence/musical-hierarchy/table-album-compilation.webp)) and the track list ([compilation](evidence/musical-hierarchy/after-release-cue.webp), [Night Transmissions](evidence/musical-hierarchy/after-album-compilation.webp)). The list keeps each performer with its title and the time within reach. It gives disc sections room, and it needs no column chrome. Natively, a click on a row, Down and Enter played the next track. The row's number became the playing glyph and the disc and title took the accent ([capture](evidence/musical-hierarchy/after-release-playing.webp)). **Play Release** then restarted the release from CD 1. Artwork does not start playback.

The Locations captures blank the breadcrumb, which shows the fixture's temporary path.

A native journey on the final qualification build clicked the lower row of the CUE compilation's release heading in grouped tracks, and the whole heading was selected ([capture](evidence/musical-hierarchy/after-heading-selected.webp)). Down moved to CD 1's lead-in, Enter played it, and the heading's name then ended in `Now playing`. A double-click on the heading opened the release page with **Play Release**. UI Automation names the heading `Live Set, Various Artists, 2 CDs · 21 tracks · 1:10:37`.

`cargo test --locked` passed 264 with 24 ignored. New tests cover multi-row heading indices and keyboard steps, page disc headings, compilation detection, page layouts beside an explicit grouped layout, saved layouts with a retired tree entry, and disc-folder covers. Formatting, warnings-denied Clippy across all targets and features, and source naming passed.

## Open items

- The tree's sort plumbing in its reader, history and reveal is unreachable now that Tree has no headings. Removing it is a separate cleanup.
- A library page's layout is chosen once its listing arrives. A page that turns out to be a compilation may first draw a frame with the album layout while its rows load.
- Physical 96 and 120 DPI, and the dock, divider and long-library journeys, were not rerun.
- A Releases row of a playing disc, in the paged global Releases list, reveals its release only once that page is loaded.
