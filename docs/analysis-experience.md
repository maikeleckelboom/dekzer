# Preparing music in Dekzer

In a Music Browser Tracks table, open a column header menu and enable **Analysis**. Click a status cell, or focus it and press Enter or Space, to inspect that track. Escape closes the inspector. The track can be paused, playing elsewhere or present twice in the same playlist. Opening the inspector reads metadata and leaves the transport alone.

The row names the product and shows the producer’s percentage when it has a total. A short line represents the same fraction. Resolving, queued, paused and attention states use text. A retained product can appear even after its original request has been released. The inspector identifies the waveform preview, waveform overview and spectral summary separately. A regional center/residual request appears in its history and can have a partial checkpoint. That separator accepts a bounded region through the analysis CLI. [Current product contracts](musical-analysis.md)

## Preparing a scope

| Intent | Where to act | Membership |
| --- | --- | --- |
| Prepare one track or a selection | Track context menu or the row inspector | Stable catalog TrackIds. Duplicate playlist occurrences share the recording’s result. |
| Prepare the filtered set | Music Browser panel menu in a filtered Tracks table | The captured result listing, up to 4,096 displayed rows. |
| Prepare an entire CD, release, playlist, collection or library | The named scope’s menu | Its catalog identity. A search or collapsed group leaves the complete named scope intact. |
| Prepare something next | **Prepare Preview Next** in a preparation menu, or **Prepare next** in an unfinished request | The selected request and any missing prerequisite. |

Choose the product you need. **Prepare** uses the current source, exact interval and engine recipe and reuses compatible results. **Retry** rechecks failed or outdated members of a sealed request. A newer control can supersede an in-flight retry. Deliberately rerunning an identical, valid computation and protecting future user-authored analysis corrections are separate future capabilities.

A new request gets a durable receipt before source binding. A named scope resolves on a worker from a consistent catalog snapshot. Membership freezes when the request seals. An interrupted, unsealed scope can take a fresh snapshot after restart. Once sealed, a later playlist edit or a closed browser leaves its membership intact. The resolver currently finishes binding a scope before admitting its jobs. Large uncached scopes can therefore spend appreciable time resolving before the first chapter appears.

## Managing work

Open **Analysis** from the workspace panel menu or **Manage analysis** from a row. The dock opens the most recent requests first. A request shows the product, scope, completed-member count, current member page and available actions. A member’s name reveals the exact track in the active Music Browser. A dedicated CD or release page retains its listening layout. Configurable physical-folder tables can show retained evidence for tracks the catalog recognizes.

A track in two requests counts twice in request totals. The separate active computation count counts jobs, including individual chapters in one decoder pass. **Cancel** withdraws one request’s unfinished interests. **Release request** relinquishes its durable pins. Other requests, prerequisites and presentation leases keep their own ownership. The storage line charges encoded products and retained regional audio. Reclaimable bytes are the subset eligible for cache eviction. SQLite pages, WAL space, original audio and authored cues have separate lifetimes. The default logical payload budget is 2 GiB and the unowned cache allowance is 32 MiB.

**Pause analysis** persists across restarts. It stops discretionary source resolution, background execution and cold visible-preview admission at checked boundaries. New requests are still acknowledged, cached results still display, and an interactive playback overview can acquire its own lease. A user pause survives the release of foreground pressure. Request-specific pause and cancellation affect only the selected owner.

The default admits one preparation batch at a time. **Prepare in parallel** adds a second CPU lane within the profile limit. Ordinary waveform batches on one source share a decoder and retain chapter-specific accumulators. A completed chapter publishes before longer siblings finish. A long spectral pass can park at a checked boundary for interactive or promoted work. After three preferred admissions, ordinary FIFO work has a turn. An independent resolver slot can accept a promoted scope while a large earlier request is binding. No analysis work was added to the audio callback. [Coordinator and observation contracts](analysis-observation-frontend.md)

## Windows measurements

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

The 240 Hz waveform journey matched 1,447 submitted presentations to input positions. Across four sustained gestures the median preview interval was 4.16–4.19 ms and the slowest interval was 9.53 ms. The transport issued zero seeks during a held preview and committed the released position within 0.001 physical pixel. The delivered build repeated the test with 1,386 matched presentations, 4.16–4.21 ms median intervals, an 11.01 ms slowest sustained interval and zero seeks during held previews. These measurements cover application presentation calls and checked rendered pixels. Illumination timing and other machines remain unmeasured.

[Qualification measurements](evidence/analysis-experience/results.json) · [Inline progress](evidence/analysis-experience/progress.webp) · [Row inspector](evidence/analysis-experience/inspector.webp) · [Compact management panel](evidence/analysis-experience/compact.webp)

## Repeating the measurements

Use a separate release target for the qualification executable and an unused output directory for each run. The scripts take a read-only SQLite backup of an isolated current-schema catalog. Select track IDs whose cataloged sources are available. The interaction workload verifies that the requested jobs are actually running during the measurement.

```powershell
python -B tools/benchmark_analysis.py $exe $fixtureCatalog $newProfile 1 2 3 --product preview --lanes 2
python -B tools/qualify_analysis.py $qualifier $fixtureCatalog $newJourney 1 2 3
python -B tools/qualify_cue_latency.py $qualifier $multiFileCue $cueJourney --disc --cross-source --count 10 --burst --analysis-catalog $fixtureCatalog --analysis-tracks $loadTrackIds
python -B tools/qualify_overview_latency.py $qualifier $multiFileCue $waveJourney --disc --analysis-catalog $fixtureCatalog --analysis-tracks $loadTrackIds
```

Pass `--capture-progress` to the inspection journey with a long recording to exercise determinate progress. Set `DEKZER_ANALYSIS_TIMINGS=1` for worker timings with the qualification executable. The native scripts use the private desktop and silent output. Qualification keeps media, full paths and test profiles outside source control.

## Product references

djay and Mixxx document both library preparation and scoped work. Dekzer keeps preparation in the current browser and leaves the choice of product with the listener. [djay analysis](https://help.algoriddim.com/user-manual/djay-ios/music-library/advanced/analyze) · [Mixxx library analysis](https://manual.mixxx.org/2.5/en/chapters/getting_started)

Serato offers explicit preparation for its optional Stems product. rekordbox documents protecting track analysis with Analysis Lock. These informed the choice to distinguish optional products, ordinary reuse and future authored corrections. [Serato preparation](https://support.serato.com/hc/en-us/articles/5700969287183-Preparing-tracks-for-use-with-Stems) · [rekordbox Analysis Lock](https://cdn.rekordbox.com/files/20251202174516/rekordbox7.2.8_manual_EN.pdf#page=153)

Traktor surfaces tracks requiring analysis in collection maintenance. Engine DJ describes explicit reanalysis for a changed key engine. Dekzer exposes recoverable diagnostics and binds regenerated evidence to an engine version. All speed comparisons above use Dekzer with equivalent inputs and outputs. [Traktor collection maintenance](https://docs.native-instruments.com/ni-tech-manuals/traktor-pro-manual/en/managing-your-track-collection.html) · [Engine DJ reanalysis](https://support.enginedj.com/support/solutions/articles/69000821210)
