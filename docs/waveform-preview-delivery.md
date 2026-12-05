# Waveform preview delivery

Analysis Core owns the committed compact spectral preview. Its recipe identifies the full audio digest and scheme, selected stream and timeline, exact frame interval, and current producer. The compact product already contains Waveform Native’s thumbnail. Painting projects its bins to the current physical column width. The view and its layout never enter the recipe.

The catalog owns the association from a Track to an observed audio revision and authored interval. Library pages and playlist entries carry that association in their row snapshots. Folder browsing can use it when the catalog still matches the source locator and CUE interval. Analysis Core restores matching products using its existing job and artifact manifests. The stored default-stream binding supplies the timeline needed to interpret CUE ticks. Existing Dekzer profiles used default stream selection. New jobs record explicit selection when applicable without changing the product recipe or rewriting existing artifacts.

## What the preview represents

- **Last-known** evidence matches the audio and interval in the presented catalog snapshot. **Waveform ready** indicates that this preview can be painted. A physical edit can precede the catalog’s observation of it.
- **Freshly verified** evidence comes from opening the current physical source through Media Core and binding the selected stream and timeline. Cold catalog analysis also verifies the CUE association where applicable. Source-accurate operations retain their verification paths.
- **Historical** evidence belongs to a prior audio revision or interval. The analysis store can retain it for other matching tracks, requests, or the return of the original media. A newly indexed association only requests evidence for its own revision and interval.
- **Outdated** applies when a current-source bind discovers that audio or the CUE program differs from the indexed association. A scan reconciles that association. An indexed missing track or a known offline collection has an unavailable cell. A file can become inaccessible between catalog observations without revoking its musical evidence.

Rescans still verify source bytes, including edits that preserve size and modification time. A relocation or supported descriptive metadata edit can keep the same audio identity. A changed audio revision, edited CUE interval, or retired analysis producer cannot supply an obsolete waveform to the new association. Catalog page refreshes replace their associations together with their rows. Detached playlist rows use their catalog snapshot for browsing and retain the existing checks for playback and queue actions.

## Work and residency

Visible demand is submitted in bounded batches. Analysis Core checks a shared memory cache, batches store misses under one database acquisition, and validates each compact artifact before reuse. Browsers and repeated entries share immutable decoded thumbnails. Repeated CUE requests reuse the stream manifest in the batch, and equivalent intervals can share one decoded recipe. The profile keeps up to 256 cache entries and the table retains only results it is displaying. The cache holds no original media handles or durable artifact pins. An evicted durable artifact can still be displayed by a valid resident copy until memory reclaim or restart. A corrupt payload discovered on disk is withdrawn by Analysis Core.

Ready products are delivered ahead of verification and cold analysis. Browsing defaults to Analyzed Only. A missing preview stays idle until playback or explicit preparation supplies it, or the listener enables On Demand. Only a visible Waveform column can request fresh previews under On Demand. The Analysis column observes work and can stop a loose file’s background previews. Cold admissions use the existing scheduler limits. The profile permits two concurrent preview-binding groups and releases their source pins before waiting for analysis. Compatible CUE jobs are admitted in the same bounded group. Superseded views cancel their demand. Analyzed-only views recheck misses when the same Analysis Core coordinator reports a change.

Unregistered folder tracks without a matching catalog observation still use verified source binding. Their path alone has insufficient history to select committed audio across physical replacement. Established collection scans, playback, and unrelated metadata work can still open media while previews are being restored.

## Windows qualification

The comparison used isolated profile copies, silent audio, a private desktop at 144 DPI and optimized qualification builds. The Hardcore copy held the 36-entry playlist and its existing analysis store. The larger fixture held 640 distinct analyzed four-second recordings. A screenshot and the table’s accessibility state established that the visible preview cells had settled.

| Workload | Accepted #77 | Persistent delivery |
| --- | ---: | ---: |
| Hardcore, initial 15 painted cells | 4.74 s | 0.88 s |
| Hardcore, 15 painted cells after returning from another playlist | 4.75 s | 0.93 s |
| Hardcore, 15 painted cells after restart | 4.38 s | 0.84 s |
| Hardcore, 30 painted cells across two browsers | 4.78 s | 0.83 s |
| 640-track sweep, elapsed | 18.94 s | 19.09 s |
| 640-track sweep, process CPU | 3.78 CPU-s | 2.72 CPU-s |
| 640-track sweep, process read volume | 172.3 MB | 73.9 MB |

Hardcore’s single-browser return went from 15 committed product reads through verified source bindings to 15 resident hits and zero persistent product reads. Two browsers shared 15 stored reads instead of reading 30 products. A restart read 15 compact records totaling 569,340 bytes. The larger sweep reached 256 entries and 1,280,000 bytes of decoded thumbnail data. The return dispatch crossed the eviction boundary and reloaded 15 records, totaling 556,020 bytes, without admitting analysis. The accepted return dispatched 56 verified restores. Both builds painted the returned first page. Neither benchmark admitted new analysis.

The timings are individual samples and include native observation overhead. The read volume is process-wide and includes scanning and metadata. The accepted trace establishes that each verified restore reopened the source at least once. It does not isolate exact source-open counts or hashing bytes. Catalog preview restoration in the new trace made zero source bindings. At the end of the larger sweep the process working set measured 127.2 MiB on the accepted build and 124.0 MiB on persistent delivery. Hardcore’s navigation checkpoint measured 144.3 and 150.0 MiB respectively. The cache’s measured payload size is the attributable bound. Whole-process memory is sensitive to which other startup work is active at capture.

The native waveform-library journey checked pixel restoration on distant return, a replacement’s committed digest and painted row, independent browsers, retry and cancellation, and CUE playback and zoom. The playlist journey also restored identical pixels while Windows denied source opens, restored them after restart, and painted them again after hiding and restoring the column.
