//! The qualification entry. Native journeys drive a silent player against an
//! isolated profile; the waveform comparator renders reference cases.
//!
//! ```text
//! dekzer-qualification --qualify-silent [--index-fixture <folder> | <source>]
//! dekzer-qualification --render-waveform-cases <arguments>
//! dekzer-qualification [<source>]
//! ```
use crate::{app, waveform};
use std::{ffi::OsString, path::PathBuf, process::ExitCode};

/// Exit status for a refused invocation, which journeys treat as a setup error.
const REFUSED: u8 = 2;

pub fn run(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    #[cfg(windows)]
    {
        use gpui_windows_gpu::frame_statistics as statistics;
        diagnostics::record_stages(diagnostics::StageRecorder {
            start: statistics::start,
            now: statistics::qpc,
            stage: statistics::stage,
            sample: statistics::record_sample,
        });
    }
    let mut source = args.next();
    if source.as_deref() == Some("--render-waveform-cases".as_ref()) {
        return waveform::qualification::run(args);
    }
    if source.as_deref() == Some("--qualify-silent".as_ref()) {
        let root = match fixture_root() {
            Ok(root) => root,
            Err(refusal) => {
                eprintln!("{refusal}");
                return ExitCode::from(REFUSED);
            }
        };
        crate::browse::places::confine_to_fixtures(root);
        audio_core::qualify_silently();
        source = args.next();
        if source.as_deref() == Some("--index-fixture".as_ref()) {
            if let Err(error) = waveform::qualification::index_fixture(args) {
                eprintln!("{error:#}");
                return ExitCode::from(REFUSED);
            }
            return ExitCode::SUCCESS;
        }
    }
    app::launch(source);
    ExitCode::SUCCESS
}

/// The folder a silent qualification run may browse: its isolated profile
/// (`DEKZER_PROFILE_DIR`, required), or `DEKZER_QUALIFY_FIXTURE_ROOT` when a
/// journey's fixtures live beside the profile rather than in it, which must
/// be an existing folder. Known folders, Places and every browser fallback
/// resolve inside it, never to the owner's media.
fn fixture_root() -> Result<PathBuf, &'static str> {
    let profile = std::env::var_os("DEKZER_PROFILE_DIR")
        .ok_or("--qualify-silent requires DEKZER_PROFILE_DIR")?;
    std::fs::create_dir_all(&profile).map_err(|_| "DEKZER_PROFILE_DIR could not be created")?;
    let root = std::env::var_os("DEKZER_QUALIFY_FIXTURE_ROOT").unwrap_or(profile);
    // An absolute path, not a canonical `\\?\` one: places and locations show it.
    std::path::absolute(&root)
        .ok()
        .filter(|root| root.is_dir())
        .ok_or("DEKZER_QUALIFY_FIXTURE_ROOT must name an existing folder")
}
