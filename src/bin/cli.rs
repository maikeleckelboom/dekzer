//! The headless command line (see `dekzer::cli`).

fn main() -> std::process::ExitCode {
    dekzer::cli::run(std::env::args_os().skip(1))
}
