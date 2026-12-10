# Glossary

This glossary is the authoritative vocabulary for Dekzer. Source, SQL, serialized data, diagnostics, interface wording and documentation use these terms. A module or type document may state its own exact contract and link here; it does not redefine a term.

Definitions are scoped. A library **release**, the **release** of a meter's ballistics and a mouse-button release are different meanings. An audio frame, a codec frame and an interface frame are also different. Qualify a word with its namespace or unit where meanings meet. Do not ban a useful word everywhere.

## The distinctions to learn first

| Question | Term |
| --- | --- |
| What can I play, favorite, rate or add to a playlist? | **Track** |
| What recorded audio does prose describe? | **Recording**, a descriptive word with no entity behind it |
| Which local ordered grouping contains these Tracks? | **Disc** |
| Do I specifically mean a Compact Disc? | **CD** |
| Which local package groups one or several discs? | **Local release** |
| Where do the audio bytes live? | A **source file**, then a selected **audio stream** |
| Which authored interval becomes this Track? | A **CUE slice**, where a CUE sheet applies |
| Which occurrence did I select? | A **playlist entry** or a **queue occurrence** |
| Which surrounding timeline does the player show? | The **program** |
| What personal position did I save? | A **cue point**, unrelated to a CUE sheet |

A CUE sheet that splits `mix.flac` into twenty sections describes one source file and twenty Tracks, plus any exposed pre-track audio. Adding one Track to a playlist three times gives one Track ID and three playlist entry IDs. A digital release with Disc 1 and Disc 2 has two discs. That structure alone does not make either one a CD. A title such as `CD 1` that the listener authored stays their text.

## Music and catalog

| Term | Meaning | Boundary |
| --- | --- | --- |
| **Track** | One logical playable item: a whole selected audio stream, a CUE slice, or exposed pre-track audio. | Need not be a song. Separate from the file, the content digest and every occurrence. |
| **Track ID** | The stable identity of a registered Track within one catalog instance. | `TrackId`. Meaningless outside its catalog instance. |
| **Recording** | Recorded audio, as a musical or descriptive concept. | No Recording entity exists. Names that identify a Track say Track. |
| **Album title** | The album name supplied by source metadata. | `Track.album` is text. It does not define a disc or prove an edition. |
| **Disc** | A local grouping of ordered Tracks: one CUE program, a tagged folder/album/disc-number group, or a folder's loose files. | Not proof of an optical medium. `DiscId` names the current indexed row; `DiscRef` names a CUE path, tagged group or indexed row. |
| **CD** | A Compact Disc, or a CD label the listener authored. | Never the generic name for a disc or program. A CUE sheet or a 44.1 kHz rate does not prove CD origin. |
| **Local release** | The package shown in Releases: one disc or a recognized group of discs. | Local and conservative. Not a global edition record. |
| **Release membership** | A disc's number and title within a recognized multi-disc release. | Navigation uses the first disc; the durable owner is separate. |
| **Catalog owner** | The durable subject of a disc or complete release, kept across rescans by unambiguous Track membership. | Artwork choices and analysis scopes attach to it. Not a navigation row. |
| **Artist** | A catalog-local identity independent of its credited names. | Confirmed artists can share a name or have several aliases. A provisional artist groups an observed spelling for browsing. |
| **Artist credit** | Ordered artist references, their credited spellings and joining phrases. | A Track has independent performer and album-artist credits. The source text and repeated tag values survive resolution. |
| **Album artist** | The album-level artist credit. | May differ from a Track's performer credit, as in Various Artists. |
| **Library** | The persistent catalog plus personal associations: collections, favorites, ratings, playlists, history and authored data. | Keeps references while media is absent. |
| **Catalog** | The indexed description and identity of library content. `Catalog` also names the application model over it. | Say catalog instance, catalog model or catalog index where roles meet. |
| **Catalog instance** | The namespace that gives a Track ID its meaning: a random 16-byte `catalog_identity.instance`. | Survives copies and upgrades. |
| **Collection** | A listener-named, registered folder whose descendants Dekzer indexes. | Unregistering never deletes media. Its persisted boundary is the collection root (`RootId`). |
| **Playlist** | A listener-authored ordered list of Track occurrences. | Repeating a Track creates no new Track. |
| **Playlist entry** | One persistent occurrence of a Track in one playlist. | `EntryId`; `PlaylistOccurrence` pairs it with its playlist. |
| **Favorite** | The listener's favorite mark on a Track. | Stored as `likes`, exposed as `liked`. |
| **Rating** | The listener's one-to-five star rating of a Track. | Unrated is the absence of a stored rating. |
| **Known duration** | A total whose Tracks all have known lengths. | Not proof that every Track of the original release is present. |
| **Place** | A saved shortcut to a folder. | Removing a Place leaves the folder and any collection alone. |
| **Browser location** | A navigation destination: a folder, playlist, Favorites or a library view. | Not necessarily a path. A **browser page** is a disc or release page within it. |
| **Visual identity** | A playlist's or collection's release covers, symbol and tint, or authored image. | Changing it never changes the entity's identity. |
| **Artwork role** | What a picture is for: cover, back, disc label, booklet page and so on. | Separate from its owner and its filename. A disc-label image is not the disc's title. |
| **Edition** | The reader and gallery order of one release's artwork. | Not a bibliographic edition entity. |
| **Pre-track audio** | Audio before a CUE file's first `INDEX 01`, exposed as its own playable item. | Not assumed to be silence. |
| **Listening occurrence** | One credited listening episode with a start, progress checkpoints and an end reason. | A **qualified play** crosses the credited-duration threshold. Listening history is distinct from queue history. |

