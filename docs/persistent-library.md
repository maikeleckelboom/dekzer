# Persistent library and personal collections

## Listening controls

- Open a folder and choose **Add Folder to Library** from the Music Browser menu, **Add to Library** from its menu in Locations, or drag it from Locations onto Library. **Add Music Folder…** is in the Library tab's menu and the empty Tracks view. Choose its Library entry to browse the index. **Albums / CDs** opens the disc list. Open a disc to browse its CUE chapters. The address bar, Back and Forward follow indexed locations.
- Ctrl+F searches the current view. Terms include `artist:`, `album:`, `format:`, `liked:yes` and `rating:4` (four or five stars). Click a heading to cycle through ascending, descending and original order.
- Right-click a track-table header to show or hide columns, pin it to either edge, or unpin it. Drag headers to reorder columns within a pin group. CD and grouped-disc views, mixed views, and playlists save their layouts separately. **Reset Columns** restores that view's defaults, with all columns unpinned and **Favorite** visible as the last column at 88 logical pixels. Title is always available.
- Drag a column's right edge to resize it. Right-pinned columns resize from their left edge. An untouched layout shares spare room between Title, Artist and Album. **Cover** is optional and appears by default in mixed views and playlists. Widening it grows the artwork up to 96 pixels and adjusts row height. When pins crowd a narrow pane, the inner columns scroll at their saved widths. Widening the pane restores their fixed positions.
- Click a heart in **Favorite** or a star in **Rating** to edit one track. Unliked hearts appear when you hover the row or focus the button. Enter or Space activates a focused heart. Alt+L toggles likes on the selection. Alt+1 through Alt+5 set its rating, and Alt+0 clears it. Liked Tracks includes saved favorites whose sources are missing.
- Ctrl+N creates a playlist. Drag tracks onto its entry in Library or choose **Add to Playlist** from their context menu. Ctrl-click or Shift-click selects multiple rows. Shift+Up and Shift+Down extend a range from the keyboard.
- Playlists preserve repeated occurrences. In the original, unfiltered order, drag entries before another entry or use Ctrl+Shift+Up and Ctrl+Shift+Down. Delete removes selected occurrences. Browsing and editing a playlist leave the playback queue independent.
- Double-click plays from the selected track within its CD, or from the chosen occurrence in a playlist. A loose recording plays individually. **Add All to Queue** explicitly requests the whole view. A root's context menu offers rescan and removal.

## Storage and identity

The permanent `library.sqlite3` lives alongside the workspace profile. Parsed sheets, audio headers, artwork-related data and waveform analysis can be rebuilt independently. Foreign keys protect tracks referenced by likes, ratings or playlist entries. Removing a root detaches personal tracks. Removing music from disk leaves its personal entries in place.

A physical audio source and its CUE sheet each have a file ID. A standalone track is anchored to its audio file. A chapter is anchored to its sheet and authored number, with a separate part for the recorded lead-in. Source IDs and CD-frame bounds describe playback. Tagged albums include the folder and disc number in their grouping. Playlist entries have independent IDs so two occurrences of the same track can be moved separately.

Indexing and catalog adoption verify the opened container and store its full SHA-256, audio revision scheme and audio digest. The catalog can recognize a tag or artwork edit when Media Core verifies the equivalent audio representation. Unqualified layouts use the whole container conservatively. Relocation requires an absent old path, unique native identity and matching verified content. Sampled bytes, file size and time narrow candidates and support economical availability checks in browse views. An explicitly converted library has only its historical observations until the first verified rescan. That scan establishes the baseline for subsequent comparisons. A tag refresh reads the observed container again before publishing metadata.

When a new recording claims a path, its predecessor keeps its last display path, marks and playlist occurrences as unavailable. For CUE chapters, the source ID and both CD-frame bounds must also agree. Text corrections keep the track ID. Reauthoring a slice creates a different track, and restoring the original slice on the same source can bring its saved entries back. Detached playlist sources are checked on a background worker. The playback queue continues to own its snapshots.

The samples cannot detect every edit between sampled regions. Re-encoding, a tag rewrite in a container without a recognized payload range, or replacing a large file without corroborating identity may create a new ID. Personal collections retain their existing entries when Dekzer cannot verify the audio.

Each index pass uses a separate connection and a root generation. Each batch checks ownership under the SQLite write lock. A retired scan cannot publish new availability after root removal or a competing scan. A completed walk marks absent paths missing and protects unreadable areas. Header reads take place outside library write transactions. New libraries are created directly at schema 9. Existing libraries at another schema are refused without a reset or an in-app upgrade.

