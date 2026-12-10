# Roadmap

The order of the architectural refactor, the seams it leaves open, and what
was decided against. Delivery checklists, evidence and handoffs live in the
[Architectural Refactor milestone](https://github.com/maikeleckelboom/dekzer/milestone/1);
this document keeps only the decisions. Status labels follow the
[README](README.md#status-labels). Merge requires explicit authorization.

## Approach

The work is structural and mostly mechanical: untangle dependencies,
introduce strong types, draw two headless boundaries and make persistence
conventional. No new patterns are needed.

- Where the implementation enforces a stronger contract than a proposal,
  keep the implementation and correct the document.
- Move files in their own commits, separate from behavior, dependency or
  schema changes.
- Remove a superseded path in the change that replaces it. Leave no second
  authority and no broad re-export to finish later.
- Reuse the tests and `tools/qualify_*` journeys named in
  [mechanisms](mechanisms.md). Add a test only for a contract a change
  creates or a named gap.

## Missions

| Mission | Outcome | Done when |
| --- | --- | --- |
| 1. Engineering foundations | Preservation baseline, current toolchain, workspace pins and lints, separate executables, architecture check, test conventions, development-loop baseline | The production executable builds without qualification code; baselines are recorded; the architecture check passes |
| 2a. Engine dependency cuts | `store/` and `audio/` import no interface module; `TrackId`, entry and occurrence identities, typed seeks; the Track interval reader in Media Core; SQL and image decoding with their owners | No engine module imports an interface module |
| 2b. Feature regrouping | Features moved toward the [target tree](codebase-structure.md#target-tree), one per commit | The declared feature graph is acyclic |
| 3. Headless engines | `crates/library` and `crates/audio`, moved with their tests; SQLite, Kira and CPAL private to them | Both build and test without GPUI; the application manifest lists none of them |
| 4. Persistence | Database review against measured workloads; `schema_migrations`; clean `0001_initial.sql` per store; `verify_personal` ([persistence](persistence.md#the-clean-baseline)) | Fresh profiles come from the chains; historical stores are refused unchanged; the application manifest no longer lists `rusqlite` |
| 5. Qualification | The integration gate at the final revision, compared with mission 1; superseded code and documents removed | All engineering acceptance criteria hold |

The owner chose a fresh profile over converting the historical one (issue
#124), so the converter that mission 4 built is archived outside the
checkout ([persistence](persistence.md#historical-profiles)).

```
1 ─► 2a ─┬─► 3 library ─► 4 library baseline ─┐
         └─► 3 audio                          ├─► 5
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

Diagnostics infrastructure, performance automation, process isolation,
installers, automatic updates, interoperability frameworks and
malformed-media hardening were studied in December 2026 and are outside this
refactor. Revisit them from the external research archive when the product
needs them, verifying against the source at that time.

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
| A `profile upgrade` command in the production CLI | Historical profiles are not converted; new-generation stores upgrade through the runner |
| Rebuilding the analysis store when its migration fails | It holds durable intent |
| Invalidating all analysis on any dependency change | Keys name output semantics, checked by golden tests |
| Deleting unknown files in the cache directory | Reclaim only recognized files |
| A time-based upgrade floor | The whole new-generation chain stays supported |
| Banning `Task::detach` | About 120 exceptions for listener loops that already exit correctly |
| One residency abstraction for waveform and artwork | Different owners and units |
| A generic `Load<T>` state | Domain enums carry what each state needs |
| A custom test framework or mandatory Nextest | `cargo test` with selectable layers suffices; see [tests](coding-conventions.md#tests) |
