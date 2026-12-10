use super::*;

#[test]
fn explicit_artist_groups_round_trip_without_changing_a_credit() -> Result<()> {
    use crate::{
        store::{
            artist_credits::CreditedArtist,
            edits::{Direction, Domain},
        },
        testing::store::{all, collection, index, titled},
    };
    let dir = tempfile::tempdir()?;
    collection(dir.path());
    let mut store = Store::memory();
    let root = store.add_root(dir.path())?;
    index(&mut store, root);
    let tracks = all(&store, Scope::Library(None));
    let one = titled(&tracks, "One").id;
    let two = titled(&tracks, "Two").id;
    let artist = store.artists("artist")?[0].id;
    let canonical = store.create_artist("DJ Noël", &["Wintersound".into()])?;
    let credit = store.performer_credit(one)?.unwrap();
    let (_, group) = store.capture(Domain::ArtistOrganization, |s| {
        s.set_artist_link(artist, None, Some(canonical))
    })?;
    let delta = group.unwrap();
    let check = |s: &Store| -> Result<()> {
        let row = all(s, Scope::Artist(canonical))
            .into_iter()
            .find(|r| r.id == one)
            .unwrap();
        assert_eq!(row.track.artist, "Artist");
        assert_eq!(row.performer_artist, Some(canonical));
        assert_eq!(s.performer_credit(one)?, Some(credit));
        assert_eq!(
            s.search_library("Artist", 5, 0)?.hits[0].target,
            Target::Artist(canonical)
        );
        assert!(s.search_track_keys("Wintersound Two")?.contains(&two));
        assert_eq!(
            s.search_library(&"DJ Noël".replace('ë', "e\u{308}"), 5, 0)?
                .hits[0]
                .target,
            Target::Artist(canonical)
        );
        Ok(())
    };
    check(&store)?;
    index(&mut store, root);
    check(&store)?;
    store.replay(&delta, Direction::Undo, |_| Ok(()))?;
    assert_eq!(
        store.search_library("Artist", 5, 0)?.hits[0].target,
        Target::Artist(artist)
    );
    assert!(all(&store, Scope::Artist(canonical)).is_empty());
    store.replay(&delta, Direction::Redo, |_| Ok(()))?;
    check(&store)?;
    let homonym = store.create_artist("DJ Noël", &[])?;
    let (_, edit) = store.capture(Domain::ArtistOrganization, |s| {
        s.assign_performer_credit(
            two,
            credit,
            &[CreditedArtist {
                artist: homonym,
                name: "Artist".into(),
                join_phrase: String::new(),
            }],
        )
    })?;
    let edit = edit.unwrap();
    assert_eq!(store.artists("DJ Noël")?.len(), 2);
    assert_eq!(all(&store, Scope::Artist(homonym))[0].id, two);
    store.replay(&edit, Direction::Undo, |_| Ok(()))?;
    assert_eq!(store.performer_credit(two)?, Some(credit));
    assert!(all(&store, Scope::Artist(homonym)).is_empty());
    store.replay(&edit, Direction::Redo, |_| Ok(()))?;
    index(&mut store, root);
    assert_eq!(
        all(&store, Scope::Artist(homonym))[0].track.artist,
        "Artist"
    );
    Ok(())
}

#[test]
fn imperfect_names_and_negative_controls_keep_stable_pages() -> Result<()> {
    use crate::testing::store::{all, collection, index, titled};
    let dir = tempfile::tempdir()?;
    collection(dir.path());
    let mut store = Store::memory();
    let root = store.add_root(dir.path())?;
    index(&mut store, root);
    let track = titled(&all(&store, Scope::Library(None)), "Two").id;
    store.rename_root(root, "Listening Room")?;
    for name in [
        "D-Passion",
        "Prømo",
        "Predator",
        "Predators",
        "Predation",
        "Promo & Co",
        "Dune Patrol",
        "Under Eastern Skies",
        "East Under",
    ] {
        store.create_playlist(name, &[track])?;
    }
    let judgments: Vec<(&str, &str, &str)> = serde_json::from_str(include_str!("cases.json"))?;
    for (query, group, title) in judgments {
        let matches = store.search_library(query, 4, 0)?;
        let first = matches
            .hits
            .first()
            .map(|h| (h.target.group(), h.title.as_str()));
        assert_eq!(
            first,
            (!group.is_empty()).then_some((group, title)),
            "{query}"
        );
    }
    let batch = store.search_library("pred", 12, 0)?;
    let mut pages = Vec::new();
    for offset in 0..batch.hits.len() {
        pages.push(
            store.search_library("pred", 1, offset)?.hits[0]
                .target
                .clone(),
        );
    }
    assert_eq!(
        pages,
        batch.hits.into_iter().map(|h| h.target).collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn shared_collaboration_correction_is_atomic_and_undoable() -> Result<()> {
    use crate::{
        store::edits::{Direction, Domain},
        testing::store::{ALBUM_A, all, collection, index, titled},
    };
    let dir = tempfile::tempdir()?;
    collection(dir.path());
    let filename = dir.path().join("Album A/a.cue");
    std::fs::write(&filename, ALBUM_A.replace("Artist", "Mistral & Cirrus"))?;
    let mut store = Store::memory();
    let root = store.add_root(dir.path())?;
    index(&mut store, root);
    let tracks = all(&store, Scope::Library(None));
    let one = titled(&tracks, "One").id;
    let two = titled(&tracks, "Two").id;
    let source = store.performer_credit(one)?.unwrap();
    let before = store.credit_members(source)?;
    assert_eq!(before.len(), 1);
    let (authored, delta) = store.capture(Domain::ArtistOrganization, |s| {
        let parts = s.split_credit_member(&before[0], " & ")?;
        s.assign_performer_credits(&[one, two], source, &parts)
    })?;
    let delta = delta.unwrap();
    let check = |s: &Store| -> Result<()> {
        assert_eq!(s.performer_credit(two)?, Some(authored));
        let parts = s.credit_members(authored)?;
        assert_eq!(
            (&parts[0].name, &parts[0].join_phrase, &parts[1].name),
            (&"Mistral".into(), &" & ".into(), &"Cirrus".into())
        );
        assert!(
            all(s, Scope::Artist(parts[1].artist))
                .iter()
                .all(|r| r.track.artist == "Mistral & Cirrus")
        );
        assert!(
            s.search_page("cirrus album a", 5, 0, Some(Kind::Release), true)?
                .hits
                .iter()
                .any(|h| h.title == "Album A")
        );
        assert!(s.search_track_keys("cirrus two")?.contains(&two));
        Ok(())
    };
    check(&store)?;
    store.replay(&delta, Direction::Undo, |_| Ok(()))?;
    assert_eq!(store.performer_credit(two)?, Some(source));
    assert_eq!(store.credit_members(source)?, before);
    store.replay(&delta, Direction::Redo, |_| Ok(()))?;
    check(&store)?;
    let failed = store.capture(Domain::ArtistOrganization, |s| {
        s.assign_performer_credits(&[one, one], authored, &before)
    });
    assert!(failed.is_err());
    check(&store)?;
    Ok(())
}
