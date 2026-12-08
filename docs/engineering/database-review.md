# Database review

The review that preceded the clean baselines of mission 4
([roadmap](roadmap.md#missions), [persistence](persistence.md)). It measured
both stores against synthetic libraries at three scales and recorded what to
keep, what to change in `0001_initial.sql`, and what to defer. Evidence lives
outside the checkout, in
`dekzer-mission-evidence/architecture-refactor/m04-review/`.

## Method

`crates/library/src/store/workloads.rs` builds a library of *n* Tracks
(albums of 8–14 Tracks, skewed artists, 5% Favorites, 10% ratings, one
playlist per 200 Tracks plus a 5,000-entry set, two listening occurrences
per Track with their minutes) through the store's own API and SQL. It then
times each read the interface issues, and the writes Dekzer makes in bulk,
on a copy of the same fixture per connection configuration. A SQLite
profile trace attributes the time to statements; `EXPLAIN QUERY PLAN` and
`dbstat` record plans and sizes.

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
| `roots`, `files`, `tracks`, `albums`, `artists`, `release_discs` | Index; identities referenced by personal data are preserved | Catalog worker, scan connections | `ON DELETE RESTRICT` from every personal reference; unique path keys; generation checks under the write lock |
| `likes`, `ratings`, `playlists`, `playlist_entries` | Personal | Catalog worker | Foreign keys; entry ids independent of Track ids, so repeated occurrences keep their order (`playlist_id, position, id`) |
| `listening_occurrences`, `listening_minutes` | Personal | Listening writer | Foreign keys; `listening_totals`, `listening_groups` maintained by triggers |
| `musical_markers` | Personal | Catalog worker | `CHECK` on frame bounds, rate, name length and revision |
| `artwork_owners`, `artwork_witnesses`, `artwork_edits`, `artwork_booklet_order`, `artwork_publication` | Personal | Catalog worker | Cascades from owners only; digest length checks; one publication row |
| `identities`, `images` | Personal | Identity ledger | Image publication protocol; unique file names; reclaimed images never referenced again |
| `catalog_identity` | Personal | Created once | One row, 16 bytes |
| `*_fts` | Derived | Triggers | External content: the index stores tokens, the catalog owns every label |
| analysis `requests`, `members`, labels, batches, retries, `execution_policy` | Durable intent | Analysis executor | Foreign keys with cascades from requests; `UNIQUE(catalog, token)`; `STRICT` tables |
| analysis `jobs`, `artifacts`, `stem_chunks`, `job_dependencies`, `locations` | Durable derived | Analysis executor | Recipe keys; producer comparison on open; trigger validating rebuilt inputs; digest checks |

Edit capture and compare-and-set undo use temporary triggers the worker
installs per connection, so they are not part of the stored schema. Both
stores keep the same boundaries; no table moved between classes.

## Library findings

Medians in milliseconds at 100,000 Tracks (150.7 MiB store), from
`library-configurations.json`:

| Operation | No statistics | Statistics | Statistics + 64 MiB cache | Statistics + 256 MiB map |
| --- | ---: | ---: | ---: | ---: |
| Artist summaries | 140,712.6 | 281.0 | 120.9 | 124.8 |
| Library keys by title | 1,094.5 | 238.0 | 182.0 | 181.7 |
| Library keys, own order | 126.2 | 198.6 | 105.6 | 143.4 |
| Release shelf | 340.5 | 206.5 | 186.6 | 172.8 |
| Recently played keys | 764.1 | 785.7 | 114.6 | 94.4 |
| Playlists | 100.6 | 98.2 | 20.9 | 18.0 |
| 5,000-entry playlist by title | 77.6 | 83.1 | 14.6 | 12.4 |
| Listening statistics, all time | 155.4 | 159.5 | 151.3 | 146.2 |
| Retag every Track | 3,127.2 | 2,945.5 | 1,428.9 | 2,958.5 |
| Opening (configuration only) | 0 | 113.8 | 128.4 | 115.8 |

1. **Without planner statistics, SQLite picks sort indexes over selective
   joins.** Artist summaries probed every Track of a collection per album
   (`tracks_root (root_id=? AND present=?)`), quadratic in collection size:
   5 s at 20,000 Tracks, 141 s at 100,000. With `sqlite_stat1` the planner
   uses `tracks_album` and the query takes 121 ms. Keys by title scanned
   `tracks_title` instead of filtering by collection.
2. **The default 2 MiB page cache thrashes** when history, Favorites and
   playlist projections visit Track rows out of order: recently played reads
   Track rows in play order, scattered across a 23 MiB table. A 64 MiB cache makes these
   projections 4–7 times faster and halves a full retag.
3. **Memory mapping is no better than the cache** for reads and loses the
   retag gain, because writes still go through the page cache.
4. **Listening statistics, all time** (150 ms) is a grouped scan of every
   occurrence; it is the slowest remaining read and is not on a typing path.
5. **Writes are cheap.** Rating, liking and appending 1,000 items take
   1–10 ms; a scan commits per 1,000 Tracks, about 14 ms per chunk at
   100,000.
6. **Space.** Listening occurrences are the largest object (37 MiB at
   100,000 Tracks with 200,000 plays), then Tracks (23 MiB) and files
   (18 MiB). The Track search index takes 5.4 MiB.

Before and after the change, at 100,000 Tracks (`library-before.json`,
`library-after.json`; separate runs, so the absolute times also reflect the
machine's state, while the table above compares configurations within one
run):

| Operation | Before | After |
| --- | ---: | ---: |
| Artist summaries | 126,372.1 | 67.5 |
| Library keys by title | 1,941.6 | 110.9 |
| Recently played keys | 788.0 | 65.8 |
| Release shelf | 325.9 | 87.4 |
| Library search, first 50 | 36.4 | 10.3 |
| Retag every Track | 2,856.7 | 736.0 |

While a second connection rewrites every Track's title in 100 commits of
1,000 (`during_rescan`), a 100-row table page takes 2.6 ms median and 11.5
ms at most, and a search for the first 50 hits 21.9 ms median and 36.5 ms
at most. The write-ahead log reaches 95.8 MiB at 100,000 Tracks and 6.9 MiB
at 20,000, because the automatic checkpoint cannot reset the log while
foreground reads keep starting on it.

## Analysis findings

1. **Request ids could be reused.** The executor seeded new ids from
   `max(id)`, so a deleted newest request's id came back and could be
   confused with retained history. `requests.id` is now `AUTOINCREMENT`.
2. **Additive DDL ran on every open,** with repair code for stores from
   schema 3. It is now part of `0001_initial.sql`; the open path only
   recovers interrupted work and installs temporary objects.
3. **The store identity changes** from `DKAN` to `DZAN` with the new file
   name, so historical builds never open it.
4. **Producers name the decoder.** `media_core::DECODE_REVISION` is part of
   every producer after revision 1, so a decoder change outdates products.
   Revision 1 keeps the earlier producers, so retained products stay valid.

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
  Readers never wait for a writer; a scan commits per chunk, so foreground
  reads above stay within a few milliseconds while it runs.
- **Keep** SQLite's automatic checkpoint (1,000 pages). **Defer** a
  `journal_size_limit`: the log grows with a full rescan beside continuous
  reads (95.8 MiB at 100,000 Tracks) and keeps that size until the last
  connection closes. It is bounded by the rescan, not by time; limit it if
  a measured session shows lasting growth.
- **Keep** 5 s busy timeouts on the permanent stores and 200 ms on the
  cache, which only skips a cache entry when it waits. The identity ledger
  now shares the library file. Its startup maintenance runs while the
  catalog connection is idle, and a duplicated playlist's identity is
  written by the catalog's own transaction, so the two writers never wait
  on each other inside one transaction.
- **Change:** the analysis store's open path recomputed the `obsolete` flag
  of every job and rewrote every row, firing observation triggers. It now
  writes only rows whose flag changes (`analysis-reopen-ab.txt`).

## Future requirements

The planned search experience and Collection Intelligence need stable
artist identities apart from raw credits, aliases and ordered multi-artist
credits. The baseline leaves room for them without anticipating their
schema: `artists` already holds one stable identity per normalized credit,
kept when a rescan removes its recordings, so a later migration can add an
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
| **Change** | Every library connection sets `cache_size = -65536`, `analysis_limit = 1000` and `optimize = 0x10002` on open, and runs `PRAGMA optimize` after a scan commits. |
| **Change** | `0001_initial.sql` drops the unused `albums.cover`, holds the indexes the open path created, and adds `identities` and `images`. |
| **Change** | Analysis `requests.id` is `AUTOINCREMENT`; batches, retries, labels, reuse, denials and the execution policy are in `0001_initial.sql`. |
| **Keep** | Write-ahead logging with `synchronous = FULL`, foreign keys on, `ON DELETE RESTRICT` for personal references, external-content full-text indexes, scan chunks of 1,000 Tracks, `WITHOUT ROWID` for the identity ledger. |
| **Keep** | `tracks_artist`: the artist summaries plan uses it. |
| **Defer** | `tracks_title` (3.5 MiB at 100,000 Tracks) is unused by every measured plan once statistics exist. Remove it in a migration only after the remaining title orderings are measured. |
| **Defer** | `STRICT` library tables. The library's types are enforced by its writers; making them strict is a table rebuild with no measured benefit. |
| **Defer** | All-time listening statistics as a maintained projection, if the grouped scan ever reaches an interactive path. |
| **Rejected** | Memory mapping: no gain over the page cache, and it loses the write gain. |
| **Rejected** | Query hints such as `+t.root_id`: statistics fix the plan without coupling the query text to one plan. |
