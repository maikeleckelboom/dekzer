//! Dekzer's persistent music library.
//!
//! The database holds three kinds of data with different lifetimes:
//!
//! - **Identities.** Physical files (audio sources and CUE sheets) and the
//!   logical tracks anchored on them. A whole file is one track; a CUE sheet
//!   anchors one track per authored chapter and per pre-track audio item. A track
//!   is identified by its anchor, part and source-frame slice, independently of title or
//!   sort order, and keeps its identity when its file is missing.
//! - **Index metadata.** Titles, albums, durations, search keys and
//!   availability, refreshed by every scan.
//! - **User-owned data.** Likes, ratings and playlists. They reference tracks
//!   with `ON DELETE RESTRICT`, so no scan or cleanup can remove a track the
//!   listener still refers to.
//!
//! Rebuildable analysis (parsed sheets, tags, waveform peaks) stays in
//! [`crate::cache`]. Deleting that cache never touches this database.
use crate::library::Track;
use anyhow::{Context, Result, ensure};
use media_core::{AudioRevision, ContainerRevision, VerifiedSource};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

pub mod analysis_requests;
pub mod artist_credits;
pub mod artwork;
pub use artwork::{PictureSource, PictureSources};
pub mod artwork_edits;

pub mod edits;
pub use edits::{Direction, MAX_EDIT_BYTES};
pub mod catalog_owners;
mod folder_matches;
mod identity;
mod index;
pub mod listening;
pub mod markers;
pub mod organization;
mod picture;
mod playlist_edits;
mod playlists;
pub mod query;
pub mod registrations;
pub mod search;
pub mod session;
#[cfg(test)]
mod tests;
mod worker;
#[cfg(test)]
mod workloads;

pub use artist_credits::{ArtistId, ArtistRow};
pub use artwork::ReleaseCoverCandidate;
pub use folder_matches::{FolderMatchReader, FolderMatches};
pub use identity::NativeFile;
#[cfg(any(test, feature = "test-support"))]
pub use index::index_root;
pub use index::{Progress, ScanCounts, ScanMode, Summary, scan_root};
pub use picture::{PictureLocator, VerifiedImage};
pub use query::{DiscRow, DiscStructure, Order, Query, Scope, Term};
pub use worker::{Canceled, Handle, Ticket, is_canceled};

/// Declares the identity of a library row. A value is created only from that
/// row, or from a listing key that carries the row value.
macro_rules! row_identity {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(i64);

        impl $name {
            /// The row value, for listing keys, element identities and diagnostics.
            pub fn get(self) -> i64 {
                self.0
            }
            /// The row named by a listing key.
            pub const fn from_key(key: i64) -> Self {
                Self(key)
            }
            /// The rows named by listing keys, in order.
            pub fn from_keys(keys: &[i64]) -> Vec<Self> {
                keys.iter().copied().map(Self::from_key).collect()
            }
        }

        impl rusqlite::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                self.0.to_sql()
            }
        }

        impl rusqlite::types::FromSql for $name {
            fn column_result(
                value: rusqlite::types::ValueRef<'_>,
            ) -> rusqlite::types::FromSqlResult<Self> {
                i64::column_result(value).map(Self)
            }
        }
    };
}

row_identity!(
    /// A Track in the library: stable across rescans, edits and verified moves.
    TrackId
);
row_identity!(
    /// One occurrence of a Track in a playlist. A playlist may list a Track
    /// more than once; each occurrence keeps its own entry.
    EntryId
);
pub type RootId = i64;
pub type PlaylistId = i64;
/// An indexed disc: the row a scan builds for one CUE program or one group of
/// tagged files. Navigation binds to it; a rescan may renumber it, so durable
/// subjects use the disc's catalog owner instead.
pub type DiscId = i64;

/// One entry of one playlist, as a queue or a reveal refers to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistOccurrence {
    pub playlist: PlaylistId,
    pub entry: EntryId,
}

/// A path key: the path lexically normalized (`.` and `..` resolved without
/// touching the file system) and, on Windows, lowercased with Rust's Unicode
/// lowercase mapping, which is neither full case folding nor NTFS's own
/// upcase table. Equal keys name the
/// same location in the usual case. They do not prove the same file: links,
/// junctions, short names and case-sensitive folders can differ. Identity is
/// decided by [`NativeFile`] and content revisions.
pub fn path_key(path: &Path) -> String {
    let mut normal = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            c => normal.push(c.as_os_str()),
        }
    }
    let text = normal.to_string_lossy();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

