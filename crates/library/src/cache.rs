//! Rebuildable data only. The versioned database can be removed independently
//! of the workspace and queue. Paths use the OS encoding without lossy conversion.
mod cue_sources;
mod thumbnails;
use crate::library::Track;
pub use cue_sources::CueSource;
use rusqlite::{Connection, params};
use std::{fs, path::Path, time::UNIX_EPOCH};
pub use thumbnails::RgbaPixels;

pub struct Cache(pub(crate) Connection);

/// A file stamp: byte length and modification time. A cheap change hint for
/// caches, not content evidence. A rewrite that keeps both passes it; anything
/// durable rechecks a content revision.
#[derive(Debug, Clone, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Stamp {
    pub bytes: i64,
    pub modified: i64,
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

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct Revision {
    pub stamp: Stamp,
    pub object: Option<crate::store::NativeFile>,
    /// File metadata change time also changes when an editor restores the
    /// previous modification time after replacing bytes in place.
    changed: Option<i64>,
}

impl Revision {
    pub fn read(path: &Path) -> Option<Self> {
        Self::from_file(&fs::File::open(path).ok()?)
    }
    pub fn from_file(file: &fs::File) -> Option<Self> {
        Some(Self {
            stamp: Stamp::from_metadata(&file.metadata().ok()?)?,
            object: crate::store::NativeFile::of(file),
            changed: change_time(file),
        })
    }
}

#[cfg(windows)]
fn change_time(file: &fs::File) -> Option<i64> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{FILE_BASIC_INFO, FileBasicInfo, GetFileInformationByHandleEx},
    };
    let mut info = FILE_BASIC_INFO::default();
    // The handle and the sized output buffer remain valid throughout this call.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileBasicInfo,
            (&mut info as *mut FILE_BASIC_INFO).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    }
    .ok()?;
    Some(info.ChangeTime)
}
#[cfg(unix)]
fn change_time(file: &fs::File) -> Option<i64> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata().ok()?;
    m.ctime()
        .checked_mul(1_000_000_000)?
        .checked_add(m.ctime_nsec())
}

/// The cache's file. A cache with another layout is a new file.
pub(crate) const DATABASE: &str = "music-cache-v4.sqlite3";
/// Earlier cache files, reclaimed when the current one opens. Nothing else
/// in the folder is touched.
const PREVIOUS: [&str; 3] = [
    "music-cache-v1.sqlite3",
    "music-cache-v2.sqlite3",
    "music-cache-v3.sqlite3",
];

/// Removes recognized earlier cache files and their journals. A file another
/// process still holds stays until a later start.
fn reclaim_previous(dir: &Path) {
    for name in PREVIOUS {
        for suffix in ["", "-wal", "-shm"] {
            let _ = fs::remove_file(dir.join(format!("{name}{suffix}")));
        }
    }
}

impl Cache {
    pub fn open(dir: &Path) -> anyhow::Result<Self> {
        fs::create_dir_all(dir)?;
        reclaim_previous(dir);
        let db = Connection::open(dir.join(DATABASE))?;
        db.busy_timeout(std::time::Duration::from_millis(200))?;
        db.execute_batch("PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS thumbnail_rgba_v1(
                id INTEGER PRIMARY KEY, digest BLOB NOT NULL, edge INTEGER NOT NULL,
                width INTEGER NOT NULL, height INTEGER NOT NULL, rgba BLOB NOT NULL,
                UNIQUE(digest,edge));
            CREATE TABLE IF NOT EXISTS audio_tags(path BLOB PRIMARY KEY, bytes INTEGER, modified INTEGER, data BLOB) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS catalog_verification(path BLOB PRIMARY KEY, witness BLOB NOT NULL, container BLOB NOT NULL) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS cue_sources(sheet BLOB, sheet_bytes INTEGER, sheet_modified INTEGER,
                path BLOB, bytes INTEGER, modified INTEGER, rate INTEGER, frames INTEGER, stream INTEGER, PRIMARY KEY(sheet,path)) WITHOUT ROWID;")?;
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
        // Older tag payloads kept only the first artist field.
        let (2, object, track): (u8, crate::store::NativeFile, Track) =
            serde_json::from_slice(&bytes).ok()?
        else {
            return None;
        };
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
                serde_json::to_vec(&(2u8, object, track))?
            ])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opening_the_current_cache_reclaims_only_recognized_earlier_files() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "music-cache-v1.sqlite3",
            "music-cache-v2.sqlite3",
            "music-cache-v2.sqlite3-wal",
        ] {
            fs::write(dir.path().join(name), b"previous cache").unwrap();
        }
        let other = dir.path().join("music-cache-v0.sqlite3");
        fs::write(&other, b"unrecognized").unwrap();
        drop(Cache::open(dir.path()).unwrap());
        let mut names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| !n.starts_with(DATABASE))
            .collect();
        names.sort();
        assert_eq!(names, ["music-cache-v0.sqlite3"]);
        assert!(dir.path().join(DATABASE).exists());
    }
}
