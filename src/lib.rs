//! Dekzer, a native local music player for Windows.
//!
//! The crate is one GPUI application. Its executables are thin entry points:
//! the player (`src/main.rs`), the qualification player behind the
//! `qualification` feature (`src/bin/qualification.rs`) and the headless
//! command line (`src/bin/cli.rs`).
extern crate gpui_kit as gpui;
extern crate release_structure as release;

mod analysis;
mod analysis_cli;
mod app;
mod artwork;
mod browser;
mod catalog;
pub mod cli;
mod collection;
mod editing;
mod folders;
mod instruments;
mod location;
#[cfg(test)]
mod media_bench;
mod musical_analysis;
mod overview;
mod panels;
mod places;
mod platform;
mod playback_indicator;
mod player;
mod profile;
#[cfg(all(windows, feature = "qualification"))]
pub mod qualification;
mod settings;
mod shell;
mod table;
mod ui;
mod waveform_detail;
#[cfg(all(windows, feature = "qualification"))]
mod waveform_qualification;

pub use app::launch;
