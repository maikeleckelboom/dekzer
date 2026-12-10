# Catalog relationships

A Track is the playable unit. A whole-file Track points to one verified audio source. A CUE Track also points to its sheet and carries its authored interval in 75 Hz ticks. Several Tracks can share the same audio. Verified audio revisions and stream identity already let analysis reuse compatible products. A separate recording identity would require evidence that two performances or editions are musically equivalent. Local ingestion supplies no such evidence.

Discs order Tracks within a local program. Folder families and CUE evidence project a release and its ordered discs. A catalog owner retains an independent local release or disc identity across unambiguous membership changes. Ambiguous splits retire the old association. This is sufficient for navigation, analysis and artwork. Release groups would require an edition-matching or authoring feature.

## Artists

An artist has a catalog-local integer identity. Its canonical name and aliases need not be unique. A provisional artist groups an observed spelling using Rust's trimmed Unicode lowercase mapping. Two people can share that spelling. A confirmed artist is created explicitly and receives credits through explicit assignment. Aliases participate in browse filtering and indexed artist search. An alias alone never reassigns a Track.

A performer credit and an album-artist credit each contain ordered members. Each member has an artist, the spelling used in the credit and its following joining phrase. A repeated artist counts once in a Track or release. The Artists destination includes available performers and album artists. A performer's releases include compilations and the other discs of a credited local release.

| Source evidence | Interpretation |
| --- | --- |
| A single artist field or CUE performer | Preserve the text. An isolated, explicit `feat.`, `ft.` or `featuring` marker with a name on each side supplies a provisional lead and guest. Preserve the marker's case and spacing. |
| Several artist fields in container order | Keep the original values and their boundaries. Display them with a semicolon and space. A literal name containing the same punctuation remains a distinct credit. |
| Ampersands, commas, slashes, similar names or repeated feature markers | Keep the literal credit. |
| An explicit performer correction | Bind the observed credit of one Track to ordered artist identities in a transaction. The member spellings and joining phrases must reproduce the source display. A retag makes the decision dormant until the same evidence returns. |

Listening occurrences retain the credit actually heard. Resolving a current artist leaves historical listening snapshots intact. Indexing and credit projection share the existing scan transactions. Reconciliation and identity resolution require no external requests.

The distinction between artist, credited name and joining phrase follows the [MusicBrainz artist credit model](https://musicbrainz.org/doc/Artist_Credits).

Artist organization links a credited spelling to a chosen browse identity in a reversible catalog edit. A Track-level correction can apply one interpretation to several Tracks sharing the same observed credit. Search uses the effective membership for artist, Track and release results. [Search and correction](search.md)

## Storage and admission

The library uses application ID `DZL2` and one `0001_initial.sql`. Opening a previous library generation refuses it unchanged. Integration requires a fresh library and a new catalog instance. Analysis has its own generation. Each product must meet its existing identity, verified audio, interval and producer requirements before reuse. [Persistence](persistence.md)

## Incremental publication

Discover directories off the UI thread. Publish verified Tracks in bounded batches as their local CUE ownership becomes known. Hold a release projection until its potential disc family is ready. Reconcile absences and durable disc and release owners after a complete scan. A canceled or unreadable subtree cannot prove removal. An unchanged NTFS journal receipt permits cheap automatic reconciliation. An explicit rescan verifies the media bytes.

Artist membership is indexed in both directions. Credit updates, search projection and Track publication participate in the same store transaction. Measure the Artists list separately from scoped Tracks and releases. Recheck query plans and the time to first playable Track as the collection grows.

Long result scans use cancellable reader connections so the catalog writer can continue. At 100,000 Tracks, a 16 MiB reader page cache covered an artist shelf’s repeated page visits. Planner statistics prevented sort-index scans on selective joins. Reproduce storage decisions with the library workload tests. [Original database measurements](https://github.com/maikeleckelboom/dekzer/blob/4c65a3e81af0a5d6e7cbd13431867c33e8f7e73c/docs/engineering/database-review.md)
