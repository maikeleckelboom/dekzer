# Roadmap

What changes, in what order, and what was decided against. Status labels
follow the [README](README.md#status-labels). Nothing here authorizes
implementation: each step is a focused mission with its own evidence and
review, and merge requires explicit authorization.

## Approach

The code is ahead of most proposals. The work is structural and mostly
mechanical: untangle dependencies, introduce strong types, draw two headless
boundaries, and make persistence conventional. No new patterns are needed.

- Where the implementation enforces a stronger contract than a proposal,
  keep the implementation.
- Move files in their own commits, separate from behavior, dependency or
  schema changes.
- Remove a superseded path in the same change that replaces it. Leave no
  second authority and no broad re-export to finish later.
- Reuse the existing tests and `tools/qualify_*` journeys named in
  [mechanisms](mechanisms.md). Add a test only for a contract that a change
  creates or that has a named gap.
- Sequence each step around open draft branches that touch the same files.

## Missions

### 1. Engineering foundations and preservation contracts

- At the chosen base, run the tests named in [mechanisms](mechanisms.md) and
  record the results with the revision. This is the preservation baseline.
- `[workspace.dependencies]` with each pin declared once, and a test that
  `Cargo.lock` has one Waveform Native revision.
- `[workspace.lints]`, warnings first. Exceptions as
  `#[expect(…, reason = "…")]`.
- Separate binaries: production entry, feature-gated qualification entry
  and the headless CLI, without changing qualification hooks.
- The architecture test with today's module graph, cycles included.

**Done when** the production executable builds without qualification code,
the baseline results are recorded, and the architecture test passes.

### 2. Structural refactoring and dependency cleanup

In two parts, because the first unblocks mission 3.

**2a. Cut engine dependencies on interface code.** An engine-local undo
direction; `SavedQueue` owned by the queue; `RowKey` computed in the table;
`Track` moved down; the profile directory passed as a value. Newtypes where
values are confused today: `TrackId`, playlist entry and queue occurrence
IDs, and seek units (`Command::Seek(f64)` is a fraction,
`Command::SeekTo(f64)` seconds).

Contain specialized dependencies with their owners, following the
[dependency convention](coding-conventions.md#third-party-dependencies):

- The Track interval reader (`PlaybackReader`) serves playback, waveform,
  cue points, the timeline and benchmarks through Kira's streaming
  `Decoder` trait and `kira::Frame`. Move its interval cursor into Media
  Core beside `AudioReader` and `StereoMix`, with inherent methods and a
  Media Core stereo frame. Opening by Track stays with the caller. The
  signal, spectrum, levels, stereo field, capture and diagnostics modules
  use the same frame. Only the audio engine's private Kira adapter sees
  `kira::Frame` and `Decoder`. The adapter converts each frame in a single
  pass into the block that Kira's `decode` returns, with no intermediate
  buffer and no allocation beyond what Kira's API requires today. Qualify the
  changed decoding path with the existing playback, waveform and cue point
  tests and journeys.
- The timeline writes `disc_sources` through a cache method instead of SQL.
- The cache's thumbnail API takes RGBA bytes and dimensions, so the library
  crate does not depend on `image`.

**2b. Regroup features.** One feature per commit, files moved without
behavior changes, toward the [target tree](codebase-structure.md#target-tree).
Analysis, waveform and the output signal are the most scattered today.
Tighten the architecture test after each removed cycle.

**Done when** `store/` and `audio/` import nothing from interface modules
(2a), and the declared feature graph has no cycles (2b).

### 3. Headless Library and Audio boundaries

After 2a. Move only; no schema or behavior change in the same mission.

- `crates/library`: store, schema, index, cache, worker and their tests,
  plus the SQLite mechanics of the browser's disk-backed result ranks
  (`ordered_result`, `browser/tree/descendants`), so SQLite stays private
  to the crate. Browser-specific presentation types stay in the browser.
- `crates/audio`: transport engine, output backend and callback, routing,
  clock, scrub and capture, with their tests. Keep the
  [command queue](mechanisms.md#transport-command-queue),
  [`PlaybackIdentity`](mechanisms.md#playbackidentity),
  [presentation clock](mechanisms.md#presentation-clock) and
  [renderer handoff](mechanisms.md#output-callback-and-renderer-handoff)
  exactly.

**Done when** both crates build and test without GPUI, the application
manifest no longer lists Kira or CPAL, and playback qualification passes
natively on silent output.

### 4. Clean persistence baselines and conventional migrations

As specified in [persistence](persistence.md#the-clean-baseline). The
analysis baseline can start after mission 1, because its crate exists. The
library baseline starts once `crates/library` exists.

1. The `schema_migrations` crate (runner and `inspect`), used by both
   stores, with refusal tests per store.
2. `0001_initial.sql` for `dekzer-analysis.sqlite3`, with the additive DDL
   folded in, a `DECODE_REVISION` in producers, and golden product tests.
3. `0001_initial.sql` for `dekzer-library.sqlite3`, with identities merged
   in and artwork under `Library/Artwork/`.
4. `verify_personal`, with mutation fixtures that prove it catches loss.
5. The historical converter, qualified on synthetic and fixture profiles.
6. Remove the runtime compatibility paths the baselines make unnecessary.

**Separate owner gate:** converting the owner's profile, and then
activating the result, each need explicit authorization. Neither blocks the
engineering work.

**Done when** fresh profiles are created through the chains, historical
stores are refused unchanged, the converter passes its engineering
qualification, and the application manifest no longer lists `rusqlite`.

### 5. Qualification and removal of superseded code

Every mission ends with its own relevant tests and native checks. This
mission closes the refactor:

- The integration gate from `AGENTS.md` at the final revision: the locked
  suite, formatting, warnings-denied Clippy, naming and American English
  checks, a production build and the relevant native journeys, compared
  with the mission 1 baseline.
- Remove what the refactor superseded: the Python conversion tool, the
  historical procedure in `docs/persistent-library.md` and any remaining
  compatibility code. Update the design specification and handoff where
  implementation status changed.
- After the owner's conversion, archive the converter with its revision,
  locked dependencies, fixtures, instructions and evidence in a
  reproducible bundle outside the checkout.

### Order

```
1 ─► 2a ─┬─► 3 library ─► 4 library baseline ─┐
         └─► 3 audio                          ├─► 4 converter ─► 5
1 ─────────► 4 analysis baseline ─────────────┘
```

2b runs after mission 3 where files overlap, and alongside it otherwise.

## Extension points

Seams to keep open. No work now.

| Seam | Kept open by |
| --- | --- |
| Multiple decks | Recyclable identities carry a generation; panels bind to playback through identities, not ownership |
| A musical time concept crate | Keeping beat-grid types out of interface code |
| Library interchange | Namespaced references in any export, mapped on import into another library and preserved on restore into the same one |
| Offline rendering | The renderer handoff stays separate from the device |
| Preserving unsupported workspace layouts | Preserving unreadable files today; the rest when workspace compatibility next changes |
| Headless consumers of the library | The `library` crate's facade |

## On demand

Adopt only when the trigger occurs or a measurement shows the need.

| Improvement | Trigger |
| --- | --- |
| A `no_std` `signal` crate for DSP kernels | Evidence that it catches what lints and review miss |
| Interface crate splits; development optimization levels | Measured rebuild cost after `crates/library` |
| A separate library model crate | A second compiled consumer |
| An allocation trap around the callback | A change to callback behavior |
| Restructuring renderer and driver | A specific unmet use case or measured limitation |
| A shared integration test binary | Measured link time of separate test binaries |
| Saturated-mailbox tests for `drain` | A change to shutdown |
| Retry on blocked renames | Observed failures from antivirus or indexers |
| A per-frame notification counter; panel release tests | A suspected feedback loop or leak |
| Automatic backups and rotation | In-app upgrades |
| Build provenance; network-share detection | Public distribution |

## Research outside the current scope

The December 2026 research also studied diagnostics infrastructure,
performance automation, production process isolation, installers and
automatic updates, interoperability frameworks, malformed-media hardening
and speculative engine abstractions. None is a requirement of this
refactor, and the structure above leaves room for each. Revisit them from
the external archive when the product needs them, verifying against the
source at that time.

## Rejected

| Proposal | Reason |
| --- | --- |
| Interface feature crates; about twenty crates | Forces a web of features into hub crates and registries |
| Shared `domain`, `common`, `core`, `types` or `runtime` crates; a universal worker | Types live with their invariant; workers keep distinct ordering and shutdown contracts |
| A global session coordinator | Becomes a god object; reactions live with their owners |
| A dropped task or closed channel proves a result is current | Cancellation is efficiency; correctness needs generation and key |
| A semantic key instead of a generation | Keys repeat: A, B, A |
| Optimistic edits with hand-written inverses | Trigger capture covers cascades; replay refuses conflicts |
| Discarding a panel's history when it closes | Undo and restoration may need it |
| A witness lifetime proves transaction identity | The check inside the committing transaction does |
| `no_std` or lints prove real-time safety | They prove less: not bounded work, panics or caller generics |
| Seeks and jogs as unconditional latest values | Loses ordering and seek scoping |
| Hashing during decoding replaces `VerifiedSource` | Decoders skip and seek; schemes differ |
| Acyclic imports prove no re-entry | Callbacks cross the graph at runtime |
| Resetting the workspace on a version mismatch | Silently loses settings |
| Disabling foreign keys for all migrations | Only declared rebuilds do |
| A `profile upgrade` command in the production CLI | The conversion is one-time and archived |
| Rebuilding the analysis store when its migration fails | It holds durable intent |
| Invalidating all analysis on any dependency change | Keys name output semantics, checked by golden tests |
| Deleting unknown files in the cache directory | Reclaim only recognized files |
| A time-based upgrade floor | The whole new-generation chain stays supported |
| Banning `Task::detach` | About 120 exceptions for listener loops that already exit correctly |
| One residency abstraction for waveform and artwork | Different owners and units |
| A generic `Load<T>` state | Domain enums carry what each state needs |
