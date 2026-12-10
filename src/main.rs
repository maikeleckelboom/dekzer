//! The Dekzer player.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    let source = std::env::args_os().nth(1);
    // The player opens one file or folder. Options such as `--qualify-silent`
    // belong to `dekzer-qualification`: refusing them keeps a journey given
    // the wrong executable from starting an audible, unconfined session.
    if source
        .as_deref()
        .is_some_and(|arg| arg.as_encoded_bytes().starts_with(b"--"))
    {
        return ExitCode::from(2);
    }
    dekzer::launch(source);
    ExitCode::SUCCESS
}
