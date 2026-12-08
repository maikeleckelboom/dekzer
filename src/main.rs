//! The Dekzer player.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    dekzer::launch(std::env::args_os().nth(1));
}
