# Catalog analysis requests

`dekzer-cli analysis` runs without a window or an audio device. Choose an existing profile with `DEKZER_PROFILE_DIR`. The catalog must use the current schema. To experiment, register and index music in a disposable profile.

```powershell
$env:DEKZER_PROFILE_DIR = 'C:\dev\profiles\analysis-test'
.\dekzer.exe --analysis submit my-preview preview track 17 | Out-Host
.\dekzer.exe --analysis status 1 | Out-Host
.\dekzer.exe --analysis run 1 | Out-Host
.\dekzer.exe --analysis activity 1 | Out-Host
```

Use the request ID printed by `submit`. PowerShell's pipeline waits for the Windows executable and displays its output. Successful commands write JSON, one value per line. A command error goes to standard error and sets a nonzero exit code.

## Submitting work

`submit TOKEN OUTPUT SCOPE` first prints a durable submission receipt. It then resolves the catalog snapshot and prints the request record when membership is sealed. A token identifies one intent within a catalog. Repeating the same token, scope and output returns the original sealed membership, even after the originating playlist has been deleted. Use a new token to take another snapshot.

| Scope arguments | Members |
| --- | --- |
| `track ID` | One logical track |
| `region ID FIRST END` | A half-open interval in sample frames relative to that track |
| `selection ID ...` | Up to 4,096 track IDs with duplicates collapsed |
| `disc OWNER`, `release OWNER` | Current tracks of a durable disc or release owner |
| `playlist ID` | Distinct tracks in the playlist, including unavailable members |
| `collection ID`, `library` | Present tracks in the registered collection or all registered collections |

Use `owner disc ALBUM` or `owner release ALBUM` to translate a current catalog album navigation ID. A detached owner or unregistered collection produces a visible scope resolution error.

Use `all` with any whole-track scope to submit the production track products together. The receipt identifies the first product request. Each entry in `list` includes its batch ID. Run, pause, resume, prioritize, retry, cancel and release operate on the stored batch from any of its product request IDs. Status and activity describe the specified product. A paused workload defers new binding until execution resumes.

Individual outputs are `preview`, `overview`, `center-residual` and `summary`. A summary computes the mean power per spectral band from the committed preview and schedules that prerequisite when needed. A center/residual request such as `submit audition center-residual region 17 48000 96000` analyzes source frames 48,000 through 95,999 of track 17. On a CUE chapter the clock starts at its own first frame. Unsupported region lengths fail the affected member. `engines` prints each engine's input, output, resource and progress contract.

## Observing and controlling work

- `list [AFTER_REQUEST]`, `status ID`, and `activity ID [AFTER_RECORDING]` open a read-only analysis connection, including while the desktop owns the worker. List and activity pages contain up to 128 rows.
- `run ID` keeps the headless executor alive while the request has queued or running work. Inspect the returned aggregate for fulfilled, unavailable, outdated, failed, paused or canceled members. A successful command can report a failed track.
- `pause ID`, `resume ID` and `cancel ID` change durable request state. `retry ID` rechecks unresolved and obsolete members of the sealed snapshot against the same catalog and binds them to current producers. `recover` resolves interrupted active scopes. `release ID` removes the request and its retention pins.
- `workload pause` and `workload resume` persist the discretionary workload policy. `run ID` returns the current status when globally paused. `workload single` and `workload parallel` choose admission effort within the configured CPU lane limit. `prioritize ID` advances an active request and its missing inputs. Request-specific Pause, Resume and Cancel retain their own ownership.
- Mutation and execution require the profile's exclusive analysis worker. Close a desktop session using that profile before running a mutating command. The CLI leaves workspace settings and the library database alone.

The coordinator upgrades its own v3 analysis store to v4 in one transaction. Existing owners, artifacts and recipes retain their identities. Earlier executors refuse the new version because they cannot honor batch controls or a pending retry. The catalog schema stays the same.

## Catalog boundary

The adapter materializes track IDs and locators from one read transaction in a disk-backed temporary database. It releases the catalog transaction before touching audio, then streams members ordered by physical source and CUE sheet. SQLite's temporary database is capped at 65,536 pages and its page cache is limited to 2 MiB. An oversized scope retains its request and reports a resolution error.

Each member needs a stable Track ID in this catalog and registered ownership of both its logical track and its backing audio. A detached history or playlist identity remains valuable, but does not confer admission. A mixed selection or playlist records the ineligible member as unavailable. Browsing never creates a member.

For a whole-track request the resolver checks the catalog’s last verified audio revision, default stream manifest, exact CUE span, current recipes and committed payload digests. A complete match pins the existing products to the new request without opening the physical source. This fulfills the indexed observation. An explicit rescan detects physical changes that occurred since that observation.

When a product is missing or damaged, binding verifies the current audio, selected stream and CUE sheet, including the authored part, source and interval. The scheduler shares compatible existing work and executes only the missing products. Retry verifies unresolved members against current media. Recovery and execution recheck registered ownership. Withdrawing unfinished work for a detached track preserves other owners and retained evidence.

See the [coordinator and artifact contracts](musical-analysis.md).
