# Musical hierarchy

The Music Browser presents music by what it is, not as one generic table. Tracks are a flat table, a release reads as a release, a disc as a disc, and Tree is a list of names. Each presentation uses the component its interaction needs. [Browsing direction](design-foundations.md#browsing-direction) · [Releases](releases.md)

## Presentations

| View | Composition | Why this component |
| --- | --- | --- |
| **Tracks** | A flat DataTable. **Group by Release** in the view menu groups a collection, or a folder shown with its subfolders. | Sorting, column layouts, pinning, multi-selection, ratings and favorites need columns. |
| **Grouped Tracks** | The same table. Each release is introduced by a heading two rows tall: 48 px artwork, title, album artist and year, and its CDs, tracks and time. A release of several discs adds a one-row divider per disc, `CD 1` and its extent, aligned with the release title. | Tracks keep every table capability; headings no longer borrow the Cover or Title columns. |
| **Release and CD pages** | A page header above the table: 104 px artwork, the release title at 20 px, its credit, year, extent, format and **Play** or **Play Release**. Several discs are divided by `CD n` rows; a single disc has no divider. A CD of a release names it as `CD 2` above the release title. In a pane shorter than 420 px the header becomes one 56 px line. | A recognizable release identity, with comfortable track rows beneath. |
| **Releases** | One 52 px row per release: 44 px artwork, the title, and the album artist and number of CDs beneath. Year, Tracks and Time stay sortable columns; Album Artist, Format and Folder can be shown. CD rows are no longer listed; a release's page divides its discs. | Sorting and paging over large libraries remain column and DataTable strengths. |
| **Tree** | The same virtualized DataTable with no heading row and one full-width name column. A release or disc closes its row with its CDs, tracks and time; a track with its length. | Lazy batches, released runs, messages, exact reveal and scroll restoration depend on the existing row engine. |

### Component evaluation

- **DataTable** is right wherever rows benefit from columns or the browser's selection model: Tracks, grouped tracks, pages and Releases. It virtualizes with uniform rows, so a heading taller than a track spans several rows. Each row draws the whole heading and shows its own slice, so the rows read as one block. The heading is selected, hovered and announced as one unit, and arrow keys step over it.
- **Kit Tree** keeps every item and its children in memory and flattens them on change. It cannot express the browser tree's lazy 4,096-item batches, released runs, inline messages or filter lenses, so it would regress large libraries. The browser tree keeps its own projection and drops only its column headings.
- **Kit List and ListItem** provide single selection without ranges, column sorting, drag sources or the browser's context menus. They fit simple pickers, not the music views.
- **VirtualList** measures variable heights and would suit a cover grid. A grid needs two-dimensional keyboard navigation, multi-selection and paging. It was considered and not built: release rows with artwork keep sorting and paging and serve the same identity.

## Context instead of repetition

- In grouped tracks and on pages, a track's Artist cell is empty when it matches the album artist the heading already names. Compilations keep every performer.
- Titles are no longer indented beneath a heading. Numbers come only from tags or sheets; an unnumbered recording leaves its number cell empty, and loose files appear in Tracks without a number column.
- A disc folder such as `CD1` without artwork of its own uses its release folder's cover. Track rows already did; headings, pages and Releases now index and group by the same rule.
- Locations keeps the physical hierarchy: folders, then CUE programs and recordings, as on disk. The Library tree keeps its verified releases and discs.

## Saved configurations

- Saved column layouts are kept as they are. Releases starts with Title, Year, Tracks and Time; a saved Releases layout that shows Album Artist keeps the column, and the credit then leaves the row's second line.
- Layouts stop saving a `tree` entry; an older one is ignored on load. A sort saved with a Tree visit is no longer restored.
- `grouped` is a new browser preference that defaults to off. A collection that was always grouped now opens as flat Tracks until **Group by Release** is chosen.
- The library schema is unchanged. Existing indexes adopt release-folder covers for disc folders on their next scan.

## Evidence

Native captures at 150 % on a private desktop with a seeded fixture: tagged albums, a compilation, an album without artwork, a release of two disc folders, a two-CD CUE release and loose unnumbered recordings, all with generated artwork and silent audio. `tools/capture_music_presentation.py` repeats them.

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

The Locations captures blank the breadcrumb, which shows the fixture's temporary path.

A native journey on the final qualification build clicked the lower row of the two-disc release heading and the whole heading was selected ([capture](evidence/musical-hierarchy/after-heading-selected.webp)). Down moved to the first track, Enter played it, and a double-click on the next release's heading opened its page with **Play**. UI Automation names the release rows `Long Form, Meridian Collective, 2 CDs · 7 tracks · 31:34`, and the divider `CD 1, 4 tracks · 17:06`.

`cargo test --locked` passed 263 with 24 ignored, including new tests for multi-row heading indices and keyboard steps, saved layouts with a retired tree entry, and disc-folder covers. Formatting, warnings-denied Clippy across all targets and features, and source naming passed.

## Open items

- The tree's sort plumbing in its reader, history and reveal is unreachable now that Tree has no headings. Removing it is a separate cleanup.
- Physical 96 and 120 DPI, and the dock, divider and long-library journeys, were not rerun.
- A Releases row of a playing disc, in the paged global Releases list, reveals its release only once that page is loaded.
