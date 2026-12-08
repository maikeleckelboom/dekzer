//! Listening lists and release pages read from an indexed library.

use gpui_kit::block_on;
use library_core::{
    store::{EntryId, Handle, Order, Query, Scope, Store, Ticket, TrackId},
    testing::store::{
        all, chapter, collection, forget_duration, index, releases, six_figure_catalog, titled,
    },
};
use std::fs;

#[test]
fn listening_list_keeps_the_displayed_occurrences_after_navigation() {
    use crate::catalog::ListeningList;

    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("Music");
    collection(&music);
    let handle = Handle::spawn(dir.path().join(library_core::schema::FILE_NAME));
    let (liked, playlist, occurrences, filtered, one, three, single) =
        block_on(handle.call(move |s| {
            let root = s.add_root(&music)?;
            index(s, root);
            let scope = Scope::Library(Some(root));
            let rows = all(s, scope);
            let one = chapter(&rows, "a.cue", 1).id;
            let three = chapter(&rows, "a.cue", 3).id;
            let single = titled(&rows, "x").id;
            s.set_liked(&[one, three, single], true)?;
            let keys = |scope, search: &str, descending| {
                s.keys(&Query {
                    scope,
                    search: search.into(),
                    order: Some((Order::Title, descending)),
                })
            };
            let liked = keys(Scope::Liked, "", true)?;
            let filtered = keys(scope, "artist:artist", true)?;
            let playlist = s.create_playlist("Repeats", &[single, one, single, three])?;
            let occurrences = s.keys(&Query {
                scope: Scope::Playlist(playlist),
                search: String::new(),
                order: Some((Order::Title, true)),
            })?;
            Ok((liked, playlist, occurrences, filtered, one, three, single))
        }))
        .unwrap();
    let resolve = |list: ListeningList, key| {
        block_on(list.resolve(
            handle.clone(),
            Some(key),
            Ticket::default(),
            0,
            Default::default(),
        ))
        .unwrap()
    };
    // The browser can issue another query and the listener can even unlike
    // a row after activation. The captured occurrence keys still own order.
    block_on(handle.call(move |s| s.set_liked(&[one], false))).unwrap();
    let (tracks, start, skipped) = resolve(
        ListeningList::for_row(Scope::Liked, &liked.clone().into(), three.get(), false),
        three.get(),
    );
    let tracks = tracks.tracks;
    let ids = |tracks: &library_core::library::TrackList| {
        tracks
            .iter()
            .map(|t| t.library_id.unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (ids(&tracks), start, skipped),
        (vec![single, three, one], 1, 0)
    );
    assert!(tracks[1].disc.is_some() && tracks[2].disc.is_some());
    let chosen = occurrences[1];
    let (tracks, start, _) = resolve(
        ListeningList::for_row(
            Scope::Playlist(playlist),
            &occurrences.clone().into(),
            chosen,
            false,
        ),
        chosen,
    );
    assert_eq!(
        (ids(&tracks.tracks), start),
        (vec![single, single, three, one], 1)
    );
    let mut queue = audio_core::queue::Queue::default();
    queue.replace(tracks, start);
    assert_eq!(
        queue
            .entries
            .iter()
            .map(|entry| entry.playlist_occurrence.unwrap().entry)
            .collect::<Vec<_>>(),
        EntryId::from_keys(&occurrences)
    );
    let restored: audio_core::queue::Queue =
        serde_json::from_str(&serde_json::to_string(&queue).unwrap()).unwrap();
    let current = restored.current_entry().unwrap();
    let occurrence = current.playlist_occurrence.unwrap();
    let saved = block_on(handle.call(move |s| {
        s.rows(
            Scope::Playlist(occurrence.playlist),
            &[occurrence.entry.get()],
        )
    }))
    .unwrap();
    assert!(current.track.library_id.is_none());
    assert!(saved[0].track.same_item(&current.track));
    assert_eq!(occurrence.entry.get(), chosen);
    let (tracks, start, _) = resolve(
        ListeningList::Displayed(Scope::Library(None), filtered.clone().into()),
        three.get(),
    );
    assert_eq!(
        ids(&tracks.tracks),
        filtered
            .into_iter()
            .map(TrackId::from_key)
            .collect::<Vec<_>>()
    );
    assert_eq!(tracks.tracks[start].library_id, Some(three));
    let (tracks, start, _) = resolve(
        ListeningList::for_row(Scope::Liked, &liked.into(), three.get(), true),
        three.get(),
    );
    assert_eq!((ids(&tracks.tracks), start), (vec![three], 0));
}

#[test]
fn indexed_releases_group_discs_of_one_folder_and_list_them_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Music");
    releases(&root);
    let mut s = Store::memory();
    let r = s.add_root(&root).unwrap();
    index(&mut s, r);
    let albums = s.albums(Some(r), "").unwrap();
    assert_eq!(albums.len(), 5);
    let by_title = |t: &str| albums.iter().find(|a| a.title == t).unwrap();
    let (one, two) = (by_title("Vol I (CD1)"), by_title("Vol I (CD2)"));
    let release = two.release.clone().unwrap();
    assert_eq!(
        (release.first, release.number, release.title.as_str()),
        (one.id, 2, "Vol I")
    );
    assert_eq!(
        by_title("Vol II (CD1)").release.as_ref().unwrap().title,
        "Vol II"
    );
    assert_ne!(
        by_title("Vol II (CD2)").release.as_ref().unwrap().first,
        one.id
    );
    assert!(by_title("Single").release.is_none());
    assert_eq!(s.release_discs(two.id).unwrap(), [one.id, two.id]);
    assert_eq!(s.release_discs(by_title("Single").id).unwrap().len(), 1);
    assert_eq!(s.membership(one.id).unwrap().unwrap().number, 1);

    // Play Release lists CD 1 then CD 2 in authored order, and only them.
    let keys = s.disc_keys(Scope::Release(one.id)).unwrap();
    let titles: Vec<_> = s
        .rows(Scope::Release(one.id), &keys)
        .unwrap()
        .into_iter()
        .map(|r| r.track.title.clone())
        .collect();
    assert_eq!(
        titles,
        [
            "Vol I (CD1) one",
            "Vol I (CD1) two",
            "Vol I (CD2) one",
            "Vol I (CD2) two"
        ]
    );
    // A release page groups its discs; a search keeps the matching disc.
    let query = Query {
        scope: Scope::Release(one.id),
        search: "title:two".into(),
        order: None,
    };
    let (listing, sections) = s.table_listing(&query, true, None).unwrap();
    assert_eq!((listing.keys.len(), sections.len()), (2, 2));
    let query = Query {
        search: "title:cd2".into(),
        ..query
    };
    let (listing, sections) = s.table_listing(&query, true, None).unwrap();
    assert_eq!((listing.keys.len(), sections.len()), (2, 1));
    assert_eq!(sections[0].id, two.id);
    // The filter narrows the table to CD 2. Header metadata and explicit
    // release/CD commands still describe the entire authored program.
    // Equal-sized images in separate files count twice, even through a filter.
    let bytes = fs::metadata(root.join("Vol I/CD1/disc.flac"))
        .unwrap()
        .len();
    assert_eq!(listing.page_source_bytes, Some(2 * bytes));
    let full = listing.page_albums.as_ref().unwrap();
    assert_eq!(
        full.iter().map(|a| (a.id, a.count)).collect::<Vec<_>>(),
        [(one.id, 2), (two.id, 2)]
    );
    use crate::catalog::PlaylistSource;
    let ids = keys
        .iter()
        .copied()
        .map(TrackId::from_key)
        .collect::<Vec<_>>();
    assert_eq!(
        PlaylistSource::Release(one.id).resolve(&mut s).unwrap(),
        ids
    );
    assert_eq!(
        PlaylistSource::Album(two.id).resolve(&mut s).unwrap(),
        ids[2..]
    );
    let repeated = [ids[2], ids[0], ids[2]];
    let source = s.create_playlist("Source", &repeated).unwrap();
    assert!(!PlaylistSource::Playlist(source).can_append_to(source));
    assert_eq!(
        PlaylistSource::Playlist(source).resolve(&mut s).unwrap(),
        repeated
    );
    forget_duration(&s, TrackId::from_key(keys[2]));
    let (partial, _) = s
        .table_listing(
            &Query {
                scope: Scope::Playlist(source),
                search: String::new(),
                order: Some((Order::Title, true)),
            },
            false,
            None,
        )
        .unwrap();
    assert_eq!(partial.duration, None);
    assert_eq!(
        s.playlists()
            .unwrap()
            .iter()
            .find(|p| p.id == source)
            .unwrap()
            .duration,
        None
    );
    let flat = Query {
        scope: Scope::Library(Some(r)),
        order: Some((Order::Title, true)),
        ..query
    };
    let child = Scope::Release(one.id);
    let (listing, _) = s.table_listing(&flat, false, Some(child)).unwrap();
    let disc_keys = s
        .keys(&Query {
            scope: Scope::Album(two.id),
            ..flat
        })
        .unwrap();
    assert_eq!(listing.child_row, Some((child, disc_keys[0])));

    // Grouping is derived on every read: personal marks keep their tracks.
    let liked = keys[2];
    s.set_liked(&[TrackId::from_key(liked)], true).unwrap();
    index(&mut s, r);
    assert_eq!(s.disc_keys(Scope::Release(one.id)).unwrap()[2], liked);
    assert_eq!(all(&s, Scope::Liked)[0].id.get(), liked);
}

#[test]
#[ignore = "six-figure catalog playback qualification"]
fn six_figure_listening_snapshot() {
    use crate::catalog::ListeningList;
    let dir = tempfile::tempdir().unwrap();
    let store = Handle::spawn(dir.path().join(library_core::schema::FILE_NAME));
    let path = dir.path().to_owned();
    let keys = block_on(store.call(move |s| {
        six_figure_catalog(s, &path)?;
        s.keys(&Query {
            scope: Scope::Library(None),
            search: String::new(),
            order: Some((Order::Title, true)),
        })
    }))
    .unwrap();
    assert_eq!(keys.len(), 100001);
    let chosen = keys[60000];
    let start = std::time::Instant::now();
    let (tracks, i, skipped) = block_on(
        ListeningList::Displayed(Scope::Library(None), keys.into()).resolve(
            store,
            Some(chosen),
            Ticket::default(),
            0,
            Default::default(),
        ),
    )
    .unwrap();
    assert_eq!((tracks.tracks.len(), i, skipped), (100001, 60000, 0));
    assert_eq!(tracks.tracks[i].library_id, Some(TrackId::from_key(chosen)));
    eprintln!(
        "100,001 sorted recordings resolved in {:?}",
        start.elapsed()
    );
}
