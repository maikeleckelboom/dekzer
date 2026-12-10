# Progressive collection ingestion

A newly registered collection can supply playback before the scanner has visited its last directory. The catalog worker writes playable programs on its own SQLite connection. Each browser retains its filter, sort, selection, history and viewport anchor. A committed batch refreshes the ordered keys of affected views and keeps resident Track metadata. Playback owns its queue snapshot and opens the selected source independently.

## Publication boundaries

- The first deduplicated CUE program can commit during traversal. A recording needs a verified container and audio identity, a selected decodable stream with a known frame count, and a nonempty Track interval inside that stream. The scanner checks the first decoded block. The playback reader still binds and seeks the selected recording when the listener plays it.
- Whole-file Tracks wait for the recursive CUE inventory. A later sheet can cover a file found in an earlier directory. Once a program is eligible, later commits collect about 256 Tracks or 650 ms of work, keeping an authored program together. Progress delivery has its own cadence. Neither cadence bounds the time required to verify one large recording.
- Discovery counts observed audio files and CUE sheets. Source verification counts distinct recordings. Indexed Tracks include already committed items. Newly available Tracks count additions published by this scan. Analysis has its own product and workload counts.
- Known anchors and possible relocation candidates go through reconciliation. A write-lock check prevents an early publication from taking over a detached personal item that another connection just adopted. Missing-file transitions, relocation matches and destructive release regrouping require a complete inventory. A disconnected root or stale scan generation cannot commit those transitions.
- An incomplete walk can still publish a newly verified whole recording. A malformed sheet reserves its readable `FILE` targets, including references into other folders. When the sheet cannot be read or a declaration cannot be resolved, recordings directly in its folder also wait. An unreadable directory leaves other visited folders eligible. If a previously inaccessible sheet later supplies chapters for a published whole recording, a complete scan exposes the chapters and retains personal associations on the original whole-Track identity.
- On a fresh collection a release becomes browsable once all potential members of its folder family have been verified and published. Named sibling discs wait for their common parent. A complete reconciliation establishes persistent catalog owners. Existing artwork choices, playlist occurrences, Favorites, ratings and listening associations continue to use their existing identities.
- Header metadata obtained under the verification lease can be reused for enrichment when the container and locator revision still match. This avoids rereading an entire large recording for tags. Automatic scans can reuse verified NTFS journal receipts. The listener’s **Rescan** command retains full-byte verification. [Receipt conditions](catalog-startup.md)
- **Activity** observes the catalog worker, outstanding on-demand artwork thumbnails and the existing analysis coordinator. Only a meaningful total produces a percentage. A hidden panel releases its subscriptions. Registration admits no musical-analysis requests. [Analysis admission and storage](analysis-experience.md)

## Measuring the native player

Use fresh isolated profiles on a private Windows desktop. The production comparison times registration from the folder-menu action, samples committed catalog rows from a separate read-only connection and locates the first Track through Windows UI Automation. A qualification build adds a timestamp at the first available indexed title’s render and at the first nonzero buffer in the final output callback before silent delivery. A callback timestamp includes recorded leading silence and excludes downstream acoustic latency.

For the concurrent journey, run `python -B tools/qualify_collection_ingestion.py <optimized-qualification-exe> <read-only-collection> <new-private-directory> --analysis`. The no-analysis control accepts the same arguments without the flag. Use `--idle` to play the same first numbered chapter or whole recording after reconciliation. Supply the production executable and `--production` for the volume-muted production comparison. Raw screenshots, profile databases and traces belong in private evidence storage.

## Windows results

The read-only workload contained 68.04 GiB of audio across 410 recording sources and 218 CUE sheets. All cold runs started with an empty application profile. Windows controlled the filesystem cache throughout. Measurements cover local storage, the Windows endpoint and a 144 DPI native workspace.

| Production player | Integrated baseline | Progressive ingestion |
| --- | ---: | ---: |
| Folder registration observed | 21 ms | 17 ms |
| First verified program committed | 99.67 s | 0.71 s |
| First titled Track located through UI Automation, upper bound | 101.84 s | 1.40 s |
| First browsable release committed | 204.04 s | 2.32 s |
| Final catalog-owner reconciliation | 204.04 s | 78.56 s |
| Process CPU time | 302.83 s | 161.39 s |
| Peak working set | 181.2 MiB | 187.5 MiB |

The final production run read 73.20 GB and wrote 98.82 MB in process I/O. A subsequent launch with retained NTFS receipts reconciled the same 2,517 Tracks in 1.62 s, read 67.93 MB and used 2.33 s of CPU. The warm catalog retained all Track, source and disc IDs and presence flags. An independent comparison of the baseline and candidate cold catalogs matched all source locators, CUE intervals, musical metadata and multi-disc memberships.

