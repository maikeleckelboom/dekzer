# Analyzing music in Dekzer

Analysis prepares each registered track’s waveform preview, waveform overview and spectral summary before the listener needs them. **Analyze** always prepares all three and reuses every result that is still valid. Track rows show each track’s state. The Activity panel shows collection operations, requested artwork thumbnails, unfinished analysis and problems that need the listener. Finished work leaves the panel and its results stay with the tracks. [Current product contracts](musical-analysis.md)

## Admission and reuse qualification

The Windows fixture uses registered CUE chapters sharing a source, a separate registered recording and 60 external recordings. It runs on a private desktop with silent audio. The journey records job and attempt counts in the analysis journal, committed artifacts, physical source bindings, retained members and catalog rows. Each restart writes a separate trace. Run `tools/qualify_waveform_library.py` with the qualification executable and a fresh output directory. Supply the Dekzer test executable with `--test-exe` to include grouped catalog and playlist pixel restoration.

| Operation | Measured result |
| --- | --- |
| Browse loose music on the integrated baseline with the retired preview preference | 10 preview requests completed for visible external files. |
| Browse 60 external recordings, scroll, resize, select and switch to a registered folder | Zero new jobs, attempts, artifacts, explicit requests or catalog tracks. |
| Play an external recording with an empty waveform store | Audio played with a seek slider. Zero persistent preparation jobs or attempts. Normal playback can retain a detached history identity. |
| Repeat Analyze Library, then reopen and repeat | Each request reused all four eligible tracks. Zero source binds, new jobs, attempts or artifacts. |
| Replace one registered recording and rescan | Three unchanged CUE tracks reused their products. One source binding, two attempts and three new artifacts prepared the replacement. |
| Replay an existing 50-track journal with Windows denying access to all 31 source files | The integrated build reported 50 unavailable. The corrected build fulfilled all 50. Both runs preserved the 98 attempts and 147 artifact digests. The corrected worker recorded zero time opening, decoding, extracting, encoding or publishing. |
| Damage one committed overview | The next authorized request repaired it in one attempt. The resulting product manifest matched the original. |

In a separate 25-second private playback run, an external recording produced 750 FFT pairs and 743 spectrum paints. There were zero persistent jobs, attempts, artifacts, capture drops, decoder errors or device errors. The playlist journey restored the same painted waveform after scrolling, returning with the source locked, restarting and toggling the column. Waveform-specific qualification tools register the supplied fixture directory in their disposable catalog before exercising prepared detail.

The storage tests also exercise independent cancellation, shared playback and durable owners, removing library membership after sealing, and recovering a journal with queued detached work. An eligible owner can finish a shared computation after a detached owner is withdrawn. A retired CUE chapter retained in a playlist loses execution ownership when the new chapter boundaries are indexed. Recovery uses the catalog’s current observation of the track, audio and anchor. Removing a playback lease during global pause leaves the library request waiting for Resume. During a shared decode, a revoked chapter drops out at a bounded work interval and an eligible sibling can finish on the same attempt.

## In the track row

In a Music Browser Tracks table, open a column header menu and enable **Analysis**.

| Cell | Meaning |
| --- | --- |
| – | Not analyzed |
| Faint check mark | All three products are ready |
| Partly analyzed | Some products are ready and nothing is pending |
| Waiting, Paused | Requested and not running now |
| Analyzing 42% with a short line | Running. The percentage appears when the producer reports a total |
| Warning mark and reason | Storage limit reached, File unavailable, File changed or Could not be analyzed |

Click the cell, or focus it and press Enter or Space, to inspect that track. The inspector is nonmodal and stays anchored to the activated row occurrence. Escape closes it. It names each product with its state, keeps the stored diagnostic as a tooltip and accessible description, and offers **Analyze**, **Analyze Next**, **Retry** and **Show in Activity** when they apply. Opening it reads status only. It creates no work and leaves the transport alone. The track can be paused, playing elsewhere or present twice in the same playlist.

## Choosing what to analyze

| Music | Command | Where |
| --- | --- | --- |
| A track or a selection | **Analyze Track**, **Analyze 12 Tracks**, and each with **Next** | Track context menu, row inspector |
| The filtered result | **Analyze 37 Filtered Tracks** | Music Browser panel menu while a filter is active, up to 4,096 tracks |
| A CD or release | **Analyze CD**, **Analyze Release**, and each with **Next** | The CD or release menu |
| A playlist or collection | **Analyze Playlist**, **Analyze Collection**, and each with **Next** | Music Browser panel menu |
| The library | **Analyze Library** | Activity panel, or the Music Browser panel menu at the library root |

