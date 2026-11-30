//! Where identities are kept: a small database beside the library, shared
//! by every workspace session that opens that library, and the authored
//! images it owns.
//!
//! An identity belongs to its playlist or collection, not to one
//! workspace, so it is not saved with the workspace profile. Changing the
//! library's own schema would make every existing library unreadable by
//! this build, so identities have a database of their own.
//!
//! Authored images are published and reclaimed inside the database
//! transaction that references or releases them:
//!
//! - An image file is written, flushed and renamed into place before the
//!   transaction that first refers to it commits. A crash before the commit
//!   leaves at most an unreferenced file, never a reference without one.
//! - A file is deleted only while the transaction that proves nothing
//!   refers to it holds the write lock, so no session can adopt it in
//!   between. If deleting fails, the image stays registered and is retried
//!   when the store next opens.
//! - Files the store never registered are left alone.
//!
//! The connection lives on its own thread. Jobs run in the order sent.
use super::model::{Choices, Identity, Subject};
use crate::artwork::CoverFile;
use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

const VERSION: i64 = 1;
const SCHEMA: &str = "
CREATE TABLE identities(
    kind INTEGER NOT NULL,
    subject INTEGER NOT NULL,
    identity TEXT NOT NULL,
    image TEXT,
    PRIMARY KEY(kind, subject)
) WITHOUT ROWID;
CREATE INDEX identity_images ON identities(image) WHERE image IS NOT NULL;
-- Authored images this store owns, by file name in its image folder.
CREATE TABLE images(name TEXT PRIMARY KEY) WITHOUT ROWID;
";

/// Edge of an authored image, in pixels: enough for a large header at 200 %
/// without keeping the original's full resolution.
pub const STORED_EDGE: u32 = 512;

fn kind(subject: Subject) -> (i64, i64) {
    match subject {
        Subject::Playlist(id) => (0, id),
        Subject::Collection(id) => (1, id),
    }
}
fn subject(kind: i64, id: i64) -> Option<Subject> {
    match kind {
        0 => Some(Subject::Playlist(id)),
        1 => Some(Subject::Collection(id)),
        _ => None,
    }
}

