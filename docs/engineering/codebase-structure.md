# Codebase structure

How Dekzer's crates and modules are organized, which way dependencies
point, and how that is enforced. The order of the work is in the
[roadmap](roadmap.md).

## Current state

- One application crate whose top-level modules are the feature groups of
  the [target tree](#target-tree), next to the engine crates `media-core`, `analysis-core`, `artwork-image`,
  `release-structure`, `library-core` and `audio-core`, and the
  `diagnostics` concept crate.
- The application is a library with three executables: the player
  (`src/main.rs`), the qualification player (`src/bin/qualification.rs`,
  only with the `qualification` feature) and the headless command line
  (`src/bin/cli.rs`). The production build contains no qualification
  dispatch.
- Every dependency is declared once in `[workspace.dependencies]`, and
  every crate uses `[workspace.lints]`.
- The library and the audio engine are crates without GPUI, so their
  boundaries are enforced by Cargo.
  [`tools/architecture.toml`](../../tools/architecture.toml) records the
  application's feature graph, which is acyclic. From the bottom:
  `editing` and `platform`; `ui`; `catalog`; `artwork`, `markers`,
  `waveform` and `instruments`; `analysis`; `playback`; `browse`;
  `workspace`; `app`.
- Panels are workspace surfaces built from the workspace's shared
  handles, so they stay in `workspace/panels` and the features own the
  models and views those panels compose.
- Specialized dependencies stay with their owners: Symphonia in Media
  Core, Kira and CPAL in `audio-core`, SQLite in `library-core` and
  `analysis-core`. The application manifest lists none of them. Its tests
  read profile databases through `library_core::testing`.

## Crates: one per constraint regime

**Accepted.** A crate boundary is earned only by a constraint that differs
from its neighbors: no GPUI, real-time execution, storage integrity, or a
separate release cadence. Features are modules, not crates.

Interface feature crates were considered and **rejected**. A track row
shows playback, analysis, artwork and ratings at once. Crate boundaries
would force that coupling into hub crates, inverted traits and registries
with downcasting.

### Target tree

```
dekzer/
├─ Cargo.toml                package `dekzer` at the root; [workspace.dependencies],
│                            [workspace.lints], [patch]
├─ src/                      one cohesive GPUI application
│  ├─ lib.rs                 the application; main.rs is the player entry
│  ├─ bin/                   qualification entry (feature-gated) and headless CLI
│  ├─ app/                   composition root: construction order, keymap, window;
│  │                         headless commands and qualification dispatch
│  ├─ workspace/             dock, panel kinds, instances and panels, saved
│  │                         workspace file, recovery, search, Settings, shutdown
│  ├─ catalog/               the application's model of the library: collections,
│  │                         discs and releases, playlists, locations and pages
│  ├─ playback/              transport model, player bar, queue, playback indicator
│  ├─ analysis/              analysis host, requests, observation, controls, commands
│  ├─ browse/                Music Browser and its router, tree, track table,
│  │                         location bar, collections, places, folders, playlists
│  ├─ waveform/              detail evidence, overview surfaces, frame motion
│  ├─ markers/               cue presentation: placed overlay, cue layer, locator
│  ├─ artwork/               covers, gallery, viewer, identity editor, delivery
│  ├─ instruments/           spectrum, stereo field, meters
│  ├─ editing/               the shared undo history
│  ├─ ui/                    domain-free primitives: appearance and materials,
│  │                         disclosure, activity, headers, navigation rows,
│  │                         pointer capture, the settings registry
│  └─ platform/              Windows integration and where the profile lives
├─ crates/
│  ├─ media_core/            Exists
│  ├─ release_structure/     Exists: release and disc structure; CUE sheets are
│  │                         read by the library, which builds Tracks from them
│  ├─ analysis/              Exists: requests, executor, engines, products;
│  │                         schema and migrations/
│  ├─ artwork_image/         Exists
│  ├─ library/               Exists: Tracks, folder reading, store, index, cache,
│  │                         worker, CUE programs, listening history, identities,
│  │                         schema and migrations/
│  ├─ schema_migrations/     Exists: the migration runner shared by both stores
│  └─ audio/                 Exists: transport engine and the queue it plays, output
│                            backend and callback, routing, clock, scrub, capture,
│                            signal levels, verified source readers
└─ vendor/  assets/  docs/  tools/
```

| Crate | Status | Why it is a crate |
| --- | --- | --- |
| `media_core`, `release_structure`, `analysis`, `artwork_image` | Exists | No GPUI; used headlessly |
| `library` (`library-core`) | Exists | Storage integrity and schema ownership; tests that should not link GPUI. SQLite is private to it. |
| `audio` (`audio-core`) | Exists | The engine thread and the output callback; no GPUI. Kira and CPAL are private to it. The engine owns the queue it plays, so the queue and its edits live here too. |
| `schema_migrations` | Exists | The shared SQLite migration mechanism only (see [persistence](persistence.md#schema-evolution)) |
| `signal` (`no_std` DSP kernels) | On demand | Only if a measurement shows the restriction catches what lints and review do not |

Waveform Native is already a model boundary: a separate repository at a
pinned revision that never depends on Dekzer.

Do not create a shared `domain`, `common`, `core`, `types` or `runtime`
crate. A type lives with the crate that defines its invariant: frames and
time with `media_core`, `TrackId` with `library`, physical pixels with
`ui`. A concept crate named for one concept, such as `musical_time` once the
audio engine needs beat grids, is an **extension point**.

## Modules

Top-level modules are product features. Inside a feature, three tiers are a
useful guide, not a mandatory layout:

| Tier | Contains | May depend on |
| --- | --- | --- |
| `model` | Entities, domain logic, requests, edits, events | Other models (acyclic), engine crates, shared capabilities |
| `view` | Reusable rendering of the feature's domain | Models, other views, `ui` |
| `surface` | What the workspace places: panels, bars, pages | Models, views, `ui`; never another surface |

A small feature stays one file until something else needs its model or
view (see [feature anatomy](coding-conventions.md#feature-anatomy)). Only
`workspace` and `app` name surfaces; surfaces reach each other through
actions. The panels themselves live in `workspace/panels`: each is built
from the handles the workspace holds, so placing it with its feature would
make every feature depend on the workspace.

`editing` is a shared capability rather than a feature: models record
their edits in it, and it knows none of them.

### Navigation

An address is plain data owned by what it addresses: a library location by
`catalog`, a folder by `browse`. A surface dispatches an action carrying
the address (`Reveal(Location)`), and the router in `browse` chooses the
Music Browser that shows it; `workspace` places a new browser when the
router asks for one. No feature depends on another feature's
panel. The action type lives with the address it carries.

### Reactions between models

There is no central coordinator. A reaction lives with the model whose
state it changes: listening history subscribes to playback; analysis
subscribes to playback to prioritize the playing track. A reaction changes
only its own state and never calls an upstream command.

An acyclic model graph keeps dependencies legible but does not by itself
prevent re-entry or feedback: callbacks and weak handles cross it at
runtime. GPUI refuses a nested update of an entity that is already being
updated, reactions reconcile with current state, and tests exercise paths
where models react to each other. A workflow that genuinely spans owners
is an explicit command on the owner that starts it.

`app` builds models in dependency order and passes each its handles. That
set of handles is used only by `app` and `workspace` to construct panels,
never passed into model code.

### Closed sets are enums

Panel kinds, destinations and settings are known at compile time, so they
are enums with exhaustive matching, not trait objects found by
downcasting. A test can then iterate every kind. `PanelKind` maps each kind
to its specification, and `Content` holds each instance's concrete content;
the workspace matches on them. Only GPUI Kit's dock, which stores panels as
dynamic views, recovers a `Panel` by downcasting, in one adapter in the
shell's skin.

## Visibility

- A feature's interface is its crate-visible submodules: each is a
  coherent unit another feature uses, such as `playback::player` or
  `artwork::identity`. A submodule no other module outside its parent uses
  is private. Root re-exports are not added just to hide a coherent module
  behind a second name.
- A facade re-exports only items from inside its own module, never another
  feature's or another crate's types. No glob imports across features.
- The declared feature graph bounds which features may reach each other;
  visibility bounds which of a feature's modules they may reach.

## Enforcement

| Guarantee | Mechanism | Status |
| --- | --- | --- |
| Engine crates do not depend on GPUI | Cargo dependencies | Exists for the engine crates |
| A specialized dependency stays with its owner | The application manifest does not list it | Exists for Symphonia, Kira, CPAL and SQLite |
| Only a feature's interface modules are reachable | Private submodules; a submodule is crate-visible only when a module outside its parent uses it | Exists; narrowed by compiling with every submodule private and restoring only those the compiler requires |
| No new edges between features; the feature graph is acyclic | [`tools/check_architecture.py`](../../tools/check_architecture.py) against [`tools/architecture.toml`](../../tools/architecture.toml) | Exists |
| One Waveform Native revision; each dependency declared once | The same check over `Cargo.lock` and the manifests | Exists |

The architecture check is a lexical scan of non-test code: it sees `use`
paths and qualified paths, including `super`, but not dependencies reached
through values, macros generating `$crate` paths, or procedural macros. The
declaration records today's graph. A new edge fails, a declared edge that
no longer exists fails, and so does a declaration that contains a cycle,
so an edge that closes a cycle cannot be added by declaring it. Crate boundaries remain the stronger guarantee.

## Naming and files

- Domain terms follow the [glossary](../glossary.md). A rename that reaches
  SQL, serialized data, a command line or a hashed producer field is a
  contract change: classify it and follow the [persistence](persistence.md)
  rules. A correction is not a rename for neatness.
- Module names name what they own. `util`, `utils`, `common`, `core`,
  `types`, `helpers`, `manager`, `service`, `misc` and `shared` are not
  module names. Do not use `bridge` or `sidecar` in new native names.
- Use `foo.rs` with a `foo/` directory, not `mod.rs`
  (`clippy::mod_module_files`).
- Larger test suites live in `foo/tests.rs`; small ones may stay inline.
- About 1,000 lines per file is a prompt to look for separate
  responsibilities, not a limit.
- Key context and module name agree. Actions keep the `dekzer` namespace
  wherever they are declared, because keymaps name them.

## Composition root

`app` is the only module that knows every feature: the initialization list,
the default keymap and the window. The workspace owns what one window holds:
the typed workspace file composed of each feature's saved state, panel
instances and the [shutdown order](mechanisms.md#shutdown-order). The undo
history is the `editing` capability. Where the profile lives is a platform
fact (`platform::profile`); the engine crates receive the profile directory
as a value instead of looking it up.

## Extraction policy

Design every module so it could become a crate: its edges point only
downward. Extract only for a different constraint, a headless consumer, or
a measured rebuild cost.

## Mistakes to avoid

- Mixing file moves with behavior changes in one commit.
- Hub crates or a central coordinator for convenience.
- Changing qualification hooks while splitting binaries, which makes
  earlier evidence incomparable.
- Renaming persisted or serialized identifiers for neatness: panel keys,
  action namespaces, revision scheme names.
