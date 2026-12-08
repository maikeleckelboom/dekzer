//! Artwork identities restored with the library's playlists and collections.

use gpui_kit::block_on;
use library_core::store::{Handle, Store, session};
use std::fs;

#[test]
fn startup_reclamation_rechecks_restored_subjects_after_peer_exit() -> anyhow::Result<()> {
    use crate::artwork::identity::prepare;
    use library_core::identities::{
        Choices,
        store::{self as identity, Ledger},
    };
    use library_core::store::Direction::Undo;
    use library_core::store::Subject;
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let database = path.join("library.sqlite3");
    let mut a = Store::open(&database)?;
    let lease = session::Session::open(&database)?;
    let playlist = a.create_playlist("Restored", &[])?;
    let orphan = a.create_playlist("Discarded", &[])?;
    let (root, _) = a.register_folder(&path.join("music"))?;
    let subjects = [Subject::Playlist(playlist), Subject::Collection(root.id)];
    let ledger = || Ledger::open(&path.join("identities.sqlite3"), path.join("Artwork"));
    let source = path.join("chosen.png");
    image::RgbImage::new(8, 8).save(&source)?;
    let picture = prepare(&source).unwrap();
    let mut authored = ledger()?;
    let file = authored.adopt(subjects[0], &picture)?;
    authored.adopt(subjects[1], &picture)?;
    authored.adopt(Subject::Playlist(orphan), &picture)?;
    let bytes = fs::read(path.join("Artwork").join(&file))?;
    let (_, deleted) = a.capture_playlist(Some(playlist), |s| {
        s.delete_playlist(playlist)?;
        Ok((playlist, ()))
    })?;
    a.unregister_folder(root.id, None)?;
    a.delete_playlist(orphan)?;
    let b = Handle::spawn(database);
    assert!(block_on(
        b.call(|s| Ok(s.list_subjects()?.playlists.is_empty()))
    )?);
    let load = |b: &Handle| -> anyhow::Result<_> {
        let handle = identity::Handle::spawn(b, "B".into(), Choices::default());
        let (tx, rx) = std::sync::mpsc::channel();
        handle.submit(move |l| {
            let _ = tx.send(l.and_then(|l| l.load("B", &Choices::default())));
        });
        Ok((handle, rx.recv()??))
    };
    block_on(b.when_alone(|_| -> anyhow::Result<()> {
        panic!("a live peer can still restore the subject")
    }))?;
    a.replay(&deleted.unwrap(), Undo, |_| Ok(()))?;
    a.restore_registration(&root)?;
    drop((a, lease));
    // B's old listing still says absent. The next startup maintenance on
    // this writer must observe both restorations before pruning the orphan.
    let (writer, after) = load(&b)?;
    for subject in subjects {
        assert_eq!(
            after.get(subject).and_then(|i| i.image()),
            Some(file.as_str())
        );
    }
    assert!(after.get(Subject::Playlist(orphan)).is_none());
    assert_eq!(fs::read(path.join("Artwork").join(file))?, bytes);
    block_on(b.call(move |s| s.delete_playlist(playlist)))?;
    let (tx, rx) = std::sync::mpsc::channel();
    writer.submit(move |ledger| {
        let _ = tx.send(ledger.and_then(|l| l.set(Subject::Playlist(playlist), None)));
    });
    assert!(
        rx.recv()?.is_err(),
        "a stale editor cannot reset a deleted subject's retained image"
    );
    assert_eq!(
        ledger()?
            .load("check", &Choices::default())?
            .get(subjects[0]),
        after.get(subjects[0])
    );
    Ok(())
}
