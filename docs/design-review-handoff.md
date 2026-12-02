# Interface refinement handoff

This review covers the interface refinements across the shell, tabs, sidebar, browser toolbar, menus, player and track table. The objective was a consistent visual language while keeping the flexible workspace intact. [Design specification](design-foundations.md)

## Decisions

Use the design specification for the current interface. This handoff records the decisions from the shell review and links to later refinements where they changed the interface.

- **Shell.** The title bar has three zones: the Library sidebar button, centered Library search, and the master output meter, queue sidebar button and application menu before the window controls. The queue button moved from the player to mirror the Library sidebar button.
- **Master output meter.** Two rows of 16 segments in the title bar, reading the rendered program after gain, clamp and endpoint channel mapping. It is the only level display. The player's detailed levels were removed with their setting; saved `show_levels` and `detailed_levels` keys are ignored on load and dropped on the next save.
- **Tabs.** No accent rule. Tabs and sheets are flat, square, full-height blocks; the selected one takes its panel's surface and continues into it, and hover lifts a whole unselected block halfway toward it. An earlier flared silhouette with a rim and an inset hover was rejected in review. Workspace tabs are text only for every panel type: the label names the panel, so the static icon and its gutter were removed, and a tab needs 22 px less. The close button appears only under the pointer, including on the selected tab. The browser that Library and Locations open into, once marked by an accent icon, keeps a full-strength label. Groups of sidebar panels present equal-width navigation sheets. Any group holding a content panel presents workspace tabs. Scope choices are text only (`panels::header::scope_choice`), shared by the player and Listening History and Statistics.
- **Sidebar.** The leading column starts 14 px in and text begins at 52 px. Destinations use glyphs in 32 px rows. Playlists and collections use 28 px identities in 40 px rows. Appearance can use release covers, a symbol or a listener-supplied image. Headings are 12 px semibold, 18 px clear of the section above. Rows run full width and square; the selected one takes the browser's canvas, as a selected tab takes its panel's, and hover lifts halfway. Locations folders use the same selection. The first review's icon removal and inset rounded selection were discarded.
- **Browser toolbar.** Back and Forward buttons are gone; mouse buttons, shortcuts and the panel menu's Go submenu reach history. The browser minimum fell from 364 to 294 logical pixels with the location's 132 px reserve unchanged.
- **Menus.** Kit's rem is 16 px so menus use the 14 px body size. Menu items are text-led without icons. Split, Stack Vertically and Group as Tabs left the tab menu; `Ctrl+\` and `Ctrl+Shift+\` split the focused panel. The panel menu no longer repeats tab commands. Open left navigation row menus, since clicking or Enter opens.
- **Player.** One black surface, the waveform renderer's clear color, holding the controls row and an edge-to-edge waveform beneath it. Recording on the left; the transport centered and framed by elapsed time and length; Track and Full CD (CD recordings only) and volume on the right. A raised grey bar above a full-bleed black lane was compared natively and discarded: it read as two strips. **Compact Waveform** and **Detailed Output Levels** were removed as player settings. The waveform lane has its own overview, follow and cue-point commands. Docked panels keep their own orientation. [Player and waveform contract](design-foundations.md#workspace-and-player-direction)
- **Tables.** Favorite prints no heading and drops from a 66 px to a 36 px minimum. New Tree layouts start with Title, Tracks and Time. Saved layouts keep their columns.

## Accepted frontend work

The design specification tracks acceptance, implementation status, verify/refine items and deferred work. Use the linked contracts for analysis, Cue Points and artwork. [Implementation status](design-foundations.md#accepted-frontend-work-awaiting-implementation) · [Analysis observation](analysis-observation-frontend.md) · [Cue Points and release artwork](marker-artwork-frontend.md)

**Analysis integration refinement.** `Observer::replace` currently waits for an existing refresh timer. When wiring the frontend, refresh promptly on explicit selection or page changes and retain the slower cadence for periodic refreshes.

## Music Browser corrections

- **Artist snap-back.** The upgraded Hardcore workspace reproduced the failure with the individual Music Browser layout taking precedence over the global template. Releasing the divider previously made Artist eligible to shrink against existing overflow. The released widths now carry their accepted overflow into subsequent projections and workspace restores.
- **Release position.** A separate Waveform resize reproduced a stale width when mouse-up arrived at a different position from the last move. The table header owns the gesture through release, including when a grip scrolls out of view, and applies the mouse-up position before saving.
- **Playlist previews.** The working preview stayed painted through an Artist resize. PR #77 kept ready previews for nearby rows and was integrated through the trusted Windows checks. The persistent delivery change replaces that neighborhood with a shared profile cache and reads committed previews against the catalog’s known audio and exact interval. Sorting, layout changes, navigation and new browser instances can reuse the same evidence. Indexed tracks rehydrate from the analysis store after restart. [Waveform preview delivery](waveform-preview-delivery.md)

At 150% scaling, the copied Hardcore layout showed 7 pending cells on scroll return before PR #77 and 16 of 16 ready with its correction. The saved-layout regression also uses a current-schema fixture, so the resize correction applies regardless of upgrade history. The `--playlist-return-only` option in `tools/qualify_waveform_library.py` exercises the focused resize, scroll, navigation and restart sequence.

## Evidence

Native captures at 150 % on a private desktop with the seeded fixture and silent output: [before](evidence/interface-refinement/before-listening.webp) and [after](evidence/interface-refinement/after-listening.webp) Listening, [Library](evidence/interface-refinement/after-library.webp), [Analysis](evidence/interface-refinement/after-analysis.webp), [player](evidence/interface-refinement/slice-player.webp), [sidebar](evidence/interface-refinement/slice-sidebar.webp), [sheets](evidence/interface-refinement/slice-sheets-and-tabs.webp), [application menu](evidence/interface-refinement/menu-application.webp), [Go submenu](evidence/interface-refinement/menu-panel-go.webp) and [tab menu](evidence/interface-refinement/menu-tab.webp). `tools/capture_design_slices.py` repeats the slices, menus and hover states; its run opened every menu and playback continued. A selected Locations folder was checked natively and not kept as evidence because it shows a personal path.

Checks after the player and sidebar correction, on the qualification build: `cargo test --locked --features qualification` passed 261 with 23 ignored, including a test that retired player keys load and are not saved again. Formatting and all-target all-feature warnings-denied Clippy passed. These checks describe the original shell review. [Reviewed change](https://github.com/maikeleckelboom/dekzer/pull/50)

## Open items

- The divider-tracking and dock journeys were not rerun. `qualify_divider_tracking.py` and `qualify_music_browser.py` now use the mouse history buttons and the breadcrumb as their anchor.
- A track title's hover tooltip can remain above a context menu opened on the same row. The tooltip predates this work and its layering belongs to Kit.
- Tree headings and the Releases table were addressed by the [musical hierarchy](musical-hierarchy.md) work.
- Physical 96 and 120 DPI displays remain unverified.
