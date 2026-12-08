//! Where identities are kept: a small database beside the library, shared
//! by every workspace session that opens that library, and the authored
//! images it owns.
//!
//! An identity belongs to its playlist or collection, not to one
//! workspace, so it is not saved with the workspace profile. Changing the
//! library's own schema would make every existing library unreadable by
//! this build, so identities have a database of their own.
//!
//! A file cannot take part in a database transaction, so authored images
//! follow an order in which no crash or rollback can leave a reference to a
//! missing file:
//!
//! - **Publication.** Each stored image has a file of its own, named by its
//!   content digest and its row. The file is written, flushed and renamed
//!   into place before the transaction that registers it and first refers
//!   to it commits. A crash before the commit leaves at most a file nothing
//!   refers to, which the store never deletes.
//! - **Reuse.** Choosing a picture that is already stored refers to that
//!   image again only if its file still holds exactly that content.
//! - **Reclamation.** Nothing is deleted while a reference is being removed.
//!   Once that transaction has committed, a second transaction checks again
//!   that nothing refers to the image and marks it as reclaimed. A marked
//!   image is never referred to again, by this session or any other: a new
//!   choice of the same picture stores a new file. Only then is the file
//!   deleted, and its row after it, under a writer lock that revalidates
//!   the mark. A row number (and therefore a filename) can be reused.
//!   Work interrupted during reclamation is
//!   finished when the store next opens.
//!
//! The connection lives on its own thread. Jobs run in the order sent.
use super::model::{Choices, Identity, default_identity};
use crate::artwork::ThumbnailSource;
use anyhow::{Context as _, Result, ensure};
use library_core::store::Subject;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

