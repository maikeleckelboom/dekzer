//! Dekzer, a native local music player for Windows.
//!
//! The crate is one GPUI application. Its executables are thin entry points:
//! the player (`src/main.rs`), the qualification player behind the
//! `qualification` feature (`src/bin/qualification.rs`) and the headless
//! command line (`src/bin/cli.rs`).
extern crate gpui_kit as gpui;
extern crate release_structure as release;

mod activity;
mod analysis;
mod analysis_cli;
mod app;
mod artwork;
mod assets;
mod browser;
mod catalog;
pub mod cli;
mod collection;
mod disclosure;
mod drag_value;
mod editing;
mod facts;
mod folders;
mod level_meter;
mod location;
#[cfg(test)]
mod media_bench;
mod musical_analysis;
mod overview;
mod panels;
mod places;
mod playback_indicator;
mod player;
#[cfg(windows)]
mod pointer_capture;
mod profile;
#[cfg(all(windows, feature = "qualification"))]
pub mod qualification;
mod row_icon_button;
mod settings;
mod shell;
mod spectral_history;
mod spectrum;
mod spectrum_worker;
mod stereo_field;
mod system;
mod table;
mod theme;
mod tooltips;
mod waveform_detail;
#[cfg(all(windows, feature = "qualification"))]
mod waveform_qualification;

pub use app::launch;
