# Persistence and versioning

How Dekzer stores data, how stored data evolves, and how it is protected.
The organizing idea: **classify persisted data by what its loss would cost,
and give each class one evolution policy.**

Status labels follow the [README](README.md#status-labels). Paths are
relative to the repository root.

## Current state

**Exists.** The clean generation described below.

| File in the profile directory | Owner | Data | Version check |
| --- | --- | --- | --- |
| `dekzer-library.sqlite3` | [`crates/library/src/schema.rs`](../../crates/library/src/schema.rs) | Personal data, the index and authored identities | `application_id` `DZLB`; `user_version` through the migration chain |
| `Library/Artwork/` | [`crates/library/src/identities/store.rs`](../../crates/library/src/identities/store.rs) | Authored playlist and collection images | Rows in `images` name and digest each file |
| `dekzer-analysis.sqlite3` | [`crates/analysis/src/schema.rs`](../../crates/analysis/src/schema.rs) | Analysis requests, scheduling, retention and products | `application_id` `DZAN`; `user_version` through the migration chain |
| `Cache/music-cache-v4.sqlite3` | [`crates/library/src/cache.rs`](../../crates/library/src/cache.rs) | Thumbnails, tags, verification witnesses, CUE sheet sources | Version in the file name; earlier recognized files are reclaimed |
| `workspace-v1.json` | [`src/workspace/snapshot.rs`](../../src/workspace/snapshot.rs) | Workspace layout and preferences | Version in the file name; missing fields default |
| `*.lock` | Several | Process coordination | Not versioned |

The profile directory is `%LOCALAPPDATA%\Dekzer` unless
`DEKZER_PROFILE_DIR` selects another. The mechanisms to keep are
[schema refusal](mechanisms.md#schema-refusal), the
[image publication protocol](mechanisms.md#image-publication-protocol),
[session locks](mechanisms.md#session-locks), the
[workspace snapshot](mechanisms.md#workspace-snapshot), analysis recovery
and invalidation, and `catalog_identity`, the library's random instance
identity that namespaces analysis rows and fences undo. The
[database review](database-review.md) records the measured workloads and
the connection configuration.

### Weaknesses the clean generation removed

1. Three evolution policies coexisted without a rule. The library and
   identity stores refused, the analysis store and cache upgraded in place
   on their open paths, and the workspace renamed a panel key
   (`dekzer.locations`) and adopted identity choices while loading.
2. Personal data was split across two files that could not commit
   together.
3. Schema knowledge had two implementations: a Python conversion tool read
   the SQL files of whatever checkout ran it.
4. The library and identity stores set no `application_id`.
5. Compatibility code on open paths had no expiry.
6. Earlier analysis producers omitted decoder revision 1; the clean generation
   now includes a decoder revision in every producer.
7. Superseded cache files stayed forever.

## Data classes

| Class | Contents | Evolution policy |
| --- | --- | --- |
| **Personal** | Favorites, ratings, playlists with repeated entries, listening history, registered collections, authored identities and artwork, cue points, booklet order | Numbered forward migrations, backup first, semantic verification after |
| **Index** | File and Track identities, verified revisions, metadata, search keys | Attributes may be recomputed by a verified rescan. Identities referenced by personal data are preserved like personal data. |
| **Durable intent** | Analysis requests, execution policy, labels, retention decisions | Migrates like personal data |
| **Durable derived** | Analysis products | Never transformed. Re-keyed, outdated and recomputed. Compatible products are retained by default. |
| **Cache** | Thumbnails, tags, verification witnesses, CUE sheet sources | Version in the file name. Never migrated. |
| **Preferences** | `workspace-v1.json` | Lenient reading, written in the current format |
| **Ephemeral** | Locks, temporary files | Never versioned |

Consequences:

- The analysis store is not a cache. It holds durable intent beside its
  products.
- Durable analysis products and caches live in **separate ownership
  namespaces**: the analysis store owns its products, `Cache/` owns
  disposable data, and neither reclaims the other's files.
- A migration never drops a row that personal data references. Foreign
  keys stay on, so `ON DELETE RESTRICT` enforces this.

## Version axes

Each axis changes for its own reason. Never derive one from another.

| Axis | Where it lives | Changes when |
| --- | --- | --- |
| Store identity | File name and `application_id` | Never, after the clean baseline |
| Store schema | `PRAGMA user_version`, `schema_history` | Each numbered migration |
| Workspace format | File name | Structural breaks only |
| Content revision scheme (`flac-audio-sha256-v2`) | Beside each digest | Never redefined; a change gets a new name |
| Engine and producer | Git pin, crate constants, `jobs.producer` | Whenever output could change |
| Cache format | File name | Any cache schema change |
| Dependencies and toolchain | `Cargo.lock`, toolchain file, vendor hashes | Dedicated upgrade changes |

## The clean baseline

**Accepted.** During the architectural refactor, and before any public
distribution, Dekzer replaces its durable stores with a new generation.
Each begins with a conventional `0001_initial.sql`. Historical development
schemas are not carried into the permanent migration chain.

### Stores

| Store | File | `application_id` | Contents |
| --- | --- | --- | --- |
| Library | `dekzer-library.sqlite3` | `DZLB` (`0x445A4C42`) | Personal data, index and authored identities |
| Library artwork | `Library/Artwork/` | | Authored images owned by library rows |
| Analysis | `dekzer-analysis.sqlite3` | `DZAN` (`0x445A414E`) | Durable intent and products |

These names and identities are permanent and carry no version. The schema
evolves only through numbered migrations inside them.

- **Identities join the library.** Personal data that must commit together
  lives in one file. A new feature gets a new table through a migration,
  never a new database to avoid one.
- **Artwork references are relative** to `Library/Artwork/`, so the profile
  can move. The image publication protocol keeps its guarantees: publish
  before commit, reuse only verified content, mark before reclaiming.
- **The analysis store stays separate**, because its size, churn and
  budgets differ. It refers to the library through `catalog_identity` and
  Track keys and is validated lazily by
  [admission](mechanisms.md#analysis-admission-and-publication). The
  library never refers to analysis.
- **`catalog_identity` is the library's identity, not its schema's.** A
  copy, backup or upgrade preserves it, so retained products and requests
  stay valid.
- **Compatibility paths leave the runtime**: the workspace key rename, the
  identity adoption, the analysis v3 path and the cache's in-place
  `ALTER TABLE`. Each is removed in the change that makes it unnecessary.

### Historical profiles

**Accepted.** Dekzer starts from a fresh profile. The owner decided not to
convert the historical development profile (issue #124), so the clean
generation starts with a separate library. The first permanent profile now
retains the library and analysis `0001_initial.sql` migrations.

- **Historical stores are refused unchanged.** Their file names and
  `application_id`s differ from the clean generation's, so no new build
  opens them.
- **Historical and new profiles stay in separate directories.** Historical
  builds check only `user_version` and still read `workspace-v1.json`, so
  each executable runs only against a profile it created.
- **The converter is archived, not maintained.** The one-time
  `profile-conversion` crate left the workspace with its fixtures. It was
  never run on personal data and is not qualified. Its source, a Git
  bundle of the revision it builds at, and its limitations are in
  `dekzer-mission-evidence/architecture-refactor/profile-conversion-archive/`.

## Schema evolution

**Exists** for both new stores.

```
crates/schema_migrations/ the runner and inspect, shared by both stores
crates/library/
  migrations/0001_initial.sql
  src/schema.rs           migration list, APPLICATION_ID
  src/schema/verify.rs    verify_personal
crates/analysis/
  migrations/0001_initial.sql
  src/schema.rs           migration list, APPLICATION_ID, intent verification
```

**Accepted.** The runner is a small concept crate because `library`
depends on `analysis`, and neither should own the other's schema mechanics.
It holds only the shared SQLite mechanism: inspecting identity and version,
applying a list of steps, `schema_history`, and the rebuild procedure. Each
store owns its schema, migrations, invariants and preservation
requirements, including its part of the verification.

Migration files use a four-digit number and a snake_case description. The
number is the schema version. SQL is the default; a Rust step is used only
when SQL cannot express the change.

### Opening a store

1. **Inspect** without writing: empty, current, older, newer or foreign,
   from `application_id` and `user_version`.
2. **Create, upgrade or refuse.** Refusal leaves the bytes unchanged.
3. **Configure** journal mode and synchronous level, only after acceptance.
4. **Recover** interrupted work, such as analysis jobs. Recovery is not
   migration.
5. **Install temporary objects.**

A `Store` value exists only at the current version.

### The runner

A list of migrations and a loop, not a framework. Each pending migration
runs in its own `BEGIN IMMEDIATE` transaction, which also runs
`foreign_key_check`, sets `user_version` and appends to `schema_history`
(version, name, digest, application version, time). An interrupted upgrade
resumes at a valid version.

1. **A fresh store runs every migration from `0001`.** There is no second
   "create the current schema" path. The runner applies the chain to a
   private in-memory database exactly as successive upgrades would, then
   publishes it with SQLite's online backup in one write transaction.
   Holding that lock, it classifies the file again through a read-only
   connection and abandons the copy when another connection created the
   store first. Other connections see the store empty or current, and an
   interrupted creation leaves it empty. A file store must use write-ahead
   logging before it is created.
2. **Foreign keys stay on.** A migration that rebuilds a table declares it.
   The runner then follows SQLite's rebuild procedure, with foreign keys
   disabled outside that migration's transaction and an empty
   `foreign_key_check` required before commit. Every other migration runs
   with foreign keys enforced, on a fresh chain as on an upgrade, so
   referential actions such as cascades act identically on both.
3. **A migration becomes immutable once applied to a retained personal
   profile.** Until then, `0001_initial.sql` may be refined deliberately.
   Inspection compares the digests in `schema_history` with this build's
   migrations and refuses, unchanged, a store whose applied migrations
   differ. A profile created from an earlier refinement of the baseline is
   therefore refused. The
   [retained migration digest test](../../crates/library/src/schema/tests.rs)
   pins the version, name and SHA-256 digest of each retained migration.
   Both stores now require a new numbered migration for schema changes.
   Add each newly retained migration to the list when a permanent profile applies it.
4. **One-time repairs are numbered migrations,** never detection code on
   open paths.
5. **Long work never runs inside a migration.** The migration records it;
   background jobs do it with visible progress.
6. **Upgrades are exclusive.** No other process may open the store while it
   migrates. **On demand:** until public distribution an older store is
   refused, and [`Schema::upgrade`](../../crates/schema_migrations/src/lib.rs)
   runs only on a copy, so no participant upgrades in place. The first
   in-app upgrade takes exclusive admission before any mutating open or
   recovery, for every participant.
7. **No down migrations.** A build never writes to a newer store; the
   backup is the downgrade.
8. **The whole new-generation chain stays supported.** There is no
   time-based upgrade floor.

### `verify_personal`

**Exists**:
[`crates/library/src/schema/verify.rs`](../../crates/library/src/schema/verify.rs)
for the library and `verify_intent` and `verify_products` in
[`crates/analysis/src/schema.rs`](../../crates/analysis/src/schema.rs). A canonical, ordered, hashed view of every personal and
durable-intent datum: Favorites, ratings, playlists with entries in
`playlist_id, position, id` order, listening occurrences, registered roots,
referenced Track and file identities, authored identities and artwork
digests, cue points, booklet order, `catalog_identity`, and analysis
requests and policies. It compares meaning, not rows. Upgrade tests and
future in-app upgrades use it.

## Upgrades by phase

| | Before public distribution | After it |
| --- | --- | --- |
| Historical store | Refused unchanged | Same |
| Older new-generation store | Refused unchanged; upgraded on a copy with the owner's approval | Back up, upgrade, verify, then open |
| Newer store | Refused unchanged | Refused, naming the version that wrote it |

## Backups

- **A complete personal backup** contains the library store, `Library/Artwork/`,
  the analysis store's durable intent and, by default, the workspace file.
  A backup that leaves out analysis products says so.
- **The set must be coherent as a whole.** SQLite's backup API and
  `VACUUM INTO` make each database consistent on its own, not the profile:
  without coordination, the library copy could refer to artwork the copy
  lacks, or the two stores could reflect different moments. Take a complete
  backup while no process can write either store or `Library/Artwork/`,
  using the same exclusive admission as upgrades. Then verify that every
  artwork file the library copy refers to is present with its digest.
- Never copy the files of an open WAL database. Reopen each copied store and
  run `quick_check` before trusting the set.
- Restore a complete set with the stores closed, and remove stale `-wal`
  and `-shm` files.
- Automatic backups and rotation are **On demand** until in-app upgrades
  exist.

## Analysis products and caches

- **Products are never migrated**, only re-keyed and recomputed.
- **Exists:** `media_core::DECODE_REVISION` in every producer as `+decodeN`,
  including `+decode1`, changed deliberately when decoded samples could change, and a
  golden product test (`crates/analysis/tests/lifecycle/golden_products.rs`)
  that fails when an output digest changes while its producer does not.
  `decoded_samples_change_only_with_the_decode_revision` in
  `crates/media_core/tests/revision.rs` pins the fully decoded samples of
  every compressed fixture (AAC, MP3, FLAC, Opus, WavPack) to
  `DECODE_REVISION`, and `revision_schemes_keep_their_recorded_digests` pins
  each content revision scheme, `pcm-wave-sha256-v1` included. A dependency
  version bump alone does not outdate analysis. Adding `+decode1` changes the
  recipe keys of products written by the former unsuffixed convention; those
  derived products become outdated and are recomputed without compatibility
  aliases.
- **Caches** are never migrated. A schema change gets a new file name, and
  opening the cache reclaims only recognized previous files.

## Workspace

- Keep `workspace-v1.json`. Missing fields default; a malformed file is
  preserved before a fresh one starts.
- **Extension point:** preserving unsupported layouts and panel records
  instead of falling back, and separating desired layout from layout
  constrained by a small window. Do it when workspace compatibility next
  changes.

## Dependencies

- Pin exactly the crates that can change persisted or analyzed bytes
  (`rusqlite` with its bundled SQLite, Symphonia and codecs, `sha2`,
  `lofty`, image decoders, Waveform Native) and the GPUI stack that the
  Windows presentation patch depends on.
- Each dependency is declared once in `[workspace.dependencies]`;
  `tools/check_architecture.py` requires one Waveform Native revision in
  `Cargo.lock`.
- Upgrade dependencies in dedicated changes that state which data classes
  they can affect.

## Qualification

| Check | When |
| --- | --- |
| Refusing an older, newer, foreign or historical store leaves its bytes unchanged, per store | With the baseline |
| A fresh store equals the declared schema | With the baseline |
| Mutation fixtures prove `verify_personal` catches lost values and occurrences | With the baseline |
| A fresh chain equals successive upgrades, data and referential actions included | Exists (`schema_migrations` tests) |
| Applied migrations match the checked-in digest list; fixtures upgrade to a store equal to a fresh one | From the first retained profile, and with `0002` |

## Mistakes to avoid

- Creating a new database to avoid a migration.
- Upgrade or repair code on open paths, or a second implementation of
  schema knowledge.
- Copying open WAL databases, or restoring next to stale sidecar files.
- Changing `catalog_identity`, revision scheme names, panel keys or other
  serialized identifiers in a migration.
- Treating the analysis store as a disposable cache, or migrating its
  products.
- Truncating index rows that personal data references.
- Letting a dependency upgrade change output without changing a key.
- Pointing a historical executable at a new-generation profile.
