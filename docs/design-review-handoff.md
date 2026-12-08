# Interface refinement handoff

This review covers the interface refinements across the shell, tabs, sidebar, browser toolbar, menus, player and track table. The objective was a consistent visual language while keeping the flexible workspace intact. [Design specification](design-foundations.md)

## Frontend interaction and visual refinement

Owner-review branch `code/frontend-refinement` refines existing surfaces without new features, audio-engine changes or virtual decks. [Design specification](design-foundations.md)

- **Waveform span.** A reusable `DragValue` scrubs the span on a logarithmic scale along the panel's time axis while playback continues. Shift refines, Escape or a right click cancels, a click types an exact duration, and keys step it. Each panel keeps its own span. Every gesture ends in a commit or a cancel: an interrupted drag keeps the span it shows, an unreadable entry stays open and marked, and a new track discards an open entry.
- **Sidebar resizing.** Rendering and dragging use the width the dock receives from its container. The center sets the horizontal scroll minimum. Sidebars keep their widths while the center keeps its comfortable width (the browser's one-line tracks width); then the sidebar touched least recently yields to its operating width, then the center down to its own, and only then the sidebar touched last, and a sidebar that cannot fit folds until room returns. A folded sidebar reserves nothing from the other's drag, and focus inside a sidebar that folds moves to the browser. Drags are anchored at the press.
- **Responsive header.** Corner clusters reserve only what they cover, so the span no longer sits under the search button. The global horizontal scrollbar is gone at 1040 px. A browser's controls do not repeat its title, and a name too short to read moves to its controls' row.
- **Release detail.** A user-sized, undoable divider sits between the identity and the tracks, and the tracks take extra space. The identity's default width is fixed, so the artwork no longer scales with the window. The CD navigator leads the tracks and scrolls with them; both columns share one content origin, so the first track or CD choice starts level with the artwork. The divider draws above the tracks, so headings never interrupt it. Titles wrap. One quiet, wrapping group of footnotes gives the CDs, tracks, duration, format and the size of the release's files, each counted once. The Lossless badge is gone.
- **CD headings.** A release page's CD heading is a section heading, not a tall row: the section break above it, a 38 px band as its only hit target and hover surface, and a little space below that keeps it with its tracks. The number, an authored disc title in quieter type and the extent share one optical center in the band, aligned with the titles and the track times. A long title yields first and shows itself whole only while it is cut short, over the CD's name and never over its extent or past the panel. The folder-path tooltip is gone.
- **Chapter rail.** One continuous rail; seams of the transport's surface, about one logical pixel wide, mark exact chapter boundaries over played and unplayed time alike, merged only in the drawing when dense. The current chapter is tinted. Hover raises the chapter to a thicker rail, visible over played time, and a readout sized to its content gives its number, title and time. The rail uses no gaps or distortion.
- **Density.** The overview waveform's height is stored separately and does not change with density. The old whole-player height is not converted.
- **Time columns.** Every Time column has room for `9:59:59`.
- **Tooltips.** Bound commands, including the timeline scope, show keycaps. Tooltips that repeated visible text, and those that showed file paths or metadata dumps in Files, Library and search, are gone. Truncated text, including the artwork panel title and the current breadcrumb, shows its full value only while it is truncated. Every tooltip wraps at 320 px. Detail tooltips stack their information instead of joining it with middle dots.
- **Fact runs.** Visible metadata such as the release footnotes, the player's artist and release, the Releases list, the tree's extents, the artwork caption and search context is separated by spacing instead of middle dots. One `Facts` primitive owns that spacing, proportional truncation and the comma-joined accessible name.

On a private Windows desktop at 144 DPI, `tools/qualify_sidebar_resize.py` placed Waveform at 200 px in the right dock. On main `e92e128`, the edge jumped 84 physical pixels on the first drag event and stayed clamped through the reversal and release at 1440 × 900. The candidate followed the pointer within 2 px through the limit and back at 1440 × 900 and 1040 × 700. A press alone did not move it in either build. Both builds start GPUI drags on the first move past 2 px and apply movement from the following event. The visual review compared listening, release, vertical and browser compositions with the baseline at both widths. An early candidate rendered a blank stacked release page because its track column was not a flex column; the recapture shows the fix. During playback at 1440 × 900, the release identity divider moved exactly with each pointer step, including its first step and reversal. It kept its width on release, and hovering the rail showed its readout while playback continued. The `--bins` tests passed (399 passed, 31 ignored). Formatting, warnings-denied all-target Clippy, naming and American English checks passed.

The second pass, at 144 DPI with fixture data, captured the release page with a WAV and a FLAC release, keycap tooltips for Search, Pause and the timeline scope, a fitting title without a tooltip, the Full CD rail readout in the middle and at the end of the slider, a span drag from 8 s to 17.28 s, and compositions at 1040 and 820 px. A readout measured in proportional figures cut `Chapter 10` short; it now measures numbers in the tabular figures they are drawn with. The sidebar journey passed again, and 165 vendored dock tests passed.

### Independent owner-review candidate

The review started at `7d28cae`. The interrupted optimized build was already current at that revision. Repeating the locked release build left its executable byte-for-byte identical. The implementation after review is `79c5668`. The draft PR and local production receipt identify the exact delivery revision, tree and executable hash. [Draft PR #107](https://github.com/maikeleckelboom/dekzer/pull/107)

- The indexed release page counts each source file once across the selected release or CD, even through a track filter. Two CDs can share one CUE image. Two different files of equal size both count. The format footnote uses the detected encoding consistently for folder discs, including ALAC in M4A. The Lossless badge describes encoding only.
- The chapter readout clears the entire transport row at 1440, 1040 and 820 logical pixels. Release identity and tracks retain their seamless divider. The production captures show the wide and stacked layouts with the same synthetic release.
- At 800 logical pixels, the Library divider reached the 83-physical-pixel limit with Queue folded, reversed with the pointer and held its released width when Queue returned. The idle Waveform title moved below the window buttons and remained readable.
- A click released before the next paint now opens the waveform span editor. Invalid input stays selected for correction. The native deep-zoom comparison measured 126 decoded-sample probes with a maximum distance to trace ink of 0.78 physical pixels.

| Native capture | What to inspect |
| --- | --- |
| [Wide release during playback](evidence/frontend-refinement/release-1440.webp) | Stable artwork size, the seamless divider and the span readout in the Waveform header. |
| [Chapter hover at 820](evidence/frontend-refinement/chapter-820.webp) | The stacked release, raised chapter segment and clearance above Pause. |
| [Folded workspace at 800](evidence/frontend-refinement/folded-800.webp) | The Library after reversing its drag, the two center panels and the Waveform title beneath the window controls. |

The locked workspace suite passed 465 tests with 35 ignored. The separate vendored dock suite passed 165. Formatting, warnings-denied Clippy, naming, American English and the Python regressions passed. The optimized Windows executable was exercised with an isolated, muted fixture profile on a private 144-DPI desktop. Playback, Full CD scope, span drag and persistence, resize, chapter hover, the scope tooltip, pause and clean exit were observed.

### Closeout

The closeout pass presents release-page CDs as section headings, separates visible facts by composition instead of middle dots, and limits tooltips to what the pointer cannot already see. The release and chapter captures above come from the optimized production executable of `9abe396` on a private 144-DPI desktop with an isolated, muted fixture profile. In that run, playback, Full CD scope, a span drag that was saved as 15.85 s, chapter hover at 1440, 1040 and 820, the scope tooltip, pause and a clean exit were observed. The same executable also completed the CD heading journey.

| Native capture | What to inspect |
| --- | --- |
| [CD heading at 1040](evidence/frontend-refinement/cd-heading-1040.webp) | The second CD's long authored title beside its number, the hover band clear of the tracks, and the tooltip that shows the whole title only while it is cut short. |
| [CD heading at 820](evidence/frontend-refinement/cd-heading-820.webp) | The title gives way first while the number, extent and times stay aligned. |

The second CD's title was authored in the fixture's CUE sheet. The locked workspace suite passed 466 tests with 35 ignored. Formatting, warnings-denied Clippy with and without all features, naming and American English checks passed. Hosted CI was not run for this revision.

### Third pass

The third pass corrected lifecycle defects found by inspection and refined the narrow compositions.

- **Waveform span.** Every press ends exactly once, through one decision: release, interruption or cancel. Before, the span was compared with and saved from the viewport last drawn, so a preview reversed before the next frame could save a span that was never shown. The span the panel asks for is now authoritative, and only a commit is saved.
- **Release identity edge.** The edge listened for its gesture only after a paint, and settled at the last move rather than at the release. Both are corrected; Escape and a right click restore the starting width, and a lost capture keeps the width shown.
- **Sidebar drag under folding.** When a sidebar folded mid-drag, the drag was dropped, so its undo lost the starting width. The press now survives and re-anchors under the pointer.
- **Composition at 820 and 800.** The center sat at its 294 px operating width beside sidebars of 232 and 280. The Music Browser now declares a comfortable width, the width at which tracks keep to one line. The sidebar touched least recently yields to its operating width first, then the center, then the sidebar touched last; in an 820 px window the Library keeps 232, the center gets 398 instead of 294 and the Queue 176. No proportional limit was added.
- **Player, rail, headings and tooltips.** The player favors a readable artist over two fragments, and Go to Release joins the Now Playing actions. The rail is one continuous line with hairline seams, and the timeline row sits level with the identity's second line. CD headings have a 38 px band, and truncated text reveals itself in place.

On a private 144-DPI desktop with a muted, isolated fixture profile, a qualification build of `5307f7e` covered these:

- A fast span drag, released 23 px past its last move, saved 22.41 s, the span at the release rather than the 16 s at the last move.
- The identity edge, moved 200 px and released at 30 px with no move between, settled at 350 px; Undo and Redo restored and reapplied it.
- The sidebar resize journey passed at 1440, 1040 and with the folded Queue at 800.

| Native capture | What to inspect |
| --- | --- |
| [Release at 820](evidence/frontend-refinement/pass3-release-820.webp) | The center's share beside the kept Library and the Queue at its operating width, and the release actions beside the artwork. |
| [Title revealed in place at 820](evidence/frontend-refinement/pass3-heading-reveal-820.webp) | The CD title shown whole over its own line, clear of the tracks. |
| [Rail and player at 1440](evidence/frontend-refinement/pass3-rail-1440.webp) | The seamed rail, the hovered chapter and its readout, and the artist with the release link. |

On `5307f7e`, the locked workspace suite passed 472 tests with 35 ignored, and the vendored dock suite passed 167. Formatting, warnings-denied Clippy across all targets and features, naming, American English and the Python regressions passed. The optimized executable of `5307f7e` (SHA-256 `1517547f…3574611`) played with a muted, isolated profile on the private desktop, switched to Full CD, saved a dragged span of 15.85 s, showed the chapter readout above the transport at 1440, 1040 and 820, paused and exited with code 0. Hosted CI was not run for this revision.

The in-place reveal stays on its own line and may cross into a neighboring pane when the window allows, rather than wrapping over rows. The stacked release page moves its actions beneath the artwork only below the narrowest center these compositions reach, so that branch was not captured.

Earlier-pass binaries, captures and logs were removed from the evidence folder on 2026-12-07; published captures remain in `docs/evidence/frontend-refinement/`. The current candidate, its receipt and the third-pass evidence are under `C:/dev/dekzer-mission-evidence/frontend-refinement/pass3`.

Physical 96 and 120 DPI displays remain unverified. Sample rate, bit depth, channel persistence, dockable Player panels and virtual decks remain deferred. Owner acceptance precedes trusted integration and squash merge.

### Final polishing pass

A focused pass on the owner's last visual review, not a redesign. Code commits `e999037`..`5b19dcc`.

- **Release identity.** The Lossless badge and the helper that existed only for it are gone. The CDs, tracks, duration, format and size form one quiet group that wraps between facts.
- **Navigator and origin.** Beside the identity, the list's first item is the content origin it shares with the artwork, followed by the CD choices, so they and the CD headings scroll with the tracks and only the breadcrumb toolbar stays pinned. A single-disc release's first track starts level with the top of the artwork. The artwork's focus ring stands outside the image, so the image sits on the shared origin in both compositions.
- **Divider.** The edge was painted before the tracks, so heading bands and row hover covered half of its line. It is now painted after them, continuous at rest, hover and drag, with no resting grip.
- **CD headings.** The number, title and extent share one optical center instead of one baseline.
- **Reveals.** A truncated text's owner can mark the room its reveal may take. A CD title's reveal moves back over the CD's name and wraps only when wider, never over its extent or into the Queue; a track title keeps to its column. Text without a marked room keeps its one-line reveal.
- **Tabs and rail.** A compressed Queue History tab reads **History**, with its full accessible name. Chapter seams are the transport's own surface, the nearest whole number of device pixels to one logical pixel, so they read over unplayed time.

On a private 144-DPI desktop with a muted, isolated fixture profile, a qualification build covered both compositions at 1440, 1040 and 820, single- and multi-disc releases, and compact, standard and comfortable density. By UIA, the first track of a single-disc release and the CD choices of a multi-disc release start within ⅓ logical px of the artwork's top at every density. The CD heading's ink centers agree within one device pixel. The divider line is continuous through heading bands at hover, drag and after scrolling.

| Native capture | What to inspect |
| --- | --- |
| [Release at 1440 (production)](evidence/frontend-refinement/pass4-release-1440.webp) | CD choices level with the artwork, one metadata line, centered CD heading, seamed rail. |
| [Single-disc release at 1440](evidence/frontend-refinement/pass4-single-1440.webp) | The first track level with the artwork. |
| [Divider held at 1440](evidence/frontend-refinement/pass4-divider-drag-1440.webp) | The line unbroken past the CD heading and the selected row. |
| [Title revealed at 820](evidence/frontend-refinement/pass4-heading-reveal-820.webp) | The CD title wrapped within its heading, the extent and the Queue clear. |
| [Release at 820](evidence/frontend-refinement/pass4-release-820.webp) | The unchanged one-column composition and the **History** tab. |

On `7246185`, the locked workspace suite passed 473 tests with 35 ignored. Formatting, warnings-denied Clippy across all targets and features, naming and American English passed. The vendored dock and Python tools are unchanged since their last passing runs (167 dock tests). The optimized executable (SHA-256 `01084bfc…332f61a6`) played muted on the private desktop, switched to Full CD, saved a dragged span of 15.85 s, showed the chapter readout at 1440, 1040 and 820, paused and exited with code 0. Hosted CI was not run.

## Transactional editing

The owner-review branch is `feat/transactional-editing`. The application menu shows available Undo and Redo actions by name. History lasts through the running session. The Windows production build created, undid and redid a playlist, then reopened its original identity with empty history. [Editing contracts and extension guide](transactional-editing.md)

On private Windows desktops at 144 DPI, one undo restored the starting geometry of a continuous splitter drag. Moving panels and changing queue repeat preserved playback. In two browsers, a rating reversal updated filtered membership. Eight favorite toggles took 398 audio callbacks with zero track listings, track-page reads, missing title cells, decode errors or device errors.

Other journeys restored all 29 resulting playlist occurrences, checked atomic rollback and retry after a competing SQLite write, restored a deleted playlist with its chosen image, moved a cue backward and forward at its exact source frame, and closed the application with a cue write blocked. The artwork reader reversed its pin/follow choice, and the analysis panel restored its saved storage limit. The production executable and isolated logs are under `C:\dev\dekzer-mission-evidence\transactional-editing`. Owner acceptance and integration review are pending.

The integrity revision guards the playlist occurrence range and insertion gap, reads catalog ownership under the startup reclamation lock, and protects restored registrations awaiting a scan. Gallery and analysis settings serialize forward edits with reversals. Quit includes accepted CD continuations and surfaces a pending edit failure through the save prompt.

## Player bar and appearance refinement

Production candidate `7881d1c` on owner review branch `feat/player-bar-refinement` starts from the integrated scrollbar and grouped-release header corrections on main. The player keeps its full-width graphite surface and centers transport between equal side regions. The trailing 32-segment stereo meter shares its axis with the gain handle. The player's scope icon sits beside the timeline. Artwork reveals an existing reader in place or opens one in the center, the title locates its playing occurrence, and the release name opens its music page. Waveforms use standard intensity and a theme-resolved neutral playhead. Older workspaces and presets retain their other appearance choices.

The native Windows runs use isolated profiles and a silent endpoint with real rendered stereo. At 144 DPI, a 20-chapter CUE program kept playing across scrubs, scope changes, gain adjustment, mute restoration and artwork navigation. A separate 1:17:45 stereo track advanced while a registered analysis job was running. At 720 × 460 logical pixels the Compact/Large slider and overview kept Play centered and both clocks on one line. The Comfortable/Small overview accommodated its larger controls. The 82 px requested overview height survived both temporary minimums and saving the workspace.

The play tooltip is centered over its trigger. The chapter tooltip uses the hovered track’s authored range. Opening the release from a workspace containing only Queue added a Music Browser and preserved the saved queue. Activating the cover reopens a matching docked reader. In the native journey, reopening an examined booklet kept page 2 in its original panel across restart. The explicit Full Window action returned to the same workspace.

| Native capture | What to inspect |
| --- | --- |
| [Player alignment before and after](evidence/player-refinement/play-clearance.webp) | The previous and updated production builds with the same paused track, Comfortable density and 150% scaling. |
| [Graphite player at rest](evidence/player-refinement/graphite-player.webp) | The centered transport, chapter rail, stereo lanes and resting gain handle during CUE playback. |
| [Adjusting gain](evidence/player-refinement/adjusting-gain.webp) | The percentage and handle against the measured stereo output. |
| [Docked artwork during playback](evidence/player-refinement/docked-artwork.webp) | The new Artwork tab in the center, with Library and Queue in their original sidebars and the transport available. |
| [Sample peak snapshot](evidence/player-refinement/sample-peaks.webp) | Right-click inspection of both measured channels at the instant the menu opened. |
| [Full CD overview](evidence/player-refinement/cue-overview.webp) | The same transport and master control above the full-width authored waveform. |
| [Minimum window in Porcelain](evidence/player-refinement/porcelain-compact.webp) | Settings above the player, with long metadata, Large type and Compact density. |
| [Play tooltip](evidence/player-refinement/transport-tooltip.webp) | The tooltip’s horizontal alignment with the play disc. |

In the finishing pass, Windows UI Automation reported Track with the scope toggle off and Full CD with it on, at identical bounds. A standalone track reported Track with the toggle disabled and off. The sample peak snapshot showed both measured channels while the gain held steady. In Comfortable density at 150% scaling, the Play disc has 19 physical pixels of clearance below the divider, down from 30. The cover has 25 pixels above it and 26 below it, compared with 39 and 23 previously. The painted title and release together and the cover each fall within half a pixel of the controls row’s midpoint. The duration clock still displayed 1:17:45 on one line at the minimum window size.

The initial Windows 11 build 26300 qualification covered all five window materials during playback and restored the requested Mica preference after the opaque fallback. The focused Rust selection passed 29 tests and skipped one optional personal-release inventory fixture. The finishing pass passed 13 timeline and rendered-output tests, warnings-denied qualification Clippy, formatting, naming, American English and two Python regressions. Native transport, geometry and artwork association results are under `C:/dev/dekzer-mission-evidence/player-bar/finish` in `transport-final`, `geometry-final` and `artwork`. Earlier material and navigation evidence is under the parent directory.

The workspace places new panels in the center by default, including Artwork, Queue and browser tabs created from a sidebar. Revealing an existing panel selects it in place. Explicit local placement, drag-and-drop, undo and restart passed on private Windows desktops at 144 DPI. A hidden Queue History recovered its original instance and sidebar after restart with no surviving group neighbor. The version 3 fixture retained its hidden sidebar, and the fresh and saved Artwork paths both kept transport accessible. All 12 dock migration and profile tests passed. Native evidence is under `C:/dev/dekzer-mission-evidence/player-bar/placement` in `workspace_regions-final`, `workspace_dock-verify`, `hidden-singleton`, `transport-verify`, `artwork_association-final` and `artwork_library-final`. Initial native checks used stale tab, header and text selectors. The corrected journeys passed.

The optimized Windows x64 candidate is `C:/dev/dekzer-mission-evidence/player-bar/balance/production/dekzer.exe`, built with `.\build.ps1 -Release`. The adjacent `native-smoke.json` and `provenance.json` record measurements from that executable and its build inputs and digest. The paired production captures are in `balance/previous` and `balance/acceptance`. The geometry journey passed across both timeline representations, including Compact/Large during analysis. All 24 playback and interaction checks passed on the separate qualification build. Results are in `balance/geometry-final` and `balance/transport`. Owner acceptance on a physical display and audio output precedes trusted integration qualification.

## Appearance and adaptive workspace

Review branches are `feat/appearance-workspace` in Dekzer and `feat/alpha-presentation` in Waveform Native. The engine's 18 local merge gates passed on the pinned revision. Native evidence is under `C:/dev/dekzer-mission-evidence/appearance-workspace`. The two repositories require independent review. Windows resource 1 contains all 15 approved icon sizes for the executable, window and tray. The application menu retains its hamburger glyph.

Appearance owns requested preferences and resolves the palette and Windows material. Waveform Native accepts straight RGBA host presentation and keeps its musical evidence independent. The dock uses functional panel minimums. Each browser negotiates the release introduction after it receives space. At 144 DPI on Windows 11 build 26300, the native journeys switched all five materials during playback, confirmed an opaque fallback retained the requested Mica, restored release and sidebar state across restarts, and appended a browser tab to a playing analyzer group. A physical mouse moved a browser by its free header into the Queue group while the window stayed in place. The adjacent caption still answered the Windows drag hit test. Transparent content changed over black and white test windows while solid content kept the same RGB value. [Native workspace captures](evidence/appearance-workspace/native-workspaces.webp)

The release keeps one outer divider so the track list retains its measured width. Text-only credits from unindexed files have no catalog artist destination. Native review covered a 150% display and the forced opaque renderer on Windows 11. Earlier Windows builds and other physical display scales remain unverified.

## Appearance review

The independent design review and finishing work are on `code/appearance-review`. Dekzer PR 98 targets the PR 96 branch. Graphite remains the default. The original comparisons, More options pointer captures and first release scan are preserved in `review-2` through `review-5` under `C:/dev/dekzer-mission-evidence/appearance-review`. [Final native review gallery](evidence/appearance-review/native-review.md)

- **Appearance** leads with three theme previews, direct color swatches, material, text size and density. More options opens in place and exposes contrast, typeface, numerals, corners, reduced motion and presets. Search reaches the advanced controls. Choice groups expose their selection to Windows accessibility. On a constrained window the cards shrink together and preset actions wrap. A workspace saved with the branch’s earlier fields loads with Standard contrast and Balanced opacity.
- **Headers** offer Add Panel on center workspace strips with multiple tabs. Pointer hover and keyboard focus reveal it in the same slot. Single-panel and sidebar headers omit it. The Library keeps Add Music Folder and New Playlist. Empty regions and the application menu provide panel creation. A top-edge browser exposes a grip because the adjacent free space moves the window. Free space in an internal header moves the displayed panel, including in a tab strip. Physical input verified both panel moves and a separate native window move.
- **Activity** uses a shared indicator after a 400 ms reveal. During a scan, progress takes the place of the collection artwork in its existing tile. Queued work keeps the artwork. A populated browser can use free toolbar space for progress, an empty table centers it, and the Waveform header reserves its slot. During a 3,200-file scan the collection row and breadcrumb kept their bounds. Progress readings, limits, failures and explanatory menu rows retain their text.
- **Sidebar and release browsing** follow the pointer. The sidebar draws an insertion line on the row half where a drop changes the order. The new order survived restart. On the three-disc release the original splitter reached a 531 px sidebar. The release switched representation once in each direction and restored its two-column layout. A checkable Single column command in the panel menu persists per browser. Earlier Two columns choices load as automatic. The release toolbar keeps Filter and the panel menu. Compilation artist links follow the text width, so clicking beside a stacked credit selects the track. Release lists, browser tables and Listening History use the full viewport width. The Kit scrollbar overlays the rows as it appears and fades.
- **Analyzer controls** reserve their actual width. The Spectrogram tab kept its full label alongside its controls at a group width of 331 logical pixels. The Waveform span edits in seconds and its glyph follows the time axis. A registered stereo recording populated Waveform, Spectrogram and Stereo Field on direct Porcelain startup and throughout a live change to Graphite and back. The previous probe had played digital silence. The Waveform Native pin and the Windows presentation patch are unchanged.
- **Integration** combines the workspace and appearance review with main’s library-scoped analysis. The Waveform panel retains the unprepared state for unregistered playback. Files browsing reads retained evidence, and each viewport and inspector keeps its own observation. Presentation controls and activity indicators use those existing states.

## Stability contracts for the frontend overhaul

- The player waveform owns explicit Fit or a preferred time span in seconds. The docked Waveform panel owns an independent span. Preserve both across playback transitions, including temporary limits imposed by short recordings. Follow and inspection use the shared playback clock independently of rendering detail. An inspected frame can be reused only for the same playback anchor, evidence generation, reachable range, overview and viewport.
- Files owns filesystem navigation. Its persisted panel key is `dekzer.files`. Restoration translates the previous key in open and closed panels while preserving instance IDs, paths and placement. General Music Browser locations still include library destinations.
- Files is a passive browser. Its tables read retained previews across navigation, resizing and independent views. Unregistered tracks can play and use the seek slider when they have no retained overview. Preparing them requires library registration.
- At Fit, an ordinary wheel notch advances or reverses the artwork sequence. Continuous scroll follows the resolved axis. Ctrl+wheel and pinch zoom around the pointer. A magnified image pans. Use the same viewer in panels, the browser and Full Window.
- Reserve space for both clocks, transport, scope and volume before allocating track metadata. At narrow Artwork widths, place slideshow and Full Window in the existing menu. Split groups retain their saved proportions and scroll at their aggregate minimum. Changing that policy requires a product decision.

## Unified shell mission

The unified shell makes the window one instrument: one shell holding the listener's compositions of panels. Its vocabulary, architecture, density table and handoff state are in [Unified shell](unified-shell.md), and the design specification describes the resulting surfaces. The integration preserves the stability contracts above.

- **Chrome.** There is no title bar. The headers of the panes that meet the top edge form the window's top row and its native caption. Two fixed corner clusters hold the Dekzer menu and left dock button, and Library search, the right dock button and the caption buttons.
- **Panes and tabs.** A pane of one panel shows an integrated header: its identity and contextual controls in one row. A pane of several shows a surface-connected tab strip with the active panel's controls below. The sidebar navigation sheets are retired, so every pane uses the same primitives. When fewer than 100 px remain beside a name, the controls take their own row.
- **Docks.** Hiding a dock keeps its composition. An empty dock is distinct from a hidden one, and moving a panel transfers its containment.
- **Transport.** The transport bar is anchored to the bottom edge. It has a neutral monochrome play button and a seek slider by default. The overview waveform is an optional, saved representation of the same timeline. The slider requests no waveform evidence. Scope now sits beside the clocks. The trailing master section combines the gain handle with stereo level observation.
- **Density and Settings.** Compact, Standard and Comfortable change only vertical rhythm. Settings is a searchable destination that takes the workspace's place and returns to it unchanged. Domains register their preferences there; the Audio Output dialog became its Audio page and Close to Tray a Window preference.

Native evidence, the qualification and production executables, and the journey results are under `unified-shell` in the mission evidence directory.

## Advanced artwork mission

The branch is `worktree-artwork-experience`. Product revision `77eaab8` includes the original workspace and reader milestones. The Music Browser’s Artwork destination, booklet arrangement, playback protection and cross-release return routes are implemented. The original workspace and carousel captures and both continuation baselines are preserved alongside the new runs in `C:/dev/dekzer-mission-evidence/artwork-experience`.

- **Reading and corrections.** Page geometry comes from verified image headers, including the encoded range inside FLAC. The reader reuses Kit springs and its existing pointer capture and image delivery. The inline arrangement editor commits all page ranks together. Save, Cancel, printed order, stale edits, immersive exploration and restart passed on private Windows desktops at 96 and 144 DPI. After restart, playing a different musical release kept the examined page. Return to Playing then opened the new release’s artwork.
- **Browsing.** The visual directory retains release identities and prepares the visible strips on a single cancelable worker. The release grid uses the same inventory, section order and thumbnail service as the reader. A private profile with 96 booklet pages exposed eight page controls at once, opened page 96 and restored the filter. Selecting a FLAC exposed its back cover and returning restored the selected source. At 800 logical pixels, revealing the panel brought its menu into view and its release command returned to the music.
- **Motion and memory.** With a 5,400 × 3,600 cover, the measured image edges varied by at most one device pixel as the thumbnail resolved. Releasing textures from the active window fixed a repeatable increase of 62–65 MiB per 16 rapid page turns. In the optimized repeat, private memory went from 217.1 to 217.8 MiB with playback running, then stayed level on the paused burst. At the 60 Hz session rate, artwork frame intervals were 16.56 ms median and 17.53 ms p95. Reader prepaint took 0.11 ms p95, and a settled, paused reader issued zero frames in one second. DXGI classified the private window as occluded. Physical high-refresh presentation and precision-touchpad hardware remain open for owner inspection.
- **Delivery.** The locked workspace suite passed 428 tests with 35 ignored. Formatting, warnings-denied Clippy across all targets and features, naming, American English and the Python suite passed. Production and qualification builds are separate. The production executable read the embedded FLAC fixture. The local evidence index records executable digests, commands, results, the motion recording and the preserved failed runs. The independent review and owner acceptance status follow below. Spatial Gallery and Inspector remain deferred.

The independent review compared the delivery head `3d2391e` with its base on `main`. On `integrate/artwork-experience`, both title-bar buttons and shortcuts now control their own dock. Alt+Q reveals the existing Queue. Canceled edition builds also stop before probing the remaining thumbnail files. The optimized reader evidence above still applies. The two affected workspace journeys passed on a private Windows desktop at 144 DPI with silent output, including a main-area Queue, a selected Artwork sheet, both shortcuts, layout undo and restart. The first selection probe matched the Library destination also named Artwork. Querying the TabItem role verified the sheet before and after toggling. The integration evidence and optimized evaluation build are under `artwork-experience/integration` in the mission evidence directory. Owner acceptance and merge authorization are pending.

### Dense artwork browsing

The owner’s Thunderdome workspace reproduced the seven-to-nine-column failure at 144 DPI. The old allocator evicted pending and displayed thumbnails in the same pass. All 36 scans and three sidebar playlist mosaics disappeared. Frame-owned rendition leases, fitted resolution buckets and a separate idle-raster budget restored the complete view. The deep return journey also exercised verified disk rehydration after the idle raster pool filled. The private evidence, before-and-after captures and optimized evaluation player are under `artwork-experience/residency-closeout`. [Delivery and resource limits](release-artwork.md#thumbnail-residency)

## Visual identity refinement

Waveform Native [PR #24](https://github.com/maikeleckelboom/waveform-native/pull/24) adds an optional opaque RGB background to `Style`. Dekzer supplies its transport or canvas material. The engine retains its dark and light defaults for other hosts. The appearance mission extends this contract with alpha-aware compositing.

- Settings Back occludes the draggable caption beneath it. The pointer journey checks client hits on application controls, the native codes for window buttons, a draggable area in Settings and restoration of workspace tabs after clicking Back.
- Surfaces: one content surface (`canvas`) for every panel and header regardless of placement, `chrome` for the frame, `transport` for the player. Waveforms and analyzers continue their surface.
- Tabs: three label steps, surface-connected selected strip tabs, inset hover fills, no underlines.
- The seek rail and metered fader have independent handles. The Volume slider exposes its percentage and accepts arrow keys in five-point steps. Home mutes and End selects full volume.
- Queue and History stack the title above the artist below 380 logical px of panel width. Wider rows show columns.
- Settings: larger page titles, filled groups, caption joined to the page list.
- The mission evidence under `dekzer-mission-evidence/visual-refinement` includes the before/after caption probe and three visual review rounds. The integration review adds captures of the playing release shelf, the registered release page, the absent-cover album and both alternative densities.
- Open: the release page's large artwork and the vertical dock's caption title were not changed; Settings pages remain sparse by design.

## Decisions

Use the design specification for the current interface. This handoff records the decisions from the shell review and links to later refinements where they changed the interface.

- **Shell.** Superseded by the [unified shell](unified-shell.md#shell-composition), which has no title bar. The title bar had three zones: the left sidebar button, centered Library search, and the master output meter, right sidebar button and application menu before the window controls. Alt+Q reveals Queue in its current group.
- **Master output meter.** The unified shell moved it to the transport bar's master section. Two rows of 32 segments read the rendered program after gain, clamp and endpoint channel mapping. It is the only level display. The player's detailed levels were removed with their setting; saved `show_levels` and `detailed_levels` keys are ignored on load and dropped on the next save.
- **Tabs.** No accent rule. Tabs and sheets are flat, square, full-height blocks; the selected one takes its panel's surface and continues into it, and hover lifts a whole unselected block halfway toward it. An earlier flared silhouette with a rim and an inset hover was rejected in review. Workspace tabs are text only for every panel type: the label names the panel, so the static icon and its gutter were removed, and a tab needs 22 px less. The close button appears only under the pointer, including on the selected tab. The browser that Library and Files open into, once marked by an accent icon, keeps a full-strength label. Groups in a sidebar presented equal-width navigation sheets until the unified shell gave every pane the same tabs and integrated headers ([Panes, headers and tabs](unified-shell.md#panes-headers-and-tabs)). Listening History and Statistics share the text scope choices in `panels::header::scope_choice`.
- **Sidebar.** The leading column starts 14 px in and text begins at 52 px. Destinations use glyphs in 32 px rows. Playlists and collections use 28 px identities in 40 px rows. Appearance can use release covers, a symbol or a listener-supplied image. Headings are 12 px semibold, 18 px clear of the section above. Rows run full width and square; the selected one takes the browser's canvas, as a selected tab takes its panel's, and hover lifts halfway. Files folders use the same selection. The first review's icon removal and inset rounded selection were discarded.
- **Browser toolbar.** Back and Forward buttons are gone; mouse buttons, shortcuts and the panel menu's Go submenu reach history. The browser minimum fell from 364 to 294 logical pixels with the location's 132 px reserve unchanged.
- **Menus.** Kit's rem is 16 px so menus use the 14 px body size. Menu items are text-led without icons. Split, Stack Vertically and Group as Tabs left the tab menu; `Ctrl+\` and `Ctrl+Shift+\` split the focused panel. The panel menu no longer repeats tab commands. Open left navigation row menus, since clicking or Enter opens.
- **Player.** Superseded by the slider-first [transport bar](unified-shell.md#transport-bar). One black surface, the waveform renderer's clear color, holding the controls row and an edge-to-edge waveform beneath it. Recording on the left; the transport centered and framed by elapsed time and length; Track and Full CD (CD recordings only) and volume on the right. A raised grey bar above a full-bleed black lane was compared natively and discarded: it read as two strips. **Compact Waveform** and **Detailed Output Levels** were removed as player settings. The waveform lane has its own overview, follow and cue-point commands. Docked panels keep their own orientation. [Player and waveform contract](design-foundations.md#workspace-and-player-direction)
- **Tables.** Favorite prints no heading and drops from a 66 px to a 36 px minimum. New Tree layouts start with Title, Tracks and Time. Saved layouts keep their columns.

## Accepted frontend work

The design specification tracks acceptance, implementation status, verify/refine items and deferred work. Use the linked contracts for analysis, Cue Points and artwork. [Implementation status](design-foundations.md#accepted-frontend-work-awaiting-implementation) · [Analysis observation](analysis-observation-frontend.md) · [Cue Points and release artwork](marker-artwork-frontend.md)

**Analysis.** The optional status column shows each track’s state in the row and opens a row-anchored inspector. Track, selection, filtered, CD, release, playlist, collection and library scopes share one **Analyze** command and its **Next** variant. The Analysis panel pages unfinished work and unresolved problems independently, counts all workloads, and follows the selected workload when its order changes. Each entry has one phase line, one progress line, measured throughput, remaining time and next and stop controls. The header pauses or resumes all analysis. Workloads have independent pause controls when several are open, and an individually paused workload always retains its Resume action. Finished work leaves the panel, and request numbers and storage diagnostics are gone. An explicit navigation change wakes the observer immediately. A hidden viewport releases its subscription. The workbench keeps analysis controls out of the transport and waveform. [Interaction, measurements and evaluation](analysis-experience.md)

## Workspace regions

The sidebars are docks of their own beside the main area, and the layout alone decides where a panel is. Before, a panel type's home inferred sidebar membership and presentation, so Artwork moved into the main area still hid with the trailing sidebar and presented as a sheet. Giving Artwork a main-area home would only have moved the fault to another type. Now a sidebar button shows or hides its own dock, opening a main-area panel reveals no sidebar, emptied sidebars close, and an emptied main area offers to open a panel. Undo, Restore Default Layout and restart restore all three regions. Version 3 layouts convert on load: an outer column holding only sidebar panels becomes that sidebar, hidden if it was, and every other column stays in the main area. The vendored dock gained a whole-area minimum and keeps a resized sidebar at its panels' operating width. [Dock patch](../vendor/README.md)

Native evidence at 150 % on a private desktop with silent output: `tools/qualify_workspace_regions.py` passed all nine checks, covering a converted hidden sidebar, Artwork dragged from the trailing sidebar beside the browser, both sidebars hidden around it, `Ctrl+T` without a sidebar, the saved docks and a restart. `qualify_workspace_dock.py`, `qualify_library_sidebar.py` and `qualify_panel_constraints.py` passed unchanged apart from reading the sidebar docks of the saved layout.

## Music Browser corrections

- **Artist snap-back.** The upgraded Hardcore workspace reproduced the failure with the individual Music Browser layout taking precedence over the global template. Releasing the divider previously made Artist eligible to shrink against existing overflow. The released widths now carry their accepted overflow into subsequent projections and workspace restores.
- **Release position.** A separate Waveform resize reproduced a stale width when mouse-up arrived at a different position from the last move. The table header owns the gesture through release, including when a grip scrolls out of view, and applies the mouse-up position before saving.
- **Playlist previews.** The working preview stayed painted through an Artist resize. PR #77 kept ready previews for nearby rows and was integrated through the trusted Windows checks. The persistent delivery change replaces that neighborhood with a shared profile cache and reads committed previews against the catalog’s known audio and exact interval. Sorting, layout changes, navigation and new browser instances can reuse the same evidence. Indexed tracks rehydrate from the analysis store after restart. [Waveform preview delivery](waveform-preview-delivery.md)

At 150% scaling, the copied Hardcore layout showed 7 pending cells on scroll return before PR #77 and 16 of 16 ready with its correction. The saved-layout regression also uses a current-schema fixture, so the resize correction applies regardless of upgrade history. The `--playlist-return-only` option in `tools/qualify_waveform_library.py` exercises the focused resize, scroll, navigation and restart sequence.

## Release surface mission

**Integrated** by squash merge of [PR #81](https://github.com/maikeleckelboom/dekzer/pull/81) on 2 December 2026, after the owner accepted the direction. Qualified code revision `fa62729` on `0bf0f3f`.

**Objective.** Make a release and its CDs one coherent place in the Music Browser, starting from the multi-disc and CUE-backed releases in the listener's collection.

**Findings that set the scope.** On *Thunderdome – Hardcore Will Never Die 'The Best Of'* (three CUE CDs, 85 tracks) a 1,190-pixel page showed 100-pixel artwork and eight two-line rows; CD 3 began about 2,400 pixels down. A CD page reused the release header and offered its sibling CDs only through the breadcrumb menu, the Go submenu and Alt+Page shortcuts. The previous redesign changed sizes and labels inside the same structure. The Releases list cut release times to `2:26...`. Space on any scope choice reached the global play and pause.

**Decisions.**

- A release and its CDs share one identity with a scope row: **All CDs**, **CD 1**, … It uses `panels::header::scope_choice`, reads the projection behind the breadcrumb's CD menu and Next CD (`Browser::disc_choices`), and opens routes through `open_breadcrumb`, so history, reveal and shelf origin are unchanged. A vertical list was tried in the column and rejected: it read as loose text rather than one control, and it pushed the CDs below a short page.
- The browser measures the release title and track-list width in its allocated pane (`table::release_list::side_width`). The artwork fills the column and yields to the measured text, actions and CDs on a short page (`side_art`). Narrower pages keep the stacked introduction.
- A CD names itself in the extent line, not on a line of its own, so the identity has the same height in every scope and the artwork never jumps.
- Compilation rows use an artist column from a 520-pixel list and two lines below it. Rows are 36 pixels; CD dividers are 48 with space above instead of a rule.

**Evidence.** [Release surface comparisons and native checks](releases.md#release-surface-comparisons). Local checks on the final source: `cargo fmt --check`, `cargo test --locked` (333 passed, 31 ignored), warnings-denied Clippy across all targets and features, `tools/check_names.py` and `typos` 1.52.2. The production build of `fa62729` (tree `43fcf76`) succeeded. The optimized qualification build passed `tools/qualify_release_page.py` on the seeded indexed fixture and a navigator journey on the listener's folder release at 150 %; 100 % was captured DPI-unaware. Hosted CI was not run.

**Open items.**

- **Sub-second lead-ins.** EAC rips carry a 32-frame `INDEX 00`, listed as `Disc lead-in 0:00` on every CD. Hiding lead-ins shorter than a second from listings, while Play CD still plays them, needs a decision because it changes what rows a CD lists.
- **Reveal position.** **All CDs** from a CD selects its divider at the nearest edge of the view; the top would read better.
- **Playlist pages** lead with their own header. Whether they adopt the identity column needs a decision.
- Physical 96 and 120 DPI displays remain unverified; the divider and dock journeys were not rerun.

**Hosted CI.** [Run 46966872244](https://github.com/maikeleckelboom/dekzer/actions/runs/46966872244) on `fcaf568` passed Formatting, Source naming, American English and Python regressions. *Require an owner-controlled revision* then stopped the job by design, because the PR came from a `code/` branch rather than an owner-promoted `integrate/` branch. Locked tests, Clippy and the production build were skipped and the gate was left unchanged. Their local equivalents on `fcaf568` (tree `3738e2e`) passed: `cargo test --workspace --locked` (385 passed, 34 ignored across the workspace), `cargo clippy --workspace --locked --all-targets --all-features -- -D warnings`, and `python -B -m unittest discover -s tools -p "test_*.py"`. Locally `RUSTFLAGS` was not set to `-D warnings`; warnings-denied Clippy covered all targets instead.

**Deferred refinements.**

- **Disc choices per frame.** `Browser::disc_choices` runs two or three times per release render and scans the projection's CD stops by exact key, without allocating per node: about 3,000 comparisons for a collection of 1,000 discs. Cache the choices per route and projection if profiling shows them.
- **Shuffle semantics.** The identity's **Shuffle** reuses the panel menu's **Shuffle All**: it shuffles the rows shown, so a filter limits it and CUE lead-ins join the shuffle. Decide whether a program shuffle should leave lead-ins out and whether it should follow the filter.
- **Workspace-wide checks.** Earlier mission checks used the root package. Run `--workspace` for tests and Clippy, as the hosted job does, in every local qualification.

### Artwork reader qualification

The release cover now opens the reader. A private Windows desktop at 144 DPI exercised *Thunderdome – Hardcore Will Never Die 'The Best Of'* (three CDs, 22 artwork items) and *Thunderdome X – Sucking For Blood* (two CDs, 23 items). Both optimized runs used disposable profiles and silent output. Each opened a booklet spread, switched between fit and actual size, toggled slideshow, pinned the page beside the tracks and switched to following playback. The working set after the track change was 349 MiB and 355 MiB respectively. The 279 × 322 pixel sample at the center of each back cover stayed identical across Next. [Booklet spread](evidence/artwork-reader/booklet-spread.webp) · [Artwork following playback](evidence/artwork-reader/follow-playback.webp)

The initial following panel showed only CD 1's image on the three-CD release. The corrected lookup verifies the playing disc belongs to the grouped edition before admitting shared packaging. A regression also exercises the fallback when a second edition shares the parent. The unoptimized first run exceeded a 30-second cover wait on the large scans. Both optimized runs displayed the full renditions.

The indexed fixture exercised cover activation by click, Enter and Space, Escape back to the paused release, the 21-entry playback queue and live cover edits on the page and player. Both native journeys passed. Local verification also passed 392 locked workspace tests (34 opt-in tests ignored), formatting, all-target all-feature warnings-denied Clippy, naming, American English, Python regressions and the production release build.

**Final refinements.** Artwork menus capture the edition and occurrence, and reject a replaced snapshot. The Music Browser routes pane focus and presentation to its reader. Hidden readers release stage images and suspend the slideshow timer. Playback retains the slideshow setting across editions and resolves the panel title from release membership. Actual Size retains native pixel scale through resizing. The reader offers one-file FLAC discovery, occurrence thumbnails and manual booklet ordering for catalog releases.

The final private-desktop fixture at 144 DPI measured a 96-pixel scan at 96 device pixels, saved and cleared a manual booklet order, and rejected a cover menu kept open across another writer’s role edit. The hidden browser held page 2 past its ten-second interval. After returning to its tab, Right Arrow selected page 3. Playback moved from *Live Set* to *Long Form* with slideshow enabled. The panel showed *Long Form* while the track tag read *Long Form (CD1)*.

In a mixed catalog release, the reader opened with one external image. Choosing the first FLAC added two pictures, and choosing the second added one. The native strip displayed each picture’s fixture color when selected. The three-CD Thunderdome journey also passed on the updated panel at 144 DPI, including the truncated title, pinned spread and playback-follow control.

Embedded reader discovery uses catalog file IDs. Unregistered folders retain external artwork browsing. Direct-folder embedded delivery would require a new verified occurrence identity.

The artwork reader was integrated through PR #83.

## Cue Points

The optional docked panel follows the playing Track or Full CD. It opens on banks of eight colored cue pads in two rows of four that play on press, with a chronological list as the alternate view. Empty pads add a cue at the playhead, and bank arrows page through longer sets in time order. Numbers are positions within a track, not slots. Alt-click on either waveform places a cue without seeking. Accepted writes and cold preparation show on the cue itself. Menus on pads, rows and waveform cues edit, recolor, move and remove without opening the editor. A pad anchors its number, in the cue's color, and any authored name to its upper left above the time. Automatic names follow a cue's number, and authored names are kept. Tooltips are reserved for hidden or cut-short names and writes in flight. The editor is a sheet below the cues. The compact overview marks cues with small triangles along its upper edge and draws its playhead as a plain line. The detailed waveform draws rimmed lines with numbered flags that stack when cues crowd. Zooming the compact overview follows playback by default, and deliberate panning starts independent inspection. [Interaction and native qualification](musical-markers-ui.md)

**Reference.** djay Pro's cue workflow informed Alt-click placement. At the owner's direction the pads follow the traditional two-row, four-column bank: eight pads per bank, empty pads that add at the playhead, and bank paging instead of a taller grid. Cues still fill the banks in time order rather than keeping fixed slots, and manual sorting and a separate edit mode were not adopted. Alt-drag moving, beat-snapped placement, section names and cue loops wait for an accurate beat grid. Analysis Experience does not deliver beat grids: exceptionally accurate beat grids and other extended musical analysis engines receive their own dedicated future sprints.

**Closeout qualification.** The Rust tree of `e059306` (tree `e72fb52`) passed `cargo test --workspace --locked` (402 passed, 34 opt-in ignored), `cargo clippy --workspace --locked --all-targets --all-features -- -D warnings`, formatting, source naming, American English on tracked files and the Python regressions. The production release player built with rustc 1.99.1 (SHA-256 `ABA18B5F…5CA2`, 56,402,432 bytes) and contains the refined pad strings. The later revisions change only documentation and a qualification script. On the qualification build at 144 DPI, the ordering journey, the Track, Full CD, narrow and short-dock reviews, and the mixed-rate and standalone `qualify_markers.py` journeys passed. The standalone journey now expects chronological names. The cue latency and pad-press activity measurements, `--partial-cd` and `--quit-during-save` were not rerun: the trigger, preparation and save paths are unchanged.

**Pad presentation.** A paused pad now settles after its final visual update. The Windows frame scheduler previously sustained a clean scene for a full second after rapid button input. Continuous pointer motion retains the display-rate behavior. [Trace and native comparison](musical-markers-ui.md#presentation-after-rapid-pad-presses)

The owner accepted the Analysis Experience. Native qualification covers workload and global pause, keyboard recovery, exact-row inspection and storage recovery. Automatic catalog reconciliation preserves explicit Rescan. [Analysis limitations and follow-ups](analysis-experience.md#limitations-and-systems-follow-ups) · [Catalog qualification](catalog-startup.md)

## Evidence

Native captures at 150 % on a private desktop with the seeded fixture and silent output: [before](evidence/interface-refinement/before-listening.webp) and [after](evidence/interface-refinement/after-listening.webp) Listening, [Library](evidence/interface-refinement/after-library.webp), [Analysis](evidence/interface-refinement/after-analysis.webp), [player](evidence/interface-refinement/slice-player.webp), [sidebar](evidence/interface-refinement/slice-sidebar.webp), [sheets](evidence/interface-refinement/slice-sheets-and-tabs.webp), [application menu](evidence/interface-refinement/menu-application.webp), [Go submenu](evidence/interface-refinement/menu-panel-go.webp) and [tab menu](evidence/interface-refinement/menu-tab.webp). `tools/capture_design_slices.py` repeats the slices, menus and hover states; its run opened every menu and playback continued. A selected Locations folder was checked natively and not kept as evidence because it shows a personal path.

Checks after the player and sidebar correction, on the qualification build: `cargo test --locked --features qualification` passed 261 with 23 ignored, including a test that retired player keys load and are not saved again. Formatting and all-target all-feature warnings-denied Clippy passed. These checks describe the original shell review. [Reviewed change](https://github.com/maikeleckelboom/dekzer/pull/50)

## Open items

- A name entered in the automatic form, such as `Cue 7`, is treated as automatic and follows the cue's number. The library schema has no separate authored-name flag; adding one needs a schema version and a conversion of existing profiles.

- The unified shell reran the dock, region and divider journeys and corrected them for the integrated headers. Its [handoff](unified-shell.md#handoff) records the results.
- A track title's hover tooltip can remain above a context menu opened on the same row. The tooltip predates this work and its layering belongs to Kit.
- Tree headings and the Releases table were addressed by the [musical hierarchy](musical-hierarchy.md) work.
- Physical 96 and 120 DPI displays remain unverified.