/// Whether two paths have the same [`path_key`]. A lexical comparison only.
pub fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Finds a track met while browsing a folder, by the files it plays from.
/// `chapter` is the CUE track number, or 0 for a whole file or pre-track audio.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Locator {
    anchor: String,
    source: String,
    chapter: u8,
    start: Option<i64>,
    end: Option<i64>,
}
impl Locator {
    pub fn of(t: &Track) -> Self {
        match &t.cue {
            Some(d) => Self {
                anchor: path_key(&d.sheet),
                source: path_key(&t.source),
                chapter: d.number,
                start: Some(d.start_tick as i64),
                end: d.end_tick.map(|tick| tick as i64),
            },
            None => {
                let key = path_key(&t.source);
                Self {
                    anchor: key.clone(),
                    source: key,
                    chapter: 0,
                    start: None,
                    end: None,
                }
            }
        }
    }
}

/// A catalog ID is authoritative once assigned. A locator can discover an
/// ID only for a track that does not already have one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TrackLookup {
    Id(TrackId),
    Locator(Locator),
}

impl From<&Track> for TrackLookup {
    fn from(track: &Track) -> Self {
        track
            .library_id
            .map_or_else(|| Self::Locator(Locator::of(track)), Self::Id)
    }
}

/// The listener's marks on a track. Rating 0 means unrated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    pub liked: bool,
    pub rating: u8,
}

/// A row of a library view: a track, or a playlist entry of one.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// The track id, or the playlist entry id in a playlist.
    pub key: i64,
    pub id: TrackId,
    pub performer_artist: Option<ArtistId>,
    pub track: Arc<Track>,
    pub disc: Option<DiscId>,
    /// False when the last scan could not find the track or its source.
    pub available: bool,
    pub root: Option<RootId>,
    pub source_root: Option<RootId>,
    source_id: i64,
    anchor_id: i64,
    part: i64,
    sheet_revision: Option<[u8; 32]>,
    container: Option<[u8; 32]>,
    audio_scheme: Option<String>,
    audio: Option<[u8; 32]>,
}

impl Row {
    pub fn registered_id(&self) -> Option<TrackId> {
        (self.root.is_some() && self.source_root.is_some()).then_some(self.id)
    }

    pub fn catalog_preview(&self) -> Option<analysis_core::CatalogPreview> {
        Some(analysis_core::CatalogPreview::new(
            self.audio_scheme.as_deref()?,
            self.audio?,
            self.track.analysis_span(),
        ))
    }

    /// Resolve embedded artwork again when the recorded audio file changes.
    pub fn cover_revision(&self, listing: u64) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        self.container.hash(&mut hash);
        if self.container.is_none() {
            listing.hash(&mut hash);
        }
        hash.finish()
    }
}

pub use analysis_requests::bindings::Bindings as AnalysisBindings;

/// Per-page observations for sources outside the registered scanner.
#[derive(Default)]
pub struct DetachedFiles {
    audio: std::collections::HashMap<PathBuf, Option<(ContainerRevision, AudioRevision)>>,
    sheets: std::collections::HashMap<PathBuf, std::collections::HashSet<Locator>>,
}
impl DetachedFiles {
    const PAGE: usize = 500;

