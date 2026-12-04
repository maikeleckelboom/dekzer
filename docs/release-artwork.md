# Release artwork

The release inventory describes external artwork for one recognized local edition. A folder inspection uses the same enriched tracks, CUE programs and grouping rules as direct browsing. A catalog inspection resolves the complete release through any of its current disc album IDs. The requested scope comes from sheet and tagged-disc directories. A CUE reference to audio in another directory grants no artwork access there.

Run these commands from PowerShell against a release folder or a disposable current-schema profile. Each inventory returns JSON on standard output. Pipe a Windows GUI executable to an output consumer to wait for completion.

~~~powershell
& $player --artwork-inventory folder $release | Out-String
& $player --artwork-inventory catalog $database $albumId | Out-String
~~~

Both modes call the same bounded observer. It reads names and file types in the established owner directories and recognized artwork folders. The manifest contains release-relative paths, suggested roles, release or disc associations, printed page spans and coverage issues. Equal encoded content at different paths retains every occurrence. A scanned spread occupies one booklet entry. TIFFs and PDFs can be inventoried as attachments. The thumbnail renderer accepts JPEG and PNG.

The reader recognizes printed page ranges such as `Inlay page 3-4`. Front and back scans with the same name prefix in that folder belong to the booklet. Inside a recognized artwork folder, bare numbers such as `7` and `3-4` also identify pages. A single CD can use `cd` and `cd back` for its label and reverse.

## Conventions

An optional profile-local file named `artwork-conventions.json` holds a JSON array of scoped rules. In folder mode the active Dekzer profile supplies the configuration. In catalog mode it comes from beside the selected database. Rules name absolute folder scopes. The nearest applicable scope for each field wins. Omit a field to inherit it and supply an empty array to disable it. Match folder names and front filename stems case-insensitively. Rule validation rejects traversal, path separators and duplicate scopes.

~~~json
[
  {
    "folder": "M:\\Music",
    "asset_folders": ["Covers", "Scans", "Album Photos"]
  },
  {
    "folder": "M:\\Music\\Atlas",
    "front_stems": ["Sleeve"]
  }
]
~~~

## Selections and role corrections

A complete successful index scan reconciles disc and release owners with the tracks observed in the scan. One prior owner and one current candidate must match uniquely in both directions. The displayed first disc can change while the release owner and its edits retain their identity. A split or merge that makes the previous match ambiguous detaches its choices. A partial scan confirms an existing owner only when its whole membership is observed unchanged. All previous witnesses and edits survive until a complete scan can reconcile changes. Removing a collection detaches its owners. Returning to the same path alone cannot reattach them.

A catalog report supplies a `binding` and saved `edits` for the release and the requested disc. An owner binding includes the catalog instance, owner ID and kind, scan generation and edit revision. Supply a relative path as the final inspection argument to verify one occurrence and obtain its SHA-256 digest. Inventory reads directory entries and available encoded file lengths. During a partial artwork inventory an explicitly named, observed occurrence can still be verified. Automatic front selection requires complete coverage.

~~~powershell
$report = & $player --artwork-inventory catalog $database $albumId $relativePath | ConvertFrom-Json
$owner = $report.owners | Where-Object { $_.binding.kind -eq 'release' }
$request = @{
    binding = $owner.binding
    change = @{
        operation = 'select'
        path = $relativePath
        digest = $report.verified_sha256
    }
} | ConvertTo-Json -Depth 8 -Compress
& $player --artwork-edit $database $albumId $request | Out-String
~~~

The **Set as cover** and **Reset cover** actions use the existing `select` and `clear_primary` operations. Setting a cover or correcting an artwork role takes an inventory location and verified digest. A role edit also supplies a role value. The `front` role means **Front cover**. Resetting the cover takes the binding and change `{"operation":"clear_primary"}`. The remaining operations are `set_role`, `clear_role`, `set_booklet_order` and `clear_booklet_order`. Fetch a fresh binding after each successful edit. A competing edit, rescan, changed file or invalid binding rejects the transaction.

A cover choice pins an occurrence and its exact bytes. Resolving the thumbnail checks the opened object through Media Core, decodes its stable reader and checks the binding again before publishing. The original source stays on its medium. A proof photograph, disc label or booklet image retains its artwork role when chosen as a cover. Role corrections and booklet order remain independent.

## Cover resolution

Each surface tries these candidates in order until it can render one.

| Surface | Precedence |
| --- | --- |
| Player, Windows Now Playing and Music Browser Cover cells | Current disc selection → release selection → current track's embedded picture → automatic disc front → automatic release front. |
| Individual disc headings and disc pages within a release | Disc selection → release selection → automatic disc front → automatic release front → embedded picture from the disc's first available track. |
| Release shelves, release pages and playlist or collection Release Covers | Release selection → automatic release front → the canonical first disc's selection, automatic front and representative embedded picture. A playlist's entry order decides which releases enter its composition. The release's disc order decides each cover's fallback. |

External automatic fronts require complete name coverage and exactly one associated JPEG or PNG with an effective Front cover role. The same conventions apply in gallery and cover discovery. A verified role correction applies within the owner for which it was saved. Missing or changed role evidence leaves the inferred role in effect. Presentation bounds verification to 32 front-related corrections per owner lookup. The gallery can still project other confirmed edits. Incomplete or ambiguous automatic fronts fall through to the next candidate. A saved selection can still resolve from an observed occurrence during a partial inventory. If it is unavailable, the next candidate can render while the selection remains saved. A pinned external location stays excluded from automatic discovery for that owner until reset.

