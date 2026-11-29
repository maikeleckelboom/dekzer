# Interface refinement handoff

Work continues on `feat/interface-refinement` in `C:\dev\disqro\.local\interface-refinement`, branched from `main` at `01d609d`. Integration waits for owner review. The objective is one coherent visual language across the shell, tabs, sidebar, browser toolbar, menus, player and track table, while keeping the flexible workspace intact. [Design specification](design-foundations.md)

## Decisions

These supersede earlier guidance in the specification and the previous handoff.

- **Shell.** The title bar has three zones: the Library sidebar button, centered Library search, and the master output meter, queue sidebar button and application menu before the window controls. The queue button moved from the player to mirror the Library sidebar button.
- **Master output meter.** Two rows of 16 segments in the title bar, reading the existing tap after Disqro's volume and mute and before the output clamp. The detailed levels in the player became optional (**Detailed Output Levels**, off by default). The profile key changed from `show_levels` to `detailed_levels`, so every profile starts without the duplicate.
- **Tabs.** No accent rule. Tabs and sheets are flat, square, full-height blocks; the selected one takes its panel's surface and continues into it, and hover lifts a whole unselected block halfway toward it. An earlier flared silhouette with a rim and an inset hover was rejected in review. Groups of sidebar panels present equal-width navigation sheets. Any group holding a content panel presents workspace tabs. Scope choices are text only (`panels::header::scope_choice`), shared by the player and Listening History and Statistics.
- **Sidebar.** Collections and playlists have no icons. Headings are quieter labels with their add button revealed on hover or focus.
- **Browser toolbar.** Back and Forward buttons are gone; mouse buttons, shortcuts and the panel menu's Go submenu reach history. The browser minimum fell from 364 to 294 logical pixels with the location's 132 px reserve unchanged.
- **Menus.** Kit's rem is 16 px so menus use the 14 px body size. Menu items are text-led without icons. Split, Stack Vertically and Group as Tabs left the tab menu; `Ctrl+\` and `Ctrl+Shift+\` split the focused panel. The panel menu no longer repeats tab commands. Open left navigation row menus, since clicking or Enter opens.
- **Player.** Recording, Favorite and actions on the left, one transport group centered, volume on the right, full-width timeline below. Native comparison chose the timeline below the controls. Track and Full CD sit at the end of the lane and appear only for CD recordings. **Compact Waveform** (right-click the player) centers a timeline of at most 760 px under the transport. The layout is saved as `wave_layout`.
- **Tables.** Favorite prints no heading and drops from a 66 px to a 36 px minimum. New Tree layouts start with Title, Tracks and Time. Saved layouts keep their columns.

## Evidence

Native captures at 150 % on a private desktop with the seeded fixture and silent output: [before](evidence/interface-refinement/before-listening.webp) and [after](evidence/interface-refinement/after-listening.webp) Listening, [Library](evidence/interface-refinement/after-library.webp), [Analysis](evidence/interface-refinement/after-analysis.webp), [compact waveform](evidence/interface-refinement/after-compact-waveform.webp), [application menu](evidence/interface-refinement/menu-application.webp), [Go submenu](evidence/interface-refinement/menu-panel-go.webp), [tab menu](evidence/interface-refinement/menu-tab.webp) and [sheets and tabs](evidence/interface-refinement/slice-sheets-and-tabs.webp). `tools/capture_design_slices.py` repeats the slices, menus, hover states and both player layouts.

Checks on the development qualification build: `cargo test --locked --features qualification` passed 256 with 18 ignored. Formatting, all-target all-feature warnings-denied Clippy and source naming passed. `typos` was not available locally. The panel constraints journey passed at 144 DPI with the new 294 px browser minimum, including mouse Back and Forward, the ancestor menu, view, filter, panel menu, a small window, restart and restored topology.

## Open items

- The divider-tracking and dock journeys were not rerun. `qualify_divider_tracking.py` and `qualify_music_browser.py` now use the mouse history buttons and the breadcrumb as their anchor.
- A track title's hover tooltip can remain above a context menu opened on the same row. The tooltip predates this work and its layering belongs to Kit.
- Tree still shows column headings, and Releases is still a table. Both belong to the browsing refinements in the specification.
- Physical 96 and 120 DPI displays remain unverified.

**Next action.** Review the branch and the native executable before authorizing integration.