## Files, media and time

| Term | Meaning | Boundary |
| --- | --- | --- |
| **Source file** | The file that supplies a Track's encoded audio. | May differ from its anchor. |
| **Anchor** | The file that establishes a Track's authored location: its audio file or its CUE sheet. | Need not supply the samples. |
| **Locator** | A location and interval used to look up a Track before it has an ID. | A mutable address, not identity or content proof. |
| **Container / audio stream** | The encoded format, and one selectable audio stream within it. | A stream is not a catalog Track, whatever a demuxer calls it. |
| **Sample** | One channel's amplitude at one PCM position. | A stereo frame holds two samples. |
| **PCM frame** | One time position holding a sample for every channel. | Not a codec frame, CUE tick or interface frame. A **stereo frame** is the frame after Dekzer's stereo interpretation. |
| **Source frame** | A frame position on the selected stream's presentation timeline. | Frame zero follows supported trimming, not the first packet. |
| **Interval** | A half-open frame range `[first, end)` in a named coordinate system. | State stream-absolute or Track-relative. `IntervalReader` positions are relative to its start. |
| **CUE sheet** | Authored text describing sources, Track order, metadata and boundaries. | May reference several files. Proves nothing about CD origin. |
| **CUE slice** | The part of a source a CUE sheet exposes as one Track. | `CueSlice`. Its bounds are CUE ticks. |
| **CUE tick** | 1/75 second, converted to source frames at the stream's rate. | Never a PCM frame or a millisecond. Names carry `tick`. |
| **Program** | The resolved ordered timeline around a Track, built from segments. | Independent of queue order. Can be a CUE program, a tagged disc or a one-Track fallback. |
| **Segment** | One Track's contribution to a program: its source frames and program-time range. | |
| **Program time** | The contiguous time across a program's segments, in nanoseconds. | Names carry `nanos`. Transport status and saved queue positions use seconds. |
| **Full program** | The playback and waveform perspective over the whole resolved program. | The alternative is the single Track. |
| **Cue point** | A personal saved position on a Track. | Stored as a source-absolute frame. Not a CUE sheet entry or a beat. |

## Playback and output

| Term | Meaning | Boundary |
| --- | --- | --- |
| **Transport** | The ordered control path for playback, seeks, queue activation and output changes. | |
| **Queue** | The session's playback sequence with its current position. | Includes past entries. **Upcoming** is the subset after the current item. |
| **Queue occurrence** | One identified appearance of a Track in the queue. | Repeating a Track creates another occurrence. |
| **Playback identity** | The guard that establishes playback continuity across occurrence, seek, voice and queue changes. | `PlaybackIdentity`. |
| **Voice** | One rendering instance of playback. | Adjacent CUE slices may share one. |
| **Seek / scrub** | Moving playback to a destination; interactive audition while dragging a position. | Seconds, fractions and source frames are never interchanged. |
| **Output tap** | Observation of Dekzer's master output for meters and plots. | Not a microphone input or recording to a file. |
| **Output latency** | The provider's estimate from callback entry to presentation of the first frame. | Not a measured end-to-end latency. |

