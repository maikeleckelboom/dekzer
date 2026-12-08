# Persistent library and personal collections

## Listening controls

- Open a folder and choose **Add Folder to Library** from the Music Browser menu, **Add to Library** from its menu in Files, or drag it from Files onto Library. **Add Music Folder…** is in the Library tab's menu and the empty Tracks view. Choose its Library entry to browse the index. **Albums / CDs** opens the disc list. Open a disc to browse its CUE chapters. The address bar, Back and Forward follow indexed locations.
- Ctrl+F searches the current view. Terms include `artist:`, `album:`, `format:`, `liked:yes` and `rating:4` (four or five stars). Click a heading to cycle through ascending, descending and original order.
- Right-click a track-table header to show or hide columns, pin it to either edge, or unpin it. Drag headers to reorder columns within a pin group. CD and grouped-disc views, mixed views, and playlists save their layouts separately. **Reset Columns** restores that view's defaults, with all columns unpinned and **Favorite** visible as the last column at 88 logical pixels. Title is always available.
- Drag a column's right edge to resize it. Right-pinned columns resize from their left edge. An untouched layout shares spare room between Title, Artist and Album. **Cover** is optional and appears by default in mixed views and playlists. Widening it grows the artwork up to 96 pixels and adjusts row height. When pins crowd a narrow pane, the inner columns scroll at their saved widths. Widening the pane restores their fixed positions.
- Click a heart in **Favorite** or a star in **Rating** to edit one track. Unliked hearts appear when you hover the row or focus the button. Enter or Space activates a focused heart. Alt+L toggles likes on the selection. Alt+1 through Alt+5 set its rating, and Alt+0 clears it. Liked Tracks includes saved favorites whose sources are missing.
- Ctrl+N creates a playlist. Drag tracks onto its entry in Library or choose **Add to Playlist** from their context menu. Ctrl-click or Shift-click selects multiple rows. Shift+Up and Shift+Down extend a range from the keyboard.
- Playlists preserve repeated occurrences. In the original, unfiltered order, drag entries before another entry or use Ctrl+Shift+Up and Ctrl+Shift+Down. Delete removes selected occurrences. Browsing and editing a playlist leave the playback queue independent.
- Double-click plays from the selected track within its CD, or from the chosen occurrence in a playlist. A loose recording plays individually. **Add All to Queue** explicitly requests the whole view. A root's context menu offers rescan and removal.

## Storage and identity

The permanent `dekzer-library.sqlite3` lives alongside the workspace profile, with authored playlist and collection images in `Library/Artwork/`. Parsed sheets, audio headers, artwork-related data and waveform analysis can be rebuilt independently. Foreign keys protect tracks referenced by likes, ratings or playlist entries. Removing a root detaches personal tracks. Removing music from disk leaves its personal entries in place.

A physical audio source and its CUE sheet each have a file ID. A standalone track is anchored to its audio file. A chapter is anchored to its sheet and authored number, with a separate part for the recorded lead-in. Source IDs and CD-frame bounds describe playback. Tagged albums include the folder and disc number in their grouping. Playlist entries have independent IDs so two occurrences of the same track can be moved separately.

Indexing and catalog adoption verify the opened container and store its full SHA-256, audio revision scheme and audio digest. The catalog can recognize a tag or artwork edit when Media Core verifies the equivalent audio representation. Unqualified layouts use the whole container conservatively. Relocation requires an absent old path, unique native identity and matching verified content. Sampled bytes, file size and time narrow candidates and support economical availability checks in browse views. An explicitly converted library has only its historical observations until the first verified rescan. That scan establishes the baseline for subsequent comparisons. A tag refresh reads the observed container again before publishing metadata.

When a new recording claims a path, its predecessor keeps its last display path, marks and playlist occurrences as unavailable. For CUE chapters, the source ID and both CD-frame bounds must also agree. Text corrections keep the track ID. Reauthoring a slice creates a different track, and restoring the original slice on the same source can bring its saved entries back. Detached playlist sources are checked on a background worker. The playback queue continues to own its snapshots.

The samples cannot detect every edit between sampled regions. Re-encoding, a tag rewrite in a container without a recognized payload range, or replacing a large file without corroborating identity may create a new ID. Personal collections retain their existing entries when Dekzer cannot verify the audio.

