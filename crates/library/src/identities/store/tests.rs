use super::{Fault, Ledger, STORED_EDGE, image_path, prepare};
use crate::{
    identities::{Choices, Identity, Symbol, Tint, default_identity},
    store::Subject,
};
use std::path::{Path, PathBuf};

fn picture(dir: &Path, name: &str, w: u32, h: u32, shade: u8) -> PathBuf {
    let path = dir.join(name);
    image::RgbImage::from_pixel(w, h, image::Rgb([shade, 40, 90]))
        .save(&path)
        .unwrap();
    path
}
fn open(dir: &Path) -> Ledger {
    Ledger::open(&dir.join("identities.sqlite3"), dir.join("Artwork")).unwrap()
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
    ledger.load("test", &Choices::default()).unwrap()
}
fn image(file: &str) -> Identity {
    Identity::Image { file: file.into() }
}
const STAR: Identity = Identity::Symbol {
    symbol: Symbol::Star,
    tint: None,
};

#[test]
fn prepared_images_are_bounded_named_by_content_and_never_outside_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let source = picture(dir.path(), "photo.png", 1600, 900, 10);
    let original = std::fs::read(&source).unwrap();
    let first = prepare(&source).unwrap();
    assert_eq!(first.digest, prepare(&source).unwrap().digest);
    assert_eq!(first.digest.len(), 32);
    let mut ledger = open(dir.path());
    let name = ledger.adopt(Subject::Playlist(1), &first).unwrap();
    assert!(name.starts_with(&first.digest));
    let file = dir.path().join("Artwork").join(&name);
    let copy = image::open(&file).unwrap();
    assert_eq!((copy.width(), copy.height()), (STORED_EDGE, 288));
    // The original is only read.
    assert_eq!(std::fs::read(&source).unwrap(), original);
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
    assert!(prepare(&dir.path().join("missing.png")).is_none());
    std::fs::write(dir.path().join("text.png"), b"not an image").unwrap();
    assert!(prepare(&dir.path().join("text.png")).is_none());
}

#[test]
fn a_shared_image_is_kept_until_its_last_reference_goes() {
    let dir = tempfile::tempdir().unwrap();
    let picture = prepare(&picture(dir.path(), "a.png", 64, 64, 200)).unwrap();
    let mut ledger = open(dir.path());
    let name = ledger.adopt(Subject::Playlist(1), &picture).unwrap();
    // A duplicated playlist shares the picture; choosing it again reuses it.
    assert_eq!(
        ledger
            .copy(Subject::Playlist(1), Subject::Playlist(2))
            .unwrap(),
        Some(image(&name))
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
    let removed = ledger
        .prune(&[Subject::Playlist(2)], &Default::default(), &[])
        .unwrap();
    assert_eq!(removed, [Subject::Playlist(2)]);
    assert!(files(dir.path()).is_empty(), "reclaimed with its last use");
    let restored = choices(&mut ledger);
    assert!(restored.playlists.is_empty());
    assert_eq!(restored.collections.len(), 1);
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
    assert!(
        ledger
            .copy(Subject::Playlist(2), Subject::Playlist(1))
            .is_err()
    );
    assert!(
        ledger
            .prune(&[Subject::Playlist(1)], &Default::default(), &[])
            .is_err()
    );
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
    let _ = primary.set(Subject::Playlist(1), None);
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
    assert!(image::open(&file).is_ok());
    // The damaged file still belongs to playlist 1 and is kept.
    assert_eq!(std::fs::read(&path).unwrap(), b"damaged");
    std::fs::remove_file(&file).unwrap();
    let fresh = ledger.adopt(Subject::Playlist(3), &picture).unwrap();
    assert_ne!(again, fresh);
    assert!(image::open(dir.path().join("Artwork").join(&fresh)).is_ok());
}

#[test]
fn pruning_spares_subjects_created_after_the_library_was_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = open(dir.path());
    for id in [1, 2, 9] {
        ledger.set(Subject::Playlist(id), Some(&STAR)).unwrap();
    }
    ledger.set(Subject::Collection(5), Some(&STAR)).unwrap();
    // Playlist 2 was deleted while no session was running; 9 was created
    // after the library was read, when the highest id was 8.
    let removed = ledger
        .prune(&[], &[Subject::Playlist(1)].into(), &[(0, 8)])
        .unwrap();
    assert_eq!(removed, [Subject::Playlist(2)]);
    let restored = choices(&mut ledger);
    assert!(restored.get(Subject::Playlist(9)).is_some());
    assert!(restored.get(Subject::Collection(5)).is_some());
}

