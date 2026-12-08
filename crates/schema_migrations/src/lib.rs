//! The SQLite migration mechanism Dekzer's stores share.
//!
//! A store declares its [`Schema`]: an `application_id` and an ordered list of
//! numbered [`Migration`]s whose number is the schema version. Opening a store
//! first [inspects](Schema::inspect) it without writing, then creates it by
//! running every migration from `0001`, accepts it when it is current, or
//! refuses it unchanged. Each store owns its migrations, invariants and
//! preservation checks; this crate owns only the mechanism.
//!
//! Each migration runs in its own `BEGIN IMMEDIATE` transaction that also
//! checks foreign keys, sets `user_version` and appends to `schema_history`,
//! so an interrupted run leaves the store at a valid earlier version.
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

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
    /// and whether it holds any schema. Only reads.
    pub fn inspect(&self, db: &Connection) -> Result<State> {
        let application_id: u32 =
            db.pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0))? as u32;
        let version: u32 =
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? as u32;
        let empty: bool =
            db.query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                r.get(0)
            })?;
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

    /// Accepts a current store, creates one in an empty database, and refuses
    /// everything else without writing. Older stores are refused too: until
    /// public distribution they are upgraded only on a copy, with
    /// [`Schema::upgrade`], by an explicit conversion.
    pub fn open(&self, db: &mut Connection, application_version: &str) -> Result<()> {
        match self.inspect(db)? {
            State::Current => return Ok(()),
            State::Empty => {}
            state => bail!(self.refusal(state)),
        }
        // Two connections may create a new profile at once. Each migration
        // re-reads the version under the write lock and skips what the other
        // connection already applied.
        self.run(db, 0, application_version)
    }

    /// Runs the migrations after the store's current version. Used for an
    /// empty store and for upgrading a copy; never on an open path for a
    /// store another process may use.
    pub fn upgrade(&self, db: &mut Connection, application_version: &str) -> Result<()> {
        let from = match self.inspect(db)? {
            State::Empty => 0,
            State::Older(version) => version,
            State::Current => return Ok(()),
            state => bail!(self.refusal(state)),
        };
        self.run(db, from, application_version)
    }

    fn run(&self, db: &mut Connection, from: u32, application_version: &str) -> Result<()> {
        self.check_chain()?;
        for migration in self.migrations.iter().filter(|m| m.version > from) {
            self.apply(db, migration, application_version)
                .with_context(|| {
                    format!(
                        "Apply {} migration {:04}_{}",
                        self.store, migration.version, migration.name
                    )
                })?;
        }
        Ok(())
    }

    fn apply(&self, db: &mut Connection, m: &Migration, application_version: &str) -> Result<()> {
        if m.rebuilds {
            db.pragma_update(None, "foreign_keys", false)?;
        } else {
            db.pragma_update(None, "foreign_keys", true)?;
        }
        let result = (|| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Another connection may have applied it while this one waited.
            let current: u32 =
                tx.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? as u32;
            let application_id =
                tx.pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0))? as u32;
            ensure!(
                application_id == 0 || application_id == self.application_id,
                "{}",
                self.refusal(State::Foreign {
                    application_id,
                    version: current
                })
            );
            if current >= m.version {
                return Ok(());
            }
            ensure!(
                current == m.version - 1,
                "The {} store is at version {current}, not {}",
                self.store,
                m.version - 1
            );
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
            tx.commit()?;
            Ok(())
        })();
        if m.rebuilds {
            db.pragma_update(None, "foreign_keys", true)?;
        }
        result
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

#[cfg(test)]
mod tests;
