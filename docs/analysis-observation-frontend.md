# Analysis observation frontend contract

The Music Browser shows a bounded projection of track activity and retained products. The Analysis panel manages durable requests. Both read the same coordinator. [Interaction and qualification](analysis-experience.md)

## Viewport and popover

A presented track table owns one `Query::Summary` observer for at most 128 distinct visible TrackIds. The table captures the catalog UUID with its keys. Folder navigation shares one viewport catalog lookup between Analysis and Waveform. A cataloged file or CUE chapter retains its TrackId after reveal. Unregistered rows show “Outside catalog.”

The indexed lead places running, queued or resolving work ahead of paused work, diagnostics and terminal history. The independent retained-product lookup consults the registered recipes for the exact known revision and interval. The anchor keeps its row identity. In a playlist, two entries for the same Track share the summary and open separate anchors. The inspector adds a chronological `Query::Tracks` page of up to four recent requests for that Track. Each track-level product has an indexed activity lead independent of the history cursor. The inspector reads these alongside the history page and displays retained availability separately. Repeated activations of an unfinished single-track intent reuse the same owner. Distinct scopes retain independent ownership. A failed physical-row lookup shows “Catalog lookup unavailable” and retries while the same viewport remains visible.

An explicit command wakes the readers of presented surfaces. `Observer::replace` wakes its reader on navigation. A generation fences delivery across query replacement. While presented, the observer samples the change sequence at 200 ms for track queries, one second for a request or three seconds for global totals. Equal row summaries suppress paint notifications. Hiding a surface or removing its anchor releases the corresponding observation. Opening the column or inspector reads metadata only.

## States and evidence

| Backend evidence | Presentation |
| --- | --- |
| `State::Loading` | Await the first snapshot for this view. |
| `State::Idle` | The observer is stopped. |
| `State::Unavailable(detail)` | Surface the observation error. Use `replace` to refresh it after recovery. |
| An empty track page | Show that there are no observed requests for this track. A separate consumer may hold cached output or temporary demand. |
| Unsealed request, `member: None` | Use request control and `resolution_error` to distinguish resolving, paused, canceled and a resolution failure. A new snapshot can show the member once it is bound or its binding attempt is recorded. |
| `MemberObservation.activity` | Use the member outcome and separate work state. Preserve queued, running, resolving, paused, fulfilled, unavailable, outdated, failed and canceled. Use `detail` for the diagnostic and `needs_reconciliation` to explain recovery at request scope. |
| `MemberObservation.artifact` | Show absent, partial regional metadata or committed metadata for the exact bound product. Partial coverage is still incomplete. A canceled or outdated member can have committed output history. |

`TrackRequest.output.engine()` describes the registered product and engine. When work is bound, `WorkIdentity` supplies the stored engine, producer, shared job ID and progress unit for that producer when known. Use `Activity.attempt`, `completed` and `total` together with that unit. An absent total means indeterminate progress. Progress can describe processed windows while only some chunks are committed. Treat a job ID as a shared recipe identity inside the live executor. Separate recipes can share one physical CUE pass.

A fulfilled member has committed metadata with no known member-level outdated condition. To promise that the current source or typed payload is usable now, use the existing verified source binding and typed artifact accessors on explicit demand. Every payload view owns that extra work and its cancellation. An observation can still show committed metadata until a typed payload read finds corruption or a fresh binding finds a source change.

## Global totals and request details

Use a global observer with `Query::Recent { before: None }` for newest-first management. The existing `Query::Global` provides ascending history. `GlobalObservation` returns the profile totals and the first page of durable requests. Page by the exclusive `next_after` with at most `REQUEST_OBSERVATION_PAGE` (32) requests. This includes requests from earlier catalogs in the same profile. Keep request IDs and cursors within the live executor. Use `Query::Request { catalog: request.catalog, id: request.id, after: None }` for exact `Status` and one bounded member page. The next cursor is an exclusive TrackId. Use that detail page for member diagnostics and reveal actions associated with the selected request.

| Total | Includes |
| --- | --- |
| `request_counts` | Every retained durable request, grouped by sealed state, control and whether resolution recorded an error. A request can have zero observed members. |
| `member_counts` | Existing request membership rows, grouped by requested product and member outcome. `committed` counts rows with the artifact marker, including retained historical output. One track in two requests counts twice. |
| `work_counts.jobs` | Each distinct coordinator recipe with a durable binding that retains interest, a presentation lease or a prerequisite interest, grouped by stored engine and work state. Count shared work once across owners and products. Canceling unfinished members releases their interest. Completed members may still retain their output. Exclude cache-only recipes with no owner. |
| `work_counts.needed_jobs` | The subset with at least one active interest in a missing product. This can include running, blocked or terminal work still needed by an owner. |
| `presentation_leases` | Live lease handles, including leases whose product is already committed. Several handles can share a recipe. |

These are counts of different entities and may overlap. Show counts and engine-specific work facts. A universal completion percentage or ETA has no defined meaning. Global queries scan profile metadata and refresh after changes at a three-second cadence. Request totals scan the selected request and refresh at a one-second cadence. These reads use one committed WAL snapshot. Global snapshots copy live lease metadata under the coordinator fence before doing the larger read, so playback preparation and analysis can continue.

## Commands and reveal

The browser captures the displayed scope identity or a bounded copy of selected TrackIds. `admit` persists the receipt on a worker and wakes the catalog resolver. A named scope resolves from one catalog snapshot and seals its membership. A reserved resolver slot can take a newly promoted scope while an ordinary scope is binding. A failed resolver records evidence against its generation. Retrying an interrupted unsealed scope captures fresh membership.

The panel identifies each request's scope and product before offering its eligible controls. Sealed Retry persists reconciliation intent and wakes the same pressure-aware resolver. Pause, Cancel and Release remain available while verification is running. Completion checks the request generation. Release gives up only that owner's pins. A member can reveal the exact TrackId in the active Music Browser through the catalog UUID fence. The detail page resolves names in one bounded catalog read. The panel displays logical retained and reclaimable payload bytes against the profile's storage budget. [Request and storage contracts](musical-analysis.md)
