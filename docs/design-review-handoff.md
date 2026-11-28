# Interface foundations handoff

Work continues on `feat/design-foundations` in `C:\dev\disqro\.local\design-foundations`. Integration remains on hold for owner review. The direct-manipulation mission follows the panel minimum and browser navigation work.

## Workspace interaction

Drag a tab to reorder it, join another group, or split at a panel edge. Split Right and Split Down are available in the tab menu. The only separate Customize Layout controls were those commands and Done, so the mode and its restricted drag implementation have been removed. Kit owns the dock payload and drop targets throughout. The insertion marker and edge preview appear during a drag. [Design specification](design-foundations.md#workspace-chrome)

## Divider correction

The original resizer combined sizes from the last update with slot origins from the last paint. A hidden slot retained its old bounds and the overflow correction subtracted its width from the moving panel. At 144 DPI, moving the pointer 82 device pixels right moved the divider 170 left. GPUI consumed the first movement that crossed its drag-and-drop threshold. The resize handler then placed the seam at the pointer, losing the original grip offset. After a sequence of drags and reversals, one sibling finished 255 device pixels from its starting position in the virtualized 96-DPI run.

The divider now captures the visible slot extents, their limits and the pointer’s contact offset at press. Each move transfers space from that snapshot, nearest eligible sibling first. A change to the enclosing split’s extent reanchors the press. Scrolling uses the current group origin. The dock fits preferred shares directly in flex layout, and a newly created layout gives unallocated space to its unsized slots. The saved file retains the weights of hidden and minimum-constrained siblings. [Patch provenance](../vendor/README.md)

## Qualification

The private Windows journeys use a 26-track fixture, native mouse messages and physically silent output. They cover both axes at nested splits, slow motion, bursts, repeated reversals, off-center grips, minimums, a window resize during a press, a scrolled dock, sidebar toggles, and closing and reopening a constrained workspace. The dock journey checks cross-group tabbing and Undo, dragging a new Queue split, playback and a nondefault Waveform setting. The constraint journey also restores two independent Music Browser settings. [Measurements](evidence/direct-workspace/results.json) · [Queue split during playback](evidence/direct-workspace/direct-split.png)

All 40 sampled seam positions matched the expected position on the physical 144-DPI display. The maximum error in 40 samples at virtualized 96 DPI was one device pixel. Both runs returned every measured sibling to its starting position and restored the exact saved weights after restarting. The default sidebars measured 232 and 300 logical pixels. In a separate 144-DPI stream with the cached dock active, all 55 posted positions reached GPUI prepaint in sequence. The median input interval was 12.3 ms. Input to matching prepaint took 5.1 ms median and 12.1 ms maximum. Six raw image samples independently matched the expected seam during a held drag.

The optimized player used 259.2 MiB private memory at the end of the 144-DPI journey and 204.5 MiB at virtualized 96 DPI. Playback remained active with zero recorded device and decoder errors across 3,632 and 3,326 callbacks respectively. The transport poll observed one repeated position in each run. Display scanout latency, physical 96/120-DPI monitors and sample-level audio continuity remain unmeasured.

The locked app suite passed 260 tests with 18 ignored. All 57 dock-area tests and 23 resizer tests passed in the standalone vendored package. That package uses its own lockfile. An initial dock test exposed a 200-pixel sidebar shrinking to 181 beside an unsized slot. After the initial allocation correction, the exact test and both affected selections passed. Formatting, all-target all-feature warnings-denied Clippy, source naming and American English passed. The production and qualification release executables were built separately with the app lockfile.

To repeat the divider measurements, run the [native pointer probe](../tools/qualify_divider_tracking.py) with the qualification executable, fixture executable and a fresh output directory. Use the default scale for the attached display and `--scale 100` for the 96-DPI compatibility run.

Raw profiles, images, frame stages, pointer input and build logs are under `C:\dev\disqro\.local\direct-workspace`. The earlier [panel constraints](evidence/panel-constraints/results.json), [toolbar resize](evidence/panel-constraints/browser-resize.json) and [design review](design-foundations-review.md) remain available.

**Next action.** Review the delivered feature branch before authorizing integration.
