# Database review

The review behind the clean baselines of mission 4
([roadmap](roadmap.md#missions), [persistence](persistence.md)), repeated
in the mission 5 corrections on the reader path Dekzer actually uses. It
measures both stores against synthetic libraries and records what to keep,
what to change in `0001_initial.sql`, and what to defer. Evidence lives
outside the checkout, in `dekzer-mission-evidence/architecture-refactor/`:
`m04-review/` for the first review and `m05-corrections/database/` for the
measurements below.

## Method

`crates/library/src/store/workloads.rs` builds a library of *n* Tracks
(discs of 8–14 Tracks, skewed artists, 5% Favorites, 10% ratings, one
playlist per 200 Tracks plus a 5,000-entry set, two listening occurrences
per Track with their minutes) through the store's own API and SQL. It then
times each read the interface issues, and the writes Dekzer makes in bulk,
on a copy of the same fixture per connection configuration. A SQLite
profile trace attributes the time to statements; `EXPLAIN QUERY PLAN` and
`dbstat` record plans and sizes.

Each configuration is a named list of statements in `CONFIGURATIONS`, so a
run is reproducible: *no statistics* deletes `sqlite_stat1`, *statistics*
keeps SQLite's 2 MiB default cache, *current* is the store as it opens, and
*current + 256 MiB map* adds memory mapping. The report separates the first
open of a file, a reopen, and the cost of the configuration statements.
Shelves are also read the way the Music Browser reads them: on a fresh
`Store::reader` per request, at 2, 16 and 64 MiB of page cache. Ratings
alternate between two values, so every rating is a changed row. A second
connection then rewrites every Track in chunks of 1,000 while the first
pages, searches, rates and appends; the run records each operation's median
and maximum, the write-ahead log's size, and SQLite's process-wide memory
high-water mark, which covers every connection.

```powershell
$env:DEKZER_WORKLOAD_REPORT = "<evidence>\library.json"
cargo test --locked --release -p library-core --lib store::workloads -- --ignored --nocapture
```

`DEKZER_WORKLOAD_SCALES` (default `1000,20000,100000`) and
`DEKZER_WORKLOAD_CONFIGURATIONS` narrow a run. The analysis store is
measured by the scale test in `crates/analysis/tests/lifecycle.rs`:

```powershell
$env:DEKZER_SCALE_TRACKS = 100000
cargo test --locked --release -p analysis-core --test lifecycle workload_observation_stays_cheap -- --ignored --nocapture
```

## Inventory and invariants

| Tables | Class | Writer | Enforced by |
| --- | --- | --- | --- |
| `roots`, `files`, `tracks`, `discs`, `artists`, `release_discs` | Index; identities referenced by personal data are preserved | Catalog worker, scan connections | `ON DELETE RESTRICT` from every personal reference; unique path keys; generation checks under the write lock |
| `likes`, `ratings`, `playlists`, `playlist_entries` | Personal | Catalog worker | Foreign keys; entry ids independent of Track ids, so repeated occurrences keep their order (`playlist_id, position, id`) |
| `listening_occurrences`, `listening_minutes` | Personal | Listening writer | Foreign keys; `listening_totals`, `listening_groups` maintained by triggers |
| `musical_markers` | Personal | Catalog worker | `CHECK` on frame bounds, rate, name length and revision |
| `catalog_owners`, `catalog_owner_witnesses`, `artwork_edits`, `artwork_booklet_order`, `artwork_publication` | Personal | Catalog worker | Cascades from owners only; digest length checks; one publication row |
| `identities`, `images` | Personal | Identity ledger | Image publication protocol; unique file names; foreign key from identities to images; triggers keep references off reclaimed images |
| `catalog_identity` | Personal | Created once | One row, 16 bytes |
| `*_fts` | Derived | Triggers | External content: the index stores tokens, the catalog owns every label |
| analysis `requests`, `members`, labels, batches, retries, `execution_policy` | Durable intent | Analysis executor | Foreign keys with cascades from requests; `UNIQUE(catalog, token)`; `STRICT` tables |
| analysis `jobs`, `artifacts`, `center_residual_chunks`, `job_dependencies`, `locations` | Durable derived | Analysis executor | Recipe keys; producer comparison on open; trigger validating rebuilt inputs; digest checks |

Edit capture and compare-and-set undo use temporary triggers the worker
installs per connection, so they are not part of the stored schema. Both
stores keep the same boundaries; no table moved between classes.

## Library findings

Medians in milliseconds at 100,000 Tracks (152.9 MiB store) at 33edcc4, from
`m05-corrections/database/library-workloads.json`. The indexed-disc table
was renamed from `albums` to `discs` afterward; the plans are unchanged.

| Operation | No statistics | Statistics | Current | Current + 256 MiB map |
| --- | ---: | ---: | ---: | ---: |
| Artist summaries | 78,604.7 | 137.2 | 60.0 | 63.8 |
| Library keys by title | 124.6 | 115.0 | 98.2 | 92.2 |
| Library keys, own order | 97.2 | 93.9 | 54.0 | 57.1 |
| Release shelf | 93.0 | 96.5 | 83.4 | 80.0 |
| Recently played keys | 390.6 | 396.4 | 52.2 | 51.9 |
| Playlists | 49.1 | 49.7 | 10.3 | 10.1 |
| 5,000-entry playlist by title | 40.9 | 41.6 | 7.4 | 6.7 |
| Listening statistics, all time | 82.7 | 85.5 | 73.4 | 72.8 |
| Library search, first 50 | 21.3 | 19.1 | 9.3 | 10.8 |
| Retag every Track | 1,404.4 | 1,414.8 | 691.7 | 667.4 |

Opening the file takes 137–163 ms the first time and 4–6 ms after; the
configuration statements take 0–1.4 ms, because the statistics they check
are already current.

1. **Without planner statistics, SQLite picks sort indexes over selective
   joins.** Artist summaries probe every Track of a collection per disc
   (`tracks_root (root_id=? AND present=?)`), quadratic in collection size:
   2.8 s at 20,000 Tracks and 79 s at 100,000. With `sqlite_stat1` the
   planner uses the performer and disc indexes. The store refreshes the
   statistics on open (`optimize = 0x10002`) and after every scan.
2. **The default 2 MiB page cache thrashes** when history, Favorites and
   playlist projections visit Track rows out of order: recently played reads
   Track rows in play order, scattered across a 24 MiB table. The 64 MiB
   cache of a store connection makes these projections 5–8 times faster and
   halves a full retag.
3. **Per-request readers need a smaller cache.** A reader serves one shelf
   and closes, so only that query's revisits count. At 100,000 Tracks the
   artist shelf takes 139 ms with 2 MiB, 100 ms with 16 MiB and 94 ms with
   64 MiB; the release shelf takes 99–109 ms at every size. At 20,000 Tracks
   every size is within 3 ms. Readers use 16 MiB. Opening a reader takes
   under 1 ms.
4. **Memory mapping is no better than the cache** for reads and loses the
   retag gain, because writes still go through the page cache.
5. **Listening statistics, all time** (73 ms) is a grouped scan of every
   occurrence; it is the slowest remaining read and is not on a typing path.
6. **Writes are cheap.** Rating, liking and appending 1,000 items take
   1–6 ms on an idle store.
7. **Space.** Listening occurrences are the largest object (37 MiB at
   100,000 Tracks with 200,000 plays), then Tracks (24 MiB) and files
   (18 MiB). The Track search index takes 6 MiB.

**Foreground work during a rescan.** While a second connection rewrites
every Track in 100 commits of 1,000 (*current*, 100,000 Tracks):

| Operation | Median | Maximum |
| --- | ---: | ---: |
| 100-row table page | 1.6 ms | 3.5 ms |
| Search, first 50 | 22.0 ms | 29.6 ms |
| Changed rating | 18.4 ms | 54.1 ms |
| Append 1,000 playlist entries | 0.6 ms | 13.6 ms |

A rating waits for the scan's current chunk to commit, because both are
writers; a chunk takes about 29 ms. At 20,000 Tracks the medians are 1.3,
6.2, 46.6 and 0.7 ms. The write-ahead log reaches 97 MiB at 100,000 Tracks
and 8 MiB at 20,000, because the automatic checkpoint cannot reset the log
while foreground reads keep starting on it. SQLite's memory peaks at 93 MiB
across all connections during the 100,000-Track rescan (26 MiB at 20,000):
the page caches fill on demand and are released when their connections
close.

**Lock order of a write.** The first run of this benchmark failed: a
playlist append beside the rescan returned *database is locked* at once,
without waiting (`library-workloads-failed-deferred-write.txt`). The append
read in a deferred transaction and then wrote; when another connection
committed in between, SQLite could not upgrade the stale snapshot and
returned `SQLITE_BUSY_SNAPSHOT`, which the busy timeout does not retry.
Writes on the app's catalog worker were already safe, because the worker
runs them in `BEGIN IMMEDIATE`, but the store's own write methods did not
take the lock themselves. Every store write that reads first now opens a
`WriteTransaction`: `BEGIN IMMEDIATE` outside a transaction, a savepoint
inside one. `a_write_holds_the_lock_before_it_reads` reproduces the
interleaving.

## Analysis findings

1. **Request ids could be reused.** The executor seeded new ids from
   `max(id)`, so a deleted newest request's id came back and could be
   confused with retained history. `requests.id` is now `AUTOINCREMENT`.
2. **Additive DDL ran on every open,** with repair code for stores from
   schema 3. It is now part of `0001_initial.sql`; the open path only
   recovers interrupted work and installs temporary objects.
3. **The store identity changes** from `DKAN` to `DZAN` with the new file
   name, so historical builds never open it.
4. **Producers name every decoder revision.** `media_core::DECODE_REVISION`
   appears as `+decodeN`, including `+decode1`. Adding that suffix to the
   former unsuffixed producer changes the recipe keys of existing products;
   they become outdated and recompute.

Scale test, release build (`analysis-scale.txt`; reopening is the fastest
of three in `analysis-reopen-ab.txt`):

| Tracks | Binding | Slowest workload observation | Problem page | Reopen | Store |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000 | 0.55 s | 1.7 ms | 0.7 ms | 0.05 s | 1.4 MiB |
| 20,000 | 8.5 s | 1.7 ms | 0.8 ms | 0.9 s | 26.2 MiB |
| 100,000 | 48–67 s | 1.1–1.3 ms | 0.8–1.0 ms | 3.8–3.9 s | 133.9 MiB |

5. **Reopening a large store costs about 4 s,** which a background task
   spends at startup before analysis work resumes:
   2.8 s installing the observation aggregates, 0.85 s recomputing every
   job's `obsolete` flag and 0.66 s for interests and session objects. The
   flag is now written only where it changes: 3.83–3.91 s against
   4.10–4.72 s before, interleaved. Persisting the observation aggregates
   instead of rebuilding them is **deferred** until a library of this size
   is in use.

## Concurrency and durability

- **Keep** write-ahead logging, `synchronous = FULL` for both permanent
  stores and `NORMAL` for the cache, one writer connection per owner with
  ordered jobs, and `BEGIN IMMEDIATE` for every write that reads first.
  Readers do not wait for writers in write-ahead logging, except while a
  checkpoint or recovery holds the file; a scan commits per chunk, so the
  foreground reads above stay within milliseconds while it runs. Writers
  wait for each other, one chunk at most.
- **Keep** SQLite's automatic checkpoint (1,000 pages). **Defer** a
  `journal_size_limit`: the log grows with a full rescan beside continuous
  reads (97 MiB at 100,000 Tracks) and keeps that size until the last
  connection closes. It grows with the size of the rescan, not with time;
  limit it if a measured session shows lasting growth.
- **Keep** 5 s busy timeouts on the permanent stores and 200 ms on the
  cache, which only skips a cache entry when it waits. The identity ledger
  now shares the library file. Its startup maintenance runs while the
  catalog connection is idle, and a duplicated playlist's identity is
  written by the catalog's own transaction, so neither writer holds the
  lock while it waits for the other.
- **Change:** the analysis store's open path recomputed the `obsolete` flag
  of every job and rewrote every row, firing observation triggers. It now
  writes only rows whose flag changes (`analysis-reopen-ab.txt`).

## Future requirements

The planned search experience and Collection Intelligence need stable
artist identities apart from raw credits, aliases and ordered multi-artist
credits. The baseline leaves room for them without anticipating their
schema: `artists` already holds one stable identity per normalized credit,
kept when a rescan removes its Tracks, so a later migration can add an
alias table and an ordered `track_credits(track_id, position, artist_id,
role)` beside the existing `artist_key` columns, then backfill from tags in
a background job. Full-text search stays external-content FTS5; a new
search experience adds indexes by migration when its queries are measured.

## Dependencies and environment

The persisted-byte dependencies are pinned exactly since mission 1:
`rusqlite` 0.43.0 with its bundled SQLite (`libsqlite3-sys` 0.40.0),
`sha2` 0.11.3, `lofty` 0.26.0, Symphonia 0.6.1 and Waveform Native at one
revision. No dependency changed in this mission, so every measured
difference is a schema, query or configuration change. Measurements ran on
the development workstation (Windows 11, release build, warm file cache)
and are compared only within one run; the machine throttles under
sustained load, so A/B comparisons interleave their runs.

## Decisions

| | Decision |
| --- | --- |
| **Change** | Every store connection sets `cache_size = -65536`, `analysis_limit = 1000` and `optimize = 0x10002` on open, and runs `PRAGMA optimize` after a scan commits. A per-request reader sets `cache_size = -16384`. |
| **Change** | Every store write that reads first takes the write lock before its first read (`WriteTransaction`). |
| **Change** | Library tables are `STRICT`. The baseline is unapplied to retained data, so this costs no rebuild, and a writer's type error now fails at the statement instead of persisting. |
| **Change** | An identity references its image through a foreign key on `images(file)`; triggers refuse a reference to a reclaimed image and the reclaiming of a referenced one. |
| **Change** | `0001_initial.sql` drops the unused disc `cover` column, holds the indexes the open path created, and adds `identities` and `images`. |
| **Change** | Analysis `requests.id` is `AUTOINCREMENT`; batches, retries, labels, reuse, denials and the execution policy are in `0001_initial.sql`. |
| **Keep** | Write-ahead logging with `synchronous = FULL`, foreign keys on, `ON DELETE RESTRICT` for personal references, external-content full-text indexes, scan chunks of 1,000 Tracks, `WITHOUT ROWID` for the identity ledger. |
| **Keep** | `tracks_artist`: the artist summaries plan uses it. |
| **Defer** | `tracks_title` (4.2 MiB at 100,000 Tracks) is unused by every measured plan once statistics exist. Remove it in a migration only after the remaining title orderings are measured. |
| **Defer** | All-time listening statistics as a maintained projection, if the grouped scan ever reaches an interactive path. |
| **Rejected** | Memory mapping: no gain over the page cache, and it loses the write gain. |
| **Rejected** | Query hints such as `+t.root_id`: statistics fix the plan without coupling the query text to one plan. |