A catalog TrackId resolves through its current track and has priority over the locator. A locator can discover a catalog identity for a track without an ID. A registered disc supplies the catalog artwork owner. A detached track can use the authored program or tagged disc observed by the Files browser or a bounded inspection of its anchor folder. This also applies after adding the track to a playlist. An album row alone supplies no registered ownership. Broader release packaging requires established release membership, and a folder shared by several editions supplies no automatic packaging. The external source of a CUE chapter never grants sidecar access.

Schema 9 reserves the retired `albums.cover` column. Remove it with the next necessary schema revision.

Visible covers use a bounded, cached name lookup per group and listing. The lookup retains front suggestions and locations with cover or role edits. It reads no image bytes for ordinary suggestions until a candidate needs pixels. Only cover-related corrections and displayed candidates require verification. Media refresh reruns discovery. A committed artwork edit invalidates the displayed cover lookups, including identity compositions and the player's Windows media metadata.

## Embedded FLAC pictures

The report lists distinct backing audio files once for the current edition. Open a file explicitly to enumerate its native FLAC PICTURE descriptors. Catalog inspection takes an album ID and one of the returned file IDs. Pass an ordinal to calculate the SHA-256 digest of that picture's encoded bytes.

~~~powershell
& $player --artwork-pictures file $audioPath | Out-String
$pictures = & $player --artwork-pictures catalog $database $albumId $fileId $ordinal | ConvertFrom-Json
~~~

Each descriptor retains its original picture type, MIME, description, declared dimensions, length and ordinal. For catalog edits use its returned `location` and `verified_sha256` in the same edit request as an external image. Front, back and disc-label tags supply role suggestions. Linked pictures remain descriptors only. No URL fetch occurs.

The locator binds the catalog file, container revision, qualified audio revision and ordinal. A replaced or reordered tag can reconnect a saved picture only when its audio evidence still matches and the complete encoded digest identifies exactly one picture in that source. Duplicates remain distinct on the original verified revision. Rescans and media access check the file's current musical owner. Enumeration and thumbnails have separate budgets. The compact tag reader tries the embedded front picture or the first picture when no front is tagged. A FLAC source with verified role corrections requires one effective JPEG or PNG front. A disc correction takes precedence over a release correction for the same embedded occurrence.

## Gallery and booklet

Open a gallery from a catalog member on a worker. The release view includes shared packaging and every disc. A disc view includes its own images, shared packaging, unresolved suggestions and other occurrences explicitly edited for that disc. Each view applies the edits of its selected owner. The returned disc list maps disc numbers to catalog navigation IDs and durable owners. A saved occurrence that fails verification remains observable in `detached_edits`.

~~~powershell
$gallery = & $player --artwork-gallery $database $albumId release | ConvertFrom-Json
$gallery.booklet | ForEach-Object { $gallery.assets[$_].path }
$disc = & $player --artwork-gallery $database $albumId disc | ConvertFrom-Json
$verified = & $player --artwork-gallery $database $albumId release --verify $relativePath | ConvertFrom-Json
~~~

`set_role` with `{"booklet_page":{"first":7,"last":8}}` associates one scan with both printed pages. Use equal positive endpoints for a single page. `set_booklet_order` takes the same occurrence and digest plus an unsigned `position`. Explicitly ranked entries form an ordered prefix, followed by entries in inferred printed order. Clearing an order leaves the role and page association intact. Equal ranks use the printed sequence and stable occurrence order. Reopening retains verified corrections. The originals stay on their medium.

The reader arranges all visible booklet entries in a draft. Saving verifies the occurrences and writes their ranks in a single owner-fenced transaction. Restoring printed order clears the owner’s ranks, including detached ranks. Cover choices and roles have independent storage.

The owner binding changes after a committed role, cover or sequence edit. Current snapshots can refresh their edits against the retained inventory. A rescan or a change to the set of physical files requires an inventory reload. The application observes the shared catalog publication revision every two seconds and publishes `CatalogEvent::ArtworkChanged`.

External JPEG/PNG and native FLAC pictures have bounded image delivery. TIFF/PDF images remain inventoried attachments. Users can stream-verify an attachment to correct its role or page association. For a uniquely reattached embedded image, the original saved edit key is in `asset.edit.path`. Use that key when clearing a detached or recovered edit from the headless interface. [Frontend integration, sizes and resource limits](marker-artwork-frontend.md)

## Thumbnail residency

A pending or displayed thumbnail belongs to the GPUI elements presenting it. Multiple surfaces share the asset and its completion notification. When the last element leaves, queued work is canceled, a ready image releases its atlas allocation, and up to 16 MiB or 256 retired results remain available on the CPU. Native rendering uploads a returning image when it paints. Two decoder permits are shared with other artwork delivery. The release overview derives its device-pixel bucket from the contained scan’s dimensions.

Each Artwork browser prepares visible release inventories before the adjacent strips. It keeps up to 24 offscreen editions with at most 1,024 artwork items between them. Hiding or replacing the browser releases its inventories. Catalog refresh and artwork edits create a fresh observation. File observations carry object identity, size, modification time and filesystem change time where available. Reading the header from the observed file preserves progressive image geometry.

Verified external scans, pinned covers and gallery FLAC pictures can reuse prepared RGBA pixels in the profile’s rebuildable music cache. The key combines the SHA-256 digest of the image bytes with the requested edge. A disk hit still opens and verifies the source and honors the caller’s owner checks. Writes and FIFO eviction share one SQLite transaction with a limit of 128 MiB of payload or 2,048 renditions. Cache failure falls back to decoding. SQLite pages and journal storage are additional.
