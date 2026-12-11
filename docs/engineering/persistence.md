# Persistence

## Schema evolution

Until Dekzer is publicly distributed and makes a compatibility commitment, each durable store has one current schema in its own `migrations/0001_initial.sql`. Consolidate schema changes there. A development database with an incompatible generation, version or migration digest is refused unchanged. Use a fresh profile for the new build. Historical development databases have no supported upgrade path.

Public distribution changes the contract. Freeze the accepted baseline and applied migration digests at that point. Subsequent compatible evolution uses immutable, consecutively numbered SQL migrations with backup, foreign-key checks and semantic verification. The shared runner already exercises these guarantees with independent test schemas.

## Ownership

| Resource | Owner and contents | Identity and lifetime |
| --- | --- | --- |
| `dekzer-library.sqlite3` | Library. Registered folders, Tracks, discs, releases, credits, personal associations, playlist folders, manual order, pins and artwork choices | Application ID `DZL2` (`0x445A4C32`). A random catalog instance scopes local IDs. |
| `Library/Artwork/` | Library. Authored images referenced by relative path and digest | Publish verified content before its row commits. Mark references before reclaiming files. |
| `dekzer-analysis.sqlite3` | Analysis. Requests, retention policy, execution state and derived products | Application ID `DZAN` (`0x445A414E`). Validate catalog bindings, source revision, stream, interval and producer on admission and reuse. |
| `Cache/music-cache-v4.sqlite3` | Library. Thumbnails, tags, verification receipts and CUE evidence | Rebuildable. A cache or payload format can change independently of either durable store. |
| `workspace-v1.json` | Workspace. Panels, layout, navigation and preferences | Read compatible optional fields with defaults. Keep the originating profile with a database backup. |
| Session locks | Library and analysis | Coordinate live processes and offline maintenance. |

Ordinary operations preserve Favorites, ratings, ordered playlist occurrences, listening history, registered collections, cue points, artwork choices and confirmed artist assignments. The canonical personal-data view and file-digest checks verify a backup's contents. Source music and source artwork belong to the listener.

A fresh library gets a new catalog instance. Equal integer IDs from another instance confer no authority. The analysis store evolves separately. Content-addressed products remain eligible wherever their versioned keys and verified bindings agree.

## Admission and recovery

The shared runner reads the application ID, user version and recorded SQL digests through a read-only connection before admitting a file for writing. A missing or empty store is initialized in a private database. The runner validates foreign keys and publishes the complete schema with SQLite's backup transaction. Readers see either the old state or the complete new schema. Concurrent creators recheck the destination under the write lock.

Library writers enable WAL, full synchronous commits, a bounded busy timeout and foreign keys. A failed operation rolls back its transaction. The numbered migration mechanism records the applied version, name, digest, application version and time together. Tests exercise interruption, concurrent creation, refusal and foreign-key validation during table rebuilds.

A profile backup includes both durable stores, their committed WAL content, authored artwork and the workspace. Close the owning processes or take consistent SQLite backups. Select a separate directory when resetting a development profile. Opening a rejected database never authorizes deleting it or its sidecars.

[Catalog relationships](catalog.md) · [Shared migration runner](../../crates/schema_migrations/src/lib.rs)

## Dependencies

Pin crates that change persisted bytes, decoder behavior or analysis identity. Review producer revisions when updating them. Library and Analysis own independent baselines, digests and compatibility decisions.
