//! Rebuildable data only. The versioned database can be removed independently
//! of the workspace and queue. Paths use the OS encoding without lossy conversion.
use crate::library::Track;
use rusqlite::{Connection, params};
use std::{fs, path::Path, time::UNIX_EPOCH};

pub struct Cache(pub(crate) Connection);

#[derive(Debug, Clone, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Stamp {
    pub(crate) bytes: i64,
    pub(crate) modified: i64,
}
impl Stamp {
    pub fn read(path: &Path) -> Option<Self> {
        Self::from_metadata(&fs::metadata(path).ok()?)
    }
    pub fn from_metadata(m: &fs::Metadata) -> Option<Self> {
        Self::from_parts(m.len(), m.modified().ok()?)
    }
    pub(crate) fn from_parts(bytes: u64, modified: std::time::SystemTime) -> Option<Self> {
        Some(Self {
            bytes: bytes.try_into().ok()?,
            modified: modified
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_nanos()
                .try_into()
                .ok()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub stamp: Stamp,
    pub object: Option<crate::store::NativeFile>,
}

impl Revision {
    pub fn read(path: &Path) -> Option<Self> {
        let file = fs::File::open(path).ok()?;
        Some(Self {
            stamp: Stamp::from_metadata(&file.metadata().ok()?)?,
            object: crate::store::NativeFile::of(&file),
        })
    }
}
pub(crate) const DATABASE: &str = "music-cache-v2.sqlite3";

impl Cache {
    pub fn open(dir: &Path) -> anyhow::Result<Self> {
        fs::create_dir_all(dir)?;
        let mut db = Connection::open(dir.join(DATABASE))?;
        db.busy_timeout(std::time::Duration::from_millis(200))?;
        db.execute_batch("PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS audio_tags(path BLOB PRIMARY KEY, bytes INTEGER, modified INTEGER, data BLOB) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS wave_evidence(path BLOB, requested BLOB, size INTEGER, modified INTEGER,
                volume INTEGER, object INTEGER, data BLOB, UNIQUE(path,requested));
            CREATE TABLE IF NOT EXISTS disc_sources(sheet BLOB, sheet_bytes INTEGER, sheet_modified INTEGER,
                path BLOB, bytes INTEGER, modified INTEGER, rate INTEGER, frames INTEGER, stream INTEGER, PRIMARY KEY(sheet,path)) WITHOUT ROWID;")?;
        let has_stream = |db: &Connection| {
            db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('disc_sources') WHERE name='stream')",
            [], |row| row.get::<_, bool>(0))
        };
        if !has_stream(&db)? {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if !has_stream(&tx)? {
                tx.execute("ALTER TABLE disc_sources ADD COLUMN stream INTEGER", [])?;
            }
            tx.commit()?;
        }
        Ok(Self(db))
    }
    pub fn tags(&self, path: &Path, stamp: &Stamp) -> Option<Track> {
        let bytes: Vec<u8> = self
            .0
            .prepare_cached("SELECT data FROM audio_tags WHERE path=? AND bytes=? AND modified=?")
            .ok()?
            .query_row(
                params![
                    path.as_os_str().as_encoded_bytes(),
                    stamp.bytes,
                    stamp.modified
                ],
                |r| r.get(0),
            )
            .ok()?;
        let (object, track): (crate::store::NativeFile, Track) =
            serde_json::from_slice(&bytes).ok()?;
        let revision = Revision::read(path)?;
        (revision.stamp == *stamp && revision.object == Some(object)).then_some(track)
    }
    pub fn store_tags(&self, track: &Track, revision: &Revision) -> anyhow::Result<()> {
        if Revision::read(&track.source).as_ref() != Some(revision) {
            return Ok(());
        }
        let stamp = &revision.stamp;
        let Some(object) = revision.object else {
            return Ok(());
        };
        self.0
            .prepare_cached("INSERT OR REPLACE INTO audio_tags VALUES(?,?,?,?)")?
            .execute(params![
                track.source.as_os_str().as_encoded_bytes(),
                stamp.bytes,
                stamp.modified,
                serde_json::to_vec(&(object, track))?
            ])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opening_the_current_cache_leaves_previous_files_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let previous = dir.path().join("music-cache-v1.sqlite3");
        fs::write(&previous, b"previous cache").unwrap();
        drop(Cache::open(dir.path()).unwrap());
        assert_eq!(fs::read(previous).unwrap(), b"previous cache");
        assert!(dir.path().join(DATABASE).exists());
    }
}
