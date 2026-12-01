# Analysis observation frontend contract

The backend supplies read-only presentation snapshots and explicit request commands. The accepted UI remains pending. Place details in a popover anchored to an optional status cell in the existing Music Browser. Use global analysis for totals and request details. Reveal affected tracks in the existing browser. [Design specification](design-foundations.md#accepted-frontend-work-awaiting-implementation)

## Viewport and popover

Use `crate::analysis_observation::Observer` with `Query::Tracks`. Take the catalog UUID from `Store::catalog_instance()` on the same store and view generation that supplied the TrackIds. A detached row without a catalog TrackId has no catalog-backed status. Key results by `TrackKey { catalog, track }`. Keep the cell anchor's existing row identity so two playlist occurrences can share analysis and open independent anchors.

- Keep one observer per presented viewport. Deduplicate visible TrackIds and pass at most `analysis_core::TRACK_OBSERVATION_WINDOW` (128). Use `before: None` and `page_size: 1` for the latest related request per track. Each requested track returns one result, including empty results. An empty page means no matching durable request observation. Show the cell as status of the latest request.
- Open a separate observer with the selected track and up to `TRACK_OBSERVATION_PAGE` (8) requests. The newest request ID comes first. `next_before` is an exclusive cursor for older requests of that track. Discard old pages when the selection or catalog changes. Each page is live for its own query and sequence. Pages from different sequences can reflect different instants.
- Scope declarations make explicitly selected tracks visible while resolution is pending, including when it fails before binding. Disc, release, playlist, collection and library scope membership appears as the resolver observes it. Temporary presentation leases are counted globally. They carry shared recipe and product identity and cannot identify a logical track.

Open with `Observer::open(query, app)`. Observe the entity via GPUI and read `Observer::state()`. Use `replace(query, cx)` when the visible set, page or selected owner changes. Drop the observer and subscription on dismissal or call `stop(cx)` when retaining a hidden panel. The observer coalesces changes with one read in flight, uses a weak entity for delivery and discards results from older generations. Track reads sample the coordinator's change sequence at 200 ms intervals while presented. The observer opens no media, reads no payloads, and submits no requests or leases.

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

Use a global observer with `Query::Global { after: None }`. `GlobalObservation` returns the profile totals and the first page of durable requests. Page by the exclusive `next_after` with at most `REQUEST_OBSERVATION_PAGE` (32) requests. This includes requests from earlier catalogs in the same profile. Keep request IDs and cursors within the live executor. Use `Query::Request { catalog: request.catalog, id: request.id, after: None }` for exact `Status` and one bounded member page. The next cursor is an exclusive TrackId. Use that detail page for member diagnostics and reveal actions associated with the selected request.

| Total | Includes |
| --- | --- |
| `request_counts` | Every retained durable request, grouped by sealed state, control and whether resolution recorded an error. A request can have zero observed members. |
| `member_counts` | Existing request membership rows, grouped by requested product and member outcome. `committed` counts rows with the artifact marker, including retained historical output. One track in two requests counts twice. |
| `work_counts.jobs` | Each distinct coordinator recipe with a durable binding that retains interest, a presentation lease or a prerequisite interest, grouped by stored engine and work state. Count shared work once across owners and products. Canceling unfinished members releases their interest. Completed members may still retain their output. Exclude cache-only recipes with no owner. |
| `work_counts.needed_jobs` | The subset with at least one active interest in a missing product. This can include running, blocked or terminal work still needed by an owner. |
| `presentation_leases` | Live lease handles, including leases whose product is already committed. Several handles can share a recipe. |

These are counts of different entities and may overlap. Show counts and engine-specific work facts. A universal completion percentage or ETA has no defined meaning. Global queries scan profile metadata and refresh after changes at a three-second cadence. Request totals scan the selected request and refresh at a one-second cadence. These reads use one committed WAL snapshot. Global snapshots copy live lease metadata under the coordinator fence before doing the larger read, so playback preparation and analysis can continue.

## Commands and reveal

- For an explicit action to analyze the selected track, call `submit_track(TrackKey, token, output, app)`. Use a unique operation token and reuse it for retrying the same submission. This creates a durable `Scope::Track` request for exactly that track. It will continue if the popover closes.
- Show Pause, Resume, Cancel, Retry and Release on a request surface after identifying the full scope and output. Call `control_request(&RequestInfo, RequestAction, app)` with the displayed request information. Track details can open the related request for these actions. Operations act on the whole request and preserve other owners' interests. Retry uses catalog reconciliation and can requeue shared work. Unsealed Resume restarts resolution. Release relinquishes the request's retention pins. Requests from another catalog remain visible and their controls are unavailable here.
- Await each command result and show scope and any error. The adapter runs one explicit command or startup recovery at a time. A busy result is recoverable by trying again after the current command. Dropping the reply task leaves the explicit request command running. Use an observer refresh to recover a read error and request Retry to recover failed or outdated work.
- For reveal, use the active browser from `Router::active()`. Call `browser.reveal_track(track, Some(catalog), router, window, cx)` through its entity. If no browser is active, use the existing “Open a Music Browser to show this track.” notification. The existing navigation generation, catalog fence and current track lookup handle stale selections and missing media. A global member page can reuse this for each reveal action.

The adapter supplies no cell layout, popover content design or animations. The headless contracts and the Windows observer journey cover data and lifetime behavior. The frontend mission owns the visible interaction and accessibility checks.
