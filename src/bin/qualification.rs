//! The qualification player for native journeys (see `dekzer::app::qualification`).
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    dekzer::app::qualification::run(std::env::args_os().skip(1))
}
