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
qualification player refuses `--qualify-silent` without it.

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

## Development-loop baseline

`python tools/measure_dev_loop.py <output.json>` runs fixed scenarios on
warm artifacts: each command runs once unedited, then again after changing
one string literal in the named file. Times are wall seconds, single
samples, serial, on a Ryzen 7 8845HS with 32 GiB under Windows 11. Results
and raw reports are kept with the mission evidence outside the repository.

| Scenario | Command after the edit | Before the refactor (`a85e47d`, Rust 1.99.1) |
| --- | --- | ---: |
| No change | `cargo check --locked` | 1.0 |
| Interface edit, development player | `cargo build --locked --bin dekzer` | 12.6 |
| Library edit, focused test (compile + run) | `cargo test --locked -p dekzer --lib <store test>` | 23.4 + 1.1 |
| Audio edit, focused test (compile + run) | `cargo test --locked -p dekzer --lib <audio test>` | 15.9 + 0.9 |
| Interface edit, production player | `cargo build --locked --release --bin dekzer` | 122.1 |
| Workspace suite, warm (compile + run) | `cargo test --workspace --locked` | 0.9 + 22.6 |

At `a85e47d` the application was a binary crate, so its focused tests used
`--bin dekzer` in place of `--lib`. When code moves, update the scenario's
file and filter in the tool and note it beside the comparison.
