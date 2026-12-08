# Frontend integration for cue points and release artwork

The Music Browser reader and Artwork panel use the gallery contracts below. The dockable Cue Points panel uses the player contracts below. [Artwork reader](releases.md#reading-artwork) · [Frontend implementation status](design-foundations.md#accepted-frontend-work-awaiting-implementation)

## Cue points

A saved cue point belongs to a catalog track. Two playlist entries for that track share its points. A standalone disc image and an authored CUE chapter over the same file have separate owners. The marker stores an integer frame in the selected, trimmed source stream. The binding includes the qualified audio revision, stream, rate, source length and half-open chapter interval. The playback device and waveform viewport supply no persistent coordinates.

Use the player's captured marker actions for add, edit, move, remove and navigation. The store verifies media on a worker and checks the expected marker revision. The player supplies the queue occurrence and seek fence. The existing program seek preserves playing or paused intent. The overlay consumes the projected snapshot separately from the waveform evidence. See [the marker interaction contract](musical-markers-ui.md).

## Open an edition or disc

On a worker, call `artwork::gallery::Gallery::open(database, member_album_id, OwnerKind, active)`. Keep the resulting snapshot with the selected gallery. The owner binding contains the catalog instance, durable owner ID, disc or release kind, scan generation and edit revision. Each asset has an occurrence path or native FLAC locator, inferred association and role, delivery kind, encoded-length observation and optional verified edit. Use `asset.role()` for the effective role. A SHA-256 digest can identify the same bytes across several distinct occurrences. Use the owner and locator for selection and focus.

Use `with_pictures(file_id, active)` on a worker to expand a listed backing file on demand. A native FLAC descriptor retains its ordinal, declared dimensions, picture type and MIME. An unopened file, an empty picture list and an incomplete source inventory are distinct states. Direct folder inspection remains available through `dekzer-cli artwork-inventory folder`. Durable gallery edits require a catalog owner.

Subscribe to `CatalogEvent::ArtworkChanged` and relevant catalog content or membership changes. On a worker call `observe()`. For `EditsChanged`, use `refresh_edits` on the existing inventory. For `MembershipChanged`, reopen the owner. For `Unavailable`, suspend delivery and retain the saved selection. An explicit media refresh reruns name discovery for changed external files. The catalog observes a committed revision shared with the headless editor.

## Cover and role controls

Use **Artwork** for the gallery and **Artwork role** for classification. Show **Set as cover** and **Reset cover** as separate actions from role editing. Render the `front` role as **Front cover**. A selection identifies the owner's cover occurrence and leaves its inferred or corrected role in place. A detached selection remains saved while representative surfaces fall through to their next candidate. Use the existing cover resolver for representative images and the gallery delivery service for explicit occurrence renditions. Playlist and collection **Appearance** uses **Release Covers** for its composition mode. [Cover precedence and scope](release-artwork.md#cover-resolution)

## Edit and navigate

On a worker, use `edit_digest(path, active)` for the current row. Supply the snapshot's binding, occurrence and verified digest in an `EditRequest`, then call `Gallery::commit`. Attachment role edits can verify larger files than the raster decoder admits. Read a fresh binding after success. A stale binding or changed file requires a new observation before retrying. `Change::SetCover` and `Change::ResetCover` use the existing `select` and `clear_primary` operation names. The report's `edit.primary` field identifies the stored cover choice. `set_role` and `clear_role` change its role. To correct printed pages, use `BookletPage { first, last }`. Equal endpoints describe one page. A larger inclusive span describes one intact scan.

Use the `booklet` index list for previous and next. Its indexes belong to one snapshot. Restore reader position using the occurrence identity after refresh. `set_booklet_order` assigns a verified entry an explicit rank and `clear_booklet_order` restores inferred order. Ranked entries form an ordered prefix. Other entries follow in printed order, with cover/end sheets included. Show inventory issues beside usable entries. Show `detached_edits` separately when a saved occurrence is missing, changed, ambiguous or waiting on embedded enumeration.

## Request pixels

The visual index, filmstrip and cover identities use the shared [thumbnail residency policy](release-artwork.md#thumbnail-residency). For detail in the reader, share one `artwork::delivery::ImageDelivery` per open profile. Own one `ImageView` for each displayed image slot. Pass its retained `Arc<Gallery>`, occurrence path and one of the following sizes to `request`. Run `ticket.receive_on_worker()` on the background executor. In the foreground entity update, consume `receipt.publish()` immediately to install the pixels for the current view. An unread ticket holds a weak raster reference. If that raster was evicted, request the visible image again.

| Size | Longest edge | Intended use |
| --- | ---: | --- |
| Thumbnail | 256 px | Explicit gallery rendition requests |
| Preview | 1,600 px | Selected image or fitted booklet |
| Fullscreen | 3,840 px | Large fitted presentation |
| Original | Source dimensions within admission limits | Booklet detail |

All sizes retain the aspect ratio. Small originals keep their native dimensions. The result holds the original dimensions and a shared `DynamicImage`. For panning, reuse the returned raster and move its crop or transform. Upload a display texture once when the raster changes. Drop offscreen texture and result references. Retain the original PNG channel depth when using the CPU raster.

A new request for the same slot supersedes its predecessor. Cancel the slot immediately when the edition, selection or binding changes, including while a worker is preparing a replacement snapshot. Dropping the view or ticket cancels its request. The gallery service admits 16 pending jobs and runs one worker under the application's shared two-permit decode budget. A full queue returns a busy error. Request visible cells first. The LRU retains at most 64 rasters and 96 MiB of pixel storage. Encoded JPEG/PNG payloads are capped at 64 MiB with an 8,192 px maximum dimension. Codec admission also limits decoded raster and working allocations. Pixel memory held by native textures or callers is additional.

The worker opens and verifies the occurrence even on a cache hit, then rechecks the digest and owner binding when a consumer claims the result. A short-lived receipt holds the verified source through handoff and checks the view generation at publication. Release the service when the profile closes. Surface load or over-budget errors in the reader, and leave the visible inventory available. JPEG and PNG have raster delivery. TIFF and PDF are discoverable attachments. Linked FLAC pictures remain descriptors. The pipeline returns decoded samples in their stored orientation and does not apply a display ICC transform.

For headless integration on a disposable catalog, use `dekzer-cli artwork-gallery DATABASE ALBUM release|disc [FILE_ID]` and `dekzer-cli artwork-rendition DATABASE ALBUM release|disc LOCATION thumbnail|preview|fullscreen|original`. The latter runs the same worker and prints the delivered dimensions and raster byte count.

## Representative media

These observations come from the integrated gallery foundations. [Integrated revision](https://github.com/maikeleckelboom/dekzer/blob/e59877028d048ec37733a8aee7cfcce3d9238504/docs/marker-artwork-frontend.md)

The Thunderdome CD Collection contained 820 JPEGs. Its largest image, Green 2003's `Covers/3-4.jpg`, is a 14,768,958-byte baseline JPEG. On this Windows machine the optimized decoder produced the following single-sample timings. They exclude catalog verification and UI texture upload.

| Size | Raster | Pixel bytes | Decode and size |
| --- | --- | ---: | ---: |
| Thumbnail | 256 × 114 | 87,552 | 179 ms |
| Preview | 1,600 × 715 | 3,432,000 | 227 ms |
| Fullscreen | 3,840 × 1,716 | 19,768,320 | 323 ms |
| Original | 6,996 × 3,127 | 65,629,476 | 154 ms |

The four sequential requests peaked at an observed 90,939,392 bytes of process working set. In a separate optimized application test, verified delivery of the original took 178 ms, including the worker-to-view handoff. A second request returned the same raster in 27 ms with fresh verification. During the first request, a playing seek to 15 seconds completed in 2.5 ms on the silent Windows transport. These figures are single observations on this machine. Panning reuses the held raster without a worker request. Larger-than-budget scans require a future delivery strategy. Gallery layout, reader gestures and slideshow behavior remain presentation work. The player already binds cue-point actions.

The four-disc Final Exam inventory returned 22 release assets, 13 in the first disc view and nine booklet entries with complete coverage. Its front cover, seven printed spreads (pages 1–14) and back cover remain nine navigable images.
