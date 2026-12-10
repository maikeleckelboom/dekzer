# Windows development builds

Build from `C:\dev\dekzer` with access to the pinned Waveform Native
dependency. The toolchain is pinned in `rust-toolchain.toml`. Test layers
and conventions are in [coding conventions](engineering/coding-conventions.md#tests).

## Executables

| Executable | Built by | Purpose |
| --- | --- | --- |
| `dekzer.exe` | `.\build.ps1` (development), `.\build.ps1 -Release` | The player |
| `dekzer-cli.exe` | `cargo build --locked --bin dekzer-cli` | Headless analysis and artwork commands ([analysis requests](analysis-requests.md), [release artwork](release-artwork.md)) |
| `dekzer-qualification.exe` | `cargo build --locked --features qualification --bins --target-dir target-qualification` | Native journeys: `--qualify-silent [--index-fixture <folder> \| <source>]`, `--render-waveform-cases …` |

Journeys that also need the command line find `dekzer-cli.exe` beside the
qualification executable, so build both with the same feature and target.

Dekzer stores its profile under `%LOCALAPPDATA%\Dekzer` ([persistence](engineering/persistence.md)).
Set `DEKZER_PROFILE_DIR` to an isolated directory for qualification; the
qualification player refuses `--qualify-silent` without it. That run
confines browsing to one disposable folder: the profile, or
`DEKZER_QUALIFY_FIXTURE_ROOT` when a journey's fixtures live beside the
profile. Music and Home resolve to that folder, Downloads and Desktop to
its subfolders of those names, and no drive root is offered. Saved Places,
browser folders and visits outside it are dropped with a note on standard
error, so a missing, malformed or rejected workspace opens the fixture,
never the owner's media. Explicit sources and `--index-fixture` folders are
the journey's own choice and are not confined.

## Choose the command for the question

| Question | Command |
| --- | --- |
| Does it type-check? | `cargo check --locked` |
| Does one owner's behavior hold? | `cargo test --locked -p <crate> <filter>` |
| Does the interaction work? | `.\build.ps1`, then run `target\debug\dekzer.exe` |
| Optimized application code, warm dependencies | `.\build.ps1 -Optimized` (application at optimization level 1) |
| Runtime performance or delivery | `.\build.ps1 -Release` |
| Everything before review | `cargo test --workspace --locked`, `cargo clippy --workspace --locked --all-targets -- -D warnings`, `cargo fmt --all -- --check`, `python tools/check_names.py`, `python tools/check_architecture.py` |

The development and test profiles reuse incremental state. Use
`cargo build --locked --timings` to see which units rebuilt before
investigating a slow edit: a small edit should rebuild only the crate you
changed and its dependents.

## Build directories

- Keep the qualification feature in its own target (`target-qualification`,
  excluded in `.git/info/exclude`); switching features in one target
  rebuilds the GPUI stack.
- Put any other scratch target under `target/`, never as a new folder at the
  repository root.
- Linked worktrees may share dependencies by pointing
  `CARGO_BUILD_BUILD_DIR` at the main checkout's `target`. Keep the
  toolchain, target triple, features and flags identical, and run writers in
  sequence: Cargo serializes them anyway.
- A shared build directory can reuse a test binary compiled in another
  checkout. Tests therefore find fixtures with
  `std::env::var_os("CARGO_MANIFEST_DIR")` at run time. Before attributing a
  production result to a revision, give the candidate a fresh build
  directory and verify the executable digest and a changed behavior.

## Hosted CI

The [Windows workflow](../.github/workflows/windows.yml) has two jobs.

| Job | Runs on | Proves |
| --- | --- | --- |
| Source checks | Every pull request and dispatch | Formatting, naming, architecture and dependency pins, American English, Python regressions. No secrets and no Rust compilation. |
| Trusted Windows verification | Owner `integrate/` pull requests to `main`, owner dispatches on `main` | Locked workspace tests and Clippy with warnings denied; with the `qualification` input, all-feature Clippy and the production player with provenance. |

On any other pull request the trusted job is **skipped**: that run proves the
source checks and nothing about compilation or tests, and its summary says
so. Never read a skipped trusted job as a pass.

The routing condition lives in the candidate's own workflow file, so it is
not the security boundary. The boundary is GitHub's environment protection,
which the owner must configure before promotion. Require the repository
owner as reviewer of `waveform-native`, permit self-review and disable
administrator bypass. Store a dedicated read-only Waveform Native deploy
key exclusively in that environment as `WAVEFORM_NATIVE_DEPLOY_KEY`.
When moving from a repository secret, rotate the key, remove the
repository secret and revoke its old deploy key. Verify the live settings
before requesting the trusted job. The owner approves the reviewed
revision in GitHub.

Trusted logs can contain private engine source. The job prints only test
identities, locations in repository-owned files (the root package and every
workspace member in `Cargo.toml`), diagnostic codes and totals, through
`tools/ci_diagnostics.py`.

When billing blocks the trusted job before execution, follow `AGENTS.md`:
record the run and diagnostic, and run the same commands locally on the
exact reviewed revision.

## Development-loop baseline

`python tools/measure_dev_loop.py <output.json>` runs fixed scenarios on
warm artifacts: each command runs once unedited, then again after changing
one string literal in the named file. Times are wall seconds, single
samples, serial, on a Ryzen 7 8845HS with 32 GiB under Windows 11. Results
and raw reports are kept with the mission evidence outside the repository.

| Scenario | Command after the edit | Before the refactor (`a85e47d`, Rust 1.99.1) | After mission 1 (Rust 1.100.1) | After mission 5 (`c0cf14b`) | Dependencies optimized (`b1877bd`) |
| --- | --- | ---: | ---: | ---: | ---: |
| No change | `cargo check --locked` | 1.0 | 0.9–1.1 | 0.8–0.9 | 1.5–1.6 |
| Interface edit, development player | `cargo build --locked --bin dekzer` | 12.6 | 12.4–17.4 | 10.8–11.8 | 10.1–16.3 |
| Library edit, focused test (compile + run) | `cargo test --locked -p library-core --lib <store test> -- --exact` | 23.4 + 1.1 | 20.1–22.5 + 1.1 | 2.8–3.0 + 0.5 | 4.7–5.6 + 0.9 |
| Audio edit, focused test (compile + run) | `cargo test --locked -p audio-core --lib <audio test> -- --exact` | 15.9 + 0.9 | 17.7–18.4 + 1.0 | 2.4–2.5 + 0.5 | 3.8 + 0.8 |
| Interface edit, production player | `cargo build --locked --release --bin dekzer` | 122.1 | 81.6–111.1 | 52.6–52.9 | 76.0–91.7 |
| Workspace suite, warm (compile + run) | `cargo test --workspace --locked` | 0.9 + 22.6 | 0.9 + 22.0–22.8 | 0.9 + 19.1–19.8 | 0.9–1.6 + 13.2–20.6 |

Mission 5 moved the focused tests into their own crates, so their edits no
longer rebuild the application. The `b1877bd` samples ran while the machine
was slower overall: the release build, which development optimization
levels do not affect, took 44–74% longer. Judge the dependency change by its
interleaved comparison instead (medians of three on one warm machine): the
lifecycle tests ran in 6.8 s instead of 12.7 s and the library tests in 4.2 s
instead of 5.2 s. A cold build of the optimized dependencies costs about a
minute once. Doc tests are off, which removes a rustdoc pass that ran none.

Repeated runs vary by about two seconds on this machine. An interface
edit spends roughly 7 s in the front end, 3 s in code generation and 4.5 s
linking the player (Cargo `--timings`), equally before and after the
library and executables were separated and the toolchain upgraded.

At `a85e47d` the application was a binary crate, so its focused tests used
`-p dekzer --bin dekzer`; mission 1 used `-p dekzer --lib`. When code moves, update the scenario's
file and filter in the tool and note it beside the comparison.
