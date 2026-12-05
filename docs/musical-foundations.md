# Musical foundations

PR #68 squash-merged the musical foundations into `main`. The merged tree `0cfe620c747582ad3e89869a68d62de32fe885ae` matches the accepted implementation and the tree checked by Windows CI. [Merged PR](https://github.com/maikeleckelboom/dekzer/pull/68) · [Squash commit](https://github.com/maikeleckelboom/dekzer/commit/5e493156fcc5eef8b0ca7487342017ec00de676e) · [Windows CI](https://github.com/maikeleckelboom/dekzer/actions/runs/46668720766)

The published investigations describe the experiments and alternatives that informed source verification, catalog ownership, analysis, and artwork. [Musical analysis proposal](https://github.com/maikeleckelboom/dekzer/blob/79ab9d9c4d51010b45e8978f3c5d14febbebcf09/docs/musical-analysis-infrastructure.md) · [Artwork proposal](https://github.com/maikeleckelboom/dekzer/blob/12e9ba86e5f6c9ae58c46a540fe8edec86180f56/docs/release-artwork-foundations.md)

The Windows evidence archive also preserves both proposals and the CUE experiment in `C:\dev\dekzer-mission-evidence\markers-gallery\archival-history.bundle`. The adjacent `reference-manifest.md` lists the original annotated tags, qualification branches and recovery commands.

## Contracts and review order

| Owner | Contract |
| --- | --- |
| Media Core | A verified source supplies independent readers, a SHA-256 container revision, qualified audio equivalence and the selected stream's timeline. FLAC, ordinary PCM WAVE and simple MPEG Layer III can retain audio equivalence through supported artwork or tag changes. Other layouts use the entire container. Revalidate the open source before publishing durable evidence. [Media Core](media-core.md) |
| Catalog and discovery | A track owns personal state. An observed location and its revisions describe available media. A CUE program describes chapter intervals in CD frames. Resolve and verify the sheet and its source when adopting it. A catalog instance namespaces logical IDs. Release and disc owners use membership witnesses to survive reordering. |
| Analysis Core | A profile owns one executor. An explicit request snapshots logical members and retains its requested product. View leases share computations and expire independently. Engine keys include verified audio, stream interpretation, interval and producer. Monitor member outcomes, attempt progress and usable coverage separately. [Coordinator](musical-analysis.md) · [Catalog commands](analysis-requests.md) |
| Release structure and artwork | Direct and indexed views use the same observer for a recognized edition. The gallery describes occurrences and roles. A saved cover choice pins an occurrence and its encoded bytes against a current owner binding. [Inventory, conventions and cover policy](release-artwork.md) |

### Domain vocabulary

| Term | Meaning in Dekzer |
| --- | --- |
| Release, edition, disc | A release groups the discs presented together. An edition is the particular local issue recognized by its musical membership and packaging scope. A disc is a tagged group or authored program within that edition. Tags, database album rows and display titles help establish grouping. They do not identify a physical edition on their own. |
| Track, media source, playlist entry, queue entry | A track is the logical playable library entity and owns personal state once assigned a `TrackId` in the catalog. It selects a whole stream or a source interval in a media source. The media source is a backing file with an observed location and verified revisions. A playlist entry is one placement of a track in a saved playlist. A queue entry is one placement in the active queue with its own playback identity. Recording describes the music or audio itself. |
| CUE program, cue point | A CUE program authors disc structure and chapter bounds. A saved cue point belongs to one track and stores a frame in the verified, trimmed source stream. |
| Source frame, track-relative coordinate, output frame | A source frame addresses the selected trimmed stream at its source rate. Track-relative position uses the track's start as zero. An output frame belongs to the active renderer's device-rate stream. CUE sheet ticks are authored at 75 per second and map into source frames. |
| Analysis request, computation, product | A request records consumer intent and the scope or retention it owns. A computation is shared work keyed by verified inputs and producer settings. A product is committed output with provenance. Progress reports work performed, availability describes what can be used, and coverage describes the regions supported by evidence. |
| Playback intent, playback state, output | The playing flag records transport intent. Playback state reports the current session presentation, and output advances when the renderer consumes source frames. The preferred output is the saved policy. The active output is the accepted endpoint and stream format. [Session and device policy](audio-session-handoff.md) |
| Artwork, occurrence, image, cover | Artwork is the collection of visual material associated with an owner. An occurrence is one sidecar location or embedded picture. Its image is the underlying visual content. A cover represents a release, disc or track. Front cover is a packaging role. Thumbnail, preview, fullscreen and original identify renditions. |
| Booklet, appearance | A booklet is an ordered publication of pages and intact scanned spreads. Appearance is how a playlist or collection identifies itself with release covers, a symbol or a listener-supplied image. |

## Profile and presentation

The player automatically prepares its active waveform. Each visible window first restores verified compact spectral previews from the analysis store. Rows that still need analysis can then share neighboring CUE work. Scrolling supersedes the old window, releases its leases and discards its offscreen thumbnails. Returning rows can restore their committed pixels while uncached neighbors wait for analysis. Explicit requests continue and resume on restart. A preview retains color-independent powers alongside its ready-to-render thumbnail. Only an overview request pins the full reusable overview. Zoom uses a bounded cache of verified, generation-scoped detail.

The command-line executor and desktop read `analysis-settings.json` beside the profile. Absent fields use the defaults below. Changes apply when the executor next opens. Browsing retrieves existing previews by default. Set `visible_previews` to `on_demand` to authorize preparation for visible waveform cells. Both modes observe analysis published while the table is open.

```json
{
  "visible_previews": "analyzed_only",
  "limits": {
    "storage_bytes": 2147483648,
    "cache_bytes": 33554432,
    "max_leases": 512,
    "chapter_window": 4
  }
}
```

The headless commands and paged Rust interfaces are the entry points for an analysis monitor, release editor and booklet viewer. The current separator demonstrates regional progress, interruption and playable coverage with a deterministic center and residual. A third adapter computes duration-weighted mean spectral band power from a committed preview. Its descriptor declares artifact-only input. The scheduler resolves and shares prerequisites, carries consumer interest through cancellation and restart, and binds the upstream computation, output ID and payload digest into the derived key. Each adapter declares PCM access, versioned settings, output validation and resource needs. The exercised artifact dependency is a compact preview. Role-chunk storage and partial coverage remain specific to the regional adapter. Admission supports one CPU lane and rejects model memory and GPU requirements before execution. Production stem separation, models and device execution remain follow-up work.

## Profile ownership

The library schema is 9 and the separate analysis schema is 3. Persistent musical markers and authored booklet ordering use the catalog. An explicit schema-8 profile copy preserves its catalog namespace, verified revisions and schema-3 analysis journal. Analysis schema 3 records dependency manifests and refuses older analysis stores. Engine upgrades within that schema preserve historical results while explicit retry can fulfill the same sealed track with current evidence. Opening an incompatible database fails before changing it. Personal-profile conversion and activation each require explicit owner approval. The first explicit rescan of the converted profile establishes revision evidence for sources that match its historical catalog observations. The runbook covers the schema-6 rollback executable, full backup, separate destination, custom settings, and validation before and after that rescan. [Personal-profile conversion](persistent-library.md#personal-profile-conversion)

## Acceptance evidence

The flat four-disc Thunderdome release supplies 24 authored chapters per sheet. The original filenames in the FILE directives differ from the physical MP3 names, including punctuation drift on disc three. The resolver combines bounded local candidates with independent checks and rejects ambiguity. The real proof photograph is inventoried as proof. The verified native cover check exercised an explicit primary selection in a disposable profile. Unselected owners use the existing automatic-cover path. External JPEG/PNG selections and native FLAC PICTURE occurrences support explicit verification. Multi-picture enumeration, ordinal selection and reattachment by verified bytes cover native FLAC. Other containers retain their existing representative-picture presentation.

A smaller MPEG source can expose an estimated frame count when opened. Missing-FILE recovery currently requires an exact timeline at that point and can decline an otherwise corroborated match. A bounded exact-length measurement for that recovery path remains follow-up work.

The corrected regional lifecycle tests retain paused and leased audio, remove unowned partial and complete chunks at zero cache budget, preserve canceled history and rebuild after reopening. Upgrade tests start from completed artifacts with two owners. The retrying owner gets a fresh binding after catalog verification while the other retains its original bytes and sees historical availability in request activity. The dependent adapter tests exercise an offline restart, interrupted prerequisites, changed input provenance and resource rejection. Resume and Retry both requeue a shared job when an active request needs a missing product through a prerequisite. A waveform overview committed for another owner stays available while the worker produces the required preview.

On local NTFS the 1 MiB verification probe measured zero digest bytes when another thread opened the same source during a verified lease, including a handoff after the first owner dropped. An unchanged disjoint reopen read all 1,048,576 bytes. Both same-size, same-timestamp rewrites with an unrelated reader open, replacement, overlapping named streams and index eviction also required a full digest. A separate phase completed concurrent renames and unrelated verifications under pressure. [Verification conditions](media-core.md)

The previous private waveform journey exercised cold, warm and replaced inputs, playback, zoom, pan, follow and full-CD detail. The final Windows suite and Clippy covered the merged tree. The PR records the revision and scope of each earlier production build and native journey. [Qualification record](https://github.com/maikeleckelboom/dekzer/pull/68)
