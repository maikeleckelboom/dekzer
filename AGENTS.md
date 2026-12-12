# Dekzer engineering

Read the [engineering specification](docs/engineering/README.md) and [glossary](docs/glossary.md) for the domain you change. Use American English. Track names the logical playable entity. Give each concern one authoritative definition, writer and policy.

## Runtime contracts

- Keep the audio callback free of blocking, allocation, file access and unbounded traversal. Use bounded workers, generation checks and weak UI handles. Give cached results an invalidation and release path.
- Admit durable analysis only for registered Tracks and verified audio. Files may consume compatible retained evidence. Preserve original media and artwork.
- Keep personal associations stable during ordinary use. Until public distribution and an explicit compatibility commitment, consolidate each store’s schema in its own `0001_initial.sql`. Retain the numbered runner and generation and digest checks. Refuse incompatible stores unchanged. Freeze baselines and add immutable migrations once the public commitment begins. [Persistence](docs/engineering/persistence.md)
- Use the existing Rust naming and dependency conventions. Modules and Python tools use snake_case, types use UpperCamelCase and packages use kebab-case. Declare dependencies once in the workspace.
- Preserve panel identities, independent browser state, preferred dimensions, recursive minima, keyboard access and gesture undo. Follow the [design foundations](docs/design-foundations.md). Use shared Kit controls, tokens and Materials. Check event routing against the locked source. [GPUI Kit design guide](https://github.com/longbridge/gpui-kit/blob/24bbe05a8345e463355792e6d070f2269aec2e7a/website/docs/design-guides.md) · [GPUI Kit coding guide](https://github.com/longbridge/gpui-kit/blob/24bbe05a8345e463355792e6d070f2269aec2e7a/website/docs/coding-guides.md)

## Native visual qualification

Every agent must visually qualify every frontend change in the running native GPUI player before calling it complete. Compilation, passing tests and correct geometry alone cannot establish visual quality.

1. **Before editing**, launch the current build on a [private, hidden Windows desktop](tools/private_desktop.py) with silent audio and an isolated profile. Keep screenshots and recordings off the user's active desktop. Run offline with local fixtures when possible. Capture baseline screenshots of the affected view or the surrounding layout for a new surface.
2. **Run the changed build** with the same content. Exercise relevant window sizes, display DPI, app zoom and interaction states. Test physical DPI configurations when available and label emulated scales separately. Capture and visually compare matching screenshots. Inspect spacing, alignment, typography, contrast, optical balance and neighboring components. Refine and repeat until the intended result holds.
3. **For animation**, also watch the interaction at runtime or review a short recording. Check for flicker, stalls and abrupt transitions. Still images alone cannot qualify motion.
4. **For review**, provide labeled before-and-after pairs with the conditions and visible differences. Keep captures outside the repository. Retain only the evidence needed for review or unresolved failures.

If any required check is blocked, report the limitation and what remains unverified. Leave the change incomplete.

## Qualification and integration

- Follow the [mission storage guidelines](docs/engineering/README.md#mission-storage). At closeout, check free space and retire only disposable outputs owned by this mission. Protect concurrent sessions, active builds and staged executables. Record any exceptions and when to revisit them.
- Keep development branches linear. Fetch and rebase or replay feature commits onto the latest integrated main. Use an expected-tip lease when updating a published branch after an authorized rewrite. Squash at integration and preserve previously integrated history.
- Use one agent by default. Choose a focused outcome, review the actual diff and start with the narrowest regression check. Exercise changed interactions in the native Windows player on a private desktop with silent audio and an isolated profile. Keep the smallest useful failure reproducer through resolution and distinguish logical scaling from a physical display.
- At review, qualify the exact revision with locked workspace tests, all-target/all-feature warnings-denied Clippy, formatting, naming, American English, architecture and relevant native journeys. Build production and qualification executables separately. Record the workload, results, limitations and optimized executable path. For multi-session work keep one short handoff outside the checkout. [Windows development](docs/development-builds.md)
- Keep Waveform Native private. Pin the engine and its Windows presentation patch to the same revision. The engine’s pushed revision must pass its local Merge gate. Keep its hosted Actions disabled. [Engine integration](docs/waveform-native.md)
- Keep GitHub spending at zero. Promote owner-reviewed Dekzer revisions through the trusted same-repository `integrate/` workflow and its protected read-only engine credential. Check every job. A compilation, Clippy, test or qualification failure blocks integration. If billing blocks a job before execution, record the run and diagnostic in the PR and run the equivalent local checks on the exact revision. Report hosted and local results separately.
- Independent review and explicit owner authorization precede squash-only integration and release. Reset a permanent development profile only during authorized installation. Verify the integrated tree, build and installation. Reserve tags for releases. Complete [branch and worktree closeout](docs/engineering/README.md#branch-and-worktree-closeout) after every mission.
