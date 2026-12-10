use super::{Fault, Ledger, Prepared, copy_playlist_identity, image_path};
use crate::{
    identities::{Choices, Symbol, VisualIdentity},
    store::Subject,
};
use std::path::{Path, PathBuf};

/// A picture file with distinct content. The store never decodes images, so
/// any bytes stand in for an encoded one.
fn picture(dir: &Path, name: &str, w: u32, h: u32, shade: u8) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("{w}x{h} picture, shade {shade}").repeat(4)).unwrap();
    path
}
/// The chosen file as the interface prepares it, without bounding it.
fn prepare(path: &Path) -> Option<Prepared> {
    std::fs::read(path).ok().map(Prepared::from_png)
}
fn open(dir: &Path) -> Ledger {
    Ledger::open(&crate::schema::database(dir), dir.join("Artwork")).unwrap()
}
fn files(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir.join("Artwork")) else {
        return vec![];
    };
    let mut names: Vec<_> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}
fn choices(ledger: &mut Ledger) -> Choices {
    ledger.load().unwrap()
}
fn image(file: &str) -> VisualIdentity {
    VisualIdentity::Image { file: file.into() }
}
const STAR: VisualIdentity = VisualIdentity::Symbol {
    symbol: Symbol::Star,
    tint: None,
};

#[test]
fn stored_images_are_named_by_content_and_never_outside_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let source = picture(dir.path(), "photo.png", 1600, 900, 10);
    let first = prepare(&source).unwrap();
    assert_eq!(first.digest, prepare(&source).unwrap().digest);
    assert_eq!(first.digest.len(), 32);
    let mut ledger = open(dir.path());
    let name = ledger.adopt(Subject::Playlist(1), &first).unwrap();
    assert!(name.starts_with(&first.digest));
    let file = dir.path().join("Artwork").join(&name);
    assert_eq!(std::fs::read(&file).unwrap(), first.png);
    let store = dir.path().join("Artwork");
    assert_eq!(image_path(&store, &name), Some(file));
    for bad in [
        "..\\..\\evil.png",
        "0123456789ABCDEF.png",
        "0123456789abcdef-.png",
        "0123456789abcdef-1-2.png",
    ] {
        assert!(image_path(&store, bad).is_none(), "{bad}");
    }
    assert!(image_path(&store, "0123456789abcdef.png").is_some());
}

#[test]
fn a_shared_image_is_kept_until_its_last_reference_goes() {
    let dir = tempfile::tempdir().unwrap();
    let picture = prepare(&picture(dir.path(), "a.png", 64, 64, 200)).unwrap();
    let mut ledger = open(dir.path());
    let name = ledger.adopt(Subject::Playlist(1), &picture).unwrap();
    // A duplicated playlist shares the picture; choosing it again reuses it.
    assert_eq!(
        copy_playlist_identity(&ledger.db, 1, 2).unwrap(),
        image(&name)
    );
    assert_eq!(
        ledger.adopt(Subject::Collection(3), &picture).unwrap(),
        name
    );
    assert_eq!(files(dir.path()), std::slice::from_ref(&name));
    ledger.set(Subject::Playlist(1), None).unwrap();
    ledger.set(Subject::Collection(3), Some(&STAR)).unwrap();
    assert_eq!(
        files(dir.path()),
        std::slice::from_ref(&name),
        "still used by 2"
    );
    ledger.prune(&[Subject::Playlist(2)]).unwrap();
    assert!(files(dir.path()).is_empty(), "reclaimed with its last use");
    let restored = choices(&mut ledger);
    assert!(restored.playlists.is_empty());
    assert_eq!(restored.collections.len(), 1);
}

