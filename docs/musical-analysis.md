# Musical analysis

A profile owns its requests and the worker that fulfills them. Each catalog supplies stable recording IDs within its own database UUID. The same verified stream interval can fulfill multiple recordings, requests and temporary presentation leases. Removing a playlist leaves its sealed requests and retained outputs available.

## Bindings and ownership

- On a worker, open a Media Core `VerifiedSource` and construct a `BoundSource` for the selected stream. Its frame count and rate describe the presentation timeline. Derive whole-stream, CUE tick or source-frame targets from this binding. Keep a verified handle while a consumer promises current path identity, and recheck the locator before publishing to that consumer.
- Computation keys cover the audio revision scheme and full digest, selected stream ID, rate, exact source length, half-open frame interval and versioned producer. Each accepted location independently names its container digest. Another verified location can supply the same audio. A newly bound FLAC with different embedded art can reuse compatible audio work. A same-stamp replacement with different audio needs a new binding.
- `analysis.sqlite3` stores the requests, generations, members, attempts, manifests and payloads. The executor holds an exclusive profile file lock. A separate `AnalysisReader` can observe committed state while that executor runs. The catalog and workspace files keep their own persistence contracts.
- The worker checks source identity, attempt and remaining demand before committing. SQLite publishes a waveform pass's requested products together. An interrupted attempt resumes with a new attempt number. An unavailable source can be rebound or retried. Accessors verify payload digests, and a damaged artifact loses availability and can be rebuilt.

## Scope, work and controls

Use `begin_scope` with a caller-supplied token, catalog UUID, scope and output. Resolve against one catalog snapshot on a background worker. Append pages of up to 256 bound, unavailable, outdated or failed members, then seal the generation. A recording region stores a half-open interval in sample frames relative to its logical track. The catalog adapter maps it to the verified physical stream. Track, region and explicit selection scopes require an observation for every requested member. A selection retains up to 4,096 unique recording IDs. CD, release, playlist, collection and library scopes can grow across pages.

The worker admits sealed generations. An interrupted resolution discards its partial pages on reopening the profile. The catalog adapter can discover its persisted scope and start a fresh, dated generation. A resolver error remains visible until another resolution begins. Reusing the token after sealing returns the original membership. Reconciliation can update unresolved members from the same catalog without adding recordings to the snapshot.

`lease` expresses temporary display demand. Dropping it releases that owner's interest. `pause`, `resume`, `cancel` and `retry` operate on a durable request. Canceling unfinished members preserves their canceled outcome even if another owner finishes the same job. Releasing a request relinquishes its durable retention pins. A configurable byte budget bounds reclaimable outputs.

One background CPU lane services both engines. Compatible CUE jobs can share a physical read within the configured chapter window and keep their own accumulators and FFT boundaries. A completed chapter publishes immediately while its longer siblings continue. PCM and native FLAC may seek directly. Other streams reconstruct the decoder from the origin, then read forward across gaps. A long spectral pass can park its decoder and accumulators for one shorter visible job before resuming. Foreground pressure suspends discretionary work at a checked media boundary.

## Products

| Product | Evidence and retention |
| --- | --- |
| Spectral preview | Up to 1,024 signed geometry bins, Waveform Native's default spectral colors, and palette-independent powers pooled onto the same intervals. Supported octave rates carry eight power bands. Other rates carry three fallback bands. Explicit requests pin this compact product. |
| Waveform overview | Waveform Native's full-precision, versioned evidence for the same interval. Request this product to retain it. Compact previews can also be derived from an existing overview, including offline. The preview alone cannot fulfill an overview request. |
| Detailed waveform | Interactive source evidence with its own deadline and cache ownership. Requesting an overview leaves detailed zoom reads demand-driven. |
| Regional stems | A deterministic center role and residual stereo role on a global, half-overlapping 8,192-frame grid. Regions cover up to 1,048,576 source frames. Published chunks include all contributors at their boundaries and add back to the source stereo signal. A restart can reuse the verified contiguous prefix. The frame limit bounds storage and validation cost for this first adapter. |

## Frontend integration

Read engine descriptors and validate outputs against a bound target. Use `availability` for lightweight indexed presence. `Committed` describes an artifact for that bound revision. It records the verification at publication. Rebinding the live source and opening the typed payload supply fresh source and integrity checks.

Use `requests`, `request`, `status` and paged `activity` for monitoring. Each member has an outcome independent of the shared computation's state, attempt, completed units and optional total. The stem engine reports processed windows independently of readable frames. `stem_coverage` validates chunk geometry, continuity and digests before exposing a prefix. A missing or corrupt middle chunk withdraws the suffix and its completion marker. Read role audio in bounded chunks.

Capture `sequence` before reading a snapshot, then `wait_for_change` on a worker. Progress notifications coalesce. A subscriber can reread authoritative state after a sequence gap.

Both current engines run without GPU or resident models. Admission for device-specific engines, artifact dependency execution and unattended catalog-wide policy triggers require concrete adapters. Mounted source changes are handled through fresh catalog evidence or retry. Storage limits charge encoded payload bytes, including incomplete regional audio. SQLite page overhead, rollback journals and filesystem free space remain separate from this logical budget.

Run `cargo test --locked -p analysis-core` for the headless lifecycle, CUE equivalence, AAC reconstruction, resource pressure, restart, source replacement, rollback and regional coverage regressions.