/// The path of the authored image `name`, if `name` is one the store could
/// have written: a content digest in lowercase hexadecimal.
pub fn image_path(dir: &Path, name: &str) -> Option<PathBuf> {
    let stem = name.strip_suffix(".png")?;
    ((16..=64).contains(&stem.len())
        && stem
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then(|| dir.join(name))
}

/// A chosen image, bounded and encoded, named by its content but not yet
/// written anywhere.
pub struct Prepared {
    pub name: String,
    png: Vec<u8>,
}

/// Reads and bounds an image the listener chose. The original is only read.
/// The caller holds a permit of the shared decoder budget.
pub fn prepare(path: &Path) -> Option<Prepared> {
    let image = crate::artwork::decode(&crate::artwork::file_bytes(path)?, STORED_EDGE)?;
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    let png = png.into_inner();
    let digest = Sha256::digest(&png);
    let name = digest[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        + ".png";
    Some(Prepared { name, png })
}

pub struct Ledger {
    db: Connection,
    /// The image folder.
    dir: PathBuf,
}

impl Ledger {
    /// Opens the store at `path`, creating it with the current schema when
    /// there is none. A store with another schema is refused unchanged.
    /// `legacy` holds choices an earlier build saved with the workspace;
    /// they are adopted once, when the store is created.
    pub fn open(path: &Path, dir: PathBuf, legacy: &Choices) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        let version = |db: &Connection| -> Result<i64> {
            let v: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
            ensure!(
                v == 0 || v == VERSION,
                "The identity store has schema {v}, which this build cannot open (schema {VERSION}). It was left unchanged."
            );
            Ok(v)
        };
        if version(&db)? == 0 {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if version(&tx)? == 0 {
                ensure!(
                    !tx.prepare("SELECT 1 FROM sqlite_schema LIMIT 1")?
                        .exists([])?,
                    "The unversioned identity store is not empty. It was left unchanged."
                );
                tx.execute_batch(SCHEMA)
                    .context("Create the identity store")?;
                tx.pragma_update(None, "user_version", VERSION)?;
                for (subject, identity) in legacy.iter() {
                    write(&tx, subject, Some(identity))?;
                    if let Some(name) = identity.image() {
                        tx.execute("INSERT OR IGNORE INTO images VALUES(?1)", [name])?;
                    }
                }
            }
            tx.commit()?;
        }
        // Only a store this build can open is switched to write-ahead logging.
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        Ok(Self { db, dir })
    }

    /// Every recorded choice. Images that lost their last reference while
    /// a session was interrupted are reclaimed first.
    pub fn load(&mut self) -> Result<Choices> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let orphans: Vec<String> = tx
            .prepare(
                "SELECT name FROM images
                 WHERE NOT EXISTS (SELECT 1 FROM identities WHERE image = images.name)",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for name in orphans {
            reclaim(&tx, &self.dir, &name)?;
        }
        let mut choices = Choices::default();
        {
            let mut stmt = tx.prepare("SELECT kind, subject, identity FROM identities")?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get::<_, String>(2)?))
            })?;
            for row in rows {
                let (kind, id, json) = row?;
                // A choice a later build wrote and this one cannot read is
                // kept in the store and shown as the default.
                if let (Some(subject), Ok(identity)) =
                    (subject(kind, id), serde_json::from_str(&json))
                {
                    choices.set(subject, Some(identity));
                }
            }
        }
        tx.commit()?;
        Ok(choices)
    }

    /// Records `identity` for `subject`, or forgets its choice.
    pub fn set(&mut self, subject: Subject, identity: Option<&Identity>) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let released = write(&tx, subject, identity)?;
        if let Some(name) = released {
            release(&tx, &self.dir, &name)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Publishes a prepared image and makes it `subject`'s identity, in one
    /// transaction. The same picture is stored once, however often chosen.
    pub fn adopt(&mut self, subject: Subject, image: &Prepared) -> Result<CoverFile> {
        let target = image_path(&self.dir, &image.name).context("Name the image")?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !target.is_file() {
            std::fs::create_dir_all(&self.dir)?;
            let mut partial = tempfile::Builder::new()
                .prefix(".import-")
                .suffix(".partial")
                .tempfile_in(&self.dir)?;
            partial.write_all(&image.png)?;
            partial.as_file().sync_all()?;
            // Another session may have published the same picture.
            if let Err(e) = partial.persist_noclobber(&target) {
                ensure!(target.is_file(), e.error);
            }
        }
        tx.execute("INSERT OR IGNORE INTO images VALUES(?1)", [&image.name])?;
        let identity = Identity::Image {
            file: image.name.clone(),
        };
        if let Some(name) = write(&tx, subject, Some(&identity))? {
            release(&tx, &self.dir, &name)?;
        }
        tx.commit()?;
        CoverFile::new(target).context("Read the stored image")
    }

    /// Gives `to` the identity `from` has, sharing any authored image.
    pub fn copy(&mut self, from: Subject, to: Subject) -> Result<Option<Identity>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (k, id) = kind(from);
        let identity: Option<String> = tx
            .query_row(
                "SELECT identity FROM identities WHERE kind = ?1 AND subject = ?2",
                params![k, id],
                |r| r.get(0),
            )
            .optional()?;
        let identity = identity.and_then(|json| serde_json::from_str::<Identity>(&json).ok());
        if let Some(name) = write(&tx, to, identity.as_ref())? {
            release(&tx, &self.dir, &name)?;
        }
        tx.commit()?;
        Ok(identity)
    }

    /// Forgets the choices of subjects that no longer exist: those listed,
    /// and those of `kind` up to `bound` that are not in `live`. Library ids
    /// are never reused, so a subject created after `live` was read, whose
    /// id is above `bound`, is never mistaken for a deleted one.
    pub fn prune(
        &mut self,
        gone: &[Subject],
        live: &[Subject],
        bounds: &[(i64, i64)],
    ) -> Result<Vec<Subject>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut removed = gone.to_vec();
        for &(k, bound) in bounds {
            let recorded: Vec<i64> = tx
                .prepare("SELECT subject FROM identities WHERE kind = ?1 AND subject <= ?2")?
                .query_map(params![k, bound], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            removed.extend(
                recorded
                    .into_iter()
                    .filter_map(|id| subject(k, id))
                    .filter(|s| !live.contains(s)),
            );
        }
        removed.sort();
        removed.dedup();
        for &s in &removed {
            if let Some(name) = write(&tx, s, None)? {
                release(&tx, &self.dir, &name)?;
            }
        }
        tx.commit()?;
        Ok(removed)
    }

    /// Looks up authored images by name. `None` is an image that is gone.
    pub fn locate(&self, names: Vec<String>) -> Vec<(String, Option<CoverFile>)> {
        names
            .into_iter()
            .map(|name| {
                let file = image_path(&self.dir, &name).and_then(CoverFile::new);
                (name, file)
            })
            .collect()
    }
}