/// The catalog duplicates a playlist while the ledger holds its own
/// connection to the same file: the copy's identity is written by the
/// catalog's transaction, never by a second writer it would wait on.
#[test]
fn a_duplicated_playlist_takes_its_identity_in_the_catalog_write() {
    let dir = tempfile::tempdir().unwrap();
    let picture = prepare(&picture(dir.path(), "a.png", 64, 64, 90)).unwrap();
    let mut catalog = crate::store::Store::open(&crate::schema::database(dir.path())).unwrap();
    let source = catalog.create_playlist("Evening", &[]).unwrap();
    let plain = catalog.create_playlist("Morning", &[]).unwrap();
    let mut ledger = open(dir.path());
    let name = ledger.adopt(Subject::Playlist(source), &picture).unwrap();
    let duplicate = |catalog: &mut crate::store::Store, id| {
        let (copied, _) = catalog
            .capture_playlist(None, |s| {
                let copied = s.duplicate_playlist(id)?;
                Ok((copied.0, copied))
            })
            .unwrap();
        copied
    };
    let (copy, identity) = duplicate(&mut catalog, source);
    assert_eq!(identity, image(&name));
    let (plain_copy, identity) = duplicate(&mut catalog, plain);
    assert_eq!(
        identity,
        crate::identities::default_identity(Subject::Playlist(plain_copy))
    );
    let restored = choices(&mut ledger);
    assert_eq!(restored.get(Subject::Playlist(copy)), Some(&image(&name)));
    assert_eq!(restored.get(Subject::Playlist(plain_copy)), None);
    // The original's choice changes alone; the copy keeps the shared image.
    ledger.set(Subject::Playlist(source), Some(&STAR)).unwrap();
    assert_eq!(files(dir.path()), std::slice::from_ref(&name));
}

/// Duplicates `source` the way the catalog does: the copy waits for the
/// identity edits sent before it, and holds back the ones sent after it.
fn duplicate_in_order(
    catalog: &crate::store::Handle,
    ledger: &super::Handle,
    source: crate::store::PlaylistId,
) -> impl Future<Output = anyhow::Result<(crate::store::PlaylistId, VisualIdentity)>> + use<> {
    let fence = ledger.fence();
    catalog.call(move |s| {
        fence.wait();
        let (copied, _) = s.capture_playlist(None, |s| {
            let copied = s.duplicate_playlist(source)?;
            Ok((copied.0, copied))
        })?;
        Ok(copied)
    })
}

/// A gate a worker job waits at, standing in for an image still being
/// prepared or a catalog busy with earlier work.
fn gate() -> (async_channel::Sender<()>, async_channel::Receiver<()>) {
    async_channel::bounded(1)
}

#[test]
fn a_copy_takes_the_identity_chosen_before_duplicating() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = crate::store::Handle::spawn(crate::schema::database(dir.path()));
    let source =
        futures_lite::future::block_on(catalog.call(|s| s.create_playlist("Mix", &[]))).unwrap();
    let ledger = super::Handle::spawn(&catalog);
    // The choice is accepted first but has not reached SQL yet.
    let (open, preparing) = gate();
    ledger.submit(move |l| {
        let _ = preparing.recv_blocking();
        l.unwrap()
            .set(Subject::Playlist(source), Some(&STAR))
            .unwrap();
    });
    let copied = duplicate_in_order(&catalog, &ledger, source);
    open.send_blocking(()).unwrap();
    let (copy, identity) = futures_lite::future::block_on(copied).unwrap();
    assert_eq!(identity, STAR);
    futures_lite::future::block_on(ledger.drain()).unwrap();
    let restored = choices(&mut open_ledger(dir.path()));
    assert_eq!(restored.get(Subject::Playlist(copy)), Some(&STAR));
}

#[test]
fn a_choice_made_after_duplicating_leaves_the_copy_alone() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = crate::store::Handle::spawn(crate::schema::database(dir.path()));
    let source =
        futures_lite::future::block_on(catalog.call(|s| s.create_playlist("Mix", &[]))).unwrap();
    let ledger = super::Handle::spawn(&catalog);
    futures_lite::future::block_on(ledger.drain()).unwrap();
    // The catalog is busy with earlier work when the listener duplicates,
    // then chooses a new identity for the original.
    let (open, busy) = gate();
    let earlier = catalog.call(move |_| Ok(busy.recv_blocking()?));
    let copied = duplicate_in_order(&catalog, &ledger, source);
    let (chose, chosen) = gate();
    ledger.submit(move |l| {
        l.unwrap()
            .set(Subject::Playlist(source), Some(&STAR))
            .unwrap();
        chose.send_blocking(()).unwrap();
    });
    open.send_blocking(()).unwrap();
    futures_lite::future::block_on(earlier).unwrap();
    let (copy, identity) = futures_lite::future::block_on(copied).unwrap();
    assert_eq!(
        identity,
        crate::identities::default_identity(Subject::Playlist(copy))
    );
    chosen.recv_blocking().unwrap();
    let restored = choices(&mut open_ledger(dir.path()));
    assert_eq!(restored.get(Subject::Playlist(source)), Some(&STAR));
    assert_eq!(restored.get(Subject::Playlist(copy)), None);
}

