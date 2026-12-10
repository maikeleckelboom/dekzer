# Coding conventions

How a Dekzer feature is built inside. Reuse the
[existing mechanisms](mechanisms.md) before writing anything new. Examples
are illustrative, not copied from the codebase. These are defaults for new
and refactored code; a rule that needs many exceptions is the wrong rule.

## Feature anatomy

A new feature begins as one facade file whose header is a contract a
reviewer can check:

```rust
//! Setlists: ordered plans of tracks for a performance.
//!
//! Owns:    setlist order and notes (library database).
//! Reads:   catalog (Track identities), playback (what is loaded).
//! Emits:   [`SetlistsChanged`].
//! Intents: [`LoadNext`], [`RemoveEntry`].
gpui::actions!(setlists, [LoadNext, RemoveEntry]);
```

Split along whichever line something else needs first:

| Trigger | Split |
| --- | --- |
| Another feature needs the state | `model.rs` |
| Another surface needs to draw the domain | `view.rs` |
| Logic can be tested without GPUI | A pure `state.rs` that the entity wraps |
| Work leaves the foreground thread | `jobs.rs` with `Send` functions and no GPUI types |
| Something is persisted | `saved.rs` with plain serde data |
| A consumer outside the interface needs it | Move it into an engine crate |

Keep logic in the pure core so most behavior is tested with plain
`#[test]`; GPUI tests then cover wiring.

## Identities and values

- Identities are `Copy` newtypes with private fields, created only at a
  boundary: a database row, the profile file, user input, a decoder.

  ```rust
  /// Created only from a library row. Never zero, so `Option<TrackId>` costs nothing.
  #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
  pub struct TrackId(NonZeroI64);
  ```

- Add unit newtypes where values are confused today or easily confused:
  source and mix frames, seconds and fractions, logical and physical pixels,
  Track IDs and playlist entry IDs. No general units framework.
- Identities that can be recycled carry a generation.
- GPUI element IDs derive from domain identities, never from row indexes.
- A value that vouches for a checked fact has no public constructor and
  does not derive `Deserialize` or `Default`. Persisted forms are plain
  data, validated again on load.

## State

Model a lifecycle as a domain-specific `enum` whose variants carry their
own data, not a generic `Load<T>`:

```rust
enum Tracks {
    Loading { query: TracksQuery, generation: u64, _task: Task<()> },
    Ready { query: TracksQuery, list: Arc<TrackList> },
    Missing { query: TracksQuery },
}
```

## Asynchronous requests

1. **Store the task in the state that waits for it.** Replacing the state
   drops the task, and GPUI stops its continuation.
