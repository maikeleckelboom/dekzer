//! The SQLite migration mechanism Dekzer's stores share.
//!
//! A store declares its [`Schema`]: an `application_id` and an ordered list of
//! numbered [`Migration`]s whose number is the schema version. Opening a store
//! first [inspects](Schema::inspect) it through a read-only connection, then
//! creates it by running every migration from `0001`, accepts it when it is
//! current, or refuses it unchanged. Each store owns its migrations,
//! invariants and preservation checks; this crate owns only the mechanism.
//!
//! A new store is created in one `BEGIN IMMEDIATE` transaction, so every
//! other connection sees it empty or current. An [upgrade](Schema::upgrade)
//! runs each migration in its own transaction, so an interrupted upgrade
//! leaves the store at a valid earlier version. Every transaction checks
//! foreign keys, sets `user_version` and appends to `schema_history`.
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    path::Path,
    time::{Duration, Instant},
};

pub mod view;

/// One numbered schema change.
#[derive(Clone, Copy, Debug)]
pub struct Migration {
    /// The schema version this migration produces, counted from 1.
    pub version: u32,
    /// The snake_case description from the file name.
    pub name: &'static str,
    pub sql: &'static str,
    /// The migration rebuilds a table. Foreign keys are then disabled outside
    /// its transaction and an empty `foreign_key_check` is required before
    /// commit, following SQLite's rebuild procedure.
    pub rebuilds: bool,
}

impl Migration {
    /// The digest of the migration's SQL, recorded in `schema_history` and
    /// compared with a checked-in list once the migration is immutable.
    pub fn digest(&self) -> String {
        hex(&Sha256::digest(self.sql.as_bytes()))
    }
}

/// What a database is, read without writing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// No schema at all: a new store may be created here.
    Empty,
    /// This store at the version this build writes.
    Current,
    /// This store at an earlier version of its chain.
    Older(u32),
    /// This store written by a later build.
    Newer(u32),
    /// Another kind of database, or a historical store that predates the
    /// clean baseline.
    Foreign { application_id: u32, version: u32 },
}

/// A store's identity and migration chain.
#[derive(Clone, Copy, Debug)]
pub struct Schema {
    /// The store's display name in refusals, such as "library".
    pub store: &'static str,
    pub application_id: u32,
    pub migrations: &'static [Migration],
}

const HISTORY: &str = "CREATE TABLE IF NOT EXISTS schema_history(
    version INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    digest TEXT NOT NULL,
    application_version TEXT NOT NULL,
    applied_at INTEGER NOT NULL
) STRICT;";

impl Schema {
    /// The version this build writes.
    pub fn version(&self) -> u32 {
        self.migrations.last().map_or(0, |m| m.version)
    }