The Artists destination indexes explicit performer and album-artist credits. An artist's Tracks view contains the recordings they perform. Releases includes both those recordings' releases and releases explicitly credited to the artist, with multi-disc releases counted once. Album-artist credits come from audio tags and the sheet-level CUE performer. Missing or conflicting release credits stay blank. Names are trimmed and compared case-insensitively without splitting credits.

## Personal-profile conversion

Conversion of personal data and activation of the converted profile each require explicit owner approval. Use PowerShell and distinct absolute paths for the original profile, full backup, working copy, and trial destination.

### Prepare rollback and back up the closed profile

1. Save the Windows production executable for the original schema (6 or 8) outside all Cargo output directories. Verify its SHA-256 with `Get-FileHash -LiteralPath $originalExe -Algorithm SHA256`. The qualified PR #66 executable has digest `B85A7C9CA3D9BB678D1490F073EA653B2A6E2E9B3F1A9C5F678F5599F3637E65`. For schema 8, preserve the original launcher and its exact binary digest. Prepare a separate schema-9 executable from the reviewed marker and artwork revision with `.\build.ps1 -Release` and record its digest before opening the trial. [Schema-6 build record](https://github.com/maikeleckelboom/dekzer/pull/66) · [Accepted schema-8 implementation](https://github.com/maikeleckelboom/dekzer/commit/5e493156fcc5eef8b0ca7487342017ec00de676e)
2. Record the path used by the current launcher. The default is `%LOCALAPPDATA%\Dekzer`. A launcher that sets `DEKZER_PROFILE_DIR` uses that directory. Quit Dekzer from its menu or tray and wait for every Dekzer process using the profile to exit. Keep the original closed through validation. If normal use resumes in the original profile, take a fresh backup and repeat the trial before cutover. Choose fresh sibling destinations under a private backup parent outside the original profile. Use storage with enough room for both full copies and the trial.
3. Set `$legacyProfile`, `$fullBackup`, and `$workingCopy` to those paths. Copy the full directory, including SQLite sidecars, custom configuration, owned artwork, and caches. Verify relative paths, file SHA-256 hashes, and link targets against the source for each copy. Keep the full backup closed as the rollback snapshot. Give the working copy its own copies of any writable profile files reached through links. Keep the original and backup links intact.

~~~powershell
robocopy $legacyProfile $fullBackup /E /COPY:DAT /DCOPY:DAT /SL /SJ /R:2 /W:2
if ($LASTEXITCODE -notin 0, 1) { throw "Verify the full profile backup before proceeding." }
robocopy $fullBackup $workingCopy /E /COPY:DAT /DCOPY:DAT /SL /SJ /R:2 /W:2
if ($LASTEXITCODE -notin 0, 1) { throw "Verify the working copy before proceeding." }
~~~

### Convert the copy and validate before rescan

1. Open `library.sqlite3` from the closed working copy with SQLite `mode=ro`. Require `PRAGMA user_version` to return `6` or `8`, `PRAGMA integrity_check` to return `ok`, and `PRAGMA foreign_key_check` to return no rows. Pause for a compatible export or conversion plan if the schema differs.
2. Set `$repo` to the checkout of the accepted implementation and `$trialProfile` to a new path with an existing parent outside the original, backup, and working copy. Run the copy tool from that checkout so it uses the matching schema.

~~~powershell
python "$repo\tools\copy_library_to_current_schema.py" $workingCopy $trialProfile
if ($LASTEXITCODE -ne 0) { throw "Profile conversion failed." }
~~~

3. Compare the closed trial with the working copy before the first launch. Apply the same SQLite checks and require schema `9` in the trial. A schema-8 copy retains the same `catalog_identity`, verified file revisions, artwork owners, membership witnesses and edits. Compare those rows and compare every table in its schema-3 `analysis.sqlite3`, including request membership, jobs, artifacts and dependency edges. Compare rows and IDs for `likes`, `ratings`, `playlists`, `playlist_entries`, and `listening_occurrences`. Compare playlist entries in `playlist_id, position, id` order to detect changed order or lost duplicates. Compare `id, path, path_key, name, added_at` in `roots`, and `id, anchor, source, part, first_tick, last_tick` in `tracks` for the combined `track_id` values referenced by Favorites, ratings, playlist entries, and listening occurrences.
4. Verify copied workspace, custom JSON settings, conventions, owned artwork and other user files by relative path and hash. Compare the identity ledger's integrity and its `identities`, `images` and `adopted` rows. The tool copies the complete closed profile except for the rebuildable `Cache`, analysis process lock, and sidecars of the databases copied via SQLite backup. A schema-8 source keeps its compatible analysis database and explicit requests. A schema-6 source starts a fresh analysis store in its new catalog namespace. Keep its original journal in the full backup. Check that trial-owned writable files and links resolve outside the original and backup directories before launch. [Analysis settings](musical-foundations.md#profile-and-presentation)

