# Windows development builds

Build from `C:\dev\dekzer` with access to the pinned Waveform Native
dependency. The toolchain is pinned in `rust-toolchain.toml`. Use the focused checks below during development and the exact-revision gate before integration.

## Executables

| Executable | Built by | Purpose |
| --- | --- | --- |
| `dekzer.exe` | `.\build.ps1` (development), `.\build.ps1 -Release` | The player |
| `dekzer-cli.exe` | `cargo build --locked --bin dekzer-cli` | Headless analysis and artwork commands |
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
| Everything before review | `cargo test --workspace --locked`, `cargo clippy --workspace --locked --all-targets --all-features -- -D warnings`, `cargo fmt --all -- --check`, `python tools/check_names.py`, `python tools/check_architecture.py` |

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
- Use one Cargo build directory per checkout when comparing revisions that change build scripts, resource files or other local inputs. A shared `CARGO_BUILD_BUILD_DIR` can return a library or executable built from another worktree. Two different target directories can still share this intermediate state.
- Reuse the registry, Git downloads and an unchanged checkout’s warm targets. For a qualified Windows image record the source revision, configuration and executable digest. Check the embedded host manifest and launch the exact binary with an isolated profile. Tests find fixtures with the runtime `CARGO_MANIFEST_DIR`.

## Mission closeout

1. Record free GiB with `(Get-PSDrive C).Free / 1GB` at start and finish. Check the [storage guidelines](engineering/README.md#mission-storage). Use one mission scratch directory outside the checkout for temporary profiles, captures and generated fixtures. Reuse fixtures within a run and record how to regenerate them.
2. Before deleting anything, start [branch and worktree closeout](engineering/README.md#branch-and-worktree-closeout). Inventory refs and checkouts with `git branch -avv`, `git ls-remote --heads origin` and `git worktree list`. Run `git status --short --ignored` in each retiring checkout.
3. Skip resources in use by active builds or other sessions. Stop only your own disposable test processes. Save the handoff and representative evidence, then verify resolved paths, link targets and current consumers before removing superseded files from the mission scratch directory. Never traverse junctions or modify hard-linked media. Leave uncertain files for review. Skip cleanup backups.
4. Keep the primary checkout's warm development cache. Review stale qualification, benchmark and release outputs first. For each retiring worktree, check Cargo target and build directory overrides. Remove only verified private outputs after all consumers exit. Never clean a shared directory from a single worktree.
5. Remove obsolete checkouts with `git worktree remove`, retire the corresponding branches and verify the remaining refs and worktrees. Verify archived revisions remain recoverable before deleting redundant bundles or clones.
6. Add reclaimed space and retained exceptions to the handoff. Count hard links once. Report drive-wide changes separately when other sessions are using the volume.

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

## Development-loop measurements

Use `python tools/measure_dev_loop.py output.json --only no_change_check,ui_edit_player` on a quiet machine. Each scenario warms the target, measures its command and restores the edited file. On the Windows 11 Ryzen 7 8845HS qualification machine the GPUI 0.13 candidate took 0.93 s for a warm check and 10.03 s for an incremental player edit. The prior qualified development profile measured 1.5–1.6 s and 10.1–16.3 s respectively.