/// Writes `subject`'s row and returns the image the old row referred to,
/// when the new one does not.
fn write(
    tx: &Transaction,
    subject: Subject,
    identity: Option<&Identity>,
) -> Result<Option<String>> {
    let (k, id) = kind(subject);
    let old: Option<Option<String>> = tx
        .query_row(
            "SELECT image FROM identities WHERE kind = ?1 AND subject = ?2",
            params![k, id],
            |r| r.get(0),
        )
        .optional()?;
    let identity = identity.filter(|i| **i != subject.default_identity());
    match identity {
        Some(identity) => {
            tx.execute(
                "INSERT INTO identities(kind, subject, identity, image) VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(kind, subject) DO UPDATE SET identity = ?3, image = ?4",
                params![k, id, serde_json::to_string(identity)?, identity.image()],
            )?;
        }
        None => {
            tx.execute(
                "DELETE FROM identities WHERE kind = ?1 AND subject = ?2",
                params![k, id],
            )?;
        }
    }
    let new = identity.and_then(Identity::image);
    Ok(old.flatten().filter(|old| Some(old.as_str()) != new))
}

/// Reclaims `name` if nothing refers to it any more.
fn release(tx: &Transaction, dir: &Path, name: &str) -> Result<()> {
    let used = tx
        .prepare_cached("SELECT 1 FROM identities WHERE image = ?1 LIMIT 1")?
        .exists([name])?;
    if !used {
        reclaim(tx, dir, name)?;
    }
    Ok(())
}

/// Deletes an unreferenced registered image while `tx` holds the write lock.
fn reclaim(tx: &Transaction, dir: &Path, name: &str) -> Result<()> {
    let registered = tx
        .prepare_cached("SELECT 1 FROM images WHERE name = ?1")?
        .exists([name])?;
    if !registered {
        return Ok(());
    }
    let removed = match image_path(dir, name) {
        Some(path) => match std::fs::remove_file(path) {
            Ok(()) => true,
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        },
        None => true,
    };
    if removed {
        tx.execute("DELETE FROM images WHERE name = ?1", [name])?;
    }
    Ok(())
}

type Job = Box<dyn FnOnce(Result<&mut Ledger, &str>) + Send>;

/// The store's thread. Dropping the last handle lets it finish the jobs
/// already sent and stop.
#[derive(Clone)]
pub struct Handle(async_channel::Sender<Job>);