2. **Publish only if the request is still current and still applies:** the
   [`Ticket`](mechanisms.md#library-worker-and-ticket) generation is current
   and the requested key matches the state.
3. **Publish once, as one complete value,** not in steps across awaits.
4. **A task that changes a model belongs to that model,** never to the view
   that asked.
5. **Writes are not cancellable.** Edits go through the catalog or the
   owner's write order and commit even if the requesting view closes.
6. **Blocking work on the shared GPUI pool stays within milliseconds.** Long
   work runs on an owned worker that checks cancellation between bounded
   steps.
7. **Hold a `WeakEntity` in asynchronous callbacks.**

```rust
fn show(&mut self, query: TracksQuery, cx: &mut Context<Self>) {
    let generation = self.ticket.next();
    let reply = self.store.query(&self.ticket, generation, query.job());
    self.tracks = Tracks::Loading {
        query: query.clone(),
        generation,
        _task: cx.spawn(async move |this, cx| {
            let result = reply.await;
            this.update(cx, |this, cx| this.publish(query, generation, result, cx))
                .ok();
        }),
    };
}

fn publish(&mut self, query: TracksQuery, generation: u64, result: Result<TrackList>, cx: &mut Context<Self>) {
    if !self.ticket.is_current(generation) || !self.tracks.is_loading(&query) {
        return;
    }
    self.tracks = Tracks::from_result(query, result);
    cx.notify();
}
```

Long-lived listener loops that exit when their weak update fails may be
detached; request tasks are always stored.

## Intents, commands, edits and events

| Concept | Form | Example |
| --- | --- | --- |
| Intent | GPUI action, imperative type name | `RemoveEntry` |
| Command | Method on the owning model | `catalog.rate(targets, stars, cx)` |
| Edit | Captured rows replayed with compare-and-set | [`Store::capture`](mechanisms.md#edit-capture-and-replay) |
| Event | Past tense, emitted after the change, identities only | `SetlistsChanged { setlist }` |

- One command path per operation, on the owning model. Every surface,
  shortcut and menu calls it, so undo and failure handling cannot be
  forgotten.
- Persistent edits are confirmed first and recorded through
  `editing::begin`, `Intent::commit` and `Store::capture`. A slow
  interaction may show a pending indication, never a committed one.
- A reaction reconciles its own state with upstream's current state. It
  does not apply deltas or call upstream commands.

## High-frequency state

Positions, levels and spectra are not entity notifications. Elements read a
shared clock or buffer at paint time and request frames only while visible
and moving, as the [presentation clock](mechanisms.md#presentation-clock)
does. Continuous gestures travel out of band, as
[scrubbing](mechanisms.md#out-of-band-scrub-control) does.

## Entities and rendering

- A child entity holds its parent weakly. Strong handles point down or
  sideways to models.
- Subscriptions live in the subscriber's fields.
- Use a `RenderOnce` component unless state must survive across frames:
  focus, scroll, text input or in-flight requests justify an entity.
- `render` is a projection. It does not spawn, subscribe, create entities,
  perform I/O or sort collections. Derived data is computed when inputs
  change.
- The interface holds windows of data, never whole collections.

## Resources

- A resource is an RAII value with one owner: a lease, a texture, a file
  handle.
- A cache is owned by an entity, keyed by content, bounded and released
  with its owner. A process-wide cache is allowed only for data valid for
  the whole process and shared by independent owners, such as the codec
  registry and `playback_reader::preparation_cache`; document its bound.
- Residency follows live demand, as the
  [waveform evidence store](mechanisms.md#waveform-evidence-store) and
  [artwork residency](mechanisms.md#artwork-residency) do with different
  mechanisms.
- Every queue is bounded and never blocks the interface. Each message kind
  has a policy for a full queue: keep the latest per key, drop and let
  demand ask again, or refuse with a notice.

## Errors

| Class | Form |
| --- | --- |
| Expected domain outcomes | An `enum` at the engine boundary, or a state variant such as `Tracks::Missing` |
| Cancellation | Not an error; prefer a typed outcome over downcasting `anyhow` errors |
| Failures the listener should see | Mapped to wording in one place per feature, shown as a notice |
| Bugs | `debug_assert!`, or `unreachable!` with an explanation |

`anyhow` remains for failures with context at model and application level.
A failed write is never discarded silently.

## Real-time audio

Dekzer owns the output callback; Kira's `Renderer` mixes inside it. See
[output callback and renderer handoff](mechanisms.md#output-callback-and-renderer-handoff).

- Code on the audio thread (the callback adapter and Dekzer's Kira `Sound`
  implementations) does not allocate, lock, block or perform I/O, and its
  work is proportional to the buffer, never to library data.
- Nothing that owns heap memory is dropped in the callback. The renderer
  returns to its owner through the existing one-slot return ring; keep
  that protocol when changing output code.
- Buffers are allocated at construction. Reporting uses atomics and bounded
  rings that drop when full.
- These rules are checked by review and by the output tests today. An
  allocation trap around the callback is **On demand**, before a change to
  callback behavior.

## Third-party dependencies

**Accepted.** A specialized dependency belongs to the crate or module that
owns its concern. Its types stay inside that owner, whose public API speaks
in Dekzer's terms. Media Core is the model: Symphonia and Lofty are private
to it, and its API is `MediaSource`, `AudioReader`, `PcmBlock`, `StereoMix`
and revisions.

| Kind | Examples | Rule |
| --- | --- | --- |
| Layer vocabulary | GPUI and GPUI Kit in presentation; `serde`, `anyhow`, `rtrb`, `tempfile`, `sha2` | Use directly wherever needed. Never wrap. |
| Specialized engine | Symphonia and Lofty (Media Core), Kira and CPAL (`audio`), SQLite (`library`, `analysis`, `schema_migrations`), image decoding (artwork), RealFFT (spectrum), Waveform Native (waveform, analysis) | One owner. Its types do not cross the owner's public API. |
| Platform API | Win32 | `#[cfg(windows)]` private code in the module that needs it; shell-wide integration in `platform/` |

- The owner's concrete API is the interface. No backend traits, no wrapper
  per library, no abstraction kept for a hypothetical replacement.
- Add a Dekzer type only where it carries Dekzer meaning or keeps a
  dependency inside its owner, and convert once, at the owner's edge. A
  conversion writes straight into its destination: no intermediate buffers,
  allocations or copies.
- A dependency's type may cross a boundary when it is the receiving layer's
  vocabulary: `image::Frame` for GPUI's `RenderImage`, decoded artwork
  within the artwork feature, Waveform Native's ranges within the waveform
  feature.
- Using a specialized crate only to write test fixtures is a
  dev-dependency, as Lofty already is.

## Tests

**Accepted.** A test belongs to the subsystem that owns the invariant it
proves, at the lowest layer that can prove it: a pure function before an
entity, an engine crate before the application, a unit test before a
native journey.

- Small tests stay inline in `#[cfg(test)] mod tests`. A larger set lives in
  `foo/tests.rs` beside `foo.rs`. A test that splits a mixed invariant goes
  to each owner. Engine crates keep public-API tests in `tests/`.
- Doc tests are off in every library (`doctest = false`): code blocks in
  documentation are `text`, and an example that must compile is a test.
- Name a test for the behavior it proves
  (`stale_playlist_keys_cannot_target_another_occurrence`), not the
  function it calls.
- Fixtures are deterministic and isolated: a `tempfile` directory per test,
  synthetic media from `crates/media_core/tests/fixtures`, no personal
  profiles. Use a file-backed SQLite database when WAL, locking or
  durability is the contract.
- Find fixtures at run time with `std::env::var_os("CARGO_MANIFEST_DIR")`,
  never `env!`: a test binary reused from another checkout through a shared
  build directory would otherwise read that checkout's paths.
- Synchronize explicitly and bound every wait. Never sleep for an outcome.
  Tests run in parallel; serialize only a genuinely exclusive resource,
  such as the output device.
- Every `#[ignore = "…"]` says what it needs. Opt-in measurements and
  hardware checks run explicitly, by package and full name, with
  `--exact --ignored`. Without `-p`, Cargo tests only the root package, and
  a filter that matches nothing still exits 0: a selection that runs no test
  proves nothing. Scripts run selections through `tools/libtest.py`, which
  requires exactly one passing test.
- Extend meaningful existing coverage before adding a scenario. Add a test
  for a contract a change creates or a named gap in
  [mechanisms](mechanisms.md); consolidate tests that prove the same thing.

| Layer | Command | Contains |
| --- | --- | --- |
| Focused | `cargo test --locked -p <crate> <filter>` | One owner's unit and integration tests |
| Workspace | `cargo test --workspace --locked` | Every non-ignored test; the merge gate |
| Opt-in | `cargo test --locked -p <crate> --lib <module::test> -- --exact --ignored` | Hardware, NTFS, private-desktop and scale checks |
| Native journeys | `python -B tools/qualify_<journey>.py …` with `dekzer-qualification.exe` | Silent, isolated-profile interaction on a private desktop |
| Static checks | `cargo fmt --check`, `cargo clippy … -D warnings`, `tools/check_names.py`, `tools/check_architecture.py`, `typos` | Format, lints, naming, feature graph and pins, spelling |
| Development loop | `python tools/measure_dev_loop.py <output.json>` | Fixed edits timed against compile, link and execution |

The commands, build directories and the recorded development-loop baseline
are in [Windows development builds](../development-builds.md).

## Shared capabilities

A module shared across features without being one (`ui`, the undo history,
the write order) names one concept, knows nothing about the domain, has at
least two real consumers, is owned by its consumers (no self-registration)
and is bounded. When it needs something from its user, take a minimal trait
with static dispatch; if only one implementation will exist, write a
function.

## Enforcement

| Guarantee | Provided by | Status |
| --- | --- | --- |
| A dropped task's continuation never runs | GPUI task ownership | Exists |
| A result publishes only into the state that asked | Generation and key comparison; store and browser navigation tests | Exists |
| Writes survive closing views | Catalog and editing history API shape | Exists |
| Edits never silently overwrite | Compare-and-set, foreign keys, replay conflict tests | Exists |
| An entity is never updated re-entrantly | GPUI's runtime check | Exists |
| Engines do not depend on GPUI | Crate dependencies | Exists for the engine crates |
| Only facades are reachable | Private submodules | Open |
| The feature graph stays acyclic | `tools/check_architecture.py` | Exists |
| Exceptions are documented and expire | `#[expect(…, reason = "…")]` under `[workspace.lints]` | Exists |
| Names | `tools/check_names.py` | Exists |
| Panels release everything | Open and close each panel kind, assert its weak handle is dead | On demand |
| No feedback loops between models | A debug counter of notifications per entity and frame | On demand |
