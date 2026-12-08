//! The qualification entry. Native journeys drive a silent player against an
//! isolated profile; the waveform comparator renders reference cases.
//!
//! ```text
//! dekzer-qualification --qualify-silent [--index-fixture <folder> | <source>]
//! dekzer-qualification --render-waveform-cases <arguments>
//! dekzer-qualification [<source>]
//! ```
use crate::{app, audio, waveform_qualification};
use std::{ffi::OsString, process::ExitCode};

/// Exit status for a refused invocation, which journeys treat as a setup error.
const REFUSED: u8 = 2;

pub fn run(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    #[cfg(windows)]
    {
        use gpui_windows_gpu::frame_statistics as statistics;
        crate::diagnostics::record_stages(crate::diagnostics::StageRecorder {
            start: statistics::start,
            now: statistics::qpc,
            stage: statistics::stage,
            sample: statistics::record_sample,
        });
    }
    let mut source = args.next();
    if source.as_deref() == Some("--render-waveform-cases".as_ref()) {
        return waveform_qualification::run(args);
    }
    if source.as_deref() == Some("--qualify-silent".as_ref()) {
        if std::env::var_os("DEKZER_PROFILE_DIR").is_none() {
            return ExitCode::from(REFUSED);
        }
        audio::qualify_silently();
        source = args.next();
        if source.as_deref() == Some("--index-fixture".as_ref()) {
            if let Err(error) = waveform_qualification::index_fixture(args) {
                eprintln!("{error:#}");
                return ExitCode::from(REFUSED);
            }
            return ExitCode::SUCCESS;
        }
    }
    app::launch(source);
    ExitCode::SUCCESS
}
