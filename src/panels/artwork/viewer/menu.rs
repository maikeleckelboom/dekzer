//! The reader's menus: actions on one image, and the reader's own choices
//! of presentation, slideshow and where the release is shown.
use super::{ArtworkViewer, Association, Chrome, INTERVALS, ViewerEvent};
use crate::{
    artwork::edition::Edition,
    panels::artwork::carousel::Orientation,
    release::artwork::Role as ArtworkRole,
    store::artwork_edits::{Change, EditRequest},
};
use anyhow::Context as _;
use gpui_kit::{
    component::{
        WindowExt,
        menu::{PopupMenu, PopupMenuItem},
    },
    prelude::*,
    *,
};
use std::{path::PathBuf, sync::Arc};

impl ArtworkViewer {
    pub(super) fn commit(
        &mut self,
        edition: Arc<Edition>,
        change: impl FnOnce(&Edition) -> anyhow::Result<Change> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .edition
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, &edition))
        {
            window.push_notification("The artwork changed. Open the menu again.", cx);
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let binding = edition
                        .gallery
                        .binding
                        .clone()
                        .context("No catalog owner")?;
                    edition.gallery.commit(
                        &EditRequest {
                            binding,
                            change: change(&edition)?,
                        },
                        &|| true,
                    )
                })
                .await;
            let _ = this.update_in(cx, |v, window, cx| match result {
                Ok(()) => v.refresh(cx),
                Err(error) => window.push_notification(format!("{error:#}"), cx),
            });
        })
        .detach();
    }
}

