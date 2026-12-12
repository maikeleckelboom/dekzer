# Engineering contracts

| Working on | Authority |
| --- | --- |
| Crate boundaries, application features, dependencies | [Architecture and generated graphs](architecture.md) |
| Musical identity, credit resolution, ingestion and retrieval | [Catalog](catalog.md), [search](search.md) and [glossary](../glossary.md) |
| Schema changes, admission, recovery | [Persistence](persistence.md) |
| Native layout, keyboard interaction, presentation | [Design foundations](../design-foundations.md) and [dock patch](../../vendor/README.md) |
| Waveform surfaces and Windows frame delivery | [Waveform Native](../waveform-native.md) |
| Local gates, trusted CI, installation | [Windows development](../development-builds.md) and [working agreements](../../AGENTS.md) |

## Mission storage

Retire disposable evidence at closeout. Keep regression tests and engineering decisions in source control. Use one short handoff for the revision, commands, results, limitations and any relevant executable digest or measurements. Keep a capture only when it demonstrates something the handoff cannot describe. Preserve unique research and unresolved failures.

Use these figures to prompt a review. They impose no quotas and never authorize deletion. Aim for about 2 GiB of temporary evidence per active mission and 25 MiB after closeout. Review the primary checkout's combined build directories around 60 GiB. Below 150 GiB free, compare the next build's expected needs with available space. Record why larger outputs still matter and when to revisit them.

Limit cleanup to resources the mission owns. Check concurrent sessions and active builds before cleanup and recheck ownership immediately before removal. Leave shared or uncertain outputs, active build directories and executables staged for review or installation in place until their owners confirm they are disposable.

Use the [Windows closeout checklist](../development-builds.md#mission-closeout) after each mission and review outstanding exceptions weekly during active development. These rules apply to development scratch space only. The installed player, permanent profiles, analysis, artwork and original media are outside its scope.

## Branch and worktree closeout

At mission closeout, fetch remote refs and compare local `main` with `origin/main`. Inventory local and remote branches, registered worktrees, active sessions and open pull requests. Check each retiring checkout for staged, unstaged, untracked and ignored work. Inspect branch tips and reflogs for unpublished changes. Keep `main`, active development and any work whose ownership or disposition is unclear.

Squash merges give the integrated change a new commit. Compare the reviewed tree with the squash commit, or review the selected diff and the owner's decision for a partial integration. Ancestry alone cannot establish what shipped. Intentionally discarded code needs no archive. If valuable research or unpublished work would otherwise be lost, preserve it once outside the checkout and verify recovery. Restore any new Git bundle in an empty repository.

Close superseded pull requests and remove obsolete worktrees without force. Delete completed, superseded and abandoned mission branches locally and remotely, including review and integration branches. Recheck tips before deletion and stop if they moved. Prune stale tracking refs with `git fetch --prune`. Verify the remaining branches, worktrees and main synchronization, then note any exceptions in the mission handoff.

## Ownership and publication

Each mutable domain has one writer. UI actions send intents to that owner. Events identify what changed and subscribers read its current state. A background request needs both a generation identifying the current request and a key identifying reusable results. Navigating away and back can repeat a key while invalidating a request.

Catalog workers serialize persistent changes. Superseded reads yield to newer tickets. Ordered publication prevents an older scan or edit from replacing a newer result. A durable personal edit commits before it appears in the UI. Undo and redo compare captured state with the current rows and report conflicts. Gesture histories record the press and release as one edit.

## Playback and analysis

All playback surfaces use the transport command queue. Scrubbing sends the most recent pointer intent without backing up ordinary transport commands. The render callback consumes prepared, bounded data. It performs no file I/O, allocation, blocking or unbounded traversal. Decoder workers own source reads. Position reports identify the active playback occurrence and advance from the shared presentation clock.

Persistent analysis requires a registered Track, verified source revision and exact interval. Work runs on bounded workers. Publish complete, versioned products only while the binding still applies. Durable requests retain their committed membership. Files and passive views can read committed products. A visible Grid requests missing music for the active registered Track through a revocable interactive lease. The background pause leaves interactive leases eligible. The complete pause stops all durable work. [Musical preparation](../musical-intelligence.md) The host gives caches explicit memory limits, invalidation and release paths.

## Closing the player

Close to Tray keeps the session alive. On Quit, keep the workspace visible, fence new input and cancel search. Settle accepted personal and cue edits, capture the layout and drain catalog and artwork writes. Each transport seals its command queue and supplies an ordered restoration snapshot. Replace changed workspace bytes atomically. Check listening writes before ending the voice and confirm the final checkpoint. A slow save shows a small status. A failed drain or save offers Keep open and Quit without saving.

After the exit decision, wake and join the transport, stop discovery and analysis, and join their active workers off the UI thread. Committed analysis requests recover on launch. Reclaim a writer’s retired rows under the exclusive session gate when it removed a collection. Release the workspace and native resources before quitting the event loop.

Historical mission reports and native captures remain available in the [pre-consolidation documentation tree](https://github.com/maikeleckelboom/dekzer/tree/4c65a3e81af0a5d6e7cbd13431867c33e8f7e73c/docs).
