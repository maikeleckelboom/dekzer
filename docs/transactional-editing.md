# Transactional editing

The Dekzer menu shows each available Undo or Redo action with the name of the edit. Ctrl+Z undoes an edit. Ctrl+Y and Ctrl+Shift+Z redo it. Text inputs handle their own editing keys. Browser Back and Forward, including mouse buttons, traverse visits. Previous and Next operate the transport. Listening history records playback independently.

## History and commit boundaries

The application owns the order of edits. The domain that owns a value also owns its mutation, inverse, validation and publication. A foreground action reserves its place in history when it starts. An asynchronous owner commits that reservation only after its write succeeds. A failed command or an unchanged value releases the reservation and preserves redo. Undo and Redo become available when all pending reservations settle. A successful new edit after Undo discards the divergent redo branch.

A reversal takes one entry and passes a completion token to the owner. The owner checks the expected state, applies the change, publishes the result and completes the token. A failed reversal returns the entry to its stack. The listener can correct the cause and retry. After a failure the menu also offers to skip that undo or discard the failed redo branch. Skipping deliberately gives up that recovery path.

History lasts for the running session. At most 64 entries share a 16 MiB budget for charged payloads, including catalog row images, queue ranges and artwork edit rows. This is a history accounting budget. Live panel entities, shared Track objects and filesystem-backed artwork have their own lifetimes. Ordinary workspace/profile saves and database writes continue during the session. During Quit the window shows save progress and closes editing controls. Accepted edits settle before the final queue and workspace snapshot. A restart opens the committed state with empty stacks. The library schema and existing profile format stay compatible.

## Mutation owners

| Owner | Participating operations and guarantees |
| --- | --- |
| Catalog writer | Favorites, star ratings, playlist creation, duplication, deletion, naming, membership and order, and collection names. A writer transaction captures exact before/after images of authored columns with connection-local SQLite triggers. A playlist occurrence keeps its ID, Track ID, position and timestamps, including duplicates. Bulk edits publish as one operation. Reverse replay visits rows in reverse write order. Conditional writes, foreign keys, the catalog instance and rollback protect against conflicting edits and late failures. A playlist with an unexpected new member cannot be cascade-deleted by replay. Duplication reserves a never-reused destination ID, copies its artwork identity on the identity writer, then commits the playlist. Failure can leave an unused ID and an unlisted identity for later reclamation. |
| Collection registration | Adding and removing a folder changes its registration. Restoration checks overlap, preserves the root ID, path, creation time and display name, and queues a fresh verified scan. The library retains detached identities through the session. Indexing reestablishes current Track membership and artwork ownership. Registered-source analysis admission and artifact validation continue to use their existing authorities. |
| Cue points | Each committed creation, move, name/color edit or deletion has one entry. Replay reopens and validates the recording and CUE evidence, checks its catalog, Track, interval and saved cue, and issues a fresh revision. Restoring a deleted cue retains its ID. Preview, pad triggering and moving the playhead are transport interactions. |
| Release and disc artwork | The gallery retains changed cover, role and booklet-order rows. Replay resolves the owner, verifies the content of associations it would restore, and publishes one SQLite transaction. A file replacement can prevent restoration until the matching image returns. Playlist and collection identities use their own ordered writer. It holds references to locally imported images while their choices are recoverable. |
| Analysis settings | Storage limits and parallel execution preferences compare and apply through the coordinator. Restoring a preference governs subsequent work. Existing results keep their normal eligibility, ownership and eviction rules. |
| Queue | Add, Play Next, remove, reorder, continue a disc, clear upcoming/history, shuffle and repeat run on the transport control thread. History holds a changed range, neighboring occurrence IDs and affected order settings. Replay preserves the active occurrence and checks the live cursor. Playback entering an affected span can prevent a reversal. Playing a new program, advancing, pausing and seeking remain transport actions. |
| Workspace | Panel creation, duplication, close/reopen, movement, splitting, tab order, naming, dock visibility, sizing and reset. Structural entries retain live instances for changed regions. Resize commands store the final gesture once. Panel-local state, browser visits and the transport remain with their original owners. |
| Presentation | Appearance and preset application, close-to-tray, timeline and scope, waveform axis, analyzer settings, cue and artwork views, explicit artwork pin/follow choices, Files places, sidebar order, folder recursion and grouping, release columns, table configuration and sorting. Table layout changes address the originating instance and layout context. Sorting belongs to the edited browser view. |

SQLite source observations and decoded metadata remain evidence. Undoing a mark or playlist edit restores its authored rows and leaves later verified metadata, analysis and listening records intact. Removing a collection never removes media files. Each running workspace holds a shared operating-system lock for each store. Reclamation checks for peer sessions before sweeping dormant rows or image files. An interrupted exit can leave unreferenced detached catalog rows for later reuse. Reversibility does not depend on recreating external files.

## Actions outside history

- Browse, select, filter, expand, change page, inspect a waveform or navigate artwork. The browser and viewer own their visit, selection and camera state.
- Start playback, adjust live gain or mute, select an audio device, scrub or seek. These affect the running audio session. Queue edits listed above have explicit independent commands.
- Scan or relocate files, refresh tags, analyze audio, generate caches and record listening activity. Starting, pausing, prioritizing, canceling or retrying an analysis workload controls a running job. These run independently of authored edits. The current Track metadata interface reads source evidence.
- Erase listening history, export a preset, open a file externally or perform an external filesystem operation. Privacy erasure and external file changes have no session inverse. Importing an appearance preset records the resulting appearance preference.

## Adding an editor

1. Identify the stable owner, the authored fields, and where the operation commits. Capture enough identity, ordering and provenance to reject a stale target.
2. Reserve an intent before asynchronous resolution. For a gesture, keep previews local and commit one before/after change at release. Return an empty result for a no-op.
3. Validate, mutate and read the authoritative projection within one transaction where persistence permits it. Leave later independent evidence alone. Charge variable-size history data and reject oversized atomic edits before commit.
4. Implement both directions through the owner. Publish the same domain events as the forward edit, complete the replay token after success, and return a specific failure to the listener. Keep audio callbacks and GPUI rendering free of database work.
5. Exercise repeat undo/redo, a divergent edit, a conflicting writer and the relevant native entry point. For media operations include source replacement and playback progression.