**Choose Product for …** in a scope menu prepares waveform preview, waveform overview or spectral summary independently. **Analyze** prepares all three. The command names its scope, so it runs at once without a confirmation. A notification confirms it, for example “Analyzing Library.” A named scope resolves one catalog snapshot. Fully prepared members attach their verified committed products directly. Missing products require a fresh media binding. A later playlist edit, search or closed browser leaves its membership intact. Duplicate playlist occurrences share one result. Repeating a command for music that is still being analyzed joins the existing work instead of starting a second copy.

## The Activity panel

Open **Activity** from the workspace panel menu, or choose **Show in Activity** in a row inspector.

- **Collections.** Each scanned root shows its current operation or last outcome. During discovery the panel reports observed audio and CUE files, verified recording sources, indexed Tracks and newly available Tracks. An operation with unknown extent has no percentage. [Collection ingestion](collection-ingestion.md)
- **Header.** “2 in progress”, “1 in progress · 1 paused”, “Analysis idle” or “All analysis paused”, with **Pause All Analysis**. On a machine with more than one analysis lane, the options menu holds **Use More Processor Cores**.
- **Library.** The track count, a note that analyzed tracks are reused, and **Analyze Library**. When the retained results would exceed the storage limit, an estimate says so before the command is used. While the library is being analyzed, its progress takes this place.
- **In progress.** One entry for each piece of music the listener asked for, with its name, phase, one progress line and controls: **Analyze Next**, **Pause** or **Resume**, and **Stop**. When only one workload is open, the header controls pause. An individually paused workload keeps its own **Resume** action. A prioritized entry is marked **Next**. Beneath it are the ready, reused and problem counts, the measured rate, the remaining time and the track being analyzed now.
- **Needs attention.** Finished work with tracks that could not be analyzed, with **Retry** and **Dismiss**. Selecting one lists those tracks with their reasons. Each track name reveals the track in the active Music Browser.
- **Storage.** Analysis payload space used, with **No limit** selected by default. **Limit** offers optional 2–100 GB budgets. A selected limit adds a usage bar.

When either group has more than 24 workloads, **Previous** and **Next** page through that group. The header counts work across all pages. An open detail follows its workload as its priority, progress or problem state changes.

The phase distinguishes binding from execution. “Finding tracks · 1,200 of 2,317” counts bound tracks against the catalog snapshot’s total. Once the scope is sealed, “Analyzing 2,317 tracks · 4%” names its size and the share of products that can still be made. Products finish in passes, waveforms first and spectral summaries in pages behind them, so whole tracks lag the products. The percentage moves with every product, and whole tracks appear in the facts beneath it, for example “312 ready · 92 need attention · 110 tracks/min · about 18 min left.” Tracks that cannot be analyzed count as problems, not remaining work.

The rate averages finished products over the last two minutes. It appears after 20 seconds of running and disappears when nothing has finished for 20 seconds. The remaining time divides outstanding products by it. Both disappear while the work is paused or waiting for playback, and the phase identifies the workload hold, global pause or wait for playback. When the storage limit stops results from being kept, the entry says **Storage is full** with **Raise Limit**, which raises the limit and retries the affected tracks. Opening an entry shows up to four tracks in progress, each product’s ready count and the problem tracks.

Request numbers, per-product requests, batch numbers, completed history, reclaimable bytes, cache allowances and database storage are not shown. The track rows already show what finished, and none of these could be acted on.

## Priority, pause and recovery

**Analyze … Next** moves music ahead of other background analysis without canceling, pausing or restarting it. The coordinator gives the prioritized request three preferred admissions and then lets ordinary work take a turn, and a long spectral pass can park at a checked boundary. Interactive and playback-critical work still comes first. The library workload keeps its membership, finished results and progress. There is one priority slot, so the most recent **Next** wins.

**Pause** holds one piece of work. **Pause All Analysis** persists across restarts and stops discretionary binding and execution at checked boundaries. New commands are still acknowledged, retained results still display, and an interactive playback overview can still acquire its own lease. **Stop** withdraws unfinished work. Finished results stay. A sealed workload continues where it left off after a restart. A workload that is still finding tracks starts finding again from a fresh snapshot.

