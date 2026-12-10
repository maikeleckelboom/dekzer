//! What can be done with a playlist wherever it is listed: play or queue it,
//! add music to it, change its appearance, duplicate or delete it.
use crate::{
    artwork::identity::Editor,
    browse::table::queue_targets,
    catalog::{Catalog, PlaylistSource, Targets},
    playback::player::Player,
};
use audio_core::Command;
use gpui_kit::{
    component::{
        WindowExt,
        menu::{PopupMenu, PopupMenuItem},
    },
    prelude::*,
    *,
};
use library_core::store::{PlaylistId, Scope, Subject};
use std::sync::Arc;

/// Play the whole playlist in its own order, play it next, or queue it.
pub(crate) fn playlist_playback(
    menu: PopupMenu,
    id: PlaylistId,
    catalog: Entity<Catalog>,
    player: Entity<Player>,
) -> PopupMenu {
    let play = move |next: Option<bool>, cx: &mut App| {
        let catalog_ = catalog.clone();
        let player = player.clone();
        let Some(store) = catalog_.read(cx).handle() else {
            return;
        };
        let Some(next) = next else {
            play_playlist(&catalog_, &player, id, cx);
            return;
        };
        let keys = store.call(move |s| {
            Ok(s.entries(id)?
                .into_iter()
                .map(|(e, _)| e.get())
                .collect::<Vec<_>>())
        });
        cx.spawn(async move |cx| {
            let Ok(keys) = keys.await else { return };
            cx.update(|cx| {
                let targets = Targets::Keys(Scope::Playlist(id), keys);
                let command = if next {
                    Command::PlayNext
                } else {
                    Command::Enqueue
                };
                queue_targets(&catalog_, &player, targets, command, cx);
            });
        })
        .detach();
    };
    let play = Arc::new(play);
    let (p1, p2, p3) = (play.clone(), play.clone(), play);
    menu.item(PopupMenuItem::new("Play").on_click(move |_, _, cx| p1(None, cx)))
        .item(PopupMenuItem::new("Play Next").on_click(move |_, _, cx| p2(Some(true), cx)))
        .item(PopupMenuItem::new("Add to Queue").on_click(move |_, _, cx| p3(Some(false), cx)))
}

/// Plays a whole playlist from its first entry, in its own order, whatever
/// a browser shows of it.
pub(crate) fn play_playlist(
    catalog: &Entity<Catalog>,
    player: &Entity<Player>,
    id: PlaylistId,
    cx: &mut App,
) {
    crate::browse::table::play_library(
        catalog,
        player,
        crate::catalog::ListeningList::Playlist(id),
        None,
        Command::Play,
        cx,
    );
}

/// The same destinations serve selected recordings, complete programs and playlists.
pub(crate) fn playlist_destinations(
    mut menu: PopupMenu,
    catalog: &Entity<Catalog>,
    source: PlaylistSource,
    suggested: String,
    cx: &App,
) -> PopupMenu {
    let source = Arc::new(source);
    if !matches!(source.as_ref(), PlaylistSource::Playlist(_)) {
        let destination = catalog.clone();
        let selection = source.clone();
        menu = menu.item(
            PopupMenuItem::new("New Playlist…").on_click(move |_, _, cx| {
                destination.update(cx, |c, cx| {
                    c.create_playlist((*selection).clone(), suggested.clone(), cx)
                });
            }),
        );
        if catalog
            .read(cx)
            .playlists
            .iter()
            .any(|p| source.can_append_to(p.id))
        {
            menu = menu.separator();
        }
    }
    for playlist in &catalog.read(cx).playlists {
        let id = playlist.id;
        if !source.can_append_to(id) {
            continue;
        }
        let (source, catalog) = (source.clone(), catalog.clone());
        menu = menu.item(
            PopupMenuItem::new(playlist.name.clone()).on_click(move |_, _, cx| {
                catalog.update(cx, |c, cx| c.add_to_playlist(id, (*source).clone(), cx));
            }),
        );
    }
    menu.max_h(px(360.)).scrollable(true)
}

/// Change the cover of, duplicate or delete a playlist.
pub(crate) fn playlist_editing(
    menu: PopupMenu,
    name: &str,
    id: PlaylistId,
    catalog: Entity<Catalog>,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenu {
    let source = PlaylistSource::Playlist(id);
    let can_append = catalog.read(cx).playlist(id).is_some_and(|p| p.entries > 0)
        && catalog
            .read(cx)
            .playlists
            .iter()
            .any(|p| source.can_append_to(p.id));
    let menu = menu.when(can_append, |menu| {
        let destinations = PopupMenu::build(window, cx, |m, _, cx| {
            playlist_destinations(m, &catalog, source, String::new(), cx)
        });
        menu.item(PopupMenuItem::submenu(
            "Add to Another Playlist",
            destinations,
        ))
    });
    let name: SharedString = name.to_owned().into();
    let duplicate = catalog.clone();
    menu.item(
        PopupMenuItem::new("Appearance…")
            .on_click(move |_, w, cx| Editor::open(Subject::Playlist(id), name.clone(), w, cx)),
    )
    .item(
        PopupMenuItem::new("Duplicate").on_click(move |_, _, cx| {
            crate::artwork::identity::duplicate_playlist(&duplicate, id, cx)
        }),
    )
    .separator()
    .item(
        PopupMenuItem::new("Delete Playlist…")
            .on_click(move |_, w, cx| confirm_delete_playlist(&catalog, id, w, cx)),
    )
}

/// Asks before deleting a playlist. Music files are never changed.
pub(crate) fn confirm_delete_playlist(
    catalog: &Entity<Catalog>,
    id: PlaylistId,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(p) = catalog.read(cx).playlist(id).cloned() else {
        return;
    };
    let catalog = catalog.clone();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let catalog = catalog.clone();
        alert
            .title(format!("Delete “{}”?", p.name))
            .description(match p.entries {
                0 => "The playlist is empty. Your music files are not changed.".to_string(),
                1 => "Its one entry will be removed. Your music files are not changed.".into(),
                n => format!("Its {n} entries will be removed. Your music files are not changed."),
            })
            .show_cancel(true)
            .ok_text("Delete Playlist")
            .on_ok(move |_, _, cx| {
                catalog.update(cx, |c, cx| c.delete_playlist(id, cx));
                true
            })
    });
}
