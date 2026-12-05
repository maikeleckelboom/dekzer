# Analysis observation frontend contract

The Music Browser shows a bounded projection of track activity and retained products. The Analysis panel shows unfinished workloads and actionable problems. Both read the same coordinator. [Interaction and qualification](analysis-experience.md)

## Viewport and popover

A presented track table owns one `Query::Summary` observer for at most 128 distinct visible TrackIds. The table captures the catalog UUID with its keys. Folder navigation shares one viewport catalog lookup between Analysis and Waveform. A cataloged file or CUE chapter retains its TrackId after reveal. Unregistered rows report waveform preview availability. Visible loose files are observed by path and authored interval. Their rows show active preview or playback preparation. Stop withdraws the observed background preview leases for that file or chapter across views. Playback and explicit library workloads retain their own interests.

The indexed lead places running, queued or resolving work ahead of paused work, diagnostics and terminal history. The independent retained-product lookup consults the registered recipes for the exact known revision and interval. The anchor keeps its row identity. In a playlist, two entries for the same Track share the summary and open separate anchors. The inspector adds a one-request `Query::Tracks` page for that Track. It uses only the indexed activity lead of each track-level product, which is independent of the history cursor, and displays retained availability separately. Repeated activations of an unfinished single-track intent reuse the same owner. Distinct scopes retain independent ownership. A failed physical-row lookup shows “Status unavailable” and retries while the same viewport remains visible.

An explicit command wakes the readers of presented surfaces. `Observer::replace` wakes its reader on navigation. A generation fences delivery across query replacement. While presented, the observer samples the change sequence at 200 ms for track queries, one second for workloads and two seconds for a problem page. Equal row summaries suppress paint notifications. Hiding a surface or removing its anchor releases the corresponding observation. Opening the column or inspector reads metadata only.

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

## Workloads and problems

The Analysis panel uses one `Query::Workloads` observer. `WorkloadsObservation` pages unfinished workloads in execution order with the prioritized one first, and settled problems newest first. Each group returns its full count and up to 24 entries. One read under the coordinator database lock resolves the requested pages, paused count, whole-library batch and inspected request. Request detail follows the catalog and durable ID across page changes and settlement. Each captured scope keeps its own unresolved problems through subsequent submissions. Finished work without problems is not observed. The snapshot also carries the global pause, parallel and playback-pressure and storage-admission state, at most eight tracks computing now, the retained payload and the current storage budget.

A workload is a scope and its product plan, named by its first request. `WorkloadProgress` counts tracks, not request rows. A track is complete when every product of the plan is committed. A problem outranks running work, running outranks waiting and paused, and a canceled product leaves the track canceled. `results`, `results_pending` and `results_total` count product members for a smooth fraction and a rate. `bound` counts actual membership inserts, including unavailable tracks. `discovered` is the catalog snapshot size the resolver reported while it binds the scope. `reused` counts tracks whose products were all committed before the workload bound them. `products` gives each product of the plan with its committed and total members, in plan order.

The writer maintains these counters with temporary triggers on the existing per-track rank index. Each rank change recomputes one track from its workload's rows with key seeks and moves it between stored states, independent of trigger order. The counters are rebuilt from durable membership when the store opens. Reading workloads therefore costs a few indexed reads per workload, independent of workload size. The job-change trigger joins changed jobs to their members with the changed jobs as the outer loop. Binding keeps its per-track statements prepared, because preparing one compiles every observation trigger it fires. With both, the ignored scale test binds 50,000 tracks for all three products, a tenth of them unavailable, in about 30 s. Its slowest workload read takes 2 ms. `Query::Problems { workload, after }` pages up to 32 problem tracks through an index on rank. It reports one reason per track with its stored diagnostic.

`observe_global` and `observe_request` remain the coordinator's profile and request diagnostics for tools and tests. Their totals count different entities and may overlap.

## Commands and reveal

The browser captures the displayed scope identity or a bounded copy of selected TrackIds. `admit` persists the receipt on a worker and wakes the catalog resolver. A named scope resolves from one catalog snapshot and seals its membership. A reserved resolver slot can take a newly promoted scope while an ordinary scope is binding. A failed resolver records evidence against its generation. Retrying an interrupted unsealed scope captures fresh membership.

Repeating a scope command while the same scope and product plan is unfinished returns that workload and resumes it if paused. **Analyze … Next** places the workload in the single priority slot. The panel controls the whole workload by its first request: Pause, Resume, Stop (cancel), Retry and Dismiss (cancel the remaining problems). Sealed Retry persists reconciliation intent and wakes the same pressure-aware resolver. Completion checks the request generation. Results already committed stay retained. A problem track can reveal the exact TrackId in the active Music Browser through the catalog UUID fence. The detail page resolves names in one bounded catalog read. The storage limit applies to later reservations at once and persists in the profile's analysis settings. [Request and storage contracts](musical-analysis.md)
