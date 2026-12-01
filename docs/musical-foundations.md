# Musical foundations

The review branch is `integrate/musical-foundations`. Its checkpoints connect source verification, catalog ownership, analysis and artwork. The published investigations contain the experiments and the alternatives that informed these decisions. [Musical analysis proposal](https://github.com/maikeleckelboom/dekzer/blob/research/musical-analysis-infrastructure/docs/musical-analysis-infrastructure.md) · [Artwork proposal](https://github.com/maikeleckelboom/dekzer/blob/docs/release-artwork-foundations/docs/release-artwork-foundations.md)

## Contracts and review order

| Owner | Contract |
| --- | --- |
| Media Core | A verified source supplies independent readers, a SHA-256 container revision, qualified audio equivalence and the selected stream's timeline. FLAC, ordinary PCM WAVE and simple MPEG Layer III can retain audio equivalence through supported artwork or tag changes. Other layouts use the entire container. Revalidate the open source before publishing durable evidence. [Media Core](media-core.md) |
| Catalog and discovery | A recording owns personal state. An observed location and its revisions describe available media. A CUE program describes chapter intervals in CD frames. Resolve and verify the sheet and its source when adopting it. A catalog instance namespaces logical IDs. Release and disc owners use membership witnesses to survive reordering. |
| Analysis Core | A profile owns one executor. An explicit request snapshots logical members and retains its requested product. View leases share computations and expire independently. Engine keys include verified audio, stream interpretation, interval and producer. Monitor member outcomes, attempt progress and usable coverage separately. [Coordinator](musical-analysis.md) · [Catalog commands](analysis-requests.md) |
| Release structure and artwork | Direct and indexed views inventory one physical edition with the same observer. A content digest identifies encoded bytes. Owner, role and occurrence identify how those bytes are used. A primary selection requires an explicit owner binding and verified content. [Inventory, conventions and edits](release-artwork.md) |

## Profile and presentation

The player automatically prepares its active waveform. Visible table rows request compact spectral previews and share neighboring CUE work. A closed table releases its leases. Explicit requests continue and resume on restart. A preview retains color-independent powers alongside its ready-to-render thumbnail. Only an overview request pins the full reusable overview. Zoom uses a bounded cache of verified, generation-scoped detail.

The command-line executor and desktop read `analysis-settings.json` beside the profile. Absent fields use the defaults below. Changes apply when the executor next opens. Set `visible_previews` to `analyzed_only` to show existing previews and skip speculative reading of unprepared files. Both modes observe analysis published while the table is open.

```json
{
  "visible_previews": "on_demand",
  "limits": {
    "storage_bytes": 2147483648,
    "cache_bytes": 33554432,
    "max_leases": 512,
    "chapter_window": 4
  }
}
```

The headless commands and paged Rust interfaces are the entry points for an analysis monitor, release editor and booklet viewer. The current separator demonstrates regional progress, interruption and playable coverage with a deterministic center and residual. Both engines use CPU. The first adapter needing a model, a GPU or a computed prerequisite will need corresponding admission and dependency execution.

## Profile ownership

The current library schema is 8. Opening an incompatible database fails before changing it. The isolated schema-6 copy tool is for an owner-approved conversion to a new directory. Its first explicit scan establishes verified revisions for sources matching the earlier catalog observations. Schema 6 contains no digest that can retrospectively verify those original bytes. Review the copied profile against the intended media before adopting it. Keep the original profile closed and intact.

## Acceptance evidence

The flat four-disc Thunderdome release supplies 24 authored chapters per sheet. The original filenames in the FILE directives differ from the physical MP3 names, including punctuation drift on disc three. The resolver combines bounded local candidates with independent checks and rejects ambiguity. The real proof photograph is inventoried as proof. Its presence does not establish a front cover.

The topic checks cover blind-spot byte edits, metadata-only edits, restart and corrupt artifacts, same-source chapter equivalence, partial stem coverage, snapshot membership and artwork ownership. The private waveform journey exercised cold, warm and replaced inputs, playback, zoom, pan, follow and full-CD detail. The [integration PR](https://github.com/maikeleckelboom/dekzer/pulls?q=is%3Apr+head%3Aintegrate%2Fmusical-foundations) records exact-tree qualification and remaining owner decisions. Merge and personal-profile conversion each require owner approval.
