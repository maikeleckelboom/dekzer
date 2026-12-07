# Design foundations

Use this specification to scope individual interface missions. The Standard measurements, permanent tabs and one browser toolbar composition are approved foundations. The browsing, player and secondary-panel directions below guide subsequent work. Their implementation status and open decisions live in the [review handoff](design-review-handoff.md).

Dekzer's interface draws its measurements and colors from one place, [`src/theme.rs`](../src/theme.rs). `Materials` holds the colors and `install` maps them onto GPUI Kit's theme, so Kit components and Dekzer's own views share one source. The `size` module holds the geometry and type scale. A surface takes its measurements from there instead of choosing its own, so headers, rows and controls line up across panels that sit side by side.

## Appearance and native materials

Graphite is the designed default. Porcelain uses a light neutral canvas, and Follow Windows resolves the system palette live. Settings → Appearance shows three previews of the workspace in their respective palettes. The previews share the available row width as the window narrows. Direct controls cover accent, surface tint, material, text size and density. Waveforms use the engine’s standard color intensity and a neutral playhead, light on Graphite and dark on Porcelain. The host material supplies the background. The custom accent and tint swatches open a color picker. **More options** opens in place and search finds its controls. Contrast adjusts secondary text, selection and separators together. The remaining options cover typeface, numeral widths, corners, reduced motion and presets. Preset actions wrap when space is limited. Across the designed solid palettes, primary, secondary and faint text meet 4.5:1 on canvas, chrome, transport, raised panels and the selected row. On the canvas, faint text never reads stronger than secondary text.

Windows supplies Solid, Mica, Mica Alt, Acrylic and Transparent. One Opacity choice, Airy, Balanced or Dense, sets the application's tint above that material; the chrome sits slightly lighter and the transport slightly denser than the panels. Windows controls the native material's lighting and blur. A solid fallback preserves the requested choice while the system limits transparency, and the page says why in one line. An appearance preset is a versioned file independent of the dock layout.

Each browser remembers **Single column** in the release panel menu. Checking it keeps the introduction above the tracks. Unchecking it restores the adaptive layout, which places the introduction beside the tracks when both fit. All releases use the same breakpoint to preserve a readable track column. Release track lists, browser tables and Listening History use overlay scrollbars. Headers, rows and their hover and selection backgrounds span the viewport. Showing or fading the thumb leaves the columns in place. In a compilation, the artist link follows the visible credit. Clicking the space beside the credit selects the track. The outer divider owns resizing, and each browser owns its musical scroll anchor. A collection alias belongs to its catalog ID. Sidebar order belongs to the saved Library panel. Dragging the Library and Playlists groups, a collection or a playlist shows one insertion line at the edge of the row under the pointer, the half it is over, and only where dropping changes the order; the drop lands exactly there. **Move Up** and **Move Down** in a row's menu reorder without a pointer.

The upper-left hamburger opens the application menu. Branding belongs to the Windows application icon. In the center workspace, groups with multiple tabs reserve an Add Panel slot after the tabs. Hovering the strip or focusing a tab or the plus reveals it. Single-panel and sidebar headers use the space for their own controls. The application menu and empty-region commands open panels throughout the workspace. The Library keeps its collection and playlist creation controls. A single browser can use its breadcrumb as its visible identity. Tabs move panels everywhere. Free space in the window's top row is its caption, so a self-naming browser there shows a grip after its location on hover, which moves the panel. Below the top row, free header space moves the panel shown, in a tab strip as well, and no grip appears. No invisible boundary decides between moving a panel and moving the window. Compact analyzer actions share the tab strip, which reserves exactly their width, so a tab keeps its full name wherever the group has room for it. Their plots retain units, axes and spectral level legends.

## Measurements

Standard is the default density. It is generous enough for long listening sessions, while a dense library still fits.

