# Interface refinement handoff

Work continues on `feat/interface-refinement` in `C:\dev\disqro\.local\interface-refinement`, branched from `main` at `01d609d`, with `main` merged in at `c36802f` so it builds in main's Cargo workspace. Integration waits for owner review. The objective is one coherent visual language across the shell, tabs, sidebar, browser toolbar, menus, player and track table, while keeping the flexible workspace intact. [Design specification](design-foundations.md)

## Decisions

These supersede earlier guidance in the specification and the previous handoff.

- **Shell.** The title bar has three zones: the Library sidebar button, centered Library search, and the master output meter, queue sidebar button and application menu before the window controls. The queue button moved from the player to mirror the Library sidebar button.
- **Master output meter.** Two rows of 16 segments in the title bar, reading the existing tap after Disqro's volume and mute and before the output clamp. It is the only level display. The player's detailed levels were removed with their setting; saved `show_levels` and `detailed_levels` keys are ignored on load and dropped on the next save.
- **Tabs.** No accent rule. Tabs and sheets are flat, square, full-height blocks; the selected one takes its panel's surface and continues into it, and hover lifts a whole unselected block halfway toward it. An earlier flared silhouette with a rim and an inset hover was rejected in review. Workspace tabs are text only for every panel type: the label names the panel, so the static icon and its gutter were removed, and a tab needs 22 px less. The close button appears only under the pointer, including on the selected tab. The browser that Library and Locations open into, once marked by an accent icon, keeps a full-strength label. Groups of sidebar panels present equal-width navigation sheets. Any group holding a content panel presents workspace tabs. Scope choices are text only (`panels::header::scope_choice`), shared by the player and Listening History and Statistics.
- **Sidebar.** Redesigned as one column on one 14 px text edge shared with the sheet labels: no indent and no empty icon gutter. Every row has a meaningful icon again (folder or unreachable folder for collections, music list for playlists). Rows are 32 px without gaps; headings are 12 px semibold, 18 px clear of the section above. Rows run full width and square; the selected one takes the browser's canvas, as a selected tab takes its panel's, and hover lifts halfway. Locations folders use the same selection. The first review's icon removal and inset rounded selection were discarded.
- **Browser toolbar.** Back and Forward buttons are gone; mouse buttons, shortcuts and the panel menu's Go submenu reach history. The browser minimum fell from 364 to 294 logical pixels with the location's 132 px reserve unchanged.
- **Menus.** Kit's rem is 16 px so menus use the 14 px body size. Menu items are text-led without icons. Split, Stack Vertically and Group as Tabs left the tab menu; `Ctrl+\` and `Ctrl+Shift+\` split the focused panel. The panel menu no longer repeats tab commands. Open left navigation row menus, since clicking or Enter opens.
- **Player.** One black surface, the waveform renderer's clear color, holding the controls row and an edge-to-edge waveform beneath it. Recording on the left; the transport centered and framed by elapsed time and length; Track and Full CD (CD recordings only) and volume on the right. A raised grey bar above a full-bleed black lane was compared natively and discarded: it read as two strips. **Compact Waveform**, **Detailed Output Levels** and the player context menu were removed; a saved `wave_layout` is ignored.
- **Tables.** Favorite prints no heading and drops from a 66 px to a 36 px minimum. New Tree layouts start with Title, Tracks and Time. Saved layouts keep their columns.

## Evidence

Native captures at 150 % on a private desktop with the seeded fixture and silent output: [before](evidence/interface-refinement/before-listening.webp) and [after](evidence/interface-refinement/after-listening.webp) Listening, [Library](evidence/interface-refinement/after-library.webp), [Analysis](evidence/interface-refinement/after-analysis.webp), [player](evidence/interface-refinement/slice-player.webp), [sidebar](evidence/interface-refinement/slice-sidebar.webp), [sheets](evidence/interface-refinement/slice-sheets-and-tabs.webp), [application menu](evidence/interface-refinement/menu-application.webp), [Go submenu](evidence/interface-refinement/menu-panel-go.webp) and [tab menu](evidence/interface-refinement/menu-tab.webp). `tools/capture_design_slices.py` repeats the slices, menus and hover states; its run opened every menu and playback continued. A selected Locations folder was checked natively and not kept as evidence because it shows a personal path.

Checks after the player and sidebar correction, on the qualification build: `cargo test --locked --features qualification` passed 261 with 23 ignored, including a test that retired player keys load and are not saved again. Formatting and all-target all-feature warnings-denied Clippy passed. A production build is at `target\release\disqro-player-sidebar.exe` in this worktree.

## Open items

- The divider-tracking and dock journeys were not rerun. `qualify_divider_tracking.py` and `qualify_music_browser.py` now use the mouse history buttons and the breadcrumb as their anchor.
- A track title's hover tooltip can remain above a context menu opened on the same row. The tooltip predates this work and its layering belongs to Kit.
- Tree still shows column headings, and Releases is still a table. Both belong to the browsing refinements in the specification.
- Physical 96 and 120 DPI displays remain unverified.

**Next action.** Owner evaluates `disqro-player-sidebar.exe`. Integration waits for authorization.