### Run the first rescan and decide whether to activate

1. Set `$schema9Exe` to the separate schema-9 executable and launch it against the trial. Use a session-scoped profile override. Confirm that the workspace layout, queue, custom views, and artwork restore in the trial. Keep playback stopped and leave personal collections unedited while comparing the two profiles.

~~~powershell
$previousProfileDir = $env:DEKZER_PROFILE_DIR
try {
    $env:DEKZER_PROFILE_DIR = $trialProfile
    Start-Process -FilePath $schema9Exe -Wait
} finally {
    $env:DEKZER_PROFILE_DIR = $previousProfileDir
}
~~~

2. In Library, open the context menu of one known online collection and choose **Rescan**. Wait for completion, then quit Dekzer and repeat the integrity and personal-row comparisons on the closed trial. Check that the selected root's scan time advanced and that expected online sources acquired `verified_container` and `verified_audio`. Inspect representative standalone and CUE playlist entries for the intended source and chapter boundaries. Check Favorites, ratings, playlist order, listening history, and custom artwork and settings again. Use the same checks for each subsequent online collection and leave offline roots registered. For a schema-6 source the first scan establishes strong revision evidence. A schema-8 source already has its established revisions and owner bindings. In both cases review unexpected missing, changed, or ambiguous sources before adoption.
3. After the owner accepts the results and explicitly approves activation, point the normal launcher to the schema-9 executable and the verified trial directory. Retain the original and the verified full backup. For rollback, close the schema-9 process, verify the archived executable's digest again, and use the same launch block with the original schema's executable and the original profile or a separate verified restoration of the full backup. Keep the trial available for investigating discrepancies.

## Paging and ownership

The browser owns navigation and search. The table delegate owns the ordered keys, painted rows and selection. The catalog sends personal edits to SQLite and projects the resulting marks and playlist summaries into GPUI. The audio engine consumes independent track snapshots.

Each search or sort materializes one 64-bit key per matching row, with stable tie breakers. Metadata is fetched around the viewport with 64 rows of prefetch. The table trims its cache after 4,096 full rows. The SQLite worker retains the latest pending read per view and up to 128 pending requests in total. Running superseded SQL reads have a progress handler. Views also check the generation before applying an asynchronous result. Personal writes retain FIFO order and shutdown drains accepted edits.

The filesystem walk and album grouping still require memory proportional to the collection being scanned. Substring searches examine the candidate set. Rendering a track page does not materialize the entire library. Explicitly queuing an entire library does.

## Windows verification

An isolated debug profile at volume zero opened a standalone WAV folder and the Thunderdome archive. Registering the archive produced 108 discs and 2,123 logical tracks. One run recorded 309 ms between root registration and the initial index commit. This was a warm-filesystem observation on the real archive. It excludes later tag enrichment and screen presentation.

Opening *The Original Dreamteam (CD1)* displayed 13 tracks. Searching for `artist:buzz` returned three. Sorting by title put *Boomerang (Koala mix)* first. Clicking its heart and fourth star left playback stopped. Two CUE chapters and a standalone WAV were dragged into *Listening set*. Moving the WAV to the first position preserved all three entries. The context menu queued *Boomerang*, and double-clicking started its transport and waveform. Browsing Liked Tracks and navigating back preserved playback. Restart restored the playlist order, four stars, favorite, registered root and paused queue position.

[Mixed playlist during muted CUE playback](https://github.com/maikeleckelboom/dekzer/blob/06c7dcdf5d2db576a4307016bb9599b6be65a062/docs/evidence/persistent-playlist.png)

In the same playlist, moving the temporary WAV outside its registered collection retained its entry at position one. Dekzer marked the entry unavailable and explained why it could not play. Returning the same file under a new name restored availability and refreshed its filename-derived title. Read-only checks confirmed that its file, track and playlist-entry IDs stayed the same. Two-row keyboard selection and reordering preserved the selected order, and the disc breadcrumb, Back and Forward restored the expected indexed views.

Temporary filesystem tests cover verified same-volume relocation, ambiguous copies, missing and restored sources, root removal during a scan, competing scans, and refusal of incompatible databases. [Current Windows and large-library tests](interaction-refinement.md#windows-qualification)