## Analysis

| Term | Meaning | Boundary |
| --- | --- | --- |
| **Analysis** | Computing products from verified audio or committed prerequisite products. | The registry is bounded. The word claims no other capability. |
| **Analysis host** | The application's profile-scoped coordinator adapter, settings and lanes. | `analysis::host::AnalysisHost`. |
| **Program preparer** | The per-player worker that resolves the program and prepares waveform evidence. | `ProgramPreparer`. |
| **Request / member** | Durable listener intent for one product over a scope; one Track's participation in it. | Requests and retention are personal data. |
| **Workload / job / attempt** | A visible group of requests; the shared execution record of a recipe; one fenced execution of a job. | A job is not a Track. |
| **Engine** | A registered adapter with declared products, resources and validation. | Does not imply a learned model. Its **producer revision** versions the computation, including decoder semantics. |
| **Recipe key / computation key** | The identity of a requested computation; that recipe bound to the exact committed inputs it consumed. | Never collapsed into one key. |
| **Artifact** | Committed result bytes and their digest. | |
| **Analysis target** | A verified stream interval with its interpretation and locator. | Revalidated at admission and publication. |
| **Presentation lease / retention** | Live demand for a product; a durable decision to keep it. | Separate from a file read lease and from cache residency. |
| **Analysis pressure** | A signal that suppresses discretionary analysis during sensitive foreground work. | |
| **Spectral preview / waveform overview / spectral summary** | Compact time-binned spectral evidence; evidence for a broad timeline view; duration-weighted mean band powers. | Not a playable preview, not key or tempo, not loudness. |
| **Center/residual** | A deterministic windowed decomposition into one center channel and two residual channels; adding the center to each residual reconstructs the stereo input. | No learned model or instrument separation. Progress counts analysis windows. |
| **Center/residual chunk** | A bounded frame range of center and residual audio. | `CenterResidualChunk`, `center_residual_chunk()` and `center_residual_chunks`; not an instrument stem. |
| **Stem** | A separated or grouped component of a mix. | Name the actual component and method. |

## Signals and displays

| Term | Meaning | Boundary |
| --- | --- | --- |
| **RMS** | Root mean square over the meter's 100 ms window. | Not loudness. |
| **Sample peak / held sample peak** | The largest absolute sample in the window; the largest over the last second. | Not true peak. |
| **dBFS** | Level relative to digital full scale. | 20 log10 for amplitude, 10 log10 for power. Name the quantity. |
| **Band power** | Window-normalized mean-square power within a frequency band. | Relative units, not watts or loudness. |
| **Energy** | A time-integrated squared quantity, or a named normalization sum. | Window-energy normalization is a valid use. |
| **Spectrum trace** | The FFT line display with sine-peak calibration. | Not a power spectral density. |
| **Mid / side** | Mid = (L + R) / 2 and side = (L − R) / 2 in the instruments. | |
| **Refresh rate** | How often an instrument publishes a new picture: 15, 30 or 60 Hz. | Not playback speed, sample rate or tempo. |
| **Analysis configuration** | An instrument's settings that key its shared computed stream. | `AnalysisConfig`. Display settings are separate. |
| **Ballistics / persistence half-life** | A meter's attack, release and hold; the time for a plotted contribution to halve. | |
| **True peak, LUFS, PSD, beat, tempo, key** | Measurements and analyses with defined algorithms. | Not implemented. Reserve the names for implementations that meet them. |

## Workspace and interface

| Term | Meaning | Boundary |
| --- | --- | --- |
| **Application profile** | The application-data directory: databases, workspace file and owned assets. | Broader than the workspace. |
| **Workspace** | The arrangement of panels, their states and interaction preferences. | Separate from the profile and the library. |
| **Workspace snapshot** | The saved workspace, queue and preferences file. | `WorkspaceSnapshot`. An unreadable snapshot is preserved and a fresh workspace opens. |
| **Panel kind / panel instance** | A supported kind of content; one identified panel with its own state. | Instances coexist where the kind's policy permits. |
| **Tab group / pane** | A dock container of panel tabs with one active tab. | Pane is the dock skin's word. Application code says panel or tab group. |
| **Dock / split / layout** | Framework placement, an axis division, and the whole docking geometry. | |
| **Settings** | The interface for user configuration. Stored choices are preferences. | |
| **Theme** | Shared visual styling. | Separate from a visual identity. |
| **Intent / command / edit / event** | An ordered reservation for a requested edit; the owning model's operation; a personal-data change kept for undo; a notification that something changed. | One command path per operation. |

