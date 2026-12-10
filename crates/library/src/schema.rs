//! The library store's identity and migration chain.
//!
//! The library holds personal data, the index personal data refers to, and
//! authored identities, so data that must commit together lives in one file.
//! A store this build cannot open is refused unchanged; [`verify`] proves
//! what an upgrade must preserve.
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags};
use schema_migrations::{Migration, Schema, State};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub mod verify;

/// The store's permanent file name in a profile directory.
pub const FILE_NAME: &str = "dekzer-library.sqlite3";
/// Library generation 2 (DZL2).
pub const APPLICATION_ID: u32 = 0x445A_4C32;

pub const SCHEMA: Schema = Schema {
    store: "library",
    application_id: APPLICATION_ID,
    migrations: &[Migration {
        version: 1,
        name: "initial",
        sql: include_str!("../migrations/0001_initial.sql"),
        rebuilds: false,
    }],
};

/// The library store in a profile directory.
pub fn database(profile: &Path) -> PathBuf {
    profile.join(FILE_NAME)
}

/// Authored images the library owns, relative to the profile so it can move.
pub fn artwork(profile: &Path) -> PathBuf {
    profile.join("Library").join("Artwork")
}

/// The authored-image folder beside a library store.
pub fn artwork_beside(database: &Path) -> PathBuf {
    artwork(database.parent().unwrap_or(Path::new("")))
}

/// How long a connection waits for another writer before it fails.
const BUSY: Duration = Duration::from_secs(5);

/// Opens the library store at `path` for writing, creating it when there is
/// none. Every writing connection enforces foreign keys and commits with full
/// durability in write-ahead-log mode.
pub(crate) fn open_writer(path: &Path) -> Result<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let db = SCHEMA.open_file(path, env!("CARGO_PKG_VERSION"))?;
    db.busy_timeout(BUSY)?;
    db.execute_batch("PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;")?;
    Ok(db)
}

/// Opens an existing library store for writing; refuses a missing one.
pub(crate) fn open_existing_writer(path: &Path) -> Result<Connection> {
    let state = SCHEMA.admit(path)?;
    ensure!(state == State::Current, "{}", SCHEMA.refusal(state));
    open_writer(path)
}

/// Opens an existing, current library store for reading only.
pub(crate) fn open_reader(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(BUSY)?;
    let state = SCHEMA.inspect(&db)?;
    ensure!(state == State::Current, "{}", SCHEMA.refusal(state));
    Ok(db)
}

pub(crate) fn catalog_instance(db: &Connection) -> Result<[u8; 16]> {
    Ok(db.query_row(
        "SELECT instance FROM catalog_identity WHERE id=1",
        [],
        |row| row.get(0),
    )?)
}

#[cfg(test)]
mod tests;
