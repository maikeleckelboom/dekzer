//! Dekzer, a native local music player for Windows.
//!
//! The crate is one GPUI application. Its executables are thin entry points:
//! the player (`src/main.rs`), the qualification player behind the
//! `qualification` feature (`src/bin/qualification.rs`) and the headless
//! command line (`src/bin/cli.rs`).
extern crate gpui_kit as gpui;
extern crate release_structure as release;

mod analysis;
pub mod app;
mod artwork;
mod browse;
mod catalog;
mod editing;
mod instruments;
mod markers;
#[cfg(test)]
mod media_bench;
mod platform;
mod playback;
mod ui;
mod waveform;
mod workspace;

pub use app::launch;