impl Handle {
    pub fn spawn(path: PathBuf, dir: PathBuf, legacy: Choices) -> Self {
        let (tx, rx) = async_channel::unbounded::<Job>();
        std::thread::Builder::new()
            .name("disqro-identities".into())
            .spawn(move || {
                let mut ledger = Ledger::open(&path, dir, &legacy).map_err(|e| format!("{e:#}"));
                while let Ok(job) = rx.recv_blocking() {
                    job(ledger.as_mut().map_err(|e| e.as_str()));
                }
            })
            .expect("start the identity store");
        Self(tx)
    }
    pub fn call<T, F>(&self, f: F) -> impl Future<Output = Result<T>> + use<T, F>
    where
        T: Send + 'static,
        F: FnOnce(&mut Ledger) -> Result<T> + Send + 'static,
    {
        let (tx, rx) = async_channel::bounded(1);
        let sent = self.0.send_blocking(Box::new(move |ledger| {
            let result = match ledger {
                Ok(ledger) => f(ledger),
                Err(e) => Err(anyhow::anyhow!("{e}")),
            };
            let _ = tx.send_blocking(result);
        }));
        async move {
            sent.map_err(|_| anyhow::anyhow!("The identity store has stopped."))?;
            rx.recv()
                .await
                .map_err(|_| anyhow::anyhow!("The identity store has stopped."))?
        }
    }
    /// Resolves once every job sent before it has finished.
    pub fn drain(&self) -> impl Future<Output = Result<()>> + use<> {
        self.call(|_| Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::{Ledger, STORED_EDGE, image_path, prepare};
    use crate::artwork::identity::model::{Choices, Identity, Subject, Symbol, Tint};

    fn picture(dir: &std::path::Path, name: &str, w: u32, h: u32, shade: u8) -> std::path::PathBuf {
        let path = dir.join(name);
        image::RgbImage::from_pixel(w, h, image::Rgb([shade, 40, 90]))
            .save(&path)
            .unwrap();
        path
    }
    fn open(dir: &std::path::Path) -> Ledger {
        Ledger::open(
            &dir.join("identities.sqlite3"),
            dir.join("Artwork"),
            &Choices::default(),
        )
        .unwrap()
    }
    fn files(dir: &std::path::Path) -> Vec<String> {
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

    #[test]
    fn prepared_images_are_bounded_named_by_content_and_never_outside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let source = picture(dir.path(), "photo.png", 1600, 900, 10);
        let original = std::fs::read(&source).unwrap();
        let first = prepare(&source).unwrap();
        let again = prepare(&source).unwrap();
        assert_eq!(first.name, again.name);
        assert_eq!(first.name.len(), 36);
        let mut ledger = open(dir.path());
        let file = ledger.adopt(Subject::Playlist(1), &first).unwrap();
        let copy = image::open(file.path()).unwrap();
        assert_eq!((copy.width(), copy.height()), (STORED_EDGE, 288));
        // The original is only read.
        assert_eq!(std::fs::read(&source).unwrap(), original);
        let store = dir.path().join("Artwork");
        assert_eq!(
            image_path(&store, &first.name),
            Some(file.path().to_owned())
        );
        assert!(image_path(&store, "..\\..\\evil.png").is_none());
        assert!(image_path(&store, "0123456789ABCDEF.png").is_none());
        assert!(prepare(&dir.path().join("missing.png")).is_none());
        std::fs::write(dir.path().join("text.png"), b"not an image").unwrap();
        assert!(prepare(&dir.path().join("text.png")).is_none());
    }

    #[test]
    fn a_shared_image_is_kept_until_its_last_reference_goes() {
        let dir = tempfile::tempdir().unwrap();
        let image = prepare(&picture(dir.path(), "a.png", 64, 64, 200)).unwrap();
        let mut ledger = open(dir.path());
        ledger.adopt(Subject::Playlist(1), &image).unwrap();
        // A duplicated playlist shares the picture.
        assert_eq!(
            ledger
                .copy(Subject::Playlist(1), Subject::Playlist(2))
                .unwrap(),
            Some(Identity::Image {
                file: image.name.clone()
            })
        );
        ledger.adopt(Subject::Collection(3), &image).unwrap();
        assert_eq!(files(dir.path()), std::slice::from_ref(&image.name));
        ledger.set(Subject::Playlist(1), None).unwrap();
        ledger
            .set(
                Subject::Collection(3),
                Some(&Identity::Symbol {
                    symbol: Symbol::Star,
                    tint: Some(Tint::Blue),
                }),
            )
            .unwrap();
        assert_eq!(
            files(dir.path()),
            std::slice::from_ref(&image.name),
            "still used by 2"
        );
        let removed = ledger.prune(&[Subject::Playlist(2)], &[], &[]).unwrap();
        assert_eq!(removed, [Subject::Playlist(2)]);
        assert!(files(dir.path()).is_empty(), "reclaimed with its last use");
        let choices = ledger.load().unwrap();
        assert_eq!(choices.playlists.len(), 0);
        assert_eq!(choices.collections.len(), 1);
    }

    #[test]
    fn replacing_an_image_keeps_the_new_one_and_reclaims_the_old() {
        let dir = tempfile::tempdir().unwrap();
        let a = prepare(&picture(dir.path(), "a.png", 64, 64, 10)).unwrap();
        let b = prepare(&picture(dir.path(), "b.png", 64, 64, 250)).unwrap();
        let mut ledger = open(dir.path());
        ledger.adopt(Subject::Playlist(1), &a).unwrap();
        ledger.adopt(Subject::Playlist(1), &b).unwrap();
        assert_eq!(files(dir.path()), std::slice::from_ref(&b.name));
        // Choosing the same picture again changes nothing.
        ledger.adopt(Subject::Playlist(1), &b).unwrap();
        assert_eq!(files(dir.path()), std::slice::from_ref(&b.name));
        let restored = open(dir.path()).load().unwrap();
        assert_eq!(
            restored.get(Subject::Playlist(1)),
            Some(&Identity::Image { file: b.name })
        );
    }

    #[test]
    fn interrupted_work_never_leaves_a_reference_to_a_missing_image() {
        let dir = tempfile::tempdir().unwrap();
        let a = prepare(&picture(dir.path(), "a.png", 64, 64, 10)).unwrap();
        let mut ledger = open(dir.path());
        ledger.adopt(Subject::Playlist(1), &a).unwrap();
        // A crash after an image lost its last reference but before it was
        // deleted: the registration survives and the next open reclaims it.
        ledger
            .db
            .execute("DELETE FROM identities WHERE subject = 1", [])
            .unwrap();
        assert_eq!(files(dir.path()).len(), 1);
        drop(ledger);
        let mut ledger = open(dir.path());
        assert!(ledger.load().unwrap().is_empty());
        assert!(files(dir.path()).is_empty());
        // A crash after an image was written but before it was referenced
        // leaves a file the store never registered. It is kept.
        std::fs::create_dir_all(dir.path().join("Artwork")).unwrap();
        std::fs::write(dir.path().join("Artwork").join(&a.name), b"x").unwrap();
        ledger.load().unwrap();
        assert_eq!(files(dir.path()), std::slice::from_ref(&a.name));
        // Adopting that name again overwrites nothing and registers it.
        ledger.adopt(Subject::Playlist(4), &a).unwrap();
        assert_eq!(ledger.load().unwrap().playlists.len(), 1);
    }

    #[test]
    fn two_sessions_share_one_store_and_neither_deletes_the_others_image() {
        let dir = tempfile::tempdir().unwrap();
        let image = prepare(&picture(dir.path(), "a.png", 64, 64, 99)).unwrap();
        let mut primary = open(dir.path());
        let mut recovery = open(dir.path());
        primary.adopt(Subject::Playlist(1), &image).unwrap();
        recovery.adopt(Subject::Playlist(2), &image).unwrap();
        primary.set(Subject::Playlist(1), None).unwrap();
        assert_eq!(files(dir.path()), std::slice::from_ref(&image.name));
        assert_eq!(primary.load().unwrap(), recovery.load().unwrap());
        recovery.set(Subject::Playlist(2), None).unwrap();
        assert!(files(dir.path()).is_empty());
    }

    #[test]
    fn pruning_spares_subjects_created_after_the_library_was_read() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = open(dir.path());
        let star = Identity::Symbol {
            symbol: Symbol::Star,
            tint: None,
        };
        for id in [1, 2, 9] {
            ledger.set(Subject::Playlist(id), Some(&star)).unwrap();
        }
        ledger.set(Subject::Collection(5), Some(&star)).unwrap();
        // Playlist 2 was deleted while no session was running; 9 was
        // created after the library was read, when the highest id was 8.
        let removed = ledger
            .prune(&[], &[Subject::Playlist(1)], &[(0, 8)])
            .unwrap();
        assert_eq!(removed, [Subject::Playlist(2)]);
        let choices = ledger.load().unwrap();
        assert!(choices.get(Subject::Playlist(9)).is_some());
        assert!(choices.get(Subject::Collection(5)).is_some());
    }

    #[test]
    fn earlier_workspace_choices_are_adopted_once_and_other_schemas_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("identities.sqlite3");
        let mut legacy = Choices::default();
        let blue_flame = Identity::Symbol {
            symbol: Symbol::Flame,
            tint: Some(Tint::Blue),
        };
        legacy.set(Subject::Collection(2), Some(blue_flame.clone()));
        let mut ledger = Ledger::open(&path, dir.path().join("Artwork"), &legacy).unwrap();
        assert_eq!(ledger.load().unwrap(), legacy);
        ledger.set(Subject::Collection(2), None).unwrap();
        drop(ledger);
        // Not adopted a second time.
        let mut ledger = Ledger::open(&path, dir.path().join("Artwork"), &legacy).unwrap();
        assert!(ledger.load().unwrap().is_empty());
        drop(ledger);

        let other = dir.path().join("other.sqlite3");
        let db = rusqlite::Connection::open(&other).unwrap();
        db.pragma_update(None, "user_version", 7).unwrap();
        drop(db);
        let before = std::fs::read(&other).unwrap();
        assert!(Ledger::open(&other, dir.path().join("Artwork"), &legacy).is_err());
        assert_eq!(std::fs::read(&other).unwrap(), before);
    }
}
