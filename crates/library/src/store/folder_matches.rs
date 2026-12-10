//! Folders that contain an indexed track matching a filter, with every
//! ancestor up to the registered collection. The set is immutable and kept in
//! a temporary file, so a large library costs little memory. Build it on a
//! worker; page lookups read it there too.
use super::{RootId, Store, path_key};
use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use std::path::Path;
use tempfile::TempPath;

pub struct FolderMatches {
    file: TempPath,
}

impl FolderMatches {
    pub fn build(store: &Store, root: Option<RootId>, search: &str) -> Result<Self> {
        let file = tempfile::NamedTempFile::new()?.into_temp_path();
        let db = Connection::open(&file)?;
        db.execute_batch(
            "PRAGMA journal_mode=OFF; PRAGMA cache_size=-2048;
            CREATE TABLE folders(path TEXT PRIMARY KEY) WITHOUT ROWID; BEGIN",
        )?;
        {
            let mut insert = db.prepare("INSERT OR IGNORE INTO folders VALUES(?)")?;
            store.visit_matching_folders(root, search, |folder| {
                for ancestor in folder.ancestors() {
                    if insert.execute([path_key(ancestor)])? == 0 {
                        break;
                    }
                }
                Ok(())
            })?;
        }
        db.execute_batch("COMMIT")?;
        Ok(Self { file })
    }

    /// A read-only view for one batch of lookups.
    pub fn reader(&self) -> Result<FolderMatchReader> {
        Ok(FolderMatchReader(Connection::open_with_flags(
            &self.file,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?))
    }
}

pub struct FolderMatchReader(Connection);

impl FolderMatchReader {
    pub fn contains(&self, folder: &Path) -> Result<bool> {
        Ok(self
            .0
            .prepare_cached("SELECT 1 FROM folders WHERE path=?")?
            .exists([path_key(folder)])?)
    }
}
