# Glossary

## Music and identity

| Term | Meaning in Dekzer |
| --- | --- |
| Track | A logical playable item. It can cover one audio stream, a CUE interval or exposed pre-track audio. Favorites, ratings and playlists refer to Tracks. |
| Track ID | A stable local key within a catalog instance. Compare the instance as well as the key across stores or sessions. |
| Recording | Recorded audio or a performance. Dekzer currently has no separate recording identity. |
| Artist | A catalog-local identity. A provisional identity groups an observed spelling. A confirmed identity can have aliases and can share a name with another artist. |
| Artist credit | Ordered references to artists, their credited spellings and the text joining them. A Track has independent performer and album-artist credits. |
| Source metadata | Text and repeated values observed in the file or CUE sheet. Preserve it separately from lookup keys, inferred credits and authored corrections. |
| Disc | An ordered local program derived from a CUE sheet, tagged group or folder. Use **CD** for a Compact Disc or an authored CD label. |
| Release | A locally identified package of one or more discs. An album tag is descriptive text. A shared album title cannot establish release identity. |
| Catalog owner | The durable local identity for a disc or release with verified membership evidence. Artwork and other personal associations attach to this owner. |
| Collection | A folder registered for library indexing. Files can be browsed without registration. |
| Playlist occurrence | One entry in an ordered playlist. The same Track may occur more than once. |
| Listening occurrence | One recorded listening event, including the snapshot of what was heard. |

## Physical sources and playback

| Term | Meaning in Dekzer |
| --- | --- |
| Locator | A way to find an input such as a path or a CUE reference. A locator can change independently of its bytes. |
| Audio source | Backing audio opened by Media Core. A selected stream and verified content revision identify evidence that can be reused. |
| CUE interval | Authored bounds in 75 ticks per second. Convert to source frames at the media boundary and preserve the original ticks. |
| Sample frame | One sample for every channel at the same instant. Audio intervals use a start-inclusive, end-exclusive frame range. |
| Program | The continuous musical context that can contain several Tracks. Track-relative seeks and program-relative seeks have different origins. |
| Queue occurrence | A specific placement of a Track in the playback queue. Repeated entries remain independently selectable. |
| Presentation clock | The shared estimate of audible transport position used by the player and instruments. |
| Cue point | A listener’s marker within playable audio. A cue point and a chapter boundary have separate ownership. |

## Analysis and the workspace

| Term | Meaning in Dekzer |
| --- | --- |
| Analysis request | A durable intent to produce specified output for a sealed set of registered members. |
| Product | Committed, versioned analysis output. Reuse depends on the verified source, interval and producer requirements. |
| Evidence | Measurements supporting a product or rendering. Waveform preview, overview and sample-level detail have different costs and scopes. |
| Panel | A stable instance of a browser, queue, instrument or other workspace surface. A tab presents an instance. A split arranges groups. |
| Player presentation | Where the player appears: the window's foot or a Player panel. Presentations never own playback, the queue or the master output. |
| Preferred size | A saved listener preference. Operating minima, temporary bounds and folding determine the size currently shown. |
| Fold | Temporarily withdraw an open sidebar when space is constrained. Showing or hiding a dock explicitly changes persistent intent. |
| Generation | A compatibility boundary for a store, or a token fencing asynchronous work. The owning domain identifies which meaning applies. |

[Catalog relationships](engineering/catalog.md) · [Persistence](engineering/persistence.md) · [Workspace behavior](design-foundations.md)
