//! The composition root: installs every feature in construction order, binds
//! the default keymap and opens the window. The workspace itself, its saved
//! state and the shutdown order live in [`crate::workspace::shell`].

pub mod cli;
#[cfg(all(windows, feature = "qualification"))]
pub mod qualification;

use crate::{
    analysis::host, artwork, browse::location, ui::assets, ui::disclosure, ui::theme,
    workspace::panels, workspace::shell,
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
        crate::waveform::qualification::start_presentation_trace();
        crate::waveform::qualification::arm_target_failure();
    }
    let source = source
        .map(PathBuf::from)
        .and_then(|path| std::path::absolute(path).ok());
    gpui_kit::application()
        .with_assets(assets::Assets)
        .run(move |cx| {
            cx.set_app_identity(APP_ID, APP_NAME);
            gpui_kit::init(cx);
            host::AnalysisHost::install(cx);
            #[cfg(windows)]
            cx.set_reduce_motion(crate::platform::system::reduce_motion());
            observe_waveform_surfaces(cx);
            watch_foreground(cx);
            theme::install(theme::Appearance::Dark, cx);
            shell::bind_keys(cx);
            disclosure::bind_keys(cx);
            artwork::identity::bind_keys(cx);
            artwork::viewer::bind_keys(cx);
            location::bind_keys(cx);
            panels::queue::bind_keys(cx);
            crate::analysis::controls::bind_keys(cx);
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
            let opening = gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title(APP_NAME);
                #[cfg(all(windows, feature = "qualification"))]
                crate::waveform::qualification::exercise_device_recreation(window, cx);
                cx.new(|cx| shell::Shell::new(source, window, cx))
            });
            cx.spawn(async move |cx| {
                opening.await.expect("Could not open Dekzer");
                cx.update(|cx| cx.activate(true));
            })
            .detach();
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
        });
}

/// Measures how late the main thread runs a short recurring timer, which
/// is how long it was blocked. Lateness within the system timer resolution,
/// usually up to 16 ms, is not a stall.
fn watch_foreground(cx: &mut App) {
    const PERIOD: std::time::Duration = std::time::Duration::from_millis(8);
    if diagnostics::get().is_none() {
        return;
    }
    cx.spawn(async move |cx| {
        loop {
            let at = std::time::Instant::now();
            cx.background_executor().timer(PERIOD).await;
            if let Some(d) = diagnostics::get() {
                let late = at.elapsed().saturating_sub(PERIOD);
                d.foreground_lag_us.fetch_max(
                    late.as_micros() as u64,
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
        }
    })
    .detach();
}

/// Counts Waveform Native surface draws, uploads and failures in the trace.
fn observe_waveform_surfaces(cx: &mut App) {
    #[cfg(windows)]
    waveform::gpui::observe_surfaces(cx, |event| match event {
        waveform::gpui::SurfaceEvent::Drawn(stats) => {
            if let Some(d) = diagnostics::get() {
                d.wave_gpu_draws
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                d.wave_upload_bytes.fetch_add(
                    stats.source_uploaded_bytes,
                    std::sync::atomic::Ordering::Relaxed,
                );
                d.wave_total_upload_bytes
                    .fetch_add(stats.uploaded_bytes, std::sync::atomic::Ordering::Relaxed);
            }
            diagnostics::stage(
                diagnostics::begin_stage(),
                "shared_device_update",
                stats.uploaded_bytes,
                stats.source_uploaded_bytes,
            );
        }
        waveform::gpui::SurfaceEvent::Failed => {
            if let Some(d) = diagnostics::get() {
                d.wave_gpu_errors
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    });
    #[cfg(not(windows))]
    let _ = cx;
}