#[test]
fn earlier_workspace_choices_are_adopted_once_per_file_without_replacing_newer_ones() {
    let dir = tempfile::tempdir().unwrap();
    let blue_flame = Identity::Symbol {
        symbol: Symbol::Flame,
        tint: Some(Tint::Blue),
    };
    let red_folder = Identity::Symbol {
        symbol: Symbol::Folder,
        tint: Some(Tint::Red),
    };
    let mut primary = Choices::default();
    primary.set(Subject::Collection(1), Some(red_folder.clone()));
    primary.set(Subject::Collection(2), Some(blue_flame.clone()));
    let mut ledger = open(dir.path());
    // A failed adoption commits nothing and is retried.
    ledger.faults.at = Some(Fault::BeforeCommit);
    assert!(ledger.load("workspace-v1.json", &primary).is_err());
    ledger.faults.at = None;
    assert_eq!(ledger.load("workspace-v1.json", &primary).unwrap(), primary);
    // A later choice is not undone by adopting the same file again.
    ledger.set(Subject::Collection(2), None).unwrap();
    let restored = ledger.load("workspace-v1.json", &primary).unwrap();
    assert_eq!(restored.get(Subject::Collection(2)), None);
    // A recovery session's file is adopted too, but only where no choice
    // exists, and an image it names that no longer exists falls back.
    let mut recovery = Choices::default();
    recovery.set(Subject::Collection(1), Some(STAR));
    recovery.set(Subject::Collection(2), Some(STAR));
    recovery.set(Subject::Playlist(7), Some(STAR));
    recovery.set(Subject::Playlist(8), Some(image("0123456789abcdef.png")));
    let restored = ledger.load("workspace-session-1.json", &recovery).unwrap();
    assert_eq!(restored.get(Subject::Collection(1)), Some(&red_folder));
    assert_eq!(restored.get(Subject::Collection(2)), None, "explicit reset");
    assert_eq!(restored.get(Subject::Playlist(7)), Some(&STAR));
    assert_eq!(
        restored.get(Subject::Playlist(8)),
        Some(&image("0123456789abcdef.png"))
    );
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
fn adoption_preserves_an_image_named_by_an_unopened_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Artwork");
    std::fs::create_dir(&folder).unwrap();
    let name = "0123456789abcdef.png";
    let original = picture(&folder, name, 12, 12, 44);
    let bytes = std::fs::read(&original).unwrap();
    let mut ledger = open(dir.path());
    let mut earlier = Choices::default();
    earlier.set(Subject::Collection(1), Some(image(name)));
    ledger.load("primary", &earlier).unwrap();
    let subject = Subject::Collection(1);
    let change = ledger
        .choose(subject, default_identity(subject), None, true)
        .unwrap();
    let restore = |ledger: &mut Ledger| {
        ledger.choose(
            subject,
            change.before.clone(),
            Some((&change.after, &change)),
            false,
        )
    };
    std::fs::write(&original, b"replacement").unwrap();
    assert!(restore(&mut ledger).is_err());
    std::fs::write(&original, &bytes).unwrap();
    restore(&mut ledger).unwrap();
    ledger.release(&change);
    ledger.set(Subject::Collection(1), None).unwrap();
    earlier.set(Subject::Collection(2), Some(image(name)));
    let mut reopened = open(dir.path());
    let recovered = reopened.load("recovery", &earlier).unwrap();
    assert_eq!(recovered.get(Subject::Collection(1)), None);
    assert_eq!(recovered.get(Subject::Collection(2)), Some(&image(name)));
    assert_eq!(std::fs::read(original).unwrap(), bytes);
}

#[test]
fn past_image_choices_survive_peer_maintenance_and_release_after_eviction() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("identities.sqlite3");
    let file = picture(dir.path(), "cover.png", 9, 9, 40);
    let mut ledger = open(dir.path());
    ledger.session = Some(crate::store::session::Session::open(&path)?);
    let subject = Subject::Playlist(3);
    let change = ledger.import(subject, &prepare(&file).unwrap(), true)?;
    let name = change.after.image().unwrap().to_owned();
    let next = ledger.choose(subject, STAR, Some((&change.after, &change)), true)?;
    let mut peer = open(dir.path());
    peer.session = Some(crate::store::session::Session::open(&path)?);
    choices(&mut peer);
    assert_eq!(files(dir.path()), std::slice::from_ref(&name));
    ledger.choose(
        subject,
        next.before.clone(),
        Some((&next.after, &next)),
        false,
    )?;
    assert_eq!(choices(&mut peer).get(subject), Some(&image(&name)));
    ledger.choose(
        subject,
        next.after.clone(),
        Some((&next.before, &next)),
        false,
    )?;
    drop(peer);
    ledger.release(&change);
    ledger.release(&next);
    assert!(files(dir.path()).is_empty());
    Ok(())
}

#[test]
fn startup_keeps_a_peer_image_pin_until_its_writer_exits() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("identities.sqlite3");
    let artwork = dir.path().join("Artwork");
    let mut first = Ledger::open_session(&path, artwork.clone())?;
    let subject = Subject::Playlist(1);
    let source = picture(dir.path(), "chosen.png", 16, 16, 40);
    let change = first.import(subject, &prepare(&source).unwrap(), true)?;
    let file = artwork.join(change.after.image().unwrap());
    first.choose(subject, STAR, None, true)?;
    let mut peer = Ledger::open_session(&path, artwork)?;
    peer.load("peer", &Choices::default())?;
    assert!(file.is_file());
    drop(first); // Interrupted exit drops process-local pins and the OS lease.
    peer.load("restart", &Choices::default())?;
    assert!(!file.exists());
    Ok(())
}