fn open_ledger(dir: &Path) -> Ledger {
    Ledger::open(&crate::schema::database(dir), crate::schema::artwork(dir)).unwrap()
}

#[test]
fn replacing_an_image_keeps_the_new_one_and_reclaims_the_old() {
    let dir = tempfile::tempdir().unwrap();
    let a = prepare(&picture(dir.path(), "a.png", 64, 64, 10)).unwrap();
    let b = prepare(&picture(dir.path(), "b.png", 64, 64, 250)).unwrap();
    let mut ledger = open(dir.path());
    ledger.adopt(Subject::Playlist(1), &a).unwrap();
    let b_name = ledger.adopt(Subject::Playlist(1), &b).unwrap();
    assert_eq!(files(dir.path()), std::slice::from_ref(&b_name));
    // Choosing the same picture again changes nothing.
    assert_eq!(ledger.adopt(Subject::Playlist(1), &b).unwrap(), b_name);
    assert_eq!(files(dir.path()), std::slice::from_ref(&b_name));
    assert_eq!(
        choices(&mut open(dir.path())).get(Subject::Playlist(1)),
        Some(&image(&b_name))
    );
}

#[test]
fn a_replacement_or_reset_that_never_commits_keeps_the_image_it_would_release() {
    let dir = tempfile::tempdir().unwrap();
    let a = prepare(&picture(dir.path(), "a.png", 64, 64, 10)).unwrap();
    let b = prepare(&picture(dir.path(), "b.png", 64, 64, 250)).unwrap();
    let mut ledger = open(dir.path());
    let a_name = ledger.adopt(Subject::Playlist(1), &a).unwrap();
    ledger.faults.at = Some(Fault::BeforeCommit);
    // Each fails before its commit, as a crash or a failed commit would.
    assert!(ledger.adopt(Subject::Playlist(1), &b).is_err());
    assert!(ledger.set(Subject::Playlist(1), None).is_err());
    assert!(ledger.set(Subject::Playlist(1), Some(&STAR)).is_err());
    assert!(ledger.prune(&[Subject::Playlist(1)]).is_err());
    drop(ledger);
    let mut ledger = open(dir.path());
    let restored = choices(&mut ledger);
    assert_eq!(restored.get(Subject::Playlist(1)), Some(&image(&a_name)));
    let path = image_path(&dir.path().join("Artwork"), &a_name).unwrap();
    assert!(
        path.is_file(),
        "the referenced image survived every rollback"
    );
    // The replacement's file, written before its commit failed, is not
    // registered and is left alone rather than deleted.
    assert_eq!(files(dir.path()).len(), 2);
    assert!(files(dir.path()).contains(&a_name));
}

#[test]
fn an_interrupted_reclamation_finishes_when_the_store_next_opens() {
    let dir = tempfile::tempdir().unwrap();
    let a = prepare(&picture(dir.path(), "a.png", 64, 64, 10)).unwrap();
    for fault in [Fault::AfterMark, Fault::Remove] {
        let mut ledger = open(dir.path());
        ledger.adopt(Subject::Playlist(1), &a).unwrap();
        ledger.faults.at = Some(fault);
        // The reset itself committed; deleting the file was interrupted.
        ledger.set(Subject::Playlist(1), None).unwrap();
        assert_eq!(files(dir.path()).len(), 1, "{fault:?}");
        drop(ledger);
        let mut ledger = open(dir.path());
        assert!(choices(&mut ledger).is_empty());
        assert!(files(dir.path()).is_empty(), "{fault:?}");
    }
}

