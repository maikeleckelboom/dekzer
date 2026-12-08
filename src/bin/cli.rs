//! The headless command line (see `dekzer::app::cli`).

fn main() -> std::process::ExitCode {
    dekzer::app::cli::run(std::env::args_os().skip(1))
}
