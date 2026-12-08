//! The qualification player for native journeys (see `dekzer::qualification`).
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    dekzer::qualification::run(std::env::args_os().skip(1))
}