const VERSION: i64 = 2;
const SCHEMA: &str = "
CREATE TABLE identities(
    kind INTEGER NOT NULL,
    subject INTEGER NOT NULL,
    identity TEXT NOT NULL,
    image TEXT,
    PRIMARY KEY(kind, subject)
) WITHOUT ROWID;
CREATE INDEX identity_images ON identities(image) WHERE image IS NOT NULL;
-- Authored images this store owns, by file name in its image folder, with
-- the digest of their content. A reclaimed image is never referred to again.
CREATE TABLE images(
    id INTEGER PRIMARY KEY,
    file TEXT NOT NULL UNIQUE,
    digest TEXT NOT NULL,
    reclaimed INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX image_digests ON images(digest) WHERE reclaimed = 0;
-- Workspace files whose earlier cover choices have been adopted.
CREATE TABLE adopted(source TEXT PRIMARY KEY) WITHOUT ROWID;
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
/// have written: a content digest in lowercase hexadecimal, optionally
/// followed by its row.
pub fn image_path(dir: &Path, name: &str) -> Option<PathBuf> {
    let stem = name.strip_suffix(".png")?;
    let (digest, row) = stem.split_once('-').unwrap_or((stem, "0"));
    ((16..=64).contains(&digest.len())
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && !row.is_empty()
        && row.len() <= 19
        && row.bytes().all(|b| b.is_ascii_digit()))
    .then(|| dir.join(name))
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A chosen image, bounded and encoded, with the digest of its content, but
/// not yet written anywhere.
pub struct Prepared {
    pub digest: String,
    png: Vec<u8>,
}

/// Reads and bounds an image the listener chose. The original is only read.
/// The caller holds a permit of the shared decoder budget.
pub fn prepare(path: &Path) -> Option<Prepared> {
    let image = crate::artwork::rendition::thumbnail_path(path, STORED_EDGE)?;
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    let png = png.into_inner();
    Some(Prepared {
        digest: digest(&png),
        png,
    })
}

/// Points where tests interrupt the store, as a crash or failure would.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Before a transaction that changes references commits.
    BeforeCommit,
    /// After an image is marked as reclaimed, before its file is deleted.
    AfterMark,
    /// Deleting a reclaimed image's file fails.
    Remove,
}

/// Where a test interrupts the store; nothing outside tests.
#[derive(Default)]
struct Faults {
    #[cfg(test)]
    at: Option<Fault>,
    #[cfg(test)]
    after_listing: Option<Box<dyn FnOnce() + Send>>,
}
impl Faults {
    /// Fails at `at` when a test asked it to.
    fn check(&self, at: Fault) -> Result<()> {
        #[cfg(test)]
        if self.at == Some(at) {
            anyhow::bail!("Injected {at:?}");
        }
        let _ = at;
        Ok(())
    }
}

fn commit(tx: Transaction, faults: &Faults) -> Result<()> {
    faults.check(Fault::BeforeCommit)?;
    tx.commit()?;
    Ok(())
}

#[derive(Clone)]
pub(super) struct ChoiceChange {
    pub before: Identity,
    pub after: Identity,
    // Legacy images can still belong to unopened workspaces. Keep their
    // content witness with the inverse, independently of file ownership.
    pub legacy: Vec<(String, String)>,
}

impl ChoiceChange {
    fn capture(
        tx: &Transaction,
        dir: &Path,
        before: Identity,
        after: Identity,
        hold: bool,
    ) -> Result<Self> {
        let mut legacy = Vec::new();
        if hold && before != after {
            for file in [before.image(), after.image()].into_iter().flatten() {
                if tx
                    .prepare_cached("SELECT 1 FROM images WHERE file=?1 AND digest=''")?
                    .exists([file])?
                    && let Some(bytes) =
                        image_path(dir, file).and_then(|path| artwork_image::read_bounded(&path))
                {
                    legacy.push((file.to_owned(), digest(&bytes)));
                }
            }
        }
        Ok(Self {
            before,
            after,
            legacy,
        })
    }
}

fn current_choice(tx: &Transaction, subject: Subject) -> Result<Identity> {
    let (kind, id) = kind(subject);
    let json: Option<String> = tx
        .query_row(
            "SELECT identity FROM identities WHERE kind=?1 AND subject=?2",
            params![kind, id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(json
        .map(|value| serde_json::from_str(&value))
        .transpose()?
        .unwrap_or_else(|| default_identity(subject)))
}

pub struct Ledger {
    session: Option<library_core::store::session::Session>,
    pins: std::collections::HashMap<String, usize>,
    catalog: Option<PathBuf>,
    db: Connection,
    /// The image folder.
    dir: PathBuf,
    faults: Faults,
}

impl Ledger {
    /// Opens the store at `path`, creating it with the current schema when
    /// there is none. A store with another schema is refused unchanged.
    pub fn open(path: &Path, dir: PathBuf) -> Result<Self> {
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
            }
            tx.commit()?;
        }
        // Only a store this build can open is switched to write-ahead logging.
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        Ok(Self {
            db,
            dir,
            faults: Faults::default(),
            pins: Default::default(),
            session: None,
            catalog: None,
        })
    }

    fn open_session(path: &Path, dir: PathBuf) -> Result<Self> {
        let mut ledger = Self::open(path, dir)?;
        ledger.session = Some(library_core::store::session::Session::open(path)?);
        Ok(ledger)
    }

    /// Every recorded choice. Choices an earlier build saved with the
    /// workspace file `source` are adopted first, once per file, for
    /// subjects that have no choice yet. Images that lost their last
    /// reference while a session was interrupted are reclaimed.
    pub fn load(&mut self, source: &str, legacy: &Choices) -> Result<Choices> {
        self.maintain(|ledger| {
            let unused = ledger
                .db
                .prepare(
                    "SELECT file FROM images WHERE reclaimed = 0
                     AND NOT EXISTS (SELECT 1 FROM identities WHERE image = images.file)",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            ledger.reclaim(unused)
        });
        if !legacy.is_empty() {
            self.adopt_legacy(source, legacy)?;
        }
        let mut choices = Choices::default();
        let mut stmt = self
            .db
            .prepare("SELECT kind, subject, identity FROM identities")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get::<_, String>(2)?))
        })?;
        for row in rows {
            let (kind, id, json) = row?;
            // A choice a later build wrote and this one cannot read is kept
            // in the store and shown as the default.
            if let (Some(subject), Ok(identity)) = (subject(kind, id), serde_json::from_str(&json))
            {
                choices.set(subject, Some(identity));
            }
        }
        Ok(choices)
    }

    fn adopt_legacy(&mut self, source: &str, legacy: &Choices) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx
            .prepare("SELECT 1 FROM adopted WHERE source = ?1")?
            .exists([source])?
        {
            return Ok(());
        }
        for (subject, identity) in legacy.iter() {
            let (k, id) = kind(subject);
            let chosen = tx
                .prepare_cached("SELECT 1 FROM identities WHERE kind = ?1 AND subject = ?2")?
                .exists(params![k, id])?;
            if chosen {
                continue;
            }
            if let Some(name) = identity.image() {
                ensure!(
                    image_path(&self.dir, name).is_some(),
                    "Invalid stored cover filename"
                );
                let state: Option<bool> = tx
                    .query_row(
                        "SELECT reclaimed FROM images WHERE file = ?1",
                        [name],
                        |r| r.get(0),
                    )
                    .optional()?;
                match state {
                    Some(true) => anyhow::bail!("An earlier cover is still being reclaimed"),
                    Some(false) => {}
                    None => {
                        tx.execute("INSERT INTO images(file, digest) VALUES(?1, '')", [name])?;
                    }
                }
            }
            write(&tx, subject, Some(identity))?;
        }
        tx.execute("INSERT INTO adopted VALUES(?1)", [source])?;
        commit(tx, &self.faults)
    }

    /// An explicit default is a durable choice that prevents stale adoption.
    #[cfg(test)]
    pub fn set(&mut self, subject: Subject, identity: Option<&Identity>) -> Result<()> {
        self.choose(
            subject,
            identity
                .cloned()
                .unwrap_or_else(|| default_identity(subject)),
            None,
            false,
        )
        .map(|_| ())
    }

    pub(super) fn choose(
        &mut self,
        subject: Subject,
        choice: Identity,
        expected: Option<(&Identity, &ChoiceChange)>,
        hold: bool,
    ) -> Result<ChoiceChange> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(catalog) = &self.catalog {
            library_core::store::Store::open_inventory_reader(catalog)?.require_subject(subject)?;
        }
        let before = current_choice(&tx, subject)?;
        ensure!(
            expected.is_none_or(|(e, _)| e == &before),
            "This artwork choice has changed."
        );
        if let Some((_, change)) = expected
            && let Some(file) = choice.image()
        {
            let hash: String = tx.query_row(
                "SELECT digest FROM images WHERE file=?1 AND reclaimed=0",
                [file],
                |r| r.get(0),
            )?;
            let path = image_path(&self.dir, file).context("The saved artwork is unavailable")?;
            let bytes =
                artwork_image::read_bounded(&path).context("The saved artwork is unavailable")?;
            let expected_digest = if hash.is_empty() {
                change
                    .legacy
                    .iter()
                    .find(|(name, _)| name == file)
                    .map(|(_, digest)| digest.as_str())
            } else {
                Some(hash.as_str())
            };
            ensure!(
                expected_digest == Some(digest(&bytes).as_str()),
                "The saved artwork has changed."
            );
        }
        let released = write(&tx, subject, Some(&choice))?;
        let change = ChoiceChange::capture(&tx, &self.dir, before, choice, hold)?;
        commit(tx, &self.faults)?;
        if hold {
            self.hold(&change);
        }
        self.cleanup(released);
        Ok(change)
    }

    fn hold(&mut self, change: &ChoiceChange) {
        if change.before != change.after {
            for file in [change.before.image(), change.after.image()]
                .into_iter()
                .flatten()
            {
                *self.pins.entry(file.into()).or_default() += 1;
            }
        }
    }

    pub(super) fn release(&mut self, change: &ChoiceChange) {
        for file in [change.before.image(), change.after.image()]
            .into_iter()
            .flatten()
        {
            if let Some(count) = self.pins.get_mut(file) {
                *count -= 1;
                if *count == 0 {
                    self.pins.remove(file);
                    self.cleanup(Some(file.to_owned()));
                }
            }
        }
    }

    /// Stores a prepared image and makes it `subject`'s identity in one
    /// transaction. A picture already stored is referred to again when its
    /// file still holds exactly that content.
    #[cfg(test)]
    pub fn adopt(
        &mut self,
        subject: Subject,
        image: &Prepared,
    ) -> Result<(String, ThumbnailSource)> {
        self.import(subject, image, false)
            .map(|(change, cover)| (change.after.image().unwrap().into(), cover))
    }

    pub(super) fn import(
        &mut self,
        subject: Subject,
        image: &Prepared,
        hold: bool,
    ) -> Result<(ChoiceChange, ThumbnailSource)> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(catalog) = &self.catalog {
            library_core::store::Store::open_inventory_reader(catalog)?.require_subject(subject)?;
        }
        let before = current_choice(&tx, subject)?;
        let stored: Vec<String> = tx
            .prepare("SELECT file FROM images WHERE digest = ?1 AND reclaimed = 0 ORDER BY id")?
            .query_map([&image.digest], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let reusable = stored.into_iter().find(|file| {
            image_path(&self.dir, file)
                .and_then(|path| artwork_image::read_bounded(&path))
                .is_some_and(|bytes| bytes == image.png)
        });
        let file = match reusable {
            Some(file) => file,
            None => {
                tx.execute(
                    "INSERT INTO images(file, digest) VALUES('', ?1)",
                    [&image.digest],
                )?;
                let id = tx.last_insert_rowid();
                let file = format!("{}-{id}.png", image.digest);
                tx.execute(
                    "UPDATE images SET file = ?1 WHERE id = ?2",
                    params![file, id],
                )?;
                // No row has this name, so a file already here is left from
                // a publication that never committed, and may be replaced.
                std::fs::create_dir_all(&self.dir)?;
                let mut partial = tempfile::Builder::new()
                    .prefix(".import-")
                    .suffix(".partial")
                    .tempfile_in(&self.dir)?;
                partial.write_all(&image.png)?;
                partial.as_file().sync_all()?;
                partial.persist(self.dir.join(&file)).map_err(|e| e.error)?;
                file
            }
        };
        let identity = Identity::Image { file: file.clone() };
        let released = write(&tx, subject, Some(&identity))?;
        let cover = ThumbnailSource::new(self.dir.join(&file)).context("Read the stored image")?;
        let change = ChoiceChange::capture(&tx, &self.dir, before, identity, hold)?;
        commit(tx, &self.faults)?;
        if hold {
            self.hold(&change);
        }
        self.cleanup(released);
        Ok((change, cover))
    }

    /// Gives `to` the identity `from` has, sharing any authored image, and
    /// returns it.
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
        let identity = identity
            .map(|json| serde_json::from_str::<Identity>(&json))
            .transpose()?;
        let released = write(
            &tx,
            to,
            Some(identity.as_ref().unwrap_or(&default_identity(to))),
        )?;
        commit(tx, &self.faults)?;
        self.cleanup(released);
        Ok(identity)
    }

    fn when_alone<T>(&mut self, job: impl FnOnce(&mut Ledger) -> Result<T>) -> Result<Option<T>> {
        let Some(session) = self.session.take() else {
            return job(self).map(Some);
        };
        let result = session.when_alone(|| job(self));
        self.session = Some(session);
        result
    }
    /// Called only from the startup job on the catalog writer, before this
    /// workspace can own an inverse. Hold both session leases and the catalog
    /// write transaction through removal of the identity references.
    fn prune_unlisted(&mut self, catalog: &library_core::store::Store) -> Result<()> {
        self.when_alone(|ledger| {
            catalog.with_subject_ids(|live, bounds| {
                ledger.prune(
                    &[],
                    &live,
                    &[(0, bounds.playlists), (1, bounds.collections)],
                )?;
                Ok(())
            })
        })?;
        Ok(())
    }

    pub(super) fn prune(
        &mut self,
        gone: &[Subject],
        live: &std::collections::HashSet<Subject>,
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
        let mut released = Vec::new();
        for &s in &removed {
            released.extend(write(&tx, s, None)?);
        }
        commit(tx, &self.faults)?;
        self.cleanup(released);
        Ok(removed)
    }

    fn maintain(&mut self, job: impl FnOnce(&mut Self) -> Result<()>) {
        if let Err(error) = job(self) {
            eprintln!("Authored image cleanup deferred: {error:#}");
        }
    }

    fn cleanup(&mut self, released: impl IntoIterator<Item = String>) {
        let mut released = released.into_iter().peekable();
        if released.peek().is_some() {
            self.maintain(|ledger| ledger.reclaim(released));
        }
    }

    /// Reclaims the images in `candidates` that nothing refers to, and
    /// finishes every reclamation an earlier session left unfinished. Runs
    /// only after the references were removed and committed.
    fn reclaim(&mut self, candidates: impl IntoIterator<Item = String>) -> Result<()> {
        self.when_alone(|ledger| ledger.reclaim_unreferenced(candidates))?;
        Ok(())
    }

    fn reclaim_unreferenced(&mut self, candidates: impl IntoIterator<Item = String>) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for file in candidates {
            if self.pins.contains_key(&file) {
                continue;
            }
            tx.execute(
                "UPDATE images SET reclaimed = 1 WHERE file = ?1 AND reclaimed = 0
                 AND NOT EXISTS (SELECT 1 FROM identities WHERE image = ?1)",
                [&file],
            )?;
        }
        tx.commit()?;
        self.faults.check(Fault::AfterMark)?;
        let marked: Vec<String> = self
            .db
            .prepare("SELECT file FROM images WHERE reclaimed = 1")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        #[cfg(test)]
        if let Some(after_listing) = self.faults.after_listing.take() {
            after_listing();
        }
        for file in marked {
            // The snapshot is a work list, never permission to unlink.
            // Publication, legacy adoption and other reclaimers use this
            // same SQLite writer lock. Hold it from the check through unlink.
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let owned: Option<bool> = tx
                .query_row(
                    "SELECT digest <> '' FROM images WHERE file = ?1 AND reclaimed = 1
                 AND NOT EXISTS (SELECT 1 FROM identities WHERE image = ?1)",
                    [&file],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(owned) = owned else {
                continue;
            };
            // A legacy workspace can still be the only other reference to
            // its original image. Retire our registration but keep its file.
            let removed = match image_path(&self.dir, &file).filter(|_| owned) {
                Some(_) if self.faults.check(Fault::Remove).is_err() => false,
                Some(path) => match std::fs::remove_file(path) {
                    Ok(()) => true,
                    Err(e) => e.kind() == std::io::ErrorKind::NotFound,
                },
                None => true,
            };
            // A file that could not be deleted keeps its mark and is
            // retried when the store next opens.
            if removed {
                tx.execute(
                    "DELETE FROM images WHERE file = ?1 AND reclaimed = 1",
                    [&file],
                )?;
            }
            tx.commit()?;
        }
        Ok(())
    }

    /// Looks up authored images by name. `None` is an image that is gone.
    pub fn locate(&self, names: Vec<String>) -> Vec<(String, Option<ThumbnailSource>)> {
        names
            .into_iter()
            .map(|name| {
                let file = image_path(&self.dir, &name).and_then(ThumbnailSource::new);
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
    match identity {
        Some(identity) => {
            if let Some(name) = identity.image() {
                ensure!(
                    tx.prepare_cached("SELECT 1 FROM images WHERE file = ?1 AND reclaimed = 0")?
                        .exists([name])?,
                    "The chosen image is no longer available"
                );
            }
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

type Job = Box<dyn FnOnce(Result<&mut Ledger>) + Send>;

/// The store's thread. Dropping the last handle lets it finish the jobs
/// already sent and stop.
#[derive(Clone)]
pub struct Handle(async_channel::Sender<Job>);

impl Handle {
    pub fn spawn(catalog: &library_core::store::Handle, source: String, legacy: Choices) -> Self {
        let library = catalog.path().to_owned();
        let path = library.with_file_name("identities.sqlite3");
        let dir = path.with_file_name("Artwork");
        let identity_path = path.clone();
        let image_dir = dir.clone();
        // Submit synchronously during installation. A later delete, restore or
        // two-writer playlist copy cannot overtake the reclamation decision.
        let maintenance = catalog.when_alone(move |catalog| {
            let mut ledger = Ledger::open_session(&identity_path, image_dir)?;
            if !legacy.is_empty() {
                ledger.adopt_legacy(&source, &legacy)?;
            }
            ledger.maintain(|ledger| ledger.prune_unlisted(catalog));
            Ok(ledger)
        });
        let (tx, rx) = async_channel::unbounded::<Job>();
        std::thread::Builder::new()
            .name("dekzer-identities".into())
            .spawn(move || {
                let opened = match gpui_kit::block_on(maintenance) {
                    Ok(Some(ledger)) => Ok(ledger),
                    Ok(None) => Ledger::open_session(&path, dir),
                    Err(error) => {
                        eprintln!("Library artwork cleanup deferred: {error:#}");
                        Ledger::open_session(&path, dir)
                    }
                };
                let mut ledger = opened
                    .map(|mut ledger| {
                        ledger.catalog = Some(library);
                        ledger
                    })
                    .map_err(|e| format!("{e:#}"));
                while let Ok(job) = rx.recv_blocking() {
                    job(ledger.as_mut().map_err(|e| anyhow::anyhow!("{e}")));
                }
            })
            .expect("start the identity store");
        Self(tx)
    }
    pub fn submit(&self, job: impl FnOnce(Result<&mut Ledger>) + Send + 'static) {
        if let Err(unsent) = self.0.send_blocking(Box::new(job)) {
            (unsent.0)(Err(anyhow::anyhow!("The identity store has stopped.")));
        }
    }
    /// Resolves once every job sent before it has finished, whether or not
    /// the store could be opened: a store that never opened has nothing to
    /// write, and must not keep the application from quitting.
    pub fn drain(&self) -> impl Future<Output = Result<()>> + use<> {
        let (tx, rx) = async_channel::bounded(1);
        let sent = self.0.send_blocking(Box::new(move |_| {
            let _ = tx.send_blocking(());
        }));
        async move {
            sent.map_err(|_| anyhow::anyhow!("The identity store has stopped."))?;
            rx.recv()
                .await
                .map_err(|_| anyhow::anyhow!("The identity store has stopped."))
        }
    }
}

#[cfg(test)]
mod tests;
