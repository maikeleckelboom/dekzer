# Automatic catalog reconciliation

Dekzer opens the saved catalog, then checks registered folders on a background indexer. A launch used to queue the same verification as the listener's Rescan command. For each distinct audio source encountered, the indexer opened a verified Media Core source. Its container digest traverses byte zero through end of file with a 128 KiB buffer and derives the format-specific audio identity in the same pass. Disabling the Analysis column or opening an empty analysis store leaves that path active.

Automatic discovery still enumerates registered online folders and reads authored sheet programs. On Windows it can reuse an existing verified catalog observation for an unchanged recording. Each receipt lives in the disposable music cache and binds the path, volume GUID, USN journal identifier, V2 file reference, file USN and verified container digest. The persisted catalog must also match the native file identity, size, modification time and bounded media samples. Those samples include a prefix of up to 64 KiB and up to three 8 KiB payload windows. A handle excludes writers and replacement during the observation, and a fresh path lookup checks the witness before reuse. When a CUE sheet names a missing file, corroboration reads tags and timeline from a clone of the pinned audio handle. It checks the recovered locator again before accepting the association. Media Core still verifies sources for playback preparation and publication.

A missing receipt, a new or changed path, an unsupported stream, an unavailable journal or an invalid journal epoch takes the full verification path. The existing verified one-to-one relocation rules preserve track ownership. An offline collection keeps its saved entries. If the root disconnects during reconciliation, the missing-entry transaction rolls back. Explicit Rescan requests full verification, including when requested while lightweight discovery is active.

The first startup after installing the change builds receipts. Each subsequent automatic scan still walks directory entries, reads small sheets and samples sources. This avoids a persistent volume-wide journal cursor, elevated permissions, and replay across disconnected volumes. Very large folder counts, remote filesystems and change notification while the app stays open remain separate measurement opportunities. [File USN data](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_read_file_usn_data) · [Change journal identifiers](https://learn.microsoft.com/en-us/windows/win32/fileio/using-the-change-journal-identifier)

## Windows measurements

Two launches of the same optimized qualifier used a private silent desktop, the same isolated catalog, three online roots, one offline root and no analysis request. The starting catalog described 210 audio files totaling 63.57 GiB. “Window” measures the appearance of the native top-level window. The sampler checked root completion every half second and allowed three seconds of settling before reading final counters.

| Measure | Empty verification cache | Warm verification cache |
| --- | ---: | ---: |
| Window visible | 0.844 s | 0.313 s |
| All online roots reconciled | 70.406 s | 1.313 s |
| Process logical reads | 66.11 GB | 0.119 GB |
| Machine-wide disk reads | 59.92 GB | 0.100 GB |
| Stored journal receipts | 118 | 118 |

The three online roots contained 118 distinct audio files. A fourth, disconnected root retained its 92 audio entries. The first implementation reused 114 receipts and still read 696 MB on warm launch. Four MP3s totaling 576 MB needed exceptional CUE filename recovery. Keeping the corroborating reader tied to its verified receipt reduced warm reads by another 577 MB. All 2,321 track identity rows and all 322 file presence and revision rows matched the starting snapshot, as did likes, ratings, playlists and playlist entries. The process counter includes cached reads. The physical counter covers the whole machine during each interval, including unrelated activity. The benchmark collected aggregate counters. The file ranges above come from the verified code paths. [Measurement record](evidence/catalog-startup.json)

Run `python -B tools/benchmark_catalog_startup.py <qualification-exe> <isolated-library.sqlite3> <new-output-directory>` on Windows with the registered media accessible. The tool copies the catalog and records both launches.

To qualify mutation detection, set `DEKZER_TEST_JOURNAL_DIR` to an existing directory on an NTFS volume with an active change journal. Run `cargo test --locked -p library-core --lib store::index::journal::tests::unchanged_audio_reuses_only_a_current_verified_journal_receipt -- --exact --nocapture`. The test creates a disposable subdirectory and reports initial receipt reuse, rejection after a same-size write with restored modification time, changed container and audio identities after discovery, and rejection of an invalid witness. With an explicit fixture directory, an unavailable journal fails the test.