Each index pass uses a separate connection and a root generation. Each batch checks ownership under the SQLite write lock. A retired scan cannot publish new availability after root removal or a competing scan. A completed walk marks absent paths missing and protects unreadable areas. Header reads take place outside library write transactions. New libraries are created by the store's migration chain. A library this build cannot open, including every store from before the clean baseline, is refused unchanged. [Persistence](engineering/persistence.md)

The Artists destination indexes explicit performer and album-artist credits. An artist's Tracks view contains the recordings they perform. Releases includes both those recordings' releases and releases explicitly credited to the artist, with multi-disc releases counted once. Album-artist credits come from audio tags and the sheet-level CUE performer. Missing or conflicting release credits stay blank. Names are trimmed and compared case-insensitively without splitting credits.

## Personal-profile conversion

Converting personal data and activating the converted profile each require explicit owner approval. The converter reads a closed historical profile (library schema 8 or 9, identity store 2, analysis store 3 or 4) and writes a new profile directory. It never modifies the original. [The historical conversion](engineering/persistence.md#the-historical-conversion)

### Prepare rollback and back up the closed profile

1. Preserve the historical production executable that matches the profile outside all Cargo output directories and record its SHA-256 with `Get-FileHash -LiteralPath $historicalExe -Algorithm SHA256`. Build the converted profile's executable from the reviewed revision with `.\build.ps1 -Release` and record its digest too.
2. Record the profile path the current launcher uses. The default is `%LOCALAPPDATA%\Dekzer`; a launcher that sets `DEKZER_PROFILE_DIR` uses that directory. Quit Dekzer from its menu or tray and wait for every Dekzer process using the profile to exit. Keep the original closed until activation; if it is used again, take a fresh backup and repeat the conversion.
3. Set `$historicalProfile` and `$fullBackup` to distinct absolute paths under a private parent outside the profile. Copy the complete directory, including SQLite sidecars, and verify relative paths, SHA-256 hashes and link targets against the source. Keep the full backup closed as the rollback snapshot.

~~~powershell
robocopy $historicalProfile $fullBackup /E /COPY:DAT /DCOPY:DAT /SL /SJ /R:2 /W:2
if ($LASTEXITCODE -notin 0, 1) { throw "Verify the full profile backup before proceeding." }
~~~

### Convert and verify

Set `$convertedProfile` to a new path outside the original and the backup, and run the converter from the reviewed checkout:

~~~powershell
cargo run --locked --release -p profile-conversion -- $fullBackup $convertedProfile --report "$convertedProfile-report.json"
if ($LASTEXITCODE -ne 0) { throw "Profile conversion failed." }
~~~

The converter stages each store with SQLite's backup API, requires integrity and foreign-key checks to pass, and refuses any other schema. It writes `dekzer-library.sqlite3`, `Library/Artwork/` and `dekzer-analysis.sqlite3` through their migration chains. It then requires the canonical views of Favorites, ratings, playlists and their entry order, listening history, registered collections, referenced Track and file identities, cue points, release artwork choices, booklet order, authored identities and `catalog_identity` to equal the historical ones, the rebuilt listening totals and groups to equal the stored ones, every authored image to match its recorded digest, and analysis requests, policies and products to be unchanged. Every other profile file is copied and verified by digest, except `Cache/`, locks and database sidecars. The workspace file keeps its values, without its cover choices and with the Files panel key renamed. On failure the destination is left empty. Review the report's rules and digests before the first launch.

### First launch and activation

1. Launch the converted profile's executable against the new profile with a session-scoped `DEKZER_PROFILE_DIR`. Confirm that the workspace layout, queue, custom views and artwork restore. Keep playback stopped and personal collections unedited while comparing.

~~~powershell
$previousProfileDir = $env:DEKZER_PROFILE_DIR
try {
    $env:DEKZER_PROFILE_DIR = $convertedProfile
    Start-Process -FilePath $convertedExe -Wait
} finally {
    $env:DEKZER_PROFILE_DIR = $previousProfileDir
}
~~~

2. Rescan one known online collection from its context menu, quit, and check that its scan time advanced and its sources acquired verified revisions. Check Favorites, ratings, playlist order, listening history, custom artwork and settings again. Review unexpected missing, changed or ambiguous sources before activation.
3. After the owner accepts the results and explicitly approves activation, point the normal launcher at the converted executable and profile. Keep the original and the full backup. To roll back, close Dekzer, verify the historical executable's digest, and launch it against the original profile or a verified restoration of the backup. A historical executable never opens a converted profile.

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