If an exact publication or center/residual checkpoint cannot fit, the coordinator records the required bytes with the affected job. Discretionary admissions wait. A running lane may finish its current batch and interactive waveform leases keep their own admission path. The Activity panel shows **Storage is full** and **Raise Limit**. Releasing eligible cache space or raising the limit lets the job resume once it fits. The storage setting persists with the profile. **No limit** removes the optional cap and keeps prepared products. Missing sources retain their original diagnostics and can be retried independently.

### Storage ownership, free space and placement

The default places no application cap on intentionally retained preparation. Requests pin their products and shared prerequisites. Completed work leaving the panel releases presentation state only. The 32 MiB default disposable allowance applies to unowned artifacts. Lowering a user limit can put existing usage above it. Owned products remain available while subsequent admissions wait for room.

The coordinator checks space available to the current account on the analysis database volume before starting a decoder and immediately before each serialized publication or center/residual checkpoint. The default leaves 256 MiB free, plus 1 MiB for page overhead and room for both the encoded write and its WAL checkpoint. Operators can adjust `limits.free_space_reserve_bytes` in the profile's `analysis-settings.json`. Actual SQLite allocation depends on page reuse and concurrent writes by other processes. If SQLite returns `SQLITE_FULL` despite preflight, the uncommitted attempt rolls back, queued demand survives, and discretionary execution backs off. A timer rechecks pressure. The panel asks the listener to free space on the analysis drive. A larger logical limit can resolve a user cap, but only filesystem headroom resolves drive pressure.

Analysis data, its SQLite journal, and its exclusive writer lock currently share the profile directory. A new profile can be placed on another volume with `DEKZER_PROFILE_DIR`. Independent relocation of an existing analysis store remains a separate settings and migration change. It needs a durable profile-to-store association, a closed-writer snapshot, space for both copies and explicit handling of a disconnected destination. A path preference alone would risk opening an empty second store and losing sight of existing owners.

## Limitations and systems follow-ups

- **Time to the first result.** The resolver captures catalog locators in a file-backed SQLite snapshot and shares verified sources across consecutive chapters. Named workloads wait for the full snapshot to bind. A separate resolver handles explicit priority while a library is binding. A durable, generation-owned snapshot of locators would allow page-by-page execution and restart at a known cursor. Admitting the current temporary pages would allow products from an abandoned snapshot to escape before sealing.
- **Priority.** The most recent **Next** owns a persisted slot through restart. Settling, canceling or failing resolution releases it. The three-to-one policy counts admissions. Chapter groups and summary jobs cost different amounts, so the ratio does not predict elapsed throughput. The individual-track and release measurements below cover this machine.
- **Capacity.** A first attempt can discover that an encoded result is too large during publication. The stored denial parks ordinary admission, including smaller discretionary jobs that might otherwise fit. Writes serialize their exact checks. Eviction uses eligible unowned results and preserves retained products and center/residual checkpoints with owners.
- **Observation.** The writer rebuilds temporary counters on open. The panel reads up to 24 active and 24 attention workloads per snapshot. An earlier sealed request keeps its problems until resolved or dismissed, even if a newer request uses the same named scope. Pausing an owner can take precedence over a member diagnostic until resume.

## Whole-library measurements before the takeover corrections

