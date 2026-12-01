# Release artwork

The release inventory describes external artwork for one recognized local edition. A folder inspection uses the same enriched tracks, CUE programs and grouping rules as direct browsing. A catalog inspection resolves the complete release through any of its current disc album IDs. The requested scope comes from sheet and tagged-disc directories. A CUE reference to audio in another directory grants no artwork access there.

Run these commands from PowerShell against a release folder or a disposable current-schema profile. Each inventory returns JSON on standard output. Pipe a Windows GUI executable to an output consumer to wait for completion.

~~~powershell
& $player --artwork-inventory folder $release | Out-String
& $player --artwork-inventory catalog $database $albumId | Out-String
~~~

Both modes call the same bounded observer. It reads names and file types in the established owner directories and recognized artwork folders. The manifest contains release-relative paths, suggested roles, release or disc associations, printed page spans and coverage issues. Equal encoded content at different paths retains every occurrence. A proof photograph is a release candidate. Automatic front selection requires one front suggestion for the owner and complete inventory coverage. Inspect individual editions when more than one candidate release occupies a folder. A scanned spread occupies one booklet entry. TIFFs and PDFs can be inventoried as attachments. The thumbnail renderer accepts JPEG and PNG.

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

A complete successful index scan reconciles disc and release owners with the logical recordings that were observed. One prior owner and one current candidate must match uniquely in both directions. The displayed first disc can change while the release owner and its edits retain their identity. A split or merge that makes the previous match ambiguous detaches its choices. A partial scan confirms an existing owner only when its whole membership is observed unchanged. All previous witnesses and edits survive until a complete scan can reconcile changes. Removing a collection detaches its owners. Returning to the same path alone cannot reattach them.

A catalog report supplies a `binding` and saved `edits` for the release and the requested disc. An owner binding includes the catalog instance, owner ID and kind, scan generation and edit revision. Supply a relative path as the final inspection argument to verify one occurrence and obtain its SHA-256 digest. Name-only inspection reads filesystem entries. During a partial artwork inventory an explicitly named, observed occurrence can still be verified. Automatic front selection requires complete coverage.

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

Supported operations are `select`, `clear_primary`, `set_role` and `clear_role`. Selection and role edits take an inventory location and verified digest. A role edit also supplies a role value from the inventory schema. Clearing the primary takes the binding alone inside the request with `{"operation":"clear_primary"}` as its change. Fetch a fresh binding after each successful edit. A competing edit, rescan, changed file or invalid binding rejects the transaction. Indexed release shelves and disc sections honor verified primary selections. Existing track-specific pictures remain available to individual track consumers.

Selections pin an occurrence and its exact bytes. Resolving a pinned thumbnail checks the opened object through Media Core, decodes its stable reader and checks the binding again before publishing. The source remains on the original medium. The stored selection survives disconnection and content replacement. A refreshed renderer cannot present replacement bytes under that selection. Cleared or unselected owners use the current automatic cover presentation.

## Embedded FLAC pictures

The report lists distinct backing audio files once for the current edition. Open a file explicitly to enumerate its native FLAC PICTURE descriptors. Catalog inspection takes an album ID and one of the returned file IDs. Pass an ordinal to calculate the SHA-256 digest of that picture's encoded bytes.

~~~powershell
& $player --artwork-pictures file $audioPath | Out-String
$pictures = & $player --artwork-pictures catalog $database $albumId $fileId $ordinal | ConvertFrom-Json
~~~

Each descriptor retains its original picture type, MIME, description, declared dimensions, length and ordinal. For catalog edits use its returned `location` and `verified_sha256` in the same edit request as an external image. Front, back and disc-label tags supply role suggestions. Linked pictures remain descriptors only. No URL fetch occurs.

The locator binds the catalog file, container revision, qualified audio revision and ordinal. A replaced or reordered tag can reconnect a saved picture only when its audio evidence still matches and the complete encoded digest identifies exactly one picture in that source. Duplicates remain distinct on the original verified revision. Rescans and media access check the file's current musical owner. Enumeration and thumbnails have separate budgets. Other containers keep their current single representative picture for normal playback and table presentation.

## Rendering and frontend integration

The `artwork-image` crate accepts a file handle or an external image path and returns a bounded thumbnail. It streams JPEG and PNG data, admits up to 64 MiB of encoded input, checks dimensions against 8,192 pixels and limits raster and codec storage estimates per job. The player, art tiles and imported identities use the application's two decode permits. Native texture caches keep their existing device-pixel sizes and eviction budgets.

The `release-structure` crate exposes the folder scope, conventions, ordered manifest and inferred associations without GPUI. Catalog owners and membership are available through `store::musical_owners`. Gallery and booklet components can use the manifest order and page spans. A stored correction applies only when its relative locator and verified digest both match. Catalog picture inventory and primary selection currently support native FLAC. Authored booklet sequence editing, original-resolution tile delivery and manual reattachment of detached owners remain separate frontend and media work.
