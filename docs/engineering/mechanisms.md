# Existing mechanisms

Dekzer already uses different mechanisms for different constraints. Every
entry here is **Exists**: preserve it, reuse it, and do not replace it with
a more uniform abstraction. The architecture review proposed several such
replacements; each would have removed a guarantee listed here.

Paths are relative to the repository root. Each entry
names its implementation, the existing tests that prove it, and the limits
of that evidence. Native qualification scripts live in `tools/`; a script's
existence does not prove that its latest run passed. Before a mission
changes a mechanism, refresh these references at the mission's base and run
the named tests.

## Choosing a mechanism

| Situation | Use |
| --- | --- |
| A library read that a newer view request supersedes | [Library worker and `Ticket`](#library-worker-and-ticket) |
| Applying catalog results in the order requests were made | [Catalog publication chaining](#catalog-publication-chaining) |
| A persistent, undoable edit of personal data | [Edit capture and replay](#edit-capture-and-replay) with [history and intents](#history-and-intents) |
| Background writes that must commit in user order | [`WriteOrder`](#writeorder) |
| Any playback control from any surface | [Transport command queue](#transport-command-queue) |
| Deciding whether a playback presentation is still the same | [`PlaybackIdentity`](#playbackidentity) |
| Drawing the moving playhead | [Presentation clock](#presentation-clock) |
| A continuous gesture such as scrubbing | [Out-of-band scrub control](#out-of-band-scrub-control) |
| Anything that runs inside the output callback | [Output callback and renderer handoff](#output-callback-and-renderer-handoff) |
| Durable work derived from a file's content | [`VerifiedSource`](#verifiedsource) |
| Admitting or publishing analysis | [Analysis admission and publication](#analysis-admission-and-publication) |
| Track identity across rescans, moves and edits | [Stable Track identity](#stable-track-identity) |
| Waveform evidence in memory | [Waveform evidence store](#waveform-evidence-store) |
| Decoded artwork in memory | [Artwork residency](#artwork-residency) |
| Files referenced by database rows | [Image publication protocol](#image-publication-protocol) |
| Opening or creating a database | [Schema refusal](#schema-refusal) and [persistence](persistence.md) |
| Maintenance that other processes must not observe | [Session locks](#session-locks) |
| Saving and restoring the workspace | [Workspace snapshot](#workspace-snapshot) |
| A directory walk the requester may abandon | [Discovery cancellation](#discovery-cancellation) |

## Library worker and `Ticket`

[`crates/library/src/store/worker.rs`](../../crates/library/src/store/worker.rs)

- One connection per worker thread. Jobs run in the order sent, so a query
  issued after a like sees the like.
- `Ticket` is a shared `AtomicU64` generation advanced by `fetch_add`. A
  64-bit counter cannot wrap in practice, but there is no checked
  exhaustion policy; do not describe it as mathematically unrepeatable.
- Submitting a newer request removes queued jobs of the same ticket. A
  stale job is skipped when dequeued. A running query is interrupted
  through the SQLite progress handler.
- The mailbox holds at most 128 jobs. A full mailbox refuses with "The
  library is busy. Try the action again."
- `drain()` is a FIFO barrier admitted like any other job, so it can also
  be refused when the mailbox is full. Quit propagates that failure; keep
  it truthful. `independent()` opens a separate connection that shares the
  session lease. `when_alone()` runs maintenance only when no peer process
  holds the library.

**Use when** a view issues library reads that newer requests supersede. At
publication, require both `ticket.is_current(generation)` and that the
requested key still matches the view's state, as the Music Browser does.
Dropping the GPUI task stops the continuation, not the worker's job, and
says nothing about whether the data is current.

**Evidence:** `replacing_pending_queries_keeps_the_new_read_after_an_intervening_edit`
and `a_superseded_scan_cannot_publish_after_root_removal_or_a_new_scan`
([`crates/library/src/store/tests.rs`](../../crates/library/src/store/tests.rs)). **Gap:** no test of
`drain` against a saturated mailbox.

## Catalog publication chaining

[`Catalog::request`](../../src/catalog.rs)

Each catalog request awaits the previous publication before applying its
own, so results apply in submission order. Edit failures are reported to
the editing history and shown as a notice.

**Evidence:** `completed_physical_mark_writes_publish_every_transition_in_input_order`
([`src/catalog.rs`](../../src/catalog.rs)).

## Edit capture and replay

[`crates/library/src/store/edits.rs`](../../crates/library/src/store/edits.rs),
[`crates/library/src/store/playlist_edits.rs`](../../crates/library/src/store/playlist_edits.rs)

- `Store::capture` opens `BEGIN IMMEDIATE` and installs temporary triggers
  that record the before and after image of every changed row of the
  authored tables (likes, ratings, collection names), including cascades
  and bulk renumbering. Playlists use `capture_playlist` snapshots.
- `Store::replay` applies the images with compare-and-set. If any row
  differs from the expected image, the replay fails with "This item has
  changed since the edit."
- Replay refuses deltas from another library instance ("This edit belongs
  to another library."), which prevents undo across a library reset.
- An edit larger than 16 MiB is refused as too large to undo.

Edits are **confirmed first**: the catalog publishes marks only after the
transaction commits. Capturing rows covers cascades that hand-written
inverse operations would miss.

**Evidence:** `catalog_edit_replays_exact_occurrences_and_rolls_back_on_conflict`
and `playlist_replay_guards_empty_gaps_and_merges_disjoint_order_changes`
([`crates/library/src/store/tests.rs`](../../crates/library/src/store/tests.rs)). **Limit:** undo lasts
for the session; it is not persisted across restarts.

## History and intents

[`src/editing.rs`](../../src/editing.rs)

- `editing::begin` reserves an undo position at the moment of user intent,
  so slow worker replies cannot reorder unrelated edits.
- `Intent::commit` records the entry only after the write succeeded.
  Dropping an intent after a failure leaves both stacks unchanged.
- A failed undo or redo (`Replay` dropped) restores the entry and records
  the failure.
- `submitted_after` keeps one owner's inverses in FIFO submission order.
- At most 64 entries and 16 MiB are retained.
- `drain` waits at quit for every accepted intent and reports a failed
  write.

**Evidence:** `reservations_failures_divergence_and_budget`,
`outstanding_redo_and_new_edits_settle_before_shutdown` and
`closing_reports_a_failed_write_after_all_accepted_intents_settle`
([`src/editing.rs`](../../src/editing.rs)).

## `WriteOrder`

[`src/editing.rs`](../../src/editing.rs)

Owners using the GPUI background pool reserve their write order on the
foreground thread. Waiting for a predecessor occupies no worker thread.

**Evidence:** `background_writes_keep_submission_order_even_when_polled_backwards`.

## Transport command queue

[`Commands::enqueue`](../../crates/audio/src/lib.rs)

- Every control path (window, tray, media keys) sends commands to one
  FIFO queue, so they never disagree about what is playing.
- Only **adjacent** commands of the same kind replace each other: volume,
  seeks, program seeks and output selection. Any transport or queue command
  seals the queue position before it, so ordering is preserved.
- Seeks are scoped to the queue entry. A seek issued for one track can
  never apply to the next.
- A preparation `Ticket` interrupts superseded preparation. A separate
  play-request generation rejects stale play requests.
- The channel is bounded. A full queue refuses with "Playback controls are
  busy."
- `snapshot` places a receipt behind every command accepted before quit.

Do not move volume or seek into atomics outside this queue. That would lose
their order relative to Play and Restore and lose seek scoping.

**Evidence:** `seek_bursts_coalesce_without_crossing_transport_actions`,
`verified_cue_seek_cannot_overtake_a_newer_seek_on_the_same_occurrence` and
`shutdown_receipt_includes_pending_queue_edits`
([`crates/audio/src/tests.rs`](../../crates/audio/src/tests.rs));
`tools/qualify_transport.py`. **Limit:** tests and silent timings do not
establish audible latency on physical devices.

## `PlaybackIdentity`

[`crates/audio/src/lib.rs`](../../crates/audio/src/lib.rs)

A composite identity of queue entry, occurrence, seek revision, voice and
queue revision. `continues`, `same_occurrence` and `same_queue_occurrence`
decide whether presentation state still applies. Use it instead of
comparing track IDs or paths.

## Presentation clock

[`Presentation`](../../crates/audio/src/lib.rs), [`crates/audio/src/clock.rs`](../../crates/audio/src/clock.rs)

The playhead is computed from a shared clock at paint time
(`Presentation::position(at)`). It is not published as entity
notifications. Observers that do re-render filter first, as the shell does
for the presented timeline. Source frames, program time and display
prediction are distinct coordinates.

**Evidence:** `interrupted_publication_never_exposes_mixed_time_and_position`
and `prediction_is_limited_by_decoded_source_and_ends_on_starvation`
([`crates/audio/src/clock.rs`](../../crates/audio/src/clock.rs));
`mixed_rate_program_round_trips_every_decoded_frame_and_excludes_eof`
([`crates/library/src/timeline/tests.rs`](../../crates/library/src/timeline/tests.rs)).

## Out-of-band scrub control

[`crates/audio/src/scrub.rs`](../../crates/audio/src/scrub.rs)

Scrub gestures travel through a shared `scrub::Control`, not the command
queue. This is the one place where continuous input bypasses the FIFO, and
it is the model for future high-frequency controls.

**Evidence:** `scrub_keeps_queue_occurrences_and_listening_separate_until_release`
([`crates/audio/src/tests.rs`](../../crates/audio/src/tests.rs));
`tools/qualify_waveform_scrub.py`.

## Output callback and renderer handoff

[`crates/audio/src/output.rs`](../../crates/audio/src/output.rs),
[`crates/audio/src/output/callback.rs`](../../crates/audio/src/output/callback.rs)

Dekzer owns the output device and its real-time callback. Kira supplies the
mixer.

- `OutputBackend` implements Kira's `Backend`. It opens one explicit CPAL
  stream at a time; discovery and opens run on the route worker.
- Kira's `Renderer` travels inside a boxed `Program` through a one-slot
  single-producer, single-consumer ring into the callback, which adopts it
  at the start of a buffer. A prospective stream renders silence until its
  first callback succeeds and the transport commits the route.
- When CPAL retires the callback, its `Drop` pushes the inbox, including any
  unread `Program`, back through a second one-slot ring. The owner recovers
  the renderer even if the device died between assignment and the next
  callback, so the renderer is never dropped on the audio thread.
- The callback reports through atomic counters and a bounded ring of CPU
  ratios that drops samples when full.
- On the audio thread run the callback adapter and Dekzer's Kira `Sound`
  implementations (`Bus`, `Audition`, `ObservedSound`). Decoders
  (`PlaybackReader`, `ObservedDecoder`) feed Kira's streaming sounds and do
  not run in the callback.

Restructure this only for a specific unmet use case or a measured
limitation; keep the handoff and return protocol either way.

**Evidence:** `candidate_failure_and_retirement_before_first_use_preserve_the_same_voice`
and the ignored hardware test `silent_wasapi_handoff`
([`crates/audio/src/output/tests.rs`](../../crates/audio/src/output/tests.rs));
`qualification_tap_reads_full_level_while_every_output_sample_is_zero`
([`crates/audio/src/tests.rs`](../../crates/audio/src/tests.rs));
`tools/qualify_audio_output.py`. **Gap:** no allocation or deallocation
trap covers the callback, and the simulated handoff does not cover every
native teardown path.

## `VerifiedSource`

[`crates/media_core/src/revision.rs`](../../crates/media_core/src/revision.rs)

- On Windows the file is opened with a share mode that denies writes and
  deletion, for existing and future handles. Elsewhere readers use a
  private snapshot.
- `ContainerRevision` is SHA-256 over every byte. `AudioRevision` uses a
  format-specific scheme (`flac-audio-sha256-v2` and others) that excludes
  qualified descriptive content such as pictures. Tags that change how the
  audio is interpreted, and unrecognized content, still change it.
- Reopening checks the native file object. `revalidate_while` runs again
  before publication.
- A bounded cache of 16 live leases avoids rehashing.

Playback deliberately uses the cheaper `MediaSource::open`. Do not extend
verification to playback, and do not relax the deny-delete share mode.

**Evidence:** `container_revision_reads_the_middle_and_resists_competing_writers`
and `mp3_picture_edits_preserve_verified_audio_but_timeline_tags_and_frame_edits_change_it`
([`crates/media_core/tests/revision.rs`](../../crates/media_core/tests/revision.rs));
`windows_verification_reuse_and_disjoint_rewrites`
([`crates/media_core/src/revision/reuse_tests.rs`](../../crates/media_core/src/revision/reuse_tests.rs)).
**Limit:** the Unix snapshot test and the ignored NTFS test have different
platform gates.

## Analysis admission and publication

[`crates/analysis/src/admission.rs`](../../crates/analysis/src/admission.rs),
[`crates/analysis/src/worker.rs`](../../crates/analysis/src/worker.rs),
[`crates/analysis/src/store.rs`](../../crates/analysis/src/store.rs)

- Library membership is checked inside the analysis transaction through the
  `analysis_registered` SQL function, backed by the host's
  `LibraryMembership`.
- Durable owners and playback leases are checked before recovery,
  execution and publication. Unfinished bindings are withdrawn when
  membership disappears.
- The source is revalidated before commit.
- Results are keyed by content, stream, interval and producer. On open,
  jobs whose producer (or a prerequisite's producer) changed become
  outdated.
- Opening recovers interrupted work (running jobs return to the queue).
- Storage budgets, a free-space reserve, pause and foreground pressure
  bound the work. Observers poll a change sequence (`wait_for_change`).

The test catalog `FixtureCatalog` admits everything. It runs the same
executor plumbing, but real admission is proven by the host-membership
tests. Keep both layers.

**Evidence:** `detached_owners_cannot_admit_or_recover_work_for_a_shared_recipe`
and `revoked_playback_lease_cannot_run_a_globally_paused_durable_owner`
([`crates/library/src/store/analysis_requests/tests.rs`](../../crates/library/src/store/analysis_requests/tests.rs));
`shared_requests_leases_and_catalog_generations_survive_restart` and
`interrupted_attempt_recovers_and_mid_commit_failure_publishes_neither_product`
([`crates/analysis/tests/lifecycle.rs`](../../crates/analysis/tests/lifecycle.rs));
`tools/qualify_analysis.py`. Producers now include `media_core::DECODE_REVISION`
in every key, including revision 1 (see
[persistence](persistence.md#analysis-products-and-caches)).

## Stable Track identity

[`crates/library/src/store/index.rs`](../../crates/library/src/store/index.rs),
[`docs/library-identities.md`](../library-identities.md)

Track and file identities survive rescans, sheet edits, tag corrections and
verified moves. A path or prefix alone never transfers personal ownership.
Playlist entries have their own identities, so repeated occurrences stay
distinct. `ON DELETE RESTRICT` keeps referenced rows.

**Evidence:** `identities_survive_rescans_sheet_edits_and_verified_moves`,
`tag_corrections_moves_and_same_path_replacement_keep_personal_ownership`
and `stale_playlist_keys_cannot_target_another_occurrence`
([`crates/library/src/store/tests.rs`](../../crates/library/src/store/tests.rs));
`rows_with_user_data_cannot_be_deleted`
([`crates/library/src/schema/tests.rs`](../../crates/library/src/schema/tests.rs)).

## Waveform evidence store

[`src/waveform/detail.rs`](../../src/waveform/detail.rs)

Waveform Native's `EvidenceStore` owns a byte `Budget`, `Reservation`s and
visible residency per evidence class. A generation change retires old
evidence and fences in-flight reads. Verified audio revisions guard detail.

**Evidence:** `normal_replacement_retires_residency_and_rejects_late_work_without_disturbing_another_source`
and `identities_follow_active_and_idle_evidence_and_are_never_reused`
([`src/waveform/detail.rs`](../../src/waveform/detail.rs)).

## Artwork residency

[`src/artwork/residency.rs`](../../src/artwork/residency.rs)

Each presented rendition holds a lease (a GPUI entity). Visible renditions
stay resident. Released ones move to an idle LRU of at most 16 MiB and 256
entries.

The waveform and artwork residencies have different owners and units. Do
not merge them into one shared abstraction.

**Evidence:** `idle_rasters_and_negative_results_have_independent_byte_and_entry_limits`.

## Image publication protocol

[`crates/library/src/identities/store.rs`](../../crates/library/src/identities/store.rs)

- A file is written, flushed and renamed into place before the transaction
  that refers to it commits. A crash leaves at most an unreferenced file.
- An existing image is reused only if its file still holds exactly that
  content.
- Reclamation marks an unreferenced image in one transaction, never refers
  to it again, then deletes the file and the row under a writer lock.
  Interrupted reclamation finishes on the next open.

Use this protocol for every file a database row refers to.

**Evidence:** `sqlite_commit_failure_preserves_the_published_reference_and_file`,
`delayed_reclaimer_cannot_unlink_a_republished_filename` and
`past_image_choices_survive_peer_maintenance_and_release_after_eviction`
([`crates/library/src/identities/store/tests.rs`](../../crates/library/src/identities/store/tests.rs)).
**Limit:** fault injection, not power-loss testing.

## Schema refusal

[`crates/schema_migrations/src/lib.rs`](../../crates/schema_migrations/src/lib.rs),
[`crates/library/src/schema.rs`](../../crates/library/src/schema.rs),
[`crates/analysis/src/schema.rs`](../../crates/analysis/src/schema.rs)

A store this build cannot open, whether older, newer, foreign or from
before the clean baseline, is refused without writing to it. An empty store
runs its migration chain, each migration inside one `BEGIN IMMEDIATE`
transaction that rechecks the version, so concurrent first opens create it
once. The switch to write-ahead logging comes first and is retried while
another connection holds the file mid-switch, because SQLite refuses that
case without waiting. The catalog, listening and identity connections all
open the library store through the same chain.

**Evidence:** `refusals_leave_the_file_unchanged`,
`other_stores_are_refused_without_changing_them`,
`other_schemas_are_refused_unchanged`,
`concurrent_file_opens_create_one_store` and
`concurrent_catalog_and_history_startup_creates_the_current_schema_once`.

## Session locks

[`crates/library/src/store/session.rs`](../../crates/library/src/store/session.rs)

Every process opening a library holds a shared lock on
`dekzer-library.sessions.lock`. `when_alone` upgrades to an exclusive lock
through `dekzer-library.sessions-gate.lock` and runs its job only if no peer
is present. A crash releases both locks. The identity ledger holds its own
lease, `identity-sessions`: file locks belong to handles, so one process
holding two leases of one name could never be alone.

The library store opens before its session lock is taken, so `when_alone`
cannot by itself exclude peers from a schema upgrade (see
[persistence](persistence.md#the-runner)). Until in-app upgrades exist an
older store is refused, so no participant upgrades in place.

**Evidence:** `maintenance_waits_until_no_peer_can_replay`.

## Workspace snapshot

[`src/workspace/snapshot.rs`](../../src/workspace/snapshot.rs)

- Saves write a temporary file, `sync_all`, then rename it over
  `workspace-v1.json`. A late snapshot cannot overwrite the shutdown save.
- An unreadable file is preserved as `workspace-recovered-*.json` and a
  fresh workspace opens with a notice.
- A workspace lock prevents two instances sharing a workspace file. A second
  instance falls back to another file with a notice.
- Missing fields fall back to defaults. A layout of another version is not
  restored, and the fallback does not preserve it.

**Evidence:** `late_snapshot_cannot_overwrite_shutdown`,
`corrupt_bytes_survive_recovery_and_subsequent_saves` and
`concurrent_sessions_cannot_replace_each_others_workspace`
([`src/workspace/snapshot.rs`](../../src/workspace/snapshot.rs));
`only_a_layout_of_this_version_is_restored` ([`src/workspace/shell.rs`](../../src/workspace/shell.rs)).

## Discovery cancellation

[`crates/library/src/discovery.rs`](../../crates/library/src/discovery.rs)

A scan owns its directory stack and publishes batches. Replacing its
receiver cancels the walk, including a producer waiting on a slow
interface. Batch thresholds are checked after each complete folder, so a
single large folder can exceed them, and a blocked operating-system call is
not interrupted.

**Evidence:** `closing_receiver_releases_backpressured_walk`
([`crates/library/src/discovery/tests.rs`](../../crates/library/src/discovery/tests.rs)).

## Shutdown order

[`Shell::quit`](../../src/workspace/shell.rs)

1. The editing history settles every accepted intent.
2. The workspace snapshot is captured.
3. Cue point edits, the library worker's drain and the identity ledger's
   drain are awaited.
4. The transport queue snapshot is taken behind every accepted command.
5. The workspace file is committed with that snapshot.
6. Listening sessions finish with a 5 second timeout, and the transport
   shuts down off the interface thread.

Any failure along the way is reported, not discarded.

## Listener loops

Long-lived `cx.spawn` loops that update a `WeakEntity` and exit when the
update fails (for example the player's transport listener in
[`src/playback/player.rs`](../../src/playback/player.rs)) may be detached. Request tasks are
always stored by the state that awaits them.