The optimized qualification build analyzed a 2,317-track library with a fresh analysis store, one analysis lane and the then-default 2 GB limit, on a private desktop with silent output. The machine is described under [Original Windows measurements](#original-windows-measurements). Ninety-two cataloged tracks were unavailable. They finished under **Needs attention** as File unavailable, and **Retry** and **Dismiss** handled them.

| Phase | Time after observed receipt |
| --- | ---: |
| First bound page | 5.0 s |
| Scope sealed | 73.0 s |
| First artifact | 73.4 s |
| At least three artifacts | 73.9 s |
| All available tracks complete (two-second sampling) | 1,062.4 s |

The fine-grained sampler started before the click. It first saw a receipt at 1.20 s on its own clock. Its three-artifact threshold could include products from different tracks.

The library holds 139.6 hours of available music in 210 files, mostly FLAC CD images with CUE chapters. Execution took 16.5 minutes for 6,675 products, 135 tracks per minute on one lane or about 500 times real time. At 3.4 minutes in, the panel estimated about 15 minutes remaining. The work finished 14.3 minutes later. The process averaged 1.04 cores, peaked at 222.6 MiB working set and 193.5 MiB private bytes, and ended at 148.6 MiB. Its launch peak before any request was already 204.8 MiB. The next 40 idle seconds accumulated about 0.01 GiB of logical reads.

Windows process counters recorded 101.5 GiB during binding, which overlapped the launch scan, and 403.3 GiB between sealing and completion. These are aggregate logical reads, including filesystem-cache hits and SQLite I/O. The measured source files total 63.6 GiB. Those totals cannot identify six complete reads of every audio file or measure physical disk traffic.

**Prioritizing under load.** While the library ran, **Analyze Release Next** on a 40-track release sealed its scope 2 s after the command, and its first track started at once. All 120 of its products were ready 56 s after the command. The library added 261 products in the same minute and kept its membership, results and progress. **Analyze Track Next** finished a track 2.1 s after the command. A 36-track playlist spent 18.5 s verifying its files and 40 s analyzing. Nothing was canceled, restarted or lost.

**Interruption and recovery.** Pausing one workload or all analysis brought running jobs to zero at the next checked boundary. A sealed library workload continued after the app restarted. In a run with the profile's limit set to 100 MB, the tracks beyond it failed with Storage limit reached and the workload said **Storage is full**. **Raise Limit** to 5 GB saved the setting, retried those tracks and completed the library. All 2,225 available tracks retain 948 MB, about 437 KB each.

**Reuse.** The saved repeat-run sampler saw 6,675 artifacts before submission, 2,317 members at sealing and zero additional artifacts. Receipt to sealing took 67.64 s. The sampler did not record per-file I/O for that interval.

**Scale.** The ignored store test binds 50,000 tracks for all three products, a tenth of them unavailable, in about 30 s. Its slowest workload read takes 1.3–2.0 ms and a page of problem tracks 0.9 ms. Before binding kept its statements prepared, 2,000 tracks took 24.6 s to bind and 50,000 took over 12 minutes. [Library run, samples and priority timings](evidence/analysis-experience/library.json)

## Takeover qualification

Two optimized Windows qualifiers prepared the same 18 tracks (71.4 minutes of MP3 and FLAC, including CUE chapters). Each used two lanes, a fresh isolated profile, Analyze All and separate processes for submission and execution. All 54 payload digests matched both the recovered qualifier and the original engineering closeout. Each store recorded 36 attempts through restart.

| Measured phase | Recovered qualifier | Takeover qualifier |
| --- | ---: | ---: |
| Submit through sealed scope | 1.144 s | 1.031 s |
| Logical bytes read during submission | 906 MB | 906 MB |
| Execution through final result and exit | 6.421 s | 6.077 s |
| Logical bytes read during execution | 1,929 MB | 1,287 MB |
| Inclusive worker verification time | 2.004 s | 1.253 s |
| Repeat submission through sealed scope | 1.098 s | 1.049 s |
| Repeat executor wall time | 64 ms | 65 ms |

The desktop catalog performs its own startup reconciliation. These CLI runs excluded it. Binding verifies the container and audio revisions, opens the selected stream and resolves chapter boundaries. The executor acquires a verified source for a PCM batch. A worker now holds that source across adjacent chapter batches while Media Core checks each actual locator against its live Windows pin. Decoder initialization, exact positioning and PCM extraction still take place. Lossy input can require reconstruction from the start. Waveform preview and overview share PCM work, and the spectral summary consumes retained waveform evidence. Publication checks the source again. A positively identified pinned Windows stream needs an object and stream check there. A stream without reliable native identity can require a full digest. The stage timer includes work on both lanes, and the process counter includes cache hits, decoder and database reads.

On a private desktop at 144 DPI the native journey submitted from the playlist, prepared one spectral summary independently, inspected duplicate occurrences, recovered a folder lookup, reused a filtered track and dismissed an unavailable track. With a two-byte budget, one of six jobs attempted publication. The remaining five stayed at zero attempts through restart. Raising the budget to 5 GB produced all nine available products and preserved the unavailable track's diagnostic. Choosing **No limit** kept those nine products after another restart. In the separate volume-reserve journey all six jobs remained queued at attempt zero. Restoring headroom completed all nine products. A third regression forced SQLite itself to reject publication at its page limit and recovered the original request on restart. [Measured results and build digests](evidence/analysis-experience/takeover.json) · [Optional limit reached](evidence/analysis-experience/storage-wait.webp) · [Analysis drive needs space](evidence/analysis-experience/drive-space.webp)

The final synthetic 50,000-track workload bound in 36.05 s with other builds stopped. Its slowest of 20 workload reads was 1.93 ms and its problem page took 0.99 ms. Late groups of 19 binding pages took 3.4–4.5 s. An earlier run during compilation measured 52.95 s binding and a 1.275 ms slowest observation. The fixture verifies database behavior without decoding a music library.

A separate paired run measured the physical disk for the machine during each CLI phase. On repeat submission both processes read 906 MB logically. The machine read 5.97 MB during the recovered submission and 0.79 MB during the candidate submission. With empty analysis stores, execution accounted for 1,929 MB and 1,287 MB of process reads while the disk counter rose by 26.03 MB and 1.11 MB, respectively. OS cache state carried across phases and other activity contributes to the disk totals. These measurements distinguish logical transfers from device traffic without assigning a physical saving to the player.

The uncapped storage implementation also ran the private waveform and prepared-cue journeys with 96 background CUE chapters. All seven waveform gestures committed with zero seeks during the hold. A 24-trigger burst reached renderer PCM in 10.56 ms at p95 and 11.20 ms at maximum. All 34 checked stereo frames matched, with zero cue underruns, endpoint xruns and dropped trace events. A subsequent change exposed the storage banner to Windows accessibility and passed the targeted native journeys again.

The Analysis measurements above used the earlier startup path. Automatic catalog reconciliation now reuses verified observations on supported NTFS volumes. Explicit Rescan still verifies the recordings in full. [Catalog reconciliation and measurements](catalog-startup.md)

## Engineering closeout

On the production Windows build, Analyze All and three separate product requests on the reviewed build produced identical bytes for all 54 artifacts. Both configurations used two lanes, a fresh analysis store, the same previously read media and 18 distinct tracks covering 71.4 minutes. The comparison submitted every product before starting the executor. The CLI clocks include process startup. The first-product time in the last row adds the measured binding and execution phases.

| Measurement | Three reviewed submissions | Analyze All |
| --- | ---: | ---: |
| Submission through verified sealing | 3.10–3.17 s | 1.10–1.11 s |
| Process bytes read during submission | 2.72 GB | 0.91 GB |
| First product after executor start | 417–418 ms | 417–442 ms |
| Execution through all 54 products | 4.50–4.55 s | 4.54–4.61 s |
| Peak executor working set | 26.6–27.1 MiB | 26.5–26.8 MiB |
| Submission through first product | 3.52–3.58 s | 1.53–1.55 s |

Analyze All bound each source once for the batch. Each of the 18 tracks required one waveform recipe for preview and overview and one summary recipe using the committed preview. The two-lane batch completed about 3.9 tracks per execution second. With the default single lane it took 6.96 s. Restart and resubmission preserved all payload digests and the 36 attempts. The warm executor exited in 59–60 ms after fresh submission and binding. A 58:54 MP3, a three-file musical FLAC CUE release and a separate mixed-rate CUE fixture also completed and reused all products on restart. A missing source left one of two tracks available across all three products. Restoring the file, retrying under global pause, canceling, and retrying through another product request recovered the original sealed membership.

In a private 144-DPI desktop, a 19-entry playlist produced 54 products for its 18 distinct tracks. The same playlist filtered to one track produced exactly three retained product memberships with no additional attempts. Dispatch to an Analyze All receipt took 16.2 ms, cancellation took 12.6 ms and global pause reached zero running jobs in 20.7 ms. A failed physical-folder catalog read recovered in place. A separate whole-library run acknowledged 2,317 tracks’ scope in 34 ms. The first 128 bindings appeared 5.54 s after resume. Pause persisted in 6 ms and cancel in 16 ms. The process peaked at 107.7 MiB. This run ended during binding. Named scopes still finish binding before execution. Sharing that pass reduces startup cost while preserving the existing snapshot and restart contract.

During each of four sustained 240 Hz waveform gestures, 16–18 samples fell inside the pointer hold and recorded advancing source-frame counters for the specified 96-chapter background workload. Median presentation intervals were 4.16–4.18 ms, the longest interval was 9.05 ms, and there were zero seeks during the holds. Released positions agreed within 0.001 physical pixel. In the 24-trigger cross-file cue burst, pointer dispatch to renderer PCM was 10.00 ms p95 idle and 10.32 ms p95 loaded. Both runs matched all 34 checked stereo frames and recorded zero underruns, endpoint xruns and trace drops. These are measurements of one machine with a silent endpoint. [Build identities, timings and per-gesture overlap](evidence/analysis-experience/closeout.json)

## Original Windows measurements

The comparison used an AMD Ryzen 7 8845HS with 8 cores and 16 logical processors, 32 GB installed memory, Radeon 780M display graphics and an RTX 4060 Laptop GPU. The native desktop ran at 2560 × 1600, 240 Hz and 144 DPI. Each preparation run used a fresh analysis store, the same isolated catalog and previously read media on the same machine. The integrated Cue Points build is the baseline. Runs alternated between baseline, single-lane and parallel candidates. The qualification binary records worker stages. The production binary omits these counters.

The equivalent-work batch comprised six standalone MP3s, eight FLAC CUE chapters and four MP3 CUE chapters totaling 71.4 minutes. All builds produced the same 18 preview payload digests, totaling 683,208 bytes. The table gives the range across two runs of each configuration. It separates CLI startup and source binding from the subsequent execution process.

| Measurement | Integrated baseline | Candidate, one lane | Candidate, two lanes |
| --- | ---: | ---: | ---: |
| Durable receipt including process startup | 51–64 ms | 35–37 ms | 35–38 ms |
| Submit through verified scope sealing | 1.02–1.15 s | 1.05–1.11 s | 1.07–1.08 s |
| First preview observed after executor start | 418–468 ms | 418–444 ms | 443–467 ms |
| At least half the previews observed | 4.31–4.41 s | 4.29–4.52 s | 2.12–2.27 s |
| All previews and executor exit | 10.08–10.48 s | 10.19–10.36 s | 6.06–6.48 s |
| Process CPU for execution | 9.63–9.70 s | 9.50–10.11 s | 7.69–8.70 s |
| Peak executor working set | 20.2–20.3 MiB | 21.1 MiB | 22.0–22.2 MiB |

Two lanes processed 2.8–3.0 tracks per second, or 661–707 seconds of audio per elapsed second. The first result arrived at roughly the same time. The improvement came in subsequent results. The delivered production executable repeated the batch in **5.92 s parallel and 9.86 s single**, a 40% reduction. Its first committed previews appeared at 445 ms and 417 ms respectively. Process I/O counters reported roughly 906 MB read while binding and 1.92 GB while executing in all configurations. Those counters include filesystem-cache reads. Restart and resubmission preserved every digest and attempt count. On the integrated build, the submit process started one job immediately before shutting down. Control-only commands now open with admission held. The candidate recorded exactly 18 attempts for 18 jobs through restart. Fresh source verification still took around one second. The subsequent warm executor check took 62–68 ms.

For single-lane execution, the qualification scopes measured 4.36 s decoding and mixing, 3.10 s extracting features, 2.30 s verifying sources, 25 ms opening or positioning, 7 ms encoding, 87 ms validating and publishing, and 62 ms in admission. These are inclusive worker times. Parallel worker times can overlap. This workload directs further optimization toward PCM processing and verification. An isolated 3:41 FLAC finished in 0.34 s and a 58:54 MP3 in 6.17 s. A three-file CUE program exercised 48, 44.1 and 32 kHz source clocks.

### Interaction under load

The private Windows journey prepared a filtered 19-entry playlist with 18 distinct tracks, promoted an overlapping spectral summary, paused and resumed its request, canceled and retried it, and paused active background work. The product inspector alone created zero requests and jobs. The restored profile showed both retained products without incrementing attempts. Revealing the member selected the original file. Its physical folder showed the same products and waveform from the shared catalog lookup. Across four native runs, pointer dispatch to a durable playlist receipt took 11–18 ms, request cancellation took 16–51 ms, and a global pause reached zero running jobs in 16–26 ms. These measurements sampled the store at 5 ms intervals. On the long recording the native accessibility tree and captured pixels both showed determinate overview progress.

On a separate silent desktop run, a two-lane workload prepared 96 chapters on four Thunderdome MP3 CD images while the player triggered prepared cues on a multi-file FLAC CD. The process read separate physical sources for the two cue destinations. Every one of the 34 rendered stereo frames matched a linear FFmpeg decode. There were zero cue underruns, endpoint xruns and trace drops. The silent endpoint requested 480 frames at 48 kHz. In the 24-trigger burst, pointer dispatch to renderer PCM measured **10.6 ms p95, 11.0 ms max idle**, and **11.6 ms p95, 17.2 ms max loaded**. The loaded repeats spanned 9.7–13.0 ms p95 and 9.9–17.2 ms maximum. The loaded tails merit continued measurement as heavier engines arrive. The silent renderer and reported endpoint timing do not measure physical audible response.

The original waveform runs sampled background jobs around the short gestures only. Their sustained-gesture measurements establish presentation timing with a workload submitted. Per-gesture overlap was not recorded. The 240 Hz waveform journey matched 1,447 submitted presentations to input positions. Across four sustained gestures the median preview interval was 4.16–4.19 ms and the slowest interval was 9.53 ms. The transport issued zero seeks during a held preview and committed the released position within 0.001 physical pixel. The delivered build repeated the test with 1,386 matched presentations, 4.16–4.21 ms median intervals, an 11.01 ms slowest sustained interval and zero seeks during held previews. These measurements cover application presentation calls and checked rendered pixels. Illumination timing and other machines remain unmeasured.

[Qualification measurements](evidence/analysis-experience/results.json) · [Inline progress](evidence/analysis-experience/progress.webp) · [Row inspector](evidence/analysis-experience/inspector.webp) · [Compact management panel](evidence/analysis-experience/compact.webp)

## Repeating the measurements

Use a separate release target for the qualification executable and an unused output directory for each run. The scripts take a read-only SQLite backup of an isolated current-schema catalog. Select track IDs whose cataloged sources are available. The sustained waveform journey samples the requested jobs while each pointer gesture is held and requires a producer’s completed count to advance.

```powershell
python -B tools/benchmark_analysis.py $exe $fixtureCatalog $newProfile 1 2 3 --product all --lanes 2
python -B tools/qualify_analysis.py $qualifier $fixtureCatalog $newJourney 1 2 3
python -B tools/qualify_workload_pages.py $qualifier $newPagingJourney
python -B tools/qualify_cue_latency.py $qualifier $multiFileCue $cueJourney --disc --cross-source --count 10 --burst --analysis-catalog $fixtureCatalog --analysis-tracks $loadTrackIds
python -B tools/qualify_overview_latency.py $qualifier $multiFileCue $waveJourney --disc --analysis-catalog $fixtureCatalog --analysis-tracks $loadTrackIds
```

Use `--product separate` to benchmark the same three outputs as individual requests on the reviewed executable. Pass `--capture-progress` to the inspection journey with a long recording to exercise determinate progress. Set `DEKZER_ANALYSIS_TIMINGS=1` for worker timings with the qualification executable. The native scripts use the private desktop and silent output. Qualification keeps media, full paths and test profiles outside source control.

## Product references

djay and Mixxx document both library preparation and scoped work. Dekzer keeps preparation in the current browser and leaves the choice of product with the listener. [djay analysis](https://help.algoriddim.com/user-manual/djay-ios/music-library/advanced/analyze) · [Mixxx library analysis](https://manual.mixxx.org/2.5/en/chapters/getting_started)

Serato offers explicit preparation for its optional Stems product. rekordbox documents protecting track analysis with Analysis Lock. These informed the choice to distinguish optional products, ordinary reuse and future authored corrections. [Serato preparation](https://support.serato.com/hc/en-us/articles/5700969287183-Preparing-tracks-for-use-with-Stems) · [rekordbox Analysis Lock](https://cdn.rekordbox.com/files/20251202174516/rekordbox7.2.8_manual_EN.pdf#page=153)

Traktor surfaces tracks requiring analysis in collection maintenance. Engine DJ describes explicit reanalysis for a changed key engine. Dekzer exposes recoverable diagnostics and binds regenerated evidence to an engine version. All speed comparisons above use Dekzer with equivalent inputs and outputs. [Traktor collection maintenance](https://docs.native-instruments.com/ni-tech-manuals/traktor-pro-manual/en/managing-your-track-collection.html) · [Engine DJ reanalysis](https://support.enginedj.com/support/solutions/articles/69000821210)