    /// Classifies the database from its `application_id`, `user_version`
    /// and whether it holds any schema, all read by one statement and so from
    /// one snapshot. Only reads, but a writable connection's first read rolls
    /// back a hot journal: inspect a file through [`Schema::admit`].
    pub fn inspect(&self, db: &Connection) -> Result<State> {
        let (application_id, version, empty) = db.query_row(
            "SELECT (SELECT application_id FROM pragma_application_id),
                    (SELECT user_version FROM pragma_user_version),
                    NOT EXISTS(SELECT 1 FROM sqlite_schema)",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)? as u32,
                    r.get::<_, i64>(1)? as u32,
                    r.get(2)?,
                ))
            },
        )?;
        Ok(if application_id == 0 && version == 0 && empty {
            State::Empty
        } else if application_id != self.application_id || version == 0 {
            State::Foreign {
                application_id,
                version,
            }
        } else if version == self.version() {
            State::Current
        } else if version < self.version() {
            State::Older(version)
        } else {
            State::Newer(version)
        })
    }

    /// Classifies the database file at `path` through a read-only
    /// connection, which never recovers an interrupted transaction: a file
    /// that needs recovery fails to read and stays unchanged. A missing file
    /// is [`State::Empty`]. Reading a database in write-ahead-log mode may
    /// create its empty `-wal` and `-shm` files, never its content.
    pub fn admit(&self, path: &Path) -> Result<State> {
        if !path.try_exists()? {
            return Ok(State::Empty);
        }
        let unreadable = || {
            format!(
                "The {} store at {} could not be read without changing it. It was left unchanged.",
                self.store,
                path.display()
            )
        };
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(unreadable)?;
        self.inspect(&db).with_context(unreadable)
    }

    /// Opens the store at `path` for writing, creating it when the file is
    /// missing or empty. The file is [admitted](Schema::admit) before any
    /// writable connection reads it; anything but an empty or current store
    /// is refused unchanged. An accepted store uses write-ahead logging,
    /// which a new store gets before its schema, so an interrupted creation
    /// leaves it empty.
    pub fn open_file(&self, path: &Path, application_version: &str) -> Result<Connection> {
        match self.admit(path)? {
            State::Empty | State::Current => {}
            state => bail!(self.refusal(state)),
        }
        let mut db = Connection::open(path)?;
        let journal = write_ahead_logging(&db)?;
        ensure!(
            journal == "wal",
            "The {} store needs write-ahead logging",
            self.store
        );
        self.open(&mut db, application_version)?;
        Ok(db)
    }

    /// Accepts a current store, creates one in an empty database, and refuses
    /// everything else without writing. Older stores are refused too: until
    /// public distribution they are upgraded only on a copy, with
    /// [`Schema::upgrade`]. Connections to a file come from
    /// [`Schema::open_file`].
    pub fn open(&self, db: &mut Connection, application_version: &str) -> Result<()> {
        match self.inspect(db)? {
            State::Current => Ok(()),
            State::Empty => self.create(db, application_version),
            state => bail!(self.refusal(state)),
        }
    }

    /// Runs every migration in one transaction. Several connections may
    /// create a new profile at once: each classifies the store again under
    /// the write lock, and one that finds it current leaves it alone. A
    /// chain that declares a rebuild is created with foreign keys disabled
    /// outside the transaction, like the rebuild itself.
    fn create(&self, db: &mut Connection, application_version: &str) -> Result<()> {
        self.check_chain()?;
        let rebuilds = self.migrations.iter().any(|m| m.rebuilds);
        db.pragma_update(None, "foreign_keys", !rebuilds)?;
        let result = (|| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            match self.inspect(&tx)? {
                State::Empty => {}
                State::Current => return Ok(()),
                state => bail!(self.refusal(state)),
            }
            for migration in self.migrations {
                self.step(&tx, migration, application_version)?;
            }
            tx.commit()?;
            Ok(())
        })();
        if rebuilds {
            db.pragma_update(None, "foreign_keys", true)?;
        }
        result
    }

    /// Runs the migrations after the store's current version, each in its
    /// own transaction. Used for upgrading a copy; never on an open path for
    /// a store another process may use.
    pub fn upgrade(&self, db: &mut Connection, application_version: &str) -> Result<()> {
        let from = match self.inspect(db)? {
            State::Empty => return self.create(db, application_version),
            State::Older(version) => version,
            State::Current => return Ok(()),
            state => bail!(self.refusal(state)),
        };
        self.check_chain()?;
        for migration in self.migrations.iter().filter(|m| m.version > from) {
            self.apply(db, migration, application_version)?;
        }
        Ok(())
    }

    fn apply(&self, db: &mut Connection, m: &Migration, application_version: &str) -> Result<()> {
        db.pragma_update(None, "foreign_keys", !m.rebuilds)?;
        let result = (|| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let state = self.inspect(&tx)?;
            ensure!(
                state == State::Older(m.version - 1),
                "The {} store is {state:?}, not at version {}",
                self.store,
                m.version - 1
            );
            self.step(&tx, m, application_version)?;
            tx.commit()?;
            Ok(())
        })();
        if m.rebuilds {
            db.pragma_update(None, "foreign_keys", true)?;
        }
        result
    }

    /// Applies one migration inside `tx` and records it.
    fn step(&self, tx: &Transaction, m: &Migration, application_version: &str) -> Result<()> {
        (|| {
            tx.execute_batch(m.sql)?;
            let violations: i64 =
                tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                    r.get(0)
                })?;
            ensure!(violations == 0, "{violations} foreign key violations");
            tx.execute_batch(HISTORY)?;
            tx.execute(
                "INSERT INTO schema_history(version,name,digest,application_version,applied_at)
                 VALUES(?1,?2,?3,?4,unixepoch())",
                params![m.version, m.name, m.digest(), application_version],
            )?;
            tx.pragma_update(None, "application_id", self.application_id as i64)?;
            tx.pragma_update(None, "user_version", m.version as i64)?;
            Ok(())
        })()
        .with_context(|| format!("Apply {} migration {:04}_{}", self.store, m.version, m.name))
    }

    fn check_chain(&self) -> Result<()> {
        for (index, m) in self.migrations.iter().enumerate() {
            ensure!(
                m.version as usize == index + 1,
                "The {} migrations are not numbered consecutively from 1",
                self.store
            );
        }
        Ok(())
    }

    /// The message shown when a store is refused. Refusal leaves it unchanged.
    pub fn refusal(&self, state: State) -> String {
        let store = self.store;
        let current = self.version();
        match state {
            State::Older(version) => format!(
                "The {store} store has schema {version}, older than this build's schema {current}. \
                 It was left unchanged; upgrade a copy."
            ),
            State::Newer(version) => format!(
                "The {store} store has schema {version}, written by a later build than this one \
                 (schema {current}). It was left unchanged."
            ),
            State::Foreign { .. } => format!(
                "This file is not a {store} store this build can open. It was left unchanged."
            ),
            State::Empty | State::Current => format!("The {store} store can be opened."),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// How long opening a store waits for concurrent connections, like the
/// busy timeout that `rusqlite` gives every connection.
const SWITCH_TIMEOUT: Duration = Duration::from_secs(5);

/// Switches a connection to write-ahead logging and returns the resulting
/// mode. While several connections create one store, a switch can find
/// another connection mid-switch. SQLite then answers `SQLITE_BUSY` at once,
/// without its busy handler, because the waiting connection already holds a
/// shared lock. The switch is retried until [`SWITCH_TIMEOUT`].
fn write_ahead_logging(db: &Connection) -> Result<String> {
    let deadline = Instant::now() + SWITCH_TIMEOUT;
    loop {
        match db.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0)) {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(2));
            }
            result => return Ok(result?),
        }
    }
}

#[cfg(test)]
mod tests;
