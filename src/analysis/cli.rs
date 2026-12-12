//! Headless analysis controls. This path runs before GPUI or the audio device starts.
use analysis_core::{AnalysisReader, Control, ENGINES, Output, RequestId, Scope};
use anyhow::{Context, Result, bail, ensure};
use library_core::store::analysis_requests;
use serde::Serialize;
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    time::Duration,
};

const USAGE: &str = "dekzer --analysis <command>

  engines
  music-notices
  owner <disc|release> <navigation-album-id>
  submit <token> <all|preview|overview|center-residual|summary|music> <scope> [ids...]
  workload <pause|resume|single|parallel|maximum>
  prioritize <request-id>
  list [after-request-id]
  recover
  status <request-id>
  activity <request-id> [after-track-id]
  run|pause|resume|cancel|retry|release <request-id>

Scopes: track, region <track> <first-frame> <end-frame>, selection (up to 4096 ids),
disc, release, playlist, collection, library.
Disc and release scopes use the durable ID returned by owner. Set DEKZER_PROFILE_DIR to select a profile.";

fn id(word: &str) -> Result<i64> {
    let n = word
        .parse()
        .context("Expected a numeric catalog or request ID")?;
    ensure!(n > 0, "Expected a positive ID");
    Ok(n)
}

fn scope(words: &[String]) -> Result<Scope> {
    match words {
        [kind] if kind == "library" => Ok(Scope::Library),
        [kind, n, first, end] if kind == "region" => {
            let first = first
                .parse()
                .context("Expected a nonnegative first frame")?;
            let end = end.parse().context("Expected an exclusive end frame")?;
            ensure!(
                first < end && end <= i64::MAX as u64,
                "Invalid frame region"
            );
            Ok(Scope::Region {
                track: id(n)?,
                first,
                end,
            })
        }
        [kind, ids @ ..] if kind == "selection" => {
            ensure!(
                !ids.is_empty() && ids.len() <= 4096,
                "Select between 1 and 4096 track IDs"
            );
            Ok(Scope::Selection(
                ids.iter().map(|n| id(n)).collect::<Result<_>>()?,
            ))
        }
        [kind, n] => {
            let n = id(n)?;
            Ok(match kind.as_str() {
                "track" => Scope::Track(n),
                "disc" => Scope::Disc(n),
                "release" => Scope::Release(n),
                "playlist" => Scope::Playlist(n),
                "collection" => Scope::Collection(n),
                _ => bail!("Unknown scope {kind}"),
            })
        }
        _ => bail!("Invalid analysis scope"),
    }
}

fn output(label: &str) -> Result<Output> {
    Ok(match label {
        "preview" => Output::SpectralPreview,
        "overview" => Output::WaveformOverview,
        "center-residual" => Output::CenterResidual,
        "summary" => Output::SpectralSummary,
        "music" => Output::Music,
        _ => bail!("Unknown analysis output {label}"),
    })
}

fn json(out: &mut impl Write, value: &impl Serialize) -> Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

pub(crate) fn run(args: impl Iterator<Item = OsString>) -> Result<()> {
    let args = args
        .map(|arg| {
            arg.into_string()
                .map_err(|_| anyhow::anyhow!("Analysis arguments must be text"))
        })
        .collect::<Result<Vec<_>>>()?;
    let profile = crate::platform::profile::directory().context("No profile location")?;
    execute(&profile, &args, &mut io::stdout().lock())
}