#[test]
fn sqlite_commit_failure_preserves_the_published_reference_and_file() {
    let dir = tempfile::tempdir().unwrap();
    let subject = Subject::Playlist(3);
    let mut ledger = open(dir.path());
    let a = prepare(&picture(dir.path(), "a.png", 16, 16, 1)).unwrap();
    let b = prepare(&picture(dir.path(), "b.png", 16, 16, 2)).unwrap();
    let name = ledger.adopt(subject, &a).unwrap();
    let original = dir.path().join("Artwork").join(&name);
    ledger
        .db
        .execute_batch(
            "PRAGMA foreign_keys = ON;
         CREATE TABLE parent(id INTEGER PRIMARY KEY);
         CREATE TABLE child(id REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TRIGGER reject_commit AFTER UPDATE ON identities
         BEGIN INSERT INTO child VALUES(1); END;",
        )
        .unwrap();
    assert!(ledger.adopt(subject, &b).is_err());
    assert!(ledger.set(subject, None).is_err());
    drop(ledger);
    assert_eq!(
        choices(&mut open(dir.path())).get(subject),
        Some(&image(&name))
    );
    assert_eq!(std::fs::read(&original).unwrap(), a.png);
}

#[test]
fn delayed_reclaimer_cannot_unlink_a_republished_filename() {
    let dir = tempfile::tempdir().unwrap();
    let picture = prepare(&picture(dir.path(), "a.png", 64, 64, 99)).unwrap();
    let subject = Subject::Playlist(1);
    let mut delayed = open(dir.path());
    let old = delayed.adopt(subject, &picture).unwrap();
    let mut other = open(dir.path());
    let (listed, snapshot) = std::sync::mpsc::channel();
    let (resume, paused) = std::sync::mpsc::channel();
    delayed.faults.after_listing = Some(Box::new(move || {
        listed.send(()).unwrap();
        paused
            .recv_timeout(std::time::Duration::from_secs(15))
            .unwrap();
    }));
    std::thread::scope(|scope| {
        scope.spawn(move || delayed.set(subject, None).unwrap());
        snapshot.recv().unwrap();
        assert!(choices(&mut other).is_empty());
        assert!(files(dir.path()).is_empty());
        let new = other.adopt(subject, &picture).unwrap();
        assert_eq!(new, old, "exercise actual SQLite row and filename reuse");
        resume.send(()).unwrap();
    });
    assert_eq!(files(dir.path()), std::slice::from_ref(&old));
    assert_eq!(choices(&mut other).get(subject), Some(&image(&old)));
    assert_eq!(std::fs::read(other.dir.join(old)).unwrap(), picture.png);
}

#[test]
fn an_image_being_reclaimed_is_never_adopted_again_by_any_session() {
    let dir = tempfile::tempdir().unwrap();
    let a = prepare(&picture(dir.path(), "a.png", 64, 64, 99)).unwrap();
    let mut primary = open(dir.path());
    let old = primary.adopt(Subject::Playlist(1), &a).unwrap();
    primary.faults.at = Some(Fault::AfterMark);
    primary.set(Subject::Playlist(1), None).unwrap();
    assert_eq!(files(dir.path()), std::slice::from_ref(&old));
    // While the primary session has marked the image and not yet deleted
    // it, a recovery session chooses the same picture: it gets a file of
    // its own.
    let mut recovery = open(dir.path());
    let new = recovery.adopt(Subject::Playlist(2), &a).unwrap();
    assert_ne!(new, old);
    primary.faults.at = None;
    choices(&mut primary);
    assert_eq!(files(dir.path()), std::slice::from_ref(&new));
    assert_eq!(
        choices(&mut recovery).get(Subject::Playlist(2)),
        Some(&image(&new))
    );
}

#[test]
fn two_sessions_share_one_store_and_neither_deletes_the_others_image() {
    let dir = tempfile::tempdir().unwrap();
    let picture = prepare(&picture(dir.path(), "a.png", 64, 64, 99)).unwrap();
    let mut primary = open(dir.path());
    let mut recovery = open(dir.path());
    let name = primary.adopt(Subject::Playlist(1), &picture).unwrap();
    assert_eq!(
        recovery.adopt(Subject::Playlist(2), &picture).unwrap(),
        name
    );
    primary.set(Subject::Playlist(1), None).unwrap();
    assert_eq!(files(dir.path()), std::slice::from_ref(&name));
    assert_eq!(choices(&mut primary), choices(&mut recovery));
    recovery.set(Subject::Playlist(2), None).unwrap();
    assert!(files(dir.path()).is_empty());
}

#[test]
fn a_stored_file_is_reused_only_while_it_holds_the_expected_picture() {
    let dir = tempfile::tempdir().unwrap();
    let picture = prepare(&picture(dir.path(), "a.png", 64, 64, 99)).unwrap();
    let mut ledger = open(dir.path());
    let name = ledger.adopt(Subject::Playlist(1), &picture).unwrap();
    let path = image_path(&dir.path().join("Artwork"), &name).unwrap();
    std::fs::write(&path, b"damaged").unwrap();
    let again = ledger.adopt(Subject::Playlist(2), &picture).unwrap();
    assert_ne!(again, name);
    let file = dir.path().join("Artwork").join(&again);
    assert_eq!(std::fs::read(&file).unwrap(), picture.png);
    // The damaged file still belongs to playlist 1 and is kept.
    assert_eq!(std::fs::read(&path).unwrap(), b"damaged");
    std::fs::remove_file(&file).unwrap();
    let fresh = ledger.adopt(Subject::Playlist(3), &picture).unwrap();
    assert_ne!(again, fresh);
    assert_eq!(
        std::fs::read(dir.path().join("Artwork").join(&fresh)).unwrap(),
        picture.png
    );
}

#[test]
fn startup_pruning_removes_only_identities_of_subjects_the_library_lacks() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = open(dir.path());
    for id in [1, 2, 9] {
        ledger.set(Subject::Playlist(id), Some(&STAR)).unwrap();
    }
    ledger.set(Subject::Collection(5), Some(&STAR)).unwrap();
    ledger.set(Subject::Collection(6), Some(&STAR)).unwrap();
    // Playlist 2 and collection 6 were deleted while no session was running.
    ledger
        .db
        .execute_batch(
            "INSERT INTO playlists(id, name, created_at, modified_at) VALUES(1, 'A', 0, 0), (9, 'B', 0, 0);
             INSERT INTO roots(id, path, path_key, name, added_at) VALUES(5, 'D:/M', 'd:/m', 'M', 0);",
        )
        .unwrap();
    ledger.prune_unlisted().unwrap();
    let restored = choices(&mut ledger);
    let kept: Vec<_> = [1, 2, 9]
        .map(|id| restored.get(Subject::Playlist(id)).is_some())
        .into();
    assert_eq!(kept, [true, false, true]);
    assert!(restored.get(Subject::Collection(5)).is_some());
    assert!(restored.get(Subject::Collection(6)).is_none());
}