The baseline verified the inventory before its first catalog write, then reopened verified sources for enrichment before publishing releases. The new worker makes the catalog useful during the first pass and reuses the observed header. An empty profile still needs the full content-verification pass. The cost of the first program depends on source size and codec. A collection containing only loose files must also finish discovering potential CUE claims.

Across three fresh-profile runs before the incomplete-inventory correction (one production run and two optimized qualification runs), the first playable commit was observed at 707–726 ms, with a median of 721 ms. The two instrumented first-title renders took 710 and 729 ms. The first release was queryable at 2.28–2.34 s. Final reconciliation ranged from 77.53 to 81.96 s. An earlier production run during concurrent release compilation took 103.14 s. The database sampler polled every 25 ms and UI Automation adds its own discovery latency.

### Individual MP3 and FLAC files

The CUE-free workload contained 3,072 individually tagged, two-minute stereo recordings across 256 album folders (1,536 MP3, 1,536 FLAC, 5.64 GiB). Twelve generated audio payloads supplied the files. Each run used a fresh application profile on local NTFS with Windows managing the filesystem cache. Changing the first filename in the generated collection let each codec play first.

| Optimized Windows run | First playable commit observed | First titled row | Play action to nonzero output callback | Catalog reconciliation |
| --- | ---: | ---: | ---: | ---: |
| Production, MP3 first | 223 ms | 872 ms, UI Automation upper bound | Uninstrumented | 14.89 s |
| Qualification, MP3 first | 237 ms | 233 ms, render | 6 ms | 14.51 s |
| Qualification, FLAC first | 237 ms | 229 ms, render | 32 ms | 15.85 s |

The committed catalog was sampled every 25 ms, so the first render can precede the first sample that sees the row. The persisted queue confirmed playback of the first published file in all three runs. Both instrumented runs delivered nonzero PCM during ingestion and recorded zero endpoint underruns, device errors and decode errors. Each run finished with 3,072 verified sources, 3,072 Tracks, 256 albums and zero analysis requests.

The previous production build observed the first playable MP3 at 268 ms on this fixture. Whole-file Tracks still wait for recursive CUE discovery before publication. Here that wait and first-source verification together took less than a quarter second on the revised player. A first Track in a large CUE-backed recording and a first Track in its own file have different verification costs. These timings cover local, OS-cached storage and output up to the application's final audio callback.

### Incomplete inventories

Two independent production journeys used disposable collections. In one, Windows denied directory enumeration with error 5. In the other, a malformed CUE named a FLAC in a sibling folder. Each run reported an incomplete scan, exposed the unaffected MP3 and played it from the library. Each left the collection's completed-scan timestamp empty and created zero permanent catalog owners. The previous production build exposed zero Tracks on the same malformed-CUE fixture.

Regression tests also exercise a previously indexed collection with two possible relocation targets, an unresolved cross-folder recording, personal playlist occurrences and a sheet that later becomes readable. Only a complete recovery scan can replace the whole recording in the browser with the authored chapters or mark a previously present Track missing.

### Playback under load

The first published CUE program opens with a 440 ms silent pre-track. The matched test activated its first numbered chapter before import finished, then activated the same source and interval after an independent cold import had finished. An independent decode found 107.55 ms of digital silence at the start of that chapter.

| Native measurement | During ingestion and explicit analysis | Idle |
| --- | ---: | ---: |
| Playback action to first nonzero PCM at the output callback | 150.56 ms | 115.05 ms |
| Reported endpoint underruns | 0 | 0 |
| Decode or device errors | 0 | 0 |

During active playback the analysis database confirmed a running job. The journey observed an empty search, found the playing Track again, switched to Releases and back, sought within the program and started another recording. The correct playing row appeared within 680 ms of the completed filter input, including UI Automation. The two view changes delivered rows in 7.0 and 1.2 ms. The seek reached the audio engine’s reconciliation point in 18.9 ms. Switching recordings opened the new voice in 22.8 ms and the playing row changed. These two measurements precede output delivery.

The loaded run completed 57 explicitly requested analysis products. Registration alone produced zero requests. Peak process working set with concurrent analysis was 239.1 MiB. A separate generated 480-Track workload produced nonzero PCM in 29 ms. None of these measurements includes the physical DAC, speakers or listening position.

This private-desktop capture uses generated music and artwork. The first Track is playing while the catalog verifies the remaining sources and analysis is idle.

![Playing an indexed Track while the Activity panel shows collection progress](evidence/progressive-collection-activity.png)
