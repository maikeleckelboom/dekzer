//! The composition root: installs every feature in construction order, binds
//! the default keymap and opens the window. The workspace itself, its saved
//! state and the shutdown order live in [`crate::shell`].
use crate::{
    artwork, assets, diagnostics, disclosure, location, musical_analysis, panels, shell, theme,
};
use gpui_kit::{component::TitleBar, prelude::*, *};
use std::{ffi::OsString, path::PathBuf};

const APP_NAME: &str = "Dekzer";
const APP_ID: &str = "Dekzer.Player";

/// Runs the player until its last window closes. `source` is a file or
/// folder to open, as given on the command line.
pub fn launch(source: Option<OsString>) {
    diagnostics::start();
    #[cfg(all(windows, feature = "qualification"))]
    {
        crate::waveform_qualification::start_presentation_trace();
        crate::waveform_qualification::arm_target_failure();
    }
    let source = source
        .map(PathBuf::from)
        .and_then(|path| std::path::absolute(path).ok());
    gpui_kit::application()
        .with_assets(assets::Assets)
        .run(move |cx| {
            cx.set_app_identity(APP_ID, APP_NAME);
            gpui_kit::init(cx);
            musical_analysis::AnalysisHost::install(cx);
            #[cfg(windows)]
            cx.set_reduce_motion(crate::system::reduce_motion());
            diagnostics::observe_waveform_surfaces(cx);
            diagnostics::watch_foreground(cx);
            theme::install(theme::Appearance::Dark, cx);
            shell::bind_keys(cx);
            disclosure::bind_keys(cx);
            artwork::identity::bind_keys(cx);
            panels::artwork::bind_keys(cx);
            location::bind_keys(cx);
            panels::queue::bind_keys(cx);
            panels::preparation::bind_keys(cx);
            panels::listening::bind_keys(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1240.), px(780.)),
                    cx,
                ))),
                window_min_size: Some(size(px(720.), px(460.))),
                app_id: Some(APP_ID.into()),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title(APP_NAME);
                #[cfg(all(windows, feature = "qualification"))]
                crate::waveform_qualification::exercise_device_recreation(window, cx);
                cx.new(|cx| shell::Shell::new(source, window, cx))
            })
            .expect("Could not open Dekzer");
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            cx.activate(true);
        });
}