    pub fn available(&mut self, row: &Row) -> bool {
        if row.source_root.is_none() {
            if row.container.is_none() && (row.audio_scheme.is_none() || row.audio.is_none()) {
                return false;
            }
            // Bulk actions can span several SQL pages. Keep only a page of
            // observations, and release the input pin before checking the next row.
            if self.audio.len() >= Self::PAGE && !self.audio.contains_key(&row.track.source) {
                self.audio.clear();
            }
            let observation = self
                .audio
                .entry(row.track.source.clone())
                .or_insert_with(|| {
                    let source = VerifiedSource::open(&row.track.source).ok()?;
                    Some((source.revision(), source.audio_revision()))
                });
            let Some((container, audio)) = observation else {
                return false;
            };
            if row.container.as_ref() != Some(container.as_bytes())
                && (row.audio_scheme.as_deref() != Some(audio.scheme())
                    || row.audio.as_ref() != Some(audio.as_bytes()))
            {
                return false;
            }
        }
        if row.root.is_none()
            && let Some(d) = &row.track.cue
        {
            if self.sheets.len() >= Self::PAGE && !self.sheets.contains_key(&d.sheet) {
                self.sheets.clear();
            }
            return self
                .sheets
                .entry(d.sheet.clone())
                .or_insert_with(|| {
                    crate::cue::read(&d.sheet)
                        .unwrap_or_default()
                        .iter()
                        .map(Locator::of)
                        .collect()
                })
                .contains(&Locator::of(&row.track));
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Root {
    pub id: RootId,
    pub path: PathBuf,
    pub name: String,
    pub tracks: usize,
    /// Total playing time of the present tracks whose length is known.
    pub duration: f64,
    pub scanned: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Playlist {
    pub id: PlaylistId,
    pub name: String,
    pub entries: usize,
    /// Total playing time, when every entry's length is known.
    pub duration: Option<f64>,
}

/// Something in the library with an identity of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Subject {
    Playlist(PlaylistId),
    Collection(RootId),
}
impl Subject {
    pub fn noun(self) -> &'static str {
        match self {
            Self::Playlist(_) => "playlist",
            Self::Collection(_) => "collection",
        }
    }
}

/// Collections and playlists from a single catalog read transaction.
pub struct SubjectListing {
    pub roots: Vec<Root>,
    pub playlists: Vec<Playlist>,
}

pub struct Store {
    pub(crate) db: Connection,
}

/// One store write. On its own it begins `IMMEDIATE`, so it holds the write
/// lock before its first read: a deferred transaction that read first could
/// not wait for the lock once another connection committed, and would fail
/// at once. Inside a caller's transaction, such as an edit capture, it is a
/// savepoint. Dropped without [`Self::commit`], it rolls back.
pub(crate) struct WriteTransaction<'a> {
    db: &'a Connection,
    nested: bool,
    open: bool,
}
impl<'a> WriteTransaction<'a> {
    pub(crate) fn begin(db: &'a Connection) -> Result<Self> {
        let nested = !db.is_autocommit();
        db.execute_batch(if nested {
            "SAVEPOINT store_write"
        } else {
            "BEGIN IMMEDIATE"
        })?;
        Ok(Self {
            db,
            nested,
            open: true,
        })
    }
    pub(crate) fn commit(mut self) -> Result<()> {
        self.db.execute_batch(if self.nested {
            "RELEASE store_write"
        } else {
            "COMMIT"
        })?;
        self.open = false;
        Ok(())
    }
}
impl std::ops::Deref for WriteTransaction<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.db
    }
}
impl Drop for WriteTransaction<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self.db.execute_batch(if self.nested {
                "ROLLBACK TO store_write; RELEASE store_write"
            } else {
                "ROLLBACK"
            });
        }
    }
}

impl Store {
    pub fn catalog_instance(&self) -> Result<[u8; 16]> {
        crate::schema::catalog_instance(&self.db)
    }