#[test]
fn other_schemas_are_refused_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    for version in [1, 7] {
        let other = dir.path().join(format!("other-{version}.sqlite3"));
        let db = rusqlite::Connection::open(&other).unwrap();
        db.execute_batch("CREATE TABLE identities(x)").unwrap();
        db.pragma_update(None, "user_version", version).unwrap();
        drop(db);
        let before = std::fs::read(&other).unwrap();
        assert!(Ledger::open(&other, dir.path().join("Artwork")).is_err());
        assert_eq!(std::fs::read(&other).unwrap(), before);
    }
}

#[test]
fn past_image_choices_survive_peer_maintenance_and_release_after_eviction() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = crate::schema::database(dir.path());
    let file = picture(dir.path(), "cover.png", 9, 9, 40);
    let mut ledger = open(dir.path());
    ledger.session = Some(crate::store::session::Session::open(
        &path,
        crate::store::session::IDENTITIES,
    )?);
    let subject = Subject::Playlist(3);
    let change = ledger.import(subject, &prepare(&file).unwrap(), true)?;
    let name = change.after.image().unwrap().to_owned();
    let next = ledger.choose(subject, STAR, Some(&change.after), true)?;
    let mut peer = open(dir.path());
    peer.session = Some(crate::store::session::Session::open(
        &path,
        crate::store::session::IDENTITIES,
    )?);
    choices(&mut peer);
    assert_eq!(files(dir.path()), std::slice::from_ref(&name));
    ledger.choose(subject, next.before.clone(), Some(&next.after), false)?;
    assert_eq!(choices(&mut peer).get(subject), Some(&image(&name)));
    ledger.choose(subject, next.after.clone(), Some(&next.before), false)?;
    drop(peer);
    ledger.release(&change);
    ledger.release(&next);
    assert!(files(dir.path()).is_empty());
    Ok(())
}

#[test]
fn startup_keeps_a_peer_image_pin_until_its_writer_exits() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = crate::schema::database(dir.path());
    let artwork = dir.path().join("Artwork");
    let mut first = Ledger::open_session(&path, artwork.clone())?;
    let subject = Subject::Playlist(1);
    let source = picture(dir.path(), "chosen.png", 16, 16, 40);
    let change = first.import(subject, &prepare(&source).unwrap(), true)?;
    let file = artwork.join(change.after.image().unwrap());
    first.choose(subject, STAR, None, true)?;
    let mut peer = Ledger::open_session(&path, artwork)?;
    peer.load()?;
    assert!(file.is_file());
    drop(first); // Interrupted exit drops process-local pins and the OS lease.
    peer.load()?;
    assert!(!file.exists());
    Ok(())
}
