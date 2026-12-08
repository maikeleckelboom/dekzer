//! The headless command line: analysis requests and read-only artwork
//! reports for native journeys and benchmarks. It opens no window.
use crate::{analysis::analysis_cli, artwork};
use anyhow::{Result, bail};
use std::{ffi::OsString, process::ExitCode};

const USAGE: &str = "Usage: dekzer-cli <analysis | artwork-inventory | artwork-pictures | \
                     artwork-gallery | artwork-rendition | artwork-edit> [arguments]";

/// Runs one command and reports its failure on standard error.
pub fn run(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let command = args.next();
    match dispatch(command.as_deref().and_then(|c| c.to_str()), args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

fn dispatch(command: Option<&str>, args: impl Iterator<Item = OsString>) -> Result<()> {
    match command {
        Some("analysis") => analysis_cli::run(args),
        Some("artwork-inventory") => print_json(&artwork::inspect(args)?),
        Some("artwork-pictures") => print_json(&artwork::picture::inspect(args)?),
        Some("artwork-gallery") => print_json(&artwork::gallery::inspect(args)?),
        Some("artwork-rendition") => {
            println!("{}", artwork::delivery::inspect(args)?);
            Ok(())
        }
        Some("artwork-edit") => artwork::edit(args),
        _ => bail!(USAGE),
    }
}

fn print_json(report: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(report)?);
    Ok(())
}