    pub fn open(path: &Path) -> Result<Self> {
        let db = crate::schema::open_writer(path)?;
        configure(&db)?;
        Ok(Self { db })
    }
    /// A long-running result scan must not monopolize the catalog mailbox.
    /// Open only after the main writer has initialized the file. A reader
    /// lives for one request, so its page cache only serves that request:
    /// 16 MiB holds an artist shelf's revisits at 100,000 Tracks, and more
    /// did not help (docs/engineering/catalog.md). SQLite fills the
    /// cache on demand and frees it when the reader closes.
    pub fn reader(&self, ticket: Ticket, generation: u64) -> Result<Self> {
        let path = self
            .db
            .path()
            .ok_or_else(|| anyhow::anyhow!("Library has no backing file"))?;
        let mut db = crate::schema::open_reader(Path::new(path))?;
        db.execute_batch(READER_CACHE)?;
        db.progress_handler(2048, Some(move || !ticket.is_current(generation)))?;
        Ok(Self { db })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn memory() -> Self {
        let mut db = Connection::open_in_memory().unwrap();
        crate::schema::SCHEMA
            .open(&mut db, env!("CARGO_PKG_VERSION"))
            .unwrap();
        configure(&db).unwrap();
        Self { db }
    }

    /// Runs `read` in one read transaction, so every query it makes sees the
    /// same committed state.
    pub fn snapshot<T>(&self, read: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        let snapshot = self.db.unchecked_transaction()?;
        let value = read(self)?;
        snapshot.commit()?;
        Ok(value)
    }

    pub fn list_subjects(&self) -> Result<SubjectListing> {
        self.snapshot(|store| {
            Ok(SubjectListing {
                roots: store.roots()?,
                playlists: store.playlists()?,
            })
        })
    }

    pub fn require_subject(&self, subject: Subject) -> Result<()> {
        let (table, id) = match subject {
            Subject::Playlist(id) => ("playlists", id),
            Subject::Collection(id) => ("roots", id),
        };
        anyhow::ensure!(
            self.db
                .prepare_cached(&format!("SELECT 1 FROM {table} WHERE id=?1"))?
                .exists([id])?,
            "This library item is unavailable."
        );
        Ok(())
    }

    // Registered collections

    pub fn roots(&self) -> Result<Vec<Root>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT r.id, r.path, r.name, r.scanned_at IS NOT NULL, count(t.id),
                coalesce(sum(t.duration), 0)
             FROM roots r LEFT JOIN tracks t ON t.root_id = r.id AND t.present = 1
             GROUP BY r.id ORDER BY r.name COLLATE NOCASE, r.id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Root {
                id: r.get(0)?,
                path: PathBuf::from(r.get::<_, String>(1)?),
                name: r.get(2)?,
                scanned: r.get(3)?,
                tracks: r.get::<_, i64>(4)? as usize,
                duration: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    /// Sets the library display name without touching the registered path.
    pub fn rename_root(&mut self, id: RootId, name: &str) -> Result<()> {
        let name = name.trim();
        anyhow::ensure!(!name.is_empty(), "A collection needs a name");
        anyhow::ensure!(
            self.db
                .execute("UPDATE roots SET name=?1 WHERE id=?2", params![name, id])?
                == 1,
            "Collection is unavailable"
        );
        Ok(())
    }

    // Likes and ratings

    pub fn marks(&self) -> Result<Vec<TrackMark>> {
        if let Some(trace) = diagnostics::get() {
            trace
                .full_mark_reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let mut stmt = self.db.prepare_cached(&format!("{MARK_SQL} WHERE t.id IN (SELECT track_id FROM likes UNION SELECT track_id FROM ratings)"))?;
        Ok(stmt
            .query_map([], read_mark)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Includes cleared marks so the interface can remove just those rows.
    pub fn marks_for(&self, ids: &[TrackId]) -> Result<Vec<TrackMark>> {
        let mut stmt = self
            .db
            .prepare_cached(&format!("{MARK_SQL} WHERE t.id = ?1"))?;
        Ok(ids
            .iter()
            .map(|id| stmt.query_row([id], read_mark))
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn set_liked(&mut self, ids: &[TrackId], liked: bool) -> Result<()> {
        self.change_likes(ids, Some(liked))
    }
    pub fn toggle_liked(&mut self, ids: &[TrackId]) -> Result<()> {
        self.change_likes(ids, None)
    }
    fn change_likes(&mut self, ids: &[TrackId], requested: Option<bool>) -> Result<()> {
        let tx = WriteTransaction::begin(&self.db)?;
        let liked = match requested {
            Some(liked) => liked,
            None => {
                let mut stmt =
                    tx.prepare_cached("SELECT EXISTS(SELECT 1 FROM likes WHERE track_id = ?1)")?;
                let mut all = true;
                for id in ids {
                    if !stmt.query_row([id], |r| r.get::<_, bool>(0))? {
                        all = false;
                        break;
                    }
                }
                !all
            }
        };
        {
            let mut like = tx.prepare_cached(
                "INSERT INTO likes(track_id, liked_at) VALUES(?1, ?2) ON CONFLICT DO NOTHING",
            )?;
            let mut unlike = tx.prepare_cached("DELETE FROM likes WHERE track_id = ?1")?;
            let at = now();
            for id in ids {
                if liked {
                    like.execute(params![id, at])?;
                } else {
                    unlike.execute([id])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }
    /// Sets 1 to 5 stars, or clears the rating with 0.
    pub fn set_rating(&mut self, ids: &[TrackId], stars: u8) -> Result<()> {
        ensure!(stars <= 5, "A rating has at most five stars");
        let tx = WriteTransaction::begin(&self.db)?;
        {
            let mut rate = tx.prepare_cached(
                "INSERT INTO ratings(track_id, stars, rated_at) VALUES(?1, ?2, ?3)
                 ON CONFLICT(track_id) DO UPDATE SET stars = excluded.stars, rated_at = excluded.rated_at WHERE ratings.stars != excluded.stars",
            )?;
            let mut clear = tx.prepare_cached("DELETE FROM ratings WHERE track_id = ?1")?;
            let at = now();
            for &id in ids {
                if stars == 0 {
                    clear.execute([id])?;
                } else {
                    rate.execute(params![id, stars, at])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The identities of tracks met while browsing. A track outside every
    /// registered collection gets an identity of its own, so liking it or
    /// adding it to a playlist never requires importing its folder.
    pub fn resolve(&mut self, tracks: &[Arc<Track>]) -> Result<Vec<TrackId>> {
        self.resolve_tracking_files(tracks, |_| {})
    }

    pub fn resolve_tracking_files(
        &mut self,
        tracks: &[Arc<Track>],
        mut touched: impl FnMut(&str),
    ) -> Result<Vec<TrackId>> {
        let mut checked = std::collections::HashSet::new();
        let mut ids = Vec::with_capacity(tracks.len());
        for t in tracks {
            let locator = Locator::of(t);
            if checked.insert(locator.anchor.clone()) {
                index::adopt(&self.db, t, &mut touched, &|| true)?;
            }
            ids.push(self.find(&locator)?.with_context(|| {
                format!(
                    "{} changed or is unavailable. Refresh the folder and try again.",
                    t.title
                )
            })?);
        }
        Ok(ids)
    }
    pub fn find(&self, l: &Locator) -> Result<Option<TrackId>> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT t.id FROM tracks t JOIN files a ON a.id = t.anchor JOIN files s ON s.id = t.source
                 WHERE a.path_key = ?1 AND s.path_key = ?2
                   AND t.present AND a.present AND s.present AND t.start_tick IS ?4 AND t.end_tick IS ?5
                   AND max(t.part, 0) = ?3
                 ORDER BY t.part DESC LIMIT 1",
            )?
            .query_row(params![l.anchor, l.source, l.chapter, l.start, l.end], |r| r.get(0))
            .optional()?)
    }
}

pub type TrackMark = (TrackId, Option<Locator>, Mark);
const MARK_SQL: &str =
    "SELECT t.id, a.path, s.path, t.part, l.track_id IS NOT NULL, coalesce(r.stars, 0),
        t.present AND a.present AND s.present, t.start_tick, t.end_tick
    FROM tracks t JOIN files a ON a.id = t.anchor JOIN files s ON s.id = t.source
    LEFT JOIN likes l ON l.track_id = t.id LEFT JOIN ratings r ON r.track_id = t.id";

fn read_mark(r: &rusqlite::Row<'_>) -> rusqlite::Result<TrackMark> {
    let part: i64 = r.get(3)?;
    Ok((
        r.get(0)?,
        if r.get(6)? {
            Some(Locator {
                anchor: path_key(Path::new(&r.get::<_, String>(1)?)),
                source: path_key(Path::new(&r.get::<_, String>(2)?)),
                chapter: part.max(0) as u8,
                start: r.get(7)?,
                end: r.get(8)?,
            })
        } else {
            None
        },
        Mark {
            liked: r.get(4)?,
            rating: r.get(5)?,
        },
    ))
}

/// Connection settings measured by the workloads in `store::workloads`
/// (docs/engineering/catalog.md). Without planner statistics,
/// SQLite picks sort indexes over selective joins: artist summaries take
/// minutes at 100,000 tracks. The page cache holds the Track rows that
/// history and playlist projections visit out of order.
fn configure(db: &Connection) -> Result<()> {
    db.execute_batch(
        "PRAGMA cache_size = -65536;
         PRAGMA analysis_limit = 1000;
         PRAGMA optimize = 0x10002;",
    )?;
    Ok(())
}

/// The page cache of a per-request reader; see [`Store::reader`].
const READER_CACHE: &str = "PRAGMA cache_size = -16384;";

/// Refreshes planner statistics after the library changed in bulk.
fn optimize(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA optimize;")?;
    Ok(())
}
