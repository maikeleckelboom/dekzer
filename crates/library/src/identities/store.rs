//! Where identities are kept: the `identities` and `images` tables of the
//! library store, shared by every workspace session that opens that
//! library, and the authored images in `Library/Artwork/` beside it.
//!
//! An identity belongs to its playlist or collection, not to one
//! workspace, so it is not saved with the workspace profile.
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
use super::{Choices, Identity, default_identity};
use crate::store::Subject;
use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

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

/// The digest an authored image is recorded and named by.
pub fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A chosen image, bounded and encoded, with the digest of its content, but
/// not yet written anywhere. The store keeps the bytes as they are; it never
/// decodes them.
pub struct Prepared {
    pub digest: String,
    png: Vec<u8>,
}

impl Prepared {
    pub fn from_png(png: Vec<u8>) -> Self {
        Self {
            digest: digest(&png),
            png,
        }
    }
}

/// The largest image the store reads back to compare with a choice. Every
/// image it has written is far smaller.
const MAX_IMAGE_BYTES: u64 = 12 << 20;

/// Reads a stored image, stopping one byte past [`MAX_IMAGE_BYTES`] so an
/// oversized file never compares equal.
fn read_image(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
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
pub struct ChoiceChange {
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
                    && let Some(bytes) = image_path(dir, file).and_then(|path| read_image(&path))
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
    session: Option<crate::store::session::Session>,
    pins: std::collections::HashMap<String, usize>,
    catalog: Option<PathBuf>,
    db: Connection,
    /// The image folder.
    dir: PathBuf,
    faults: Faults,
}

impl Ledger {
    /// Opens the identities of the library store at `library`, creating the
    /// store when there is none, with authored images in `dir`. A store this
    /// build cannot open is refused unchanged.
    pub fn open(library: &Path, dir: PathBuf) -> Result<Self> {
        if let Some(parent) = library.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut db = Connection::open(library)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        crate::schema::SCHEMA.open(&mut db, env!("CARGO_PKG_VERSION"))?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;",
        )?;
        Ok(Self {
            db,
            dir,
            faults: Faults::default(),
            pins: Default::default(),
            session: None,
            catalog: None,
        })
    }

    fn open_session(library: &Path, dir: PathBuf) -> Result<Self> {
        let mut ledger = Self::open(library, dir)?;
        ledger.session = Some(crate::store::session::Session::open(
            library,
            crate::store::session::IDENTITIES,
        )?);
        Ok(ledger)
    }

    /// Every recorded choice. Images that lost their last reference while a
    /// session was interrupted are reclaimed first.
    pub fn load(&mut self) -> Result<Choices> {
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

    /// An explicit default is a durable choice that prevents stale adoption.
    #[cfg(any(test, feature = "test-support"))]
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

    pub fn choose(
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
            crate::store::Store::open_inventory_reader(catalog)?.require_subject(subject)?;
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
            let bytes = read_image(&path).context("The saved artwork is unavailable")?;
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

    pub fn release(&mut self, change: &ChoiceChange) {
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
    #[cfg(any(test, feature = "test-support"))]
    pub fn adopt(&mut self, subject: Subject, image: &Prepared) -> Result<String> {
        self.import(subject, image, false)
            .map(|change| change.after.image().unwrap().into())
    }

    pub fn import(
        &mut self,
        subject: Subject,
        image: &Prepared,
        hold: bool,
    ) -> Result<ChoiceChange> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(catalog) = &self.catalog {
            crate::store::Store::open_inventory_reader(catalog)?.require_subject(subject)?;
        }
        let before = current_choice(&tx, subject)?;
        let stored: Vec<String> = tx
            .prepare("SELECT file FROM images WHERE digest = ?1 AND reclaimed = 0 ORDER BY id")?
            .query_map([&image.digest], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let reusable = stored.into_iter().find(|file| {
            image_path(&self.dir, file)
                .and_then(|path| read_image(&path))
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
        crate::cache::Revision::read(&self.dir.join(&file)).context("Read the stored image")?;
        let change = ChoiceChange::capture(&tx, &self.dir, before, identity, hold)?;
        commit(tx, &self.faults)?;
        if hold {
            self.hold(&change);
        }
        self.cleanup(released);
        Ok(change)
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
    /// workspace can own an inverse, while no peer session can restore a
    /// subject. One write transaction reads the library's playlists and
    /// collections and removes the identities of every other subject.
    fn prune_unlisted(&mut self) -> Result<()> {
        self.when_alone(|ledger| {
            let tx = ledger
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let orphans: Vec<Subject> = tx
                .prepare(
                    "SELECT kind, subject FROM identities
                     WHERE (kind = 0 AND subject NOT IN (SELECT id FROM playlists))
                        OR (kind = 1 AND subject NOT IN (SELECT id FROM roots))",
                )?
                .query_map([], |r| Ok(subject(r.get(0)?, r.get(1)?)))?
                .filter_map(|row| row.transpose())
                .collect::<rusqlite::Result<_>>()?;
            let mut released = Vec::new();
            for &s in &orphans {
                released.extend(write(&tx, s, None)?);
            }
            commit(tx, &ledger.faults)?;
            ledger.cleanup(released);
            Ok(())
        })?;
        Ok(())
    }

    /// Removes the identities of subjects that are gone.
    pub fn prune(&mut self, gone: &[Subject]) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut released = Vec::new();
        for &s in gone {
            released.extend(write(&tx, s, None)?);
        }
        commit(tx, &self.faults)?;
        self.cleanup(released);
        Ok(())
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

    /// Looks up authored images by name. `None` is a name this store could
    /// not have written.
    pub fn locate(&self, names: Vec<String>) -> Vec<(String, Option<PathBuf>)> {
        names
            .into_iter()
            .map(|name| {
                let file = image_path(&self.dir, &name);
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

/// Adopts cover choices an earlier build kept in its workspace file, for
/// subjects that have no choice yet, into the identity tables `tx` writes.
/// An image a choice names must be in `artwork`; its row records the digest
/// of its content. Only the historical profile conversion calls this.
pub fn adopt_workspace_choices(
    tx: &Transaction,
    choices: &Choices,
    artwork: &Path,
) -> Result<usize> {
    let mut adopted = 0;
    for (subject, identity) in choices.iter() {
        let (k, id) = kind(subject);
        if tx
            .prepare_cached("SELECT 1 FROM identities WHERE kind = ?1 AND subject = ?2")?
            .exists(params![k, id])?
        {
            continue;
        }
        if let Some(name) = identity.image() {
            let path = image_path(artwork, name)
                .with_context(|| format!("The workspace names an invalid cover file {name}"))?;
            let bytes = std::fs::read(&path)
                .with_context(|| format!("The workspace's cover {name} is missing"))?;
            let reclaimed: Option<bool> = tx
                .query_row(
                    "SELECT reclaimed FROM images WHERE file = ?1",
                    [name],
                    |r| r.get(0),
                )
                .optional()?;
            match reclaimed {
                Some(true) => anyhow::bail!("The workspace's cover {name} was reclaimed"),
                Some(false) => {}
                None => {
                    tx.execute(
                        "INSERT INTO images(file, digest) VALUES(?1, ?2)",
                        params![name, digest(&bytes)],
                    )?;
                }
            }
        }
        write(tx, subject, Some(identity))?;
        adopted += 1;
    }
    Ok(adopted)
}

type Job = Box<dyn FnOnce(Result<&mut Ledger>) + Send>;

/// The store's thread. Dropping the last handle lets it finish the jobs
/// already sent and stop.
#[derive(Clone)]
pub struct Handle(async_channel::Sender<Job>);

impl Handle {
    pub fn spawn(catalog: &crate::store::Handle) -> Self {
        let library = catalog.path().to_owned();
        let path = library.clone();
        let dir = crate::schema::artwork_beside(&library);
        let identity_path = path.clone();
        let image_dir = dir.clone();
        // Submit synchronously during installation. A later delete, restore or
        // two-writer playlist copy cannot overtake the reclamation decision.
        let maintenance = catalog.when_alone(move |_| {
            let mut ledger = Ledger::open_session(&identity_path, image_dir)?;
            ledger.maintain(Ledger::prune_unlisted);
            Ok(ledger)
        });
        let (tx, rx) = async_channel::unbounded::<Job>();
        std::thread::Builder::new()
            .name("dekzer-identities".into())
            .spawn(move || {
                let opened = match futures_lite::future::block_on(maintenance) {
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
