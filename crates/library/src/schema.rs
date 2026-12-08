//! The library store's identity and migration chain.
//!
//! The library holds personal data, the index personal data refers to, and
//! authored identities, so data that must commit together lives in one file.
//! A store this build cannot open, including one from before the clean
//! baseline, is refused unchanged; [`verify`] proves what a conversion or an
//! upgrade must preserve.
use anyhow::{Result, ensure};
use rusqlite::Connection;
use schema_migrations::{Migration, Schema, State};
use std::path::{Path, PathBuf};

pub mod verify;

/// The store's permanent file name in a profile directory.
pub const FILE_NAME: &str = "dekzer-library.sqlite3";
/// `DZLB`.
pub const APPLICATION_ID: u32 = 0x445A_4C42;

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

/// Opens nothing and writes nothing: confirms that a connection another
/// owner opened is a current library store.
pub(crate) fn require_current(db: &Connection) -> Result<()> {
    let state = SCHEMA.inspect(db)?;
    ensure!(state == State::Current, "{}", SCHEMA.refusal(state));
    Ok(())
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