/// The pages a scan most likely shows, for the Booklet role.
fn inferred_pages(edition: &Edition, index: usize) -> (u32, u32) {
    if let Some(ArtworkRole::BookletPage { first, last }) =
        edition.asset(index).map(|a| a.role().clone())
    {
        return (first, last);
    }
    let item = &edition.items[index];
    let stem = item
        .path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let numbers: Vec<u32> = stem
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|s| s.parse().ok())
        .filter(|n| *n > 0)
        .collect();
    match numbers.as_slice() {
        [first, last, ..] if last >= first => (*first, *last),
        [page, ..] => (*page, *page),
        [] => {
            let after = edition
                .gallery
                .booklet
                .iter()
                .filter_map(|&i| match edition.gallery.assets[i].role() {
                    ArtworkRole::BookletPage { last, .. } => Some(*last),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            // A scan much wider than tall is most likely a spread.
            let spread = item.dims.is_some_and(|(w, h)| w as f32 > h as f32 * 1.5);
            (after + 1, after + 1 + u32::from(spread))
        }
    }
}

fn occurrence_action(
    label: &str,
    viewer: &WeakEntity<ArtworkViewer>,
    edition: &Arc<Edition>,
    path: &std::path::Path,
    change: impl Fn(PathBuf, String) -> Change + Clone + Send + 'static,
) -> PopupMenuItem {
    let viewer = viewer.clone();
    let edition = edition.clone();
    let path = path.to_owned();
    PopupMenuItem::new(label.to_owned()).on_click(move |_, window, cx| {
        let path = path.clone();
        let change = change.clone();
        let _ = viewer.update(cx, |v, cx| {
            v.commit(
                edition.clone(),
                move |target| {
                    let digest = target.gallery.edit_digest(&path, &|| true)?;
                    Ok(change(path, digest))
                },
                window,
                cx,
            )
        });
    })
}

/// Actions on one image: its file, its cover choice and its role.
pub(super) fn image_actions(
    viewer: &Entity<ArtworkViewer>,
    edition: Option<Arc<Edition>>,
    index: usize,
    mut menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(edition) = edition else {
        return menu;
    };
    let Some(item) = edition.items.get(index) else {
        return menu;
    };
    let Some(asset) = edition.asset(index) else {
        return menu;
    };
    if asset.picture.is_none() {
        let file = edition.gallery.folder.join(&item.path);
        if !item.image {
            let open = file.clone();
            menu = menu.item(
                PopupMenuItem::new("Open with Default App")
                    .on_click(move |_, _, cx| cx.open_with_system(&open)),
            );
        }
        menu = menu.item(
            PopupMenuItem::new("Show in File Explorer")
                .on_click(move |_, _, cx| cx.reveal_path(&file)),
        );
    }
    if !edition.gallery.editable() {
        return menu;
    }
    let is_cover = asset.edit.as_ref().is_some_and(|e| e.is_cover);
    let has_cover = edition
        .gallery
        .assets
        .iter()
        .any(|a| a.edit.as_ref().is_some_and(|e| e.is_cover));
    let edited_role = asset.edit.as_ref().is_some_and(|e| e.role.is_some());
    let role = asset.role().clone();
    let (first, last) = inferred_pages(&edition, index);
    let path = item.path.clone();
    let action = {
        let target = edition.clone();
        let viewer = viewer.downgrade();
        move |label: &str, change: fn(PathBuf, String) -> Change| {
            occurrence_action(label, &viewer, &target, &path, change)
        }
    };
    let reset_target = edition.clone();
    let reset_viewer = viewer.downgrade();
    menu = menu
        .separator()
        .item(
            action("Set as Cover", |path, digest| Change::SetCover {
                path,
                digest,
            })
            .disabled(!item.image || is_cover),
        )
        .item(
            PopupMenuItem::new("Reset Cover")
                .disabled(!has_cover)
                .on_click(move |_, window, cx| {
                    let _ = reset_viewer.update(cx, |v, cx| {
                        v.commit(reset_target.clone(), |_| Ok(Change::ResetCover), window, cx)
                    });
                }),
        );
    let roles = viewer.downgrade();
    let path = item.path.clone();
    menu.submenu("Artwork Role", window, cx, move |mut menu, _, _| {
        let pages = if first == last {
            format!("Booklet Page {first}")
        } else {
            format!("Booklet Pages {first}\u{2013}{last}")
        };
        let choices = [
            ("Front Cover".to_owned(), ArtworkRole::FrontCover),
            ("Back Cover".to_owned(), ArtworkRole::Back),
            ("Inlay".to_owned(), ArtworkRole::Inlay),
            ("Booklet Front".to_owned(), ArtworkRole::BookletFront),
            (pages, ArtworkRole::BookletPage { first, last }),
            ("Booklet Back".to_owned(), ArtworkRole::BookletBack),
            ("Disc Label".to_owned(), ArtworkRole::DiscLabel),
            ("Disc Reverse".to_owned(), ArtworkRole::DiscReverse),
            ("Proof".to_owned(), ArtworkRole::Proof),
        ];
        for (label, choice) in choices {
            let checked = role == choice;
            menu = menu.item(
                occurrence_action(&label, &roles, &edition, &path, move |path, digest| {
                    Change::SetRole {
                        path,
                        digest,
                        role: choice.clone(),
                    }
                })
                .checked(checked),
            );
        }
        menu.separator().item(
            occurrence_action("Reset Role", &roles, &edition, &path, |path, digest| {
                Change::ClearRole { path, digest }
            })
            .disabled(!edited_role),
        )
    })
}

/// The reader's own menu: the image's actions, how the release is
/// presented, the slideshow and where else the release can be shown.
pub(super) fn reader_menu(
    viewer: &Entity<ArtworkViewer>,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let v = viewer.read(cx);
    let (current, chrome, association, pin) = (v.current, v.chrome, v.association, v.pin());
    let preferences = v.preferences;
    let several = v.count() > 1;
    let immersive = v.immersive.is_some();
    let target = v.edition.clone();
    let mut menu = menu;
    if let Some(edition) = target.clone() {
        let subject = viewer.clone();
        let image = edition.clone();
        menu = menu.submenu("Image Actions", window, cx, move |menu, w, cx| {
            image_actions(&subject, Some(image.clone()), current, menu, w, cx)
        });
        if edition.gallery.editable()
            && (!edition.gallery.booklet.is_empty()
                || edition
                    .gallery
                    .assets
                    .iter()
                    .any(|a| a.edit.as_ref().is_some_and(|e| e.booklet_order.is_some())))
        {
            let view = viewer.downgrade();
            menu = menu.item(
                PopupMenuItem::new("Arrange Booklet").on_click(move |_, w, cx| {
                    let _ = view.update(cx, |v, cx| v.begin_arrangement(&edition, w, cx));
                }),
            );
        }
        menu = menu.separator();
    }
    if let Some(edition) = target
        .clone()
        .filter(|e| e.gallery.picture_files().next().is_some())
    {
        let viewer = viewer.downgrade();
        menu = menu.submenu("Embedded Artwork", window, cx, move |menu, _, _| {
            let mut menu = menu.scrollable(true);
            for source in edition.gallery.picture_files() {
                let Some(file) = source.id else { continue };
                let loaded = edition.gallery.enumerated_files.contains(&file);
                let label = source
                    .path
                    .strip_prefix(&edition.gallery.folder)
                    .unwrap_or(&source.path);
                let viewer = viewer.clone();
                let edition = edition.clone();
                menu = menu.item(
                    PopupMenuItem::new(label.display().to_string())
                        .checked(loaded)
                        .disabled(loaded)
                        .on_click(move |_, window, cx| {
                            let _ =
                                viewer.update(cx, |v, cx| v.discover(&edition, file, window, cx));
                        }),
                );
            }
            menu
        });
    }
    let orientations = viewer.downgrade();
    let filmstrip = viewer.downgrade();
    let full = viewer.downgrade();
    menu = menu
        .submenu("Orientation", window, cx, move |mut menu, _, _| {
            for (label, choice) in [
                ("Automatic", Orientation::Automatic),
                ("Horizontal", Orientation::Horizontal),
                ("Vertical", Orientation::Vertical),
            ] {
                let viewer = orientations.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(preferences.orientation == choice)
                        .on_click(move |_, _, cx| {
                            let _ = viewer.update(cx, |v, cx| {
                                v.update_preferences(|p| p.orientation = choice, cx)
                            });
                        }),
                );
            }
            menu
        })
        .item(
            PopupMenuItem::new("Show Filmstrip")
                .checked(preferences.filmstrip)
                .disabled(!several)
                .on_click(move |_, _, cx| {
                    let _ = filmstrip.update(cx, |v, cx| {
                        v.update_preferences(|p| p.filmstrip = !p.filmstrip, cx)
                    });
                }),
        )
        .item(
            PopupMenuItem::new(if immersive {
                "Exit Full Window"
            } else {
                "Full Window"
            })
            .disabled(target.is_none())
            .on_click(move |_, window, cx| {
                let _ = full.update(cx, |v, cx| v.toggle_immersive(window, cx));
            }),
        );
    if several {
        let toggle = viewer.downgrade();
        let intervals = viewer.downgrade();
        let looping = viewer.downgrade();
        let playing = preferences.slideshow;
        menu = menu
            .separator()
            .item(
                PopupMenuItem::new(if playing {
                    "Stop Slideshow"
                } else {
                    "Start Slideshow"
                })
                .on_click(move |_, _, cx| {
                    let _ = toggle.update(cx, |v, cx| v.set_slideshow(!playing, cx));
                }),
            )
            .submenu("Slideshow Interval", window, cx, move |mut menu, _, _| {
                for seconds in INTERVALS {
                    let viewer = intervals.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("Every {seconds} Seconds"))
                            .checked(preferences.interval == seconds)
                            .on_click(move |_, _, cx| {
                                let _ = viewer.update(cx, |v, cx| {
                                    v.update_preferences(|p| p.interval = seconds, cx)
                                });
                            }),
                    );
                }
                menu
            })
            .item(
                PopupMenuItem::new("Loop Slideshow")
                    .checked(preferences.looping)
                    .on_click(move |_, _, cx| {
                        let _ = looping.update(cx, |v, cx| {
                            v.update_preferences(|p| p.looping = !p.looping, cx)
                        });
                    }),
            );
    }
    match chrome {
        Chrome::Browser => {
            let viewer = viewer.clone();
            menu.separator().item(
                PopupMenuItem::new("Show in Artwork Panel")
                    .disabled(pin.is_none())
                    .on_click(move |_, _, cx| {
                        if let Some(pin) = pin.clone() {
                            viewer.update(cx, |_, cx| cx.emit(ViewerEvent::ShowInPanel(pin)));
                        }
                    }),
            )
        }
        Chrome::Panel => {
            let association = association.unwrap_or_default();
            let follow = viewer.clone();
            let keep = viewer.clone();
            menu.separator()
                .item(
                    PopupMenuItem::new(if association == Association::Exploring {
                        "Return to Playing"
                    } else {
                        "Follow Playback"
                    })
                    .checked(association == Association::Following)
                    .on_click(move |_, _, cx| {
                        follow.update(cx, |_, cx| {
                            cx.emit(ViewerEvent::Associate(Association::Following))
                        })
                    }),
                )
                .item(
                    PopupMenuItem::new("Keep This Release")
                        .checked(association == Association::Pinned)
                        .disabled(pin.is_none())
                        .on_click(move |_, _, cx| {
                            keep.update(cx, |_, cx| {
                                cx.emit(ViewerEvent::Associate(Association::Pinned))
                            })
                        }),
                )
        }
    }
}
