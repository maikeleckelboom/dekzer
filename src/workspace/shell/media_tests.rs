//! Run twice on the same disposable profile to exercise a platform file drop
//! and subsequent workspace and paused-queue restoration.
use super::*;
use crate::catalog::Location;
use std::{cell::Cell, path::Path, time::Instant};

async fn wait_for_track(browser: &Entity<Browser>, path: &Path, cx: &AsyncApp) {
    let start = Instant::now();
    loop {
        let found = browser.read_with(cx, |b, cx| {
            let table = b.table.read(cx).delegate();
            !b.busy && (0..table.len()).any(|i| table.track(i).is_some_and(|t| t.source == path))
        });
        if found {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "Explicit track missing: {}",
            path.display()
        );
        cx.background_executor()
            .timer(Duration::from_millis(15))
            .await;
    }
}

#[::core::prelude::v1::test]
#[ignore = "private native Windows desktop and disposable profile required"]
fn explicit_drop_navigation_and_restart() {
    let profile = PathBuf::from(std::env::var_os("DEKZER_PROFILE_DIR").unwrap());
    let path = PathBuf::from(std::env::var_os("DEKZER_EXPLICIT_FIXTURE").unwrap());
    assert!(path.starts_with(&profile) && path.is_file());
    let restored = profile.join("workspace-v1.json").exists();
    audio_core::qualify_silently();
    let done = Rc::new(Cell::new(false));
    let completed = done.clone();
    gpui_kit::application()
        .with_assets(crate::ui::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            crate::ui::theme::install(crate::ui::theme::Appearance::Dark, cx);
            let opening = gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| {
                cx.new(|cx| Shell::new(None, w, cx))
            });
            cx.spawn(async move |cx| {
                let (handle, workspace) = opening.await.unwrap();
                let (browser, player, ready) = cx.update(|cx| {
                    let browser = workspace.read(cx).browser(cx).unwrap();
                    let player = workspace.read(cx).services.player.clone();
                    let (first_frame, ready) = async_channel::bounded(1);
                    handle
                        .update(cx, |_, w, _| {
                            w.on_next_frame(move |_, _| {
                                let _ = first_frame.try_send(());
                            })
                        })
                        .unwrap();
                    (browser, player, ready)
                });
                ready.recv().await.unwrap();
                if !restored {
                    handle
                        .update(cx, |_, w, cx| {
                            use gpui::{ExternalPaths, FileDropEvent, PlatformInput};
                            let position = point(px(160.), px(160.));
                            for event in [
                                FileDropEvent::Entered {
                                    position,
                                    paths: ExternalPaths([path.clone()].into_iter().collect()),
                                },
                                FileDropEvent::Pending { position },
                                FileDropEvent::Submit { position },
                            ] {
                                w.dispatch_event(PlatformInput::FileDrop(event), cx);
                            }
                        })
                        .unwrap();
                }
                wait_for_track(&browser, &path, cx).await;
                let started = Instant::now();
                loop {
                    if player.read_with(cx, |p, _| {
                        p.status.track.as_ref().is_some_and(|t| t.source == path)
                            && (restored || p.status.position > 0.)
                    }) {
                        break;
                    }
                    assert!(
                        started.elapsed() < Duration::from_secs(8),
                        "Queue did not select the dropped source"
                    );
                    cx.background_executor()
                        .timer(Duration::from_millis(20))
                        .await;
                }
                let track = player.read_with(cx, |p, _| {
                    if restored {
                        assert!(!p.status.playing);
                    }
                    p.status.track.clone().unwrap()
                });
                handle
                    .update(cx, |_, w, cx| {
                        browser.update(cx, |b, cx| b.show(Location::Liked, w, cx))
                    })
                    .unwrap();
                handle
                    .update(cx, |_, w, cx| browser.update(cx, |b, cx| b.back(w, cx)))
                    .unwrap();
                wait_for_track(&browser, &path, cx).await;
                handle
                    .update(cx, |_, w, cx| browser.update(cx, |b, cx| b.forward(w, cx)))
                    .unwrap();
                assert_eq!(
                    browser.read_with(cx, |b, _| b.location.clone()),
                    Location::Liked
                );
                handle
                    .update(cx, |_, w, cx| {
                        browser.update(cx, |b, cx| {
                            b.locate(
                                track,
                                library_core::library::DiscContext::Inferred,
                                crate::playback::player::Destination::Files,
                                w,
                                cx,
                            )
                        })
                    })
                    .unwrap();
                wait_for_track(&browser, &path, cx).await;
                handle
                    .update(cx, |_, w, cx| browser.update(cx, |b, cx| b.reload(w, cx)))
                    .unwrap();
                wait_for_track(&browser, &path, cx).await;
                completed.set(true);
                handle
                    .update(cx, |_, w, cx| workspace.update(cx, |ws, cx| ws.quit(w, cx)))
                    .unwrap();
            })
            .detach();
        });
    assert!(done.get());
}