| Role | Token | Logical px |
| --- | --- | ---: |
| Body text: rows, tabs, menus | `text()` | 14 |
| Secondary text: artists, durations, status | `text_small()` | 13 |
| Column headings, section and axis labels | `label()` | 12 |
| Prominent single titles, such as Now Playing | `title()` | 16 |
| Settings page title | `page_title()` | 20 |
| Release title | `release_title()` | Up to 24 |
| Pane headers, tab strips and panel toolbars; the top row is the caption | `metrics().header` | 40 |
| Table column headings | `metrics().heading` | 30 |
| Table, tree, single-line Queue, Files rows and Library destinations | `metrics().row` | 32 |
| Queue and History rows below 380 logical px of panel width | `metrics().two_line` | 46 |
| Library rows led by an identity | `metrics().art_row` | 40 |
| Standard control | `metrics().control` | 30 |
| Icon button in a toolbar or header | `metrics().icon_button` | 30 |
| Player bar with the seek slider, including its divider | Play button, timeline row, density insets | 82 |
| Icons | `ICON`, `ICON_SMALL` | 16, 14 |
| Content inset, group gap, section gap | `INSET`, `GAP`, `SECTION` | 12, 8, 16 |
| Controls, rows and selection | `radius()` | 6 |

The `metrics()` values are the Standard density. Compact and Comfortable change only this vertical rhythm; type, icons, insets and the display scale stay the same. Settings → Appearance chooses the density. [Density table](unified-shell.md#design-tokens-and-density)

Durations, counts, levels and times use tabular figures by default. The Numerals preference switches these roles to proportional figures through `theme::number_features`.

At the Standard text size GPUI Kit uses a 16 px rem, 14 px menu text and 26 px menu rows. The Text size preference scales the Kit rem and Dekzer's text roles together.

Analyzer and Waveform panels build their header row from [`panels::header`](../src/panels/header.rs), which fixes its height, inset, summary and detail styles.

## Shell

There is no title bar. The panes that meet the window's top edge form its top row. Dragging its caption space moves the window, double-clicking maximizes it and Snap layouts open from Maximize. Movable panels reserve a separate region for panel dragging. Two corner clusters belong to the shell and lie over the panes. The leading corner holds the application menu (**Dekzer menu**) and the left dock button. The trailing corner holds Library search (Ctrl+K), the right dock button and the caption buttons. The pane under a corner reserves the cluster's width in its header; a tab strip that would then hide tabs moves to a row of its own below the caption. The two dock buttons mirror each other and show their state by the strength of their icon. [Unified shell](unified-shell.md)

Settings (Ctrl+,) takes the workspace's place below the top row while the player stays. Back or Escape returns to the workspace as it was, with focus in the pane that held it.

Transient work speaks through one small, muted indicator rather than status words: a turning arc while its extent is unknown, a ring that fills once it is known, and an empty ring while it waits its turn. It appears only once work has lasted 400 ms, keeps a stable slot, names the work in its tooltip and accessible name, stills under reduced motion and animates nothing on a surface that is not drawn. Collection indexing, folder reads, search, history, statistics, cue points, analysis reads and waveform detail use it. It never takes room from what it describes, so nothing shifts when work begins or ends. During indexing the indicator takes the place of the collection artwork in its tile. While queued, the collection keeps its artwork. A browser draws it over free toolbar space, only while the pane lists rows and that space can hold it; an empty table centers the work itself. The waveform header always reserves its slot. Progress that needs a reading, such as Analyzing 42%, limits and failures keep their words. [`activity`](../src/activity.rs)

The trailing master control has two rows of 32 segments, left above right. A narrow translucent handle marks configured volume. Pointing at the fader, focusing it with the keyboard or dragging it brings the handle and percentage forward. Click or drag for absolute gain, use the wheel for relative adjustment, or use the arrow keys in five-point steps. Home and End select the endpoints. The speaker button mutes and restores the previous gain. Right-clicking the meter captures the left and right sample peaks in dBFS for inspection.

The meter reads the rendered program after gain, clamp and output mapping. RMS lights the body of each lane. A dimmer run reaches the sample peak, with a separate one-second peak hold. The upper range turns warm at −6 dBFS and red at −1 dBFS. A held full-scale sample lights the final segment at full strength. Each channel exposes its measurement separately from the Volume slider. The meter samples on visible transport updates and invalidates its own view when a displayed segment changes. [Signal path](playback-signal.md)

## Workspace chrome

New panels open in the central workspace. They join the active Music Browser’s group when it is central, or the first central group otherwise. A group’s **Add Panel**, a sidebar’s **Open a Panel Here**, **Open Beside** and drag-and-drop use the chosen location. Revealing an existing panel selects it where the listener placed it. Alt+Q follows this rule for Queue. Hiding a sidebar preserves its composition. Showing an empty sidebar offers a panel picker. A sidebar closes when its last panel moves away, and an empty center offers its own picker. The starter layout and saved layouts supply their own placements. Version 3 restoration still recognizes the original sidebar columns and their visibility.

A single panel integrates its identity and controls in the pane header. Groups with several panels show their tabs. Drag a tab to reorder it, to another group, or toward a panel edge to split. Insertion markers and edge previews appear during a panel drag. `Ctrl+\` and `Ctrl+Shift+\` split the focused panel to the right or downward from the keyboard. A tab names its panel, so a panel's own header never repeats that name. The active panel supplies its own controls.

Three kinds of control share one visual language and differ by purpose:

| Control | Purpose | Treatment |
| --- | --- | --- |
| Navigation sheets | Switch what a sidebar shows, such as Library and Files | The sheets share the strip's width equally. The selected sheet takes the sidebar's own surface and continues into it. Inactive sheets stay on the recess. |
| Workspace tabs | Name, reorder and arrange panel instances | Text only, at natural widths, with a close button on hover. The label starts on the same edge as the panel's content below. The selected tab takes its panel's canvas and continues into it; other tabs rest on the chrome recess and show an inset hover fill. Labels have three steps: the panel in use, the panel each other pane shows, and the panels behind them. No underline marks selection. The browser that Library and Files open into keeps a full-strength label while another panel has focus. |
| Scope choices | Choose what one surface presents, such as Track and Full CD, a history period or a release's CDs | Text only. The chosen scope is full-strength medium text; the others rest quietly. No fill, so a row of them reads as one control (`panels::header::scope_choice`). Enter and Space choose the focused scope; Space never reaches the global play and pause. |

Tabs and sheets are flat, square blocks the full height of the strip, with medium-weight labels. A selected one takes its panel's surface and continues straight into it, with no rim, rounding or accent rule. Unselected ones rest on the recess. The selected tab of the panel the listener is working in has a full-strength label; another group's selected tab rests a step back. The pointer lifts an unselected tab halfway toward the surface it would take, across its whole block, so hover never outshines the selection. A workspace tab's close button shows only while the pointer is over the tab, selected or not, always in the same place; its space stays reserved so the label never moves. The tab menu, middle-click and Ctrl+W still close a tab. Keyboard focus outlines the tab inside a border it always reserves.

## Sidebar

The sidebar is one column. Sheet labels, section headings and every row's leading column start 14 px from the sidebar's edge. The leading column is as wide as a 28 px identity, and destination glyphs are centered in it, so every label in Library starts on one edge 52 px in, whether the row leads with a glyph or with artwork.

Library opens with ways to browse the whole library: **Tracks**, **Releases** and **Artists**. A small gap, not a heading, separates the listener's own destinations, **Favorites** and **Recently Played**. Tracks names what All Music listed: every recording, beside the release and artist views of the same library. Releases keeps its name because it covers compilations, singles, multi-disc sets and CUE programs, not only albums. The glyphs are restrained outlines: notes, a disc in a sleeve, a person rather than a microphone (artists include producers and instrumentalists), a heart and a fading clock. Destination rows are 32 px.

Collections and playlists lead with an identity: a 28 px tile, 4 px rounded, in a 40 px row. A playlist shows a composition of covers by default, drawn from the covers of its first distinct releases in playlist order: one cover fills the tile, two share it side by side, three give the first the left half, and four make a two-by-two grid. A release counts once however many of its tracks or discs the playlist holds, the same picture never fills two cells, even from different files, and releases without artwork are passed over. An empty playlist, or one without usable release covers, shows a music-list symbol. A collection is a folder on disk, so it shows a folder until the listener chooses otherwise; a collection that cannot be reached shows a crossed-out folder. **Appearance…** in a playlist's or collection's menu chooses Release Covers, one of 28 symbols with an optional muted tint, or an image of the listener's own, and resets it. Comparison at 24, 28 and 32 px chose 28: at 24 a four-cover mosaic stops reading as four covers, and at 32 the list loosens without showing more.

Section headings are 28 px, in the 12 px label size and semibold, and stand 18 px clear of the section above, so they read as labels for the rows below them rather than as rows. A heading's disclosure sits beside its title and its add button at the trailing edge. While a section is open, both appear with the pointer or keyboard focus; a collapsed section keeps its disclosure, which says so. Their space stays reserved, so the heading never shifts.

Rows run the full width of the sidebar and are square, like tabs. The selected row takes the surface of the browser it opens in, as a selected tab takes its panel's, and its glyph and label brighten to full strength; there is no accent line or colored icon. Identities keep their own colors in every state. The pointer lifts a row halfway toward the selected surface. Files uses the same selection for folders. [Playlist and collection identities](library-identities.md)

## Menus

Menus carry what is specific to where they open. Apply this order: remove redundant actions, prefer direct manipulation, centralize what is global, group related secondary choices in a meaningful submenu, and keep important contextual actions at the top level.

- The **Application menu** in the leading corner provides commands for opening folders and files, adding music, new playlist, New Music Browser Tab, a **Panels** submenu with every other panel type, Reopen Closed Panel, descriptive Undo and Redo actions, Restore Default Layout, **Settings…**, **Audio Output…** (Settings at its Audio page), Hide to Tray and Quit. Close to Tray is a Window preference in Settings.
- Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z act on the session editing history. Text editors handle local undo while focused. Browser mouse buttons retain Back and Forward. [Transactional editing](transactional-editing.md)
- **Tab menu**: the instance's own actions only, such as Duplicate Tab, Rename Tab…, Copy Address and Close Tab. Arranging is direct, so split and stacking commands are not menu entries.
- **Music Browser panel menu**: play and queue what the browser shows, a **Go** submenu (Back, Forward, Up, and stepping between CDs or releases, each with its shortcut), then actions on the place itself such as Refresh or Rescan. Tab commands stay on the tab.
- **Row menus**: the row's actions. Clicking a row or pressing Enter opens it, so navigation menus begin with Open in New Tab and Open Beside.

Menu items are text-led. Icons are left out; checkmarks show state. Shortcuts appear beside the items they belong to.

### Panel sizing

Each panel type declares its operating width and content height. The dock adds one header per group, 40 px at Standard density. The table gives Standard measurements at the default text size. Starting sizes and saved divider positions are preferences. Dragging can give space to a neighbor down to these operating sizes.

| Panel | Minimum width × height including tabs, logical px | Space reserved for |
| --- | --- | --- |
| Music Browser | 294 × 182 | Interactive location, Filter, View and menu, with room for an open filter row, heading and recording |
| Library / Files | 168 × 144 / 160 × 144 | Destination or folder label, icon, disclosure and multiple rows |
| Queue / Queue History | 176 × 136 | Title and duration in a compact list |
| Listening History / Listening Statistics | 272 × 280 / 224 × 204 | Wrapped period controls, search or rankings and result content |
| Spectrogram / Spectrum / Stereo Field | 208 × 168 / 224 × 168 / 176 × 168 | Graphical axes and panel settings |
| Cue Points | 244 × 196 | Scope and cue navigation, banks of eight cue pads or chronological rows, and an editor sheet with scrollable fields and a fixed action footer |
| Artwork | 200 × 200 | Association, artwork menu and image. At widths below 320 logical px the menu also holds Full Window and slideshow. |
| Waveform | 256 × 148 | Visible span, Follow playback and the waveform lane |

A group reserves the largest width and height of its visible members, including inactive tabs. A horizontal split adds child widths and takes the tallest child. A vertical split adds heights and takes the widest child. Handles overlay their shared edges. All-hidden groups occupy zero space. A divider keeps the point where the pointer grabbed it. When its nearest neighbor reaches its minimum, further travel can take space from the next visible sibling. Returning to the press position within the same drag restores the starting proportions.

Sidebar rendering and dragging share the width resolved from the space the workspace receives. The center's operating width sets the horizontal scroll minimum. A drag starts from the width on screen and keeps the edge under the pointer, at a limit and back from it. A sidebar holding a panel wider than its stored width shows at the panel's operating width. When the window narrows, the center gives way first, down to its own minimum, so a composition led by its sidebars keeps them however small a share the center is left. Then the sidebar the listener touched least recently gives way, down to its operating width, then the other. A sidebar that cannot fit beside the center at its operating width folds away, and its button shows it as hidden. Showing it folds the other sidebar instead, and keyboard focus inside a sidebar that folds moves to the browser. Folding reads only operating widths, so a drag never folds or reveals a sidebar, and a folded sidebar reserves nothing from the other's drag. Widening the window restores both widths. None of this changes the stored preferences. The corner clusters reserve exactly the part of each top-row header they cover, so a cluster wider than a narrow sidebar never covers the controls of the pane beside it. A self-naming browser whose controls move below a corner cluster leaves the caption and its grip above them, without repeating its title. A pane name too cut short beside a cluster to read leads its controls' row instead, rather than showing a bare ellipsis.

When the center alone cannot fit the window, scroll the dock horizontally or vertically. Scrollbars appear on the overflowing axes. The corner clusters and the full-width transport bar stay in place. Widening or raising the window makes the panels visible together again. Selecting a tab never changes the group's minimum. Saving in a constrained window retains the preferred proportions, so restoring the larger window also restores its divider positions.

## Music Browser toolbar

The toolbar has one composition at every width:

```text
Breadcrumb ……………………………  Filter  View ▾  More
```

History has no permanent buttons. The mouse's Back and Forward buttons, Alt+Left, Alt+Right and Backspace, and the panel menu's **Go** submenu reach it, with each destination named. Give available width to the breadcrumb. Fold its earliest ancestors into Earlier locations, then truncate the current location at its end. Size the view picker to its current label with consistent icon, caret and padding. Keep the panel menu anchored on the right. The filter can shift when the selected view changes. As space tightens, shorten the picker label only once the breadcrumb reaches its reserve. Preserve the control order and access to navigation, filtering and views. Folder scope belongs in the view picker wherever a folder offers one. Up and CD and release stepping are in the Go submenu and keep their shortcuts. Reserve 132 logical pixels for the location and at least 78 for the picker. Together with the two icon buttons, insets and gaps, the browser needs 294 logical pixels across. A tab that shares its group keeps that space when selected.

Filter opens a row below the toolbar, so the field never takes space from the breadcrumb or moves a control. The row stays while a filter hides rows, and Escape or its close button clears and closes it.

## Truncation

Names and titles end in an ellipsis. Times never do: every Time column has room for `9:59:59`, and a narrower saved width rises to it. Middle truncation is kept for folder paths and other identifiers whose ends both matter.

Short facts set side by side, such as an artist and a release, a count and a duration, or a format and a size, are separated by composition rather than punctuation: a gap a little wider than a word space, alignment and weight say where one ends. When a run is too narrow, each fact ellipsizes in proportion to its length. Accessible names join the same facts with commas. Status messages and command labels keep their own wording. [`facts`](../src/facts.rs)

## Tooltips

A tooltip adds what the pointer cannot already see. Text that fits has none, and truncated text shows its full value only while it is cut short. An icon-only control names its command. A command with a key binding shows the keys as keycaps from the binding itself, never written into the text. A tooltip with a subject and a detail, such as a scope and its limit, stacks them with the subject first and does not join them with separators. Tooltips never show filesystem paths or repeat a row's visible metadata; locations and technical details belong to context actions and properties. Every tooltip shares Kit's styling and wraps at 320 px. Kit's managed tooltips handle delay, placement and collisions, and a press dismisses them, so they never compete with a drag, a seek or a resize. Accessible names stay on the controls. [`tooltips`](../src/tooltips.rs)

## Color roles

Use `text` for primary labels, `text_muted` for secondary metadata and `text_faint` for column headings, axes and quiet labels. Target at least 4.5:1 for small text. The theme test holds faint text to at least 4.5:1 on the canvas at rest, on the hover tint and on the selection tint.

The default surfaces are a deep neutral graphite with small steps between them: `chrome` (#0b0b0d) frames the window and recesses behind tabs, `canvas` (#111113) holds every panel wherever it is placed, `transport` (#0d0d0f) holds the player, and `raised` and `overlay` hold popovers and menus. Hairline `line` rules separate regions only where a surface step is not enough. Waveform Native takes the host's background: the overview draws on `transport` and docked waveforms on `canvas`, and the analyzers' silence is the canvas, so musical content sits on its surface without a plate. An absent cover is a quiet `placeholder` tile with a small disc glyph. Artwork and the musical visualizations supply the color. The play button is a neutral monochrome disc: its prominence comes from contrast, size and its circular form rather than a finish.

## Browsing direction

- The current implementation of this direction is described in [Musical hierarchy](musical-hierarchy.md).
- **Tree** gives the available width to the item name in a minimal hierarchical list. Use a disclosure for expandable rows, restrained indentation and contextual counts or durations. Remove permanent column headers and repetitive metadata. Keep lazy loading, virtualization, keyboard and range selection, drag and drop, expansion, exact reveal, scroll restoration and independent browser history. In Library, simplify verified musical relationships. In Files, show the physical hierarchy. Matching titles alone cannot establish identity.
- **Tracks** provides a flat track table by default, with optional grouping. Preserve configured column order, widths, pinning, sorting, filtering, selection, contextual playback order and each browser’s saved choices. A released column divider stays in place at the same pane width, including while the table scrolls horizontally. Title, Artist and Album still share spare room and can give way as the pane narrows. Visible waveform cells retrieve retained previews. Browsing, selecting tracks and changing the workspace never authorize preparation. Only registered library tracks are eligible for persistent analysis. Browsers share committed previews for the catalog’s known audio revision and exact track interval. Returning to a view or changing its layout can reuse the same preview. [Waveform preview delivery](waveform-preview-delivery.md)
- **Playlists** and **Collections** list each identity at the Releases list's artwork size beside its name and contents, without a column heading. A playlist page leads with its identity, name, contents and Play Playlist, and compacts in a short pane; collections keep their toolbar and breadcrumb. [Identities](library-identities.md)
- **Releases** centers artwork, release and artist identity, contextual playback actions and a clear disc-to-track hierarchy. Multi-disc releases and CUE chapters keep stable navigation and playback identities. A release and its CDs are one surface with a scope: **All CDs** or one CD, chosen at the head of the tracks and aligned with their titles. A wide page keeps the identity in a column beside the tracks; a narrow page leads the tracks with it. The column has a fixed default width that does not follow the window, so its artwork keeps its size while the window changes. The edge between the identity and the tracks can be dragged, and a double click restores the default. Each browser keeps that width as an undoable preference, and the tracks take any extra space. Beneath the title, artist and actions, quiet footnotes give what the release holds and what its audio is, as the library already knows it: the format, or Mixed formats, and the size of its files, each physical source counted once across the displayed program, including a CUE image shared by multiple CDs. A Lossless badge appears only when every disc's encoding is lossless by definition (FLAC or ALAC); it does not claim verified provenance. Sample rate, bit depth and channels are not stored in the library, so the page does not show them. [Browser contracts](unified-music-browser.md) · [Releases](releases.md#browsing)
- **Artwork** in the Library opens a visual index of releases. Select a scan to read it, or a release name to browse all its artwork by section. Browser history restores the collection, filter and visible artwork. Resizing keeps the visible scans and sidebar identities available together. Thumbnail resolution follows the fitted image and display scale. Release and CD covers open the same reader. Its continuous horizontal or vertical sequence fits images using their intrinsic aspect ratio. The optional filmstrip and full-window view share the selection. Actual Size maps source pixels to device pixels. Turning a page, magnifying or entering Full Window protects the release from playback changes. An explicit pin keeps it across listening sessions. [Reader and booklet controls](releases.md#reading-artwork)

Spatial Gallery is an approved future presentation. Its spatial composition will need its own layout over stable occurrence identities and canonical booklet order. The current carousel's track, travel coordinate and neighbor calculation belong to the sequential reader. The Inspector is also deferred.
- **Grouped CDs** use a compact divider with a disc icon and a muted label.
- **Playback indicator.** The playing track shows five strokes that ease into two pillars on pause. Its CD and release titles take a quiet tint. When the track is out of view, the closest visible ancestor shows a small stationary play or pause symbol. Track numbers return when playback ends. Saved playlist entry identity determines which occurrence owns the indicator. [Playback indicator](playback-indicator.md)

Throughout the Music Browser, use a restrained background fill for selection and the viewport outline for keyboard focus.

## Workspace and player direction

Pressing the seekable overview acquires the pointer and freezes its time mapping. The temporary seek line tracks the pointer while the neutral playhead and elapsed time continue to report the transport. Releasing commits the final source position and preserves play or pause intent. The detailed waveform continues to audition audio while held. [Overview interaction qualification](waveform-overview-latency.md)

Listening, Library preparation and Analysis are reference arrangements of the same flexible workspace. Keep groups, splits, multiple independent panel instances, drag targets, keyboard focus and layout restoration available in each. Keep navigation and queue controls reachable while the player spans the full client width.

The full-width player centers Shuffle, Previous, Play, Next and Repeat between two equally flexible side regions. At the leading edge, activating the artwork reveals a docked reader for the playing release. An open booklet keeps its page. A following panel supplies the reader when the release is not already open, and a new reader opens in the central workspace. The cover menu offers Full Window explicitly. The title locates the playing track or playlist occurrence, and the release name opens its music page. The cover menu and Now Playing actions retain the other destinations.

The shell and player derive the controls’ height from the play disc, the active typography, the timeline row and density insets. The cover, two-line track identity and master output share the midpoint of the controls row. The slider stack reserves about one third of the Play disc’s diameter above it. In overview, the clocks and Play share the same horizontal axis as the cover. Both clocks stay on one line and reserve the width of the longest time in their scope in tabular figures. On narrow windows the bar reduces gaps and shortens the master control. Metadata ellipsizes within its own region. The saved overview height is a preference applied above the controls’ operating minimum.

The seek slider is the default. **Show Overview Waveform** in the timeline menu or Settings → Playback switches to a resizable full-width waveform. Both representations use the same authored position, duration and scrub gesture. A fixed-size icon beside the clocks shows a note for Track and a highlighted disc for the whole program. Its accessible name identifies the effective scope. The tooltip names the next perspective with its keys. Expanding offers Album, Disc, Full CD, Full Recording or Full Program as appropriate. Returning offers Track. Alt+W and the timeline menu also switch scope. In the program view, chapter widths follow authored durations on one continuous axis. Each boundary is a notch cut into the rail at its exact time, drawn in device pixels so it stays crisp at every display scale and readable over both the played and unplayed parts. The rest of the current chapter is a shade lighter. Hovering raises the chapter under the pointer to a thicker rail, which reads over played and unplayed time alike, and a readout aligned with the pointer above the transport buttons gives its number, title and the time there. The readout is as wide as its content, up to a limit and never wider than the slider, stays within the slider's ends, and shortens a long title first. Notches closer than three of their own widths merge, so many short chapters read as texture. Density changes the player's controls but never the rail, the overview waveform's height or any other visualization geometry. The listener sets the overview waveform's own height by dragging the player's edge from where it was pressed.

The waveform lane's context menu holds cue-point actions, Fit Overview and Follow Playback. Docked waveforms have independent presentation settings and share the musical clock and analysis data. A docked Waveform shows its visible span at the trailing end of its header, read like a dimension: arrows along the time axis, horizontal or vertical with the panel's orientation, then the duration. Dragging along that axis scrubs the span on a logarithmic scale while playback continues. Shift gives fine control, and Escape or a right click restores the starting span. A click without movement opens the field for an exact duration in seconds or milliseconds. Arrow, Page, Home and End keys step the span. A drag that is interrupted, by lost pointer capture, the window losing focus or the panel being hidden, keeps the span it shows. An entry that cannot be read stays open and marked; a new track discards an open entry. Each panel keeps its own span, and the wheel still zooms around the pointer. [`DragValue`](../src/drag_value.rs) Docked waveforms support Vertical Time Axis and Reverse Time Axis. Each panel saves its own orientation. Preserve source-accurate seeking, pointer-anchored zoom, Track and Full CD scope, continuous playback and queue occurrence identity.

Use list-oriented Queue and History views, readable statistics, and common header, axis and control roles for analyzers. Keep playback, DSP, asynchronous loading, cache ownership and personal-library persistence under their existing domain owners. [Workspace architecture](listening-workspace.md) · [Musical timeline](musical-timeline.md)

The optional Cue Points panel follows the player's Track or Full CD scope and plays like an instrument. Banks of eight colored cue pads in two rows of four hold the cues in time order, play on press and light the section playback is in. Empty pads add a cue at the playhead, and bank arrows page through longer sets. A chronological list serves preparation and long names. Full CD pages through the whole disc, its pads name their chapter, and its list groups rows by chapter. Numbers are positions in time within a track rather than slots, and pads, list rows and waveform flags share them. A pad anchors its number, set in the cue's color, and any authored name to its upper left above the time, and only an empty pad centers its **+**. Automatic names follow the number; authored names are never rewritten. Alt-click on either waveform adds a cue under the pointer without seeking. Accepted writes and cold preparation show on the cue itself without blocking other cues. A pad, row or waveform cue opens a menu for editing, recoloring, moving to the playhead and removal. The editor opens as a sheet below the cues and pairs track time with exact source frames. The compact overview marks cues with small colored triangles along its upper edge, and the detailed waveform draws rimmed lines with numbered flags. Saved destinations are prepared ahead of activation. The mixer preserves play or pause intent when it switches to the selected source frame. [Cue Points controls](musical-markers-ui.md) · [Transport qualification](prepared-navigation.md)

The optional Analysis column shows each catalog track’s state in its row: not analyzed, ready, waiting, paused, analyzing with its percentage, or a short problem reason. Its nonmodal inspector follows the activated playlist occurrence and lists the three products with **Analyze**, **Analyze Next**, **Retry** and **Show in Analysis**. Every scope offers one **Analyze** command that prepares all products, names its scope and needs no confirmation, and **Analyze … Next** moves it ahead of background work without restarting that work. The dockable Analysis panel shows only unfinished work and problems that need the listener, with **Analyze Library**, pause, stop, retry and the storage limit. Each group pages independently. The header counts the full queue and pauses or resumes all analysis. Independent pause controls appear when multiple workloads are open. A workload paused individually keeps its Resume action when it is the last one left. An open detail follows its workload across pages. Finished work leaves the panel. Both surfaces use the shared observation adapter. [Analysis Experience](analysis-experience.md)

## Accepted frontend work awaiting implementation

| Agreement | Current runtime | Accepted direction |
| --- | --- | --- |
| Files naming | The filesystem panel and reveal actions use Files. Places supply roots within that panel. | Implemented, including restoration of open and closed panel instances. |
| Collection display names | The catalog stores a collection name and initializes it from the registered folder. The Library has no collection rename control. | Let listeners edit the collection's display name independently of its folder name and path. Use the same display name across Library and Music Browser. |
| Empty sections | Library section actions appear on hover or keyboard focus. | Keep an actionable empty section visible and offer its relevant create or add action in context. |
| Semantic Tree | The current Tree uses virtualized rows and a configurable table layout. The indexed tree already groups verified releases and discs. | Present a name-first hierarchy with disclosures and contextual metadata. Keep physical folders in Files and verified release, disc and track relationships in Library. Preserve keyboard navigation, selection and reveal. |
| Playhead | The detailed waveform uses solid neutral inward wedges for playback. The compact overview uses a plain neutral line, so its colored cue triangles stay distinct from the playhead and the seek preview. The fitted overview remains stationary. Zoom follows playback until the listener pans. | Use a clearly identifiable playhead treatment in the seek slider and optional waveform. Keep the actual playback position distinct from cue points and temporary seek previews, with position driven by the shared playback clock. Preserve the centered playhead during docked waveform follow. |
| Seek slider and waveform | The player shows a waveform lane. Dedicated Waveform panels are available in the workspace. | Make the seek slider the default transport surface and the player waveform optional. Both presentations share the same position, scope and seek behavior. |

### Verify/refine

Inspect the earlier Tracks and Releases presentation refinements and the player and analyzer layouts in the running app as those surfaces are revised. [Interface foundations review](design-foundations-review.md)

### Deferred work

Unattended analysis policy and additional engine resource capabilities remain future research. Personal-profile conversion and release each require separate approval. [Analysis capabilities](musical-analysis.md#static-adapters)

## Qualification

`tools/capture_reference_workspaces.py` opens the Listening, Library and Analysis reference workspaces on a private desktop with a seeded fixture library, generated artwork and a synthetic musical CD image. It captures them at 1440 × 900 and 1100 × 720 while the fixture plays silently. At the display's own scale it also records the Music Browser toolbar through a continuous window resize and a continuous divider drag, records the keyboard focus order, and checks that playback continues.

```powershell
python tools/capture_reference_workspaces.py <dekzer.exe> <test.exe> <output>
python tools/capture_reference_workspaces.py <dekzer.exe> <test.exe> <output> --scale 100 --journeys listening,library,analysis
```

`--scale 100` runs the player DPI-unaware, so it lays out at 96 DPI whatever the display's scale; the tool sizes the window in the display's pixels and keeps only the player's own surface. Other scales need the display itself set to them. The player must be built with the `qualification` feature.
