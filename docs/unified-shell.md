# Unified shell

One instrument, one shell, many compositions. This document records the architecture and design decisions of the unified-shell mission, and its handoff state. The [design specification](design-foundations.md) remains the reference for individual surfaces.

## Vocabulary

The [glossary](glossary.md#workspace-and-interface) defines these terms. This table maps them to the shell's implementation.

| Concept | Meaning | Implementation |
| --- | --- | --- |
| Shell | The window's composition and its global functions: chrome corners, library search, application menu, Settings, the transport bar | `shell` module (`Shell` entity) |
| Workspace | The listener's arrangement of panels | GPUI Kit `DockArea`, composed by `shell::docks` |
| Dock | An independently hideable region attached to the leading or trailing edge | `DockPlacement::Left` / `Right` |
| Center | The primary region between the docks. It cannot be hidden | `DockPlacement::Center` |
| Pane | A region hosting one or more panels: the dock's tab group | Kit `TabGroup`, addressed by `NodeId` |
| Panel instance | One instance of a panel kind, with a stable `InstanceId` | `panels::Panel` |
| Tab | The affordance that activates a panel within a pane | `shell::skin` |
| Split | A structural division of space | Kit `PaneTree` split nodes |
| View | A representation of data inside a panel, such as Tracks or Releases | Browser presentations |
| Deck | A playback entity with its queue and transport. Today there is one | `Player` |

The layout engine knows geometry and containment. It never knows a panel's type beyond the operating size the panel declares. Playback never knows geometry.

## Shell composition

The window has no title bar. The workspace runs edge to edge and its top row is the window chrome:

```text
[≡][◧] Library │ Collections › Reference Library ▾   ⫶  Tracks ▾  ⋯ │ Queue      [⌕][◨] — □ ×
               │                                                  │
   left dock   │                  center                           │ right dock
               │                                                  │
[cover] Title · Artist     ⏮ ▶ ⏭    0:42 ━━━━━━━━━━━○──────── 4:10    🔊 ━━━ ▮▮▮
```

- The top row is made of the headers of the panes that touch the window's top edge. Each region extends into the upper window area. Free header space is a native caption area: dragging moves the window, double-click maximizes, Snap and the system menu work, and the top edge still resizes.
- Two corner clusters belong to the shell and never move: the **leading corner** holds the application menu and the left dock button; the **trailing corner** holds library search, the right dock button and the caption buttons. The workspace reserves their width in whichever pane header occupies that corner.
- Library search is a button (Ctrl+K) that opens a field centered over the top row, with suggestions below it and full results in the workspace. It no longer holds a permanent field in a bar.
- The master output meter leaves the chrome. It joins the volume in the transport bar's **master section**, which stays application-wide when more decks exist.
- Settings is a destination of its own (Ctrl+,), reached from the application menu. It replaces the workspace view while open and returns to the same workspace; playback and background work continue.

## Panes, headers and tabs

- A pane with one panel shows an **integrated header**: the panel's identity and its contextual controls in one row. The identity drags, closes (hover ×, Ctrl+W, middle-click) and carries the panel menu, exactly as a tab does.
- A pane with several panels shows a **tab strip**, and the active panel's controls in a row below it. When the pane returns to one panel it returns to the integrated header.
- Tabs are surface-connected: the selected tab takes its panel's surface and opens into it; inactive tabs rest on the shell's recess and lift halfway on hover. There is no underline, rim or accent rule. Keyboard focus outlines the tab inside a reserved border.
- Every pane uses the same tab and header primitives wherever it is. The former equal-width navigation sheets in docks are retired: a tab is a tab.
- Headers, tab strips and panel toolbars share one height, `header`, so edges line up across the window.
- A tab compressed below its title shows the panel's short label where the strip already gives the context, such as **History** for Queue History, rather than a few letters and an ellipsis. Its accessible name stays the whole title, and a name the listener gave the tab is never shortened.
- Panels that name themselves through their controls (the Music Browser's location) show those controls as their identity.
- A panel's controls fit the room its header gives them (`HeaderContext::available`), dropping their least important parts first. When fewer than 100 px remain beside the name, as in a narrow dock or under a corner cluster, the controls take a row of their own below the name, as they do below a tab strip. The name stays whole and no control slides under a corner.
- A pane under a corner cluster gives the cluster its part of the top row. When that would hide some of a tab strip's tabs, as in a 300 px trailing dock holding Queue and Artwork, the strip takes a row of its own the full width of the pane, below a band that stays the window's caption. A single panel's identity stays in the top row.

## Docks

- The center and both docks are regions of one `DockArea`. The workspace places new panels in the center by default. Local add commands and dragging target the chosen group. Revealing a panel selects it in its existing region.
- Hiding a dock keeps its composition, sizes and active tabs. Showing it restores them. Hiding never stops playback, analysis or other work owned outside the panel.
- An **empty dock** is different from a hidden one. Its button still shows it, as an empty region offering panels to open there, so nothing is created behind the listener's back. Removing its last panel closes it.

## Design tokens and density

`theme` owns appearance. `Materials` holds the colors. `Metrics` holds the resolved geometry of the current density. Typography (`size::TEXT` and friends) is independent of density, as are display scale, workspace dimensions and musical zoom.

Density changes vertical rhythm: rows, headers, controls and thumbnails. Horizontal insets and alignment edges stay fixed, so columns line up at every density.

| Token | Compact | Standard | Comfortable |
| --- | ---: | ---: | ---: |
| `row` (tables, trees, queues, Library destinations) | 26 | 32 | 38 |
| `header` (top row, tab strips, integrated headers, panel toolbars) | 34 | 40 | 46 |
| `heading` (table column headings) | 26 | 30 | 34 |
| `control` (fields, labeled buttons) | 26 | 30 | 34 |
| `icon_button` | 26 | 30 | 32 |
| `art_row` / `art` (identity rows in Library) | 34 / 24 | 40 / 28 | 46 / 32 |
| `section` (vertical gap between list sections) | 14 | 18 | 22 |
| Derived player height with the seek slider and standard type, including divider | 75 | 82 | 89 |

Standard is the default and keeps the previously approved geometry.

## Transport bar

- One integrated, edge-anchored surface. Three zones with constrained width: the **deck** (artwork, title, artist and release), the **transport** (Shuffle, Previous, Play, Next, Repeat above the timeline with elapsed and total time), and the **master section** (metered fader and mute).
- The play button is neutral and monochrome. Its prominence comes from contrast, size and a circular form, not from a finish.
- The default timeline is a seek slider. The overview waveform is an optional representation of the same timeline, chosen from the timeline's context menu and saved as a preference. Both share position, duration, scope and press-hold-release seeking. Switching never touches playback. The slider does not request waveform evidence; the overview or an open Waveform panel does.
- The fixed scope button beside the clocks shows a note for Track and a highlighted disc for the whole program. Its tooltip names the current perspective and action. The timeline menu and Alt+W reach the same perspectives. Chapter lengths, clocks and seek targets follow the selected scope.

## Preferences

| Kind | Owner | Persistence |
| --- | --- | --- |
| Application preferences: density, timeline representation, full-program scope, audio output, close to tray | Their domains, through `settings::Registry` | Profile sections owned by each domain |
| Workspace configuration: layout, docks, closed panels | `DockArea` and `Shell` | `layout`, `workspace` |
| Panel and view preferences | Each panel instance | Inside its panel record |
| Playback session | `Player` | `queue`, `volume`, `show_full_program` |
| Library data | Catalog and stores | SQLite |

Settings reads descriptors from the registry: category, title, description, keywords and a typed field bound to its domain. Settings owns no persistence and never touches engine state directly.

## Settings

- Settings is a destination, not a dialog. Ctrl+, or **Settings…** in the Dekzer menu shows it in the workspace's place below the top row; the transport bar stays and playback and analysis continue. **Audio Output…** opens it at the Audio page.
- Its top row is a caption like the panes' headers, between the corner clusters, with **Back to Workspace** (Esc). Escape first clears a search query, then leaves. Leaving restores the workspace exactly, with focus in the pane that held it; a menu that opened Settings is not a place to return to.
- Pages, in order: Appearance (density), Playback (timeline representation, whole-CD scope), Audio (output choice and its state), Workspace (Restore Default Layout), Window (Close to Tray, disabled with its reason when there is no notification area) and Keyboard (the live bindings). Search matches titles, descriptions and keywords across every page.
- Each domain registers what it owns: `theme::preferences`, `player::preferences`, and the shell's own in `shell::settings`. The GPUI Kit `Settings` component presents them with its sidebar, groups and search; each opening starts it afresh at the requested page.
- The Audio Output dialog and the Close to Tray menu item are retired. Hide to Tray stays in the Dekzer menu as an action.

## Deck direction

The `Player` is today's single deck: playback entity, queue and transport. The transport bar is one presentation of it. Future work separates the deck entity from its presentations so a deck can be shown as the compact bar or as an expanded deck panel without creating a second deck, and so panels can follow the focused deck or address a specific one. Nothing in this mission adds a second audio path.

## Original mission qualification

- Branch `code/unified-shell`, worktree `.claude/worktrees/unified-shell`, based on `main` `b4cfca0`. The delivery head for independent review was `f7e59d1` (PR #92).
- Commits: vocabulary `7dbf8c9`, density `e3a485f`, integrated chrome and tab fitting `5ee100b`, slider-first transport `a4cb1de`, Settings `6ed3501`, narrow-pane controls row `c656eaf`, browser minimum at every density `9a0abe4`, Clippy types `cf0236e`, specifications `149b7b6`, tab strip below a corner `ba40a0c1dd0012a65584ab512c36d04c8280fc0d`, dock journeys `855787c`, and this handoff.
- The evidence is in `C:\dev\dekzer-mission-evidence\unified-shell`:
  - Baseline captures are in `baseline-workspaces`, from the `main` qualification build in `baseline-bin`.
  - `comparison` holds before-and-after sheets of Listening, Library and Analysis at 1440 and 1100 px, at 144 DPI.
  - `final-bin` is the qualification build of `855787c`, and `release-bin` is the production build of the same revision. Each folder has a `revision.txt` with the SHA-256.
- Local checks on `855787c`:
  - `cargo test --workspace --locked` passed. Dekzer ran 373 tests with 31 ignored, and every workspace crate passed.
  - Warnings-denied Clippy across all targets and features passed.
  - `cargo fmt --check`, `tools/check_names.py`, `typos` and the tool unit tests passed.
  - `cargo build --locked --release` passed.
- Native journeys on `855787c` ran on a private desktop with silent output. Results are in `final-journeys`:
  - Workspace captures with their toolbar, split, keyboard and tab-arrow journeys, and the overview-waveform captures, passed at 144 DPI.
  - Transport passed 12 of 12 and Settings 24 of 24.
  - Artwork association, audio output, the dock journey (16 of 16) and the regions journey (13 of 13) passed. These four ran at 96 DPI on 1024 × 768 after the display changed during the run.
- The divider journey passed on `cf0236e` at 144 DPI, with exact painted and UIA tracking and default docks of 232 and 300 px. On `855787c` it could not reach its 1440 px window on the 1024 × 768 display, and both failed runs are kept. The tab strip change does not apply to its layout. On `main` its multi-slot expectation already failed. The journey now expects the left dock to keep its width.
- Qualification builds need `--features qualification` in `C:\dev\dekzer\target-qualification`. Without it, `--qualify-silent` exits with code 2.

### Original qualification limits

- In narrow center panes, tabs truncate to their compact width ("Spectro…", "Spectru…") before the switcher takes over.
- The decisions to give controls their own row or move a tab strip below a corner are made in layout. They take effect from the next frame, so one frame after a resize can show the previous arrangement.
- Real pointer input has not verified caption drag, double-click maximize or Snap. The journeys address controls through UI Automation.
- The Kit Settings component places a page's reset button at the far right. Space does not play or pause while Settings is open, because it belongs to the focused control there.
- Switching to the overview waveform shows a progressive grey preview while its evidence is prepared.
- UI Automation does not report the focused control's name, so the focus-return checks observe behavior instead.
- Physical 96 and 120 DPI displays at full size remain unverified. Only the 1024 × 768 fallback ran at 96 DPI.
- Multi-deck audio is out of scope; the transport bar and `Player` are shaped for it.

## Integration review

The stability integration preserves the persisted Files identity, independent waveform cameras and preview ownership. The slider always seeks across its full scope. Returning to the overview restores its camera, and the last visible waveform consumer releases analysis demand. Waveform zoom editing and Escape handling belong to its header wherever the panel is placed.

The shell owns the window and composes one Kit dock area. The area owns layout and panel containment. Panel records carry stable identity and view state across dock moves and restoration. Settings edits domain preferences through Kit fields while the playback entity and workspace survive navigation. The master meter samples the one active output. A separately presentable deck entity remains future work.

The integrated private Windows evidence is under `C:\dev\dekzer-mission-evidence\unified-shell\integration`. It includes rendered Listening, Library, Analysis and Settings surfaces, native divider tracking, and the playback, Files and artwork regression journeys.

The 2560 × 1600 Windows display ran at 144 DPI. Painted divider tracking and split restoration passed. Foreground pointer input on a disposable, silent player verified window dragging, double-click maximize and restore, top-edge resizing and left-edge Windows Snap. The original qualification limits above refer to the mission before integration.