## Identity, evidence and persistence

| Term | Meaning | Boundary |
| --- | --- | --- |
| **Identity / ID** | What distinguishes an entity within a stated namespace and lifetime. | Track, playlist entry, queue occurrence, catalog owner and panel instance identities differ. |
| **Key** | A value for lookup, ordering, a recipe or applicability. | Always qualified: path key, sort key, recipe key. Need not be cryptographic. |
| **Path key** | A lexically normalized path, lowercased on Windows. | Unicode lowercase mapping, not case folding. Does not prove the same file. |
| **File stamp** | Byte length and modification time. | A cheap change hint, not content evidence. |
| **Native file identity** | The operating system's identity of an opened file. | Can be reused after deletion. Says nothing about contents. |
| **Relocation evidence** | Native identity, a file stamp and 64-bit FNV-1a prefix and payload-sample hashes for a moved file. | Bounded and not collision resistant. |
| **Container revision** | SHA-256 over every byte of a source file. | Tag and artwork edits change it. |
| **Audio revision** | A scheme-qualified digest of the encoded audio, or a whole-container fallback. | Stream, decoder and interval still belong in a computation key. |
| **Decoder revision** | The version of decoded-sample semantics. | Separate from content, schema and request generations. |
| **Perceptual fingerprint** | An approximate visual-similarity descriptor for artwork. | Never replaces an exact digest. |
| **Witness** | Evidence for one stated assertion, such as owner membership. | Say what it witnesses and where it is rechecked. |
| **Verified source** | A held read lease over verified source bytes. | Denies writes on Windows; a private snapshot elsewhere. |
| **Generation / epoch / ticket** | A counter for the current incarnation; a context-specific time origin; the library worker's cancellation handle. | Freshness, not content applicability. Qualify each. |
| **Lease** | Scoped ownership of, or demand for, a resource. | Read, presentation and session leases guarantee different things. |
| **Cache** | Rebuildable data whose loss is acceptable. | The analysis database also holds personal intent and is not a cache. |
| **Schema version / application ID** | The applied migration number in one database's chain; the SQLite header that identifies the database kind. | Neither is a user or profile ID. |
| **Initial baseline / forward migration** | The first numbered migration of the chain; a numbered change from an earlier schema. | Consolidate the baseline during pre-distribution development. Freeze it and start immutable incremental migrations at public distribution and a compatibility commitment. |
| **Personal data / derived result** | Listener-authored choices and records; data computed from identified inputs by a producer revision. | Personal data is preserved deliberately. Derived results are recomputed or re-keyed when their meaning changes. |
| **Verification** | A check of a stated property at a stated boundary. | Integrity, foreign-key, preservation and payload checks do not imply one another. |

## Engineering evidence

| Term | Meaning |
| --- | --- |
| **Fixture** | Controlled input for a test or qualification run, never the personal library. |
| **Golden** | A fixed expected result for a defined output contract. State what it pins. |
| **Native journey** | An exercised end-to-end interaction in the native application. |
| **Qualification** | Recorded verification of a specific revision under a stated workload, build and environment. Unrelated to a qualified play. |
| **Benchmark** | A reproducible measurement of a stated workload, with inputs, units and baseline. |

## Naming rules

1. Use **Track** wherever a value identifies the logical playable item.
2. Name the role and the unit the implementation actually provides.
3. Keep entity identity, occurrence identity, location, content and freshness distinct.
4. Let the module carry context. Keep useful qualification at public boundaries.
5. Preserve authored metadata, filenames and external protocol identifiers exactly.
6. A Rust name, an interface label, a SQL or serde identifier and a hashed producer field are different change surfaces. Classify each rename. Consolidate development baselines until public distribution and a compatibility commitment, then use immutable forward migrations, and re-key derived results whose meaning changes. Keep no old-name aliases.