pub(crate) fn execute(profile: &Path, args: &[String], out: &mut impl Write) -> Result<()> {
    let Some((command, args)) = args.split_first() else {
        writeln!(out, "{USAGE}")?;
        return Ok(());
    };
    if command == "help" || command == "--help" {
        writeln!(out, "{USAGE}")?;
        return Ok(());
    }
    if command == "music-notices" && args.is_empty() {
        writeln!(out, "{}", analysis_core::musical::NOTICES)?;
        return Ok(());
    }
    if command == "engines" && args.is_empty() {
        let engines: Vec<_> = ENGINES
            .iter()
            .map(|engine| serde_json::json!({"engine":engine,"producer":engine.producer()}))
            .collect();
        return json(out, &engines);
    }
    if let ("owner", [kind, n]) = (command.as_str(), args) {
        let release = match kind.as_str() {
            "release" => true,
            "disc" => false,
            _ => bail!("Expected disc or release"),
        };
        return json(out, &analysis_requests::owner(profile, id(n)?, release)?);
    }
    #[cfg(feature = "qualification")]
    if let ("verify-products", [leader, plan, control, missing, rest @ ..]) =
        (command.as_str(), args)
    {
        let scope = scope(rest)?;
        let missing = (missing != "none").then(|| id(missing)).transpose()?;
        let (catalog, members) =
            analysis_requests::qualification_members(profile, &scope, missing)?;
        let product = (plan != "all").then(|| output(plan)).transpose()?;
        ensure!(
            matches!(control.as_str(), "active" | "canceled"),
            "Unexpected control"
        );
        AnalysisReader::open(profile)?.verify_workload(
            RequestId(id(leader)?),
            analysis_core::ExpectedWorkload {
                catalog,
                scope: &scope,
                products: product
                    .as_ref()
                    .map_or(&analysis_core::TRACK_PRODUCTS[..], std::slice::from_ref),
                members: &members,
                missing,
                dismissed: control == "canceled",
            },
        )?;
        return json(out, &members.iter().map(|m| m.track).collect::<Vec<_>>());
    }
    if matches!(command.as_str(), "status" | "list" | "activity") {
        let reader = AnalysisReader::open(profile)?;
        return match (command.as_str(), args) {
            ("list", args) if args.len() <= 1 => {
                let after = args.first().map(|s| id(s).map(RequestId)).transpose()?;
                json(out, &reader.requests(after, 128)?)
            }
            ("activity", [n, rest @ ..]) if rest.len() <= 1 => {
                let request = RequestId(id(n)?);
                reader.request(request)?;
                let after = rest.first().map(|s| id(s)).transpose()?;
                json(out, &reader.activity(request, after, 128)?)
            }
            ("status", [n]) => {
                let id = RequestId(id(n)?);
                json(
                    out,
                    &serde_json::json!({"request":reader.request(id)?,"status":reader.status(id)?}),
                )
            }
            _ => bail!("Invalid analysis command\n{USAGE}"),
        };
    }
    ensure!(
        matches!(
            (command.as_str(), args),
            ("submit", [_, _, _, ..])
                | ("workload" | "prioritize", [_])
                | ("recover", [])
                | (
                    "run" | "release" | "retry" | "pause" | "resume" | "cancel",
                    [_]
                )
        ),
        "Invalid analysis command\n{USAGE}"
    );
    let catalog = analysis_requests::catalog_instance(profile)?;
    let coordinator = analysis_requests::executor(
        profile,
        || crate::analysis::host::limits(profile),
        command != "run",
    )?;
    let current = |id| {
        let info = coordinator.request(id)?;
        ensure!(
            info.catalog == catalog,
            "Request belongs to a different catalog"
        );
        Ok::<_, anyhow::Error>(info)
    };
    match (command.as_str(), args) {
        ("submit", [token, product, rest @ ..]) => {
            let scope = scope(rest)?;
            let label = analysis_requests::scope_label(profile, catalog, &scope)?;
            let submission = if product == "all" {
                coordinator.begin_all(token, catalog, scope)?
            } else {
                coordinator.begin_scope(token, catalog, scope, output(product)?)?
            };
            if let Some(label) = label {
                coordinator.label_request(submission.id, &label)?;
            }
            json(out, &submission)?;
            if !coordinator.paused() {
                analysis_requests::complete(profile, &coordinator, submission, &|| true)?;
            }
            json(out, &coordinator.request(submission.id)?)
        }
        ("workload", [mode]) => {
            match mode.as_str() {
                "pause" => coordinator.set_paused(true)?,
                "resume" => coordinator.set_paused(false)?,
                "single" => coordinator.set_parallel(false)?,
                "parallel" => coordinator.set_parallel(true)?,
                "maximum" => {
                    coordinator.change_performance(None, analysis_core::Performance::Maximum)?;
                }
                _ => bail!("Unknown workload policy"),
            }
            json(
                out,
                &serde_json::json!({"workload": mode,"workers":coordinator.worker_budget()}),
            )
        }
        ("recover", []) => {
            let paused = coordinator.paused();
            if !paused {
                analysis_requests::recover_pending(profile, &coordinator, &|| true)?;
            }
            json(out, &serde_json::json!({"recovered":!paused}))
        }
        (command, [n]) => {
            let request = RequestId(id(n)?);
            let info = current(request)?;
            match command {
                "run" => {
                    if !coordinator.paused() && info.control == "active" {
                        if info.retry_pending {
                            analysis_requests::reconcile_pending(
                                profile,
                                &coordinator,
                                &info,
                                &|| true,
                            )?;
                        } else if !info.sealed {
                            let s = coordinator.restart_resolution(&info)?;
                            analysis_requests::complete(profile, &coordinator, s, &|| true)?;
                        }
                    }
                    let products = coordinator.workload_requests(request)?;
                    loop {
                        let sequence = coordinator.sequence();
                        let mut pending = false;
                        for id in &products {
                            let status = coordinator.status(*id)?;
                            pending |= status.queued > 0 || status.running > 0;
                        }
                        if coordinator.paused() || !pending {
                            break;
                        }
                        coordinator.wait_for_change(sequence, Duration::from_secs(2))?;
                    }
                }
                "prioritize" => coordinator.prioritize(request)?,
                "release" => {
                    coordinator.release(request)?;
                    return json(out, &serde_json::json!({"released":request.0}));
                }
                "retry" => analysis_requests::retry(profile, &coordinator, request, &|| {
                    !coordinator.paused()
                })?,
                "cancel" => coordinator.control(request, Control::Cancel)?,
                "pause" => coordinator.control(request, Control::Pause)?,
                "resume" => analysis_requests::resume(profile, &coordinator, &info, &|| true)?,
                _ => bail!("Unknown analysis command {command}\n{USAGE}"),
            }
            #[cfg(feature = "qualification")]
            if command == "run"
                && let Some(micros) = analysis_core::worker_microseconds()
            {
                eprintln!("analysis-worker-us {}", serde_json::to_string(&micros)?);
                eprintln!("music-passes {}", coordinator.music_passes());
            }
            json(out, &coordinator.status(request)?)
        }
        _ => bail!("Invalid analysis command\n{USAGE}"),
    }
}

#[cfg(test)]
mod tests;
