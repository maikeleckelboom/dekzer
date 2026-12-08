//! `dekzer-convert-profile <historical> <destination> [--report <file>]`
//!
//! Converts a closed historical Dekzer profile into a new profile directory
//! and prints what it verified. The historical profile is only read.
use anyhow::{Context, Result, bail};
use std::path::PathBuf;

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut paths = Vec::new();
    let mut report = None;
    while let Some(arg) = args.next() {
        if arg == "--report" {
            report = Some(PathBuf::from(args.next().context("--report needs a file")?));
        } else {
            paths.push(PathBuf::from(arg));
        }
    }
    let [historical, destination] = <[PathBuf; 2]>::try_from(paths).or_else(|_| {
        bail!("Usage: dekzer-convert-profile <historical> <destination> [--report <file>]")
    })?;
    let converted = profile_conversion::convert(&historical, &destination)?;
    let text = serde_json::to_string_pretty(&converted)?;
    if let Some(report) = report {
        std::fs::write(&report, &text).with_context(|| format!("Write {}", report.display()))?;
    }
    println!(
        "Converted library schema {}, identity schema {:?}, analysis schema {:?} into {}.",
        converted.library_schema,
        converted.identity_schema,
        converted.analysis_schema,
        destination.display()
    );
    for section in converted
        .personal
        .iter()
        .chain(&converted.intent)
        .chain(&converted.products)
    {
        println!(
            "  {:<28} {:>8} rows  {}",
            section.name, section.rows, section.digest
        );
    }
    for rule in &converted.rules {
        println!("  {rule}");
    }
    println!(
        "  {} authored images and {} other files verified by digest.",
        converted.images,
        converted.files.len()
    );
    if converted.foreign_requests > 0 {
        println!(
            "  {} analysis requests name another catalog and stay inactive.",
            converted.foreign_requests
        );
    }
    Ok(())
}
