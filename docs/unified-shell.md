# Unified shell

One instrument, one shell, many compositions. This document records the architecture and design decisions of the unified-shell mission, and its handoff state. The [design specification](design-foundations.md) remains the reference for individual surfaces.

## Vocabulary

| Concept | Meaning | Implementation |
| --- | --- | --- |
| Shell | The window's composition and its global functions: chrome corners, library search, application menu, Settings, the transport bar | `shell` module (`Shell` entity) |
| Workspace | The listener's arrangement of panels | GPUI Kit `DockArea`, the `workspace` module |
| Dock | An independently hideable region attached to the leading or trailing edge | `DockPlacement::Left` / `Right` |
| Center | The primary region between the docks. It cannot be hidden | `DockPlacement::Center` |
| Pane | A region hosting one or more panels: the dock's tab group | Kit `TabGroup`, addressed by `NodeId` |
| Panel | One instance of a panel type, with a stable `InstanceId` | `panels::Panel` |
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
- Panels that name themselves through their controls (the Music Browser's location) show those controls as their identity.
- A panel's controls fit the room its header gives them (`HeaderContext::available`), dropping their least important parts first. When fewer than 100 px remain beside the name, as in a narrow dock or under a corner cluster, the controls take a row of their own below the name, as they do below a tab strip. The name stays whole and no control slides under a corner.

## Docks

- Both docks and the center are regions of one `DockArea`. Moving a panel transfers its containment; its type's home only decides where a new instance opens.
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
| `transport` (transport bar height) | 64 | 72 | 80 |

Standard is the default and keeps the previously approved geometry.

## Transport bar

- One integrated, edge-anchored surface. Three zones with constrained width: the **deck** (artwork, title, artist and release), the **transport** (Shuffle, Previous, Play, Next, Repeat above the timeline with elapsed and total time), and the **master section** (volume and master output meter).
- The play button is neutral and monochrome. Its prominence comes from contrast, size and a circular form, not from a finish.
- The default timeline is a seek slider. The overview waveform is an optional representation of the same timeline, chosen from the timeline's context menu and saved as a preference. Both share position, duration, scope and press-hold-release seeking. Switching never touches playback. The slider does not request waveform evidence; the overview or an open Waveform panel does.
- Track and whole-program scope (Full CD, Full Recording) left the permanent text buttons. A scope switch beside the volume shows a disc glyph for a recording that belongs to a larger program, and is lit and labeled with the program's name while the timeline spans it, so the wider scope stays perceptible. The timeline's context menu and Alt+W switch too. In that scope the slider parts at each chapter and the times read the whole program.

## Preferences

| Kind | Owner | Persistence |
| --- | --- | --- |
| Application preferences: density, timeline representation, whole-CD scope, audio output, close to tray | Their domains, through `settings::Registry` | Profile sections owned by each domain |
| Workspace configuration: layout, docks, closed panels | `workspace` | `layout`, `workspace` |
| Panel and view preferences | Each panel instance | Inside its panel record |
| Playback session | `Player` | `queue`, `volume`, `full_cd` |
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

## Handoff

- Branch `code/unified-shell`, worktree `.claude/worktrees/unified-shell`, based on `main` `b4cfca0`.
- Baseline captures: `C:\dev\dekzer-mission-evidence\unified-shell\baseline-workspaces`, made with the `main` qualification build kept in `baseline-bin`.
- Done: vocabulary (`7dbf8c9`), density (`e3a485f`), integrated chrome and tab fitting (`5ee100b`), slider-first transport with evidence on demand (`a4cb1de`), Settings destination (`6ed3501`).
- Evidence: `after-chrome`, `after-transport`, `after-transport-waveform`, `transport-journey` (12/12) and `settings-journey` (24/24) under the evidence directory. Qualification binaries come from `--features qualification` in `C:\dev\dekzer\target-qualification`; `--qualify-silent` exits 2 without it.
- Next: whole-app refinement (artwork viewer header, narrow pane headers), then integration qualification, documentation and the owner review. Do not merge.
