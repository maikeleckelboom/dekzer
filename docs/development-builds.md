# Windows development builds

Use `cargo check --locked` for compiler feedback, a focused `cargo test --locked <name>` for behavior, and `.\build.ps1` when you need the development executable. Both the development and test profiles reuse incremental compiler state for workspace code.

The canonical Windows checkout is `C:\dev\dekzer`. Build from [the Dekzer repository](https://github.com/maikeleckelboom/dekzer) with access to the pinned Waveform Native dependency. Development and production builds produce `target\debug\dekzer.exe` and `target\release\dekzer.exe`, respectively.

Dekzer stores `workspace-v1.json`, `library.sqlite3`, and `identities.sqlite3` under `%LOCALAPPDATA%\Dekzer`. Rebuildable data lives in its `Cache` subdirectory. Set `DEKZER_PROFILE_DIR` to an isolated directory for native qualification. Use a separate Cargo target when building with the `qualification` feature.

## Windows CI

The pull request workflow checks formatting, source naming, American English, and the waveform comparator. It runs locked workspace tests first, then warnings-denied Clippy across all targets with the same default features and Cargo target directory. The workflow records the checked merge tree. Verify tree equality when squash-merging a qualified revision so the same source needs only one routine run.

For release preparation, run the Windows workflow on main with **qualification** enabled. This extends Clippy to all features and builds the optimized player. Use the existing private native journeys and release benchmarks when a change warrants them. Hosted registry caching shares only public crates.io downloads and index entries keyed by the lockfile. [Windows workflow](../.github/workflows/windows.yml)

## Reuse one dependency build

For sequential worktrees, point Cargo's intermediate build directory at an already warm target. Cargo can then reuse dependencies while each worktree keeps its own output directory. In a normal Git repository with linked worktrees, the following PowerShell session uses intermediates from the main checkout. If an existing campaign has a different warm directory, use its absolute path here.

~~~powershell
$commonGit = git rev-parse --path-format=absolute --git-common-dir
$env:CARGO_BUILD_BUILD_DIR = Join-Path (Split-Path -Parent $commonGit) 'target'
cargo check --locked
cargo test --locked browser::tree
.\build.ps1
~~~

Use `cargo run --locked` in the intended checkout. For a build while its player is running, pass `--target-dir <separate-output-directory>` with the same intermediate directory. Windows locks a running executable. A shared `CARGO_TARGET_DIR` also works, but then all worktrees share the top-level executable as well. Cargo serializes writers to a shared build directory. Schedule builds in sequence or give concurrent jobs independent build directories and a CPU budget. [Cargo build and output directories](https://doc.rust-lang.org/cargo/reference/config.html#buildbuild-dir)

Keep the toolchain, target triple, feature selection and compiler flags consistent. Changing these inputs can invalidate dependency artifacts. A workspace edit normally invalidates its own crate and downstream users. A new worktree can reuse matching registry and Git dependencies even when its local crate and build script need compilation. Preserve the target between iterations.

## Choose the build for the question

For production qualification across worktrees, give each revision its own
intermediate build directory as well as its own executable output. During
identity qualification, two worktrees sharing intermediates produced
byte-identical optimized players even though the candidate contained a new
diagnostic and the resulting binary contained only the old one. A separate
`--target-dir` did not isolate those intermediates. Use a fresh
`CARGO_BUILD_BUILD_DIR` for the candidate, then reuse it for that checkout.
Verify the executable digest, a changed behavior and the Media Core fixture
paths before attributing results to a revision.

| Work | Command | Output |
| --- | --- | --- |
| Types and borrow checking | `cargo check --locked` | Compiler diagnostics, without the player link |
| Normal interaction work | `.\build.ps1` | Incremental development player |
| Exercise optimized Dekzer code | `.\build.ps1 -Optimized` | App compiled at optimization level 1 in the dev target |
| Runtime performance or delivery | `.\build.ps1 -Release` | Production release profile |
| Standalone engine work | `cargo test --locked -p waveform-core` in the engine checkout | Core tests without the GPUI viewer |

The optimized iteration command applies Cargo's package-specific dev override to Dekzer. It reuses the normal dependency graph and writes the dev executable. Production performance measurements use release optimization for the entire graph. Cargo reads profile settings from the workspace root. Dekzer controls its Git dependencies' profiles, while standalone Waveform Native controls its workspace builds. [Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)

## Measurements

Windows x64, Rust 1.99.1. The Dekzer comparison used the PR's starting revision in one isolated checkout and the same warm target. Each profile built a baseline, changed the same diagnostic string in the same module, then built the identical source again. Runs were serial. The table gives Cargo's elapsed time including preparation. A seed builds the local crate and initializes that configuration. Dependencies were already available for the Dekzer seeds.

| Build | Seed | One-line edit | No changes |
| --- | ---: | ---: | ---: |
| Dekzer dev, previous settings | 25.34 s | 21.75 s | 0.74 s |
| Dekzer dev, incremental | 25.23 s | 11.34 s | 0.75 s |
| Dekzer dev, incremental, app at level 1 | 53.07 s | 26.55 s | 0.73 s |
| Standalone waveform-core, previous settings | 9.20 s | 3.14 s | 0.20 s |
| Standalone waveform-core, incremental | 4.13 s | 1.25 s | 0.22 s |

Each Dekzer edit rebuilt one binary unit and reused 593 units. Each no-change build reused all 594. The first build from the isolated checkout reused 591 units and built three. The engine edits each reused 26 of 27 units. The first engine seed built 22 units, so the engine seed times include different amounts of dependency work. Measurements are single samples on this machine.

The reported 7 min 29 s release matches a worktree-local dependency build. That target contained 576 compiler invocation timestamps spanning 447.84 s from the first crate to the release executable. The Dekzer binary unit began about 80.6 s before the executable was written. These filesystem times corroborate a cold target and do not measure downloads or individual compiler phases. With these intermediates, a production release took 73.7 s on the first corrected source and 71.9 s after the rescan correction. Each run reused 637 units and compiled the Dekzer binary. Windows denied replacement of the running player during an earlier attempt. Both successful builds wrote a separate executable.

For the engine library edit, Cargo separated front-end time (1.16 s before, 0.54 s incremental) and code generation (1.77 s before, 0.47 s incremental). This library build produced an rlib.

Use `cargo build --locked --timings` to examine the unit graph, fresh units, and dirty units. Cargo writes a timestamped report in `cargo-timings` below the active target. The Dekzer binary unit has no separate code-generation or linking sections in this toolchain's HTML. During the controlled edits, 100 ms polling observed the Windows linker in 27, 26 and 45 samples respectively for previous dev, incremental dev and app-optimized dev. These are approximate linker occupancy observations. Front-end work, code generation, incremental serialization and other overhead share the remaining unit time. [Cargo timing reports](https://doc.rust-lang.org/cargo/reference/timings.html)

The shared target already supplied every dependency on each measured edit. The remaining Dekzer unit invokes the system linker, which sccache excludes. An sccache benchmark would be relevant for a workload with frequent cold targets and repeated cacheable library compilations. No speedup from sccache is assumed in these measurements. [sccache Rust support](https://github.com/mozilla/sccache/blob/main/docs/Rust.md)

## December 2026 integration baseline

These single Windows x64 samples used the canonical checkout, Rust 1.99.1 and a Ryzen 7 8845HS with 32 GiB of RAM. Local times are wall time. Both release builds and some checks overlapped, so the timings include contention. The first three measurements use the final Analysis refinement. The test measurement adds catalog reconciliation.

| Measurement | Reproduce with warm artifacts | Elapsed |
| --- | --- | ---: |
| Compiler feedback after the panel change | `cargo check --locked` | 24.13 s |
| Same compiler check, no source changes | `cargo check --locked` | 3.32 s |
| Production build after the panel change | `cargo build --locked --release --timings` | 139.68 s |
| Compiled workspace suite, 414 passed and 35 ignored | `cargo test --workspace --locked --no-run`, then time `cargo test --workspace --locked` | 20.28 s |
| Hosted Windows verification, 412 passed and 35 ignored | Job start to finish on the refined Analysis PR | 9 min 8 s |

The panel edit rebuilt one of 656 production units. Adding the catalog's Windows features rebuilt 20 units and reused 636. Cargo timing reports distinguish a dependency change from an unexpectedly cold target. For a small UI edit, check how many units rebuilt before investigating link time. [Hosted Analysis job](https://github.com/maikeleckelboom/dekzer/actions/runs/47180838760/job/144519347586)

Across the Analysis and catalog builds the canonical target grew from 35.69 to 39.22 GB and its separate qualification target from 2.63 to 3.45 GB. The catalog worktree already held 8.25 GB of build output. The earlier consumer campaign had another 4.88 GB in its evidence target. These are decimal sums of file lengths and can count linked artifacts more than once. Compare the same paths before and after a mission, keep each feature/profile target warm, and retain provenance with archived binaries when retiring worktrees.
