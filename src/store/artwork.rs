//! Where a playlist's or collection's artwork comes from: its first distinct
//! releases, each represented by one available recording.
//!
//! Order follows what the listener owns, never a browser's sorting or
//! filter: a playlist's own entry order, and a collection's folder order.
//! The discs of one release count once, so a box set fills one tile, not four.
use super::{AlbumId, Locator, PlaylistId, RootId, Store};
use anyhow::Result;
use rusqlite::params;
use std::path::PathBuf;

/// How many distinct releases a subject offers as artwork candidates. The
/// composition shows four at most, and the rest stand in for releases
/// without usable artwork.
pub const CANDIDATES: usize = 8;

/// A release that can contribute a cover to an identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ReleaseCoverCandidate {
    pub member: Option<AlbumId>,
    pub recording: PathBuf,
}

fn grouped(
    rows: impl Iterator<Item = rusqlite::Result<(i64, ReleaseCoverCandidate)>>,
) -> Result<Vec<(i64, Vec<ReleaseCoverCandidate>)>> {
    let mut out: Vec<(i64, Vec<ReleaseCoverCandidate>)> = Vec::new();
    for row in rows {
        let (id, source) = row?;
        match out.last_mut() {
            Some((last, sources)) if *last == id => sources.push(source),
            _ => out.push((id, vec![source])),
        }
    }
    Ok(out)
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct PictureSource {
    pub id: Option<i64>,
    pub path: PathBuf,
}
#[derive(Clone, Default, serde::Serialize)]
pub(crate) struct PictureSources {
    pub files: Vec<PictureSource>,
    pub more: bool,
}

impl Store {
    pub(crate) fn cover_member(&self, locator: &Locator) -> Result<Option<AlbumId>> {
        use rusqlite::OptionalExtension;
        let Some(track) = self.find(locator)? else {
            return Ok(None);
        };
        Ok(self
            .db
            .prepare_cached(
                "SELECT album_id FROM tracks WHERE id=?1 AND present=1 AND root_id IS NOT NULL",
            )?
            .query_row([track], |r| r.get(0))
            .optional()?
            .flatten())
    }

    pub(crate) fn representative_recording(&self, member: AlbumId) -> Result<Option<PathBuf>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .db
            .prepare_cached(
                "SELECT s.path FROM tracks t JOIN files s ON s.id=t.source
             WHERE t.album_id=?1 AND t.present=1 AND s.present=1 ORDER BY t.ordinal,t.id LIMIT 1",
            )?
            .query_row([member], |r| Ok(PathBuf::from(r.get::<_, String>(0)?)))
            .optional()?)
    }

    pub(crate) fn artwork_snapshot(&self) -> Result<rusqlite::Transaction<'_>> {
        Ok(self.db.unchecked_transaction()?)
    }

    /// Editing requires an existing catalog on the current schema.
    pub(crate) fn open_artwork_writer(path: &std::path::Path) -> Result<Self> {
        let db = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        anyhow::ensure!(
            super::schema::version(&db)? == super::schema::VERSION,
            "Unsupported library schema"
        );
        db.pragma_update(None, "foreign_keys", true)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Self { db })
    }

    /// Inspection never initializes a database or starts its writer.
    pub(crate) fn open_inventory_reader(path: &std::path::Path) -> Result<Self> {
        let db = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        anyhow::ensure!(
            super::schema::version(&db)? == super::schema::VERSION,
            "Unsupported library schema"
        );
        Ok(Self { db })
    }

    /// One snapshot of the accepted musical membership, independent of filters.
    /// The folder is the sheet/tag location, which can differ from the audio location.
    pub(crate) fn artwork_folders(&self, album: super::AlbumId) -> Result<Vec<(u32, PathBuf)>> {
        let mut stmt = self.db.prepare_cached(
            "WITH members AS (
                SELECT album_id AS id, number FROM release_discs WHERE first_id = (
                   SELECT first_id FROM release_discs WHERE album_id = ?1)
                UNION ALL SELECT ?1, NULL WHERE NOT EXISTS (SELECT 1 FROM release_discs WHERE album_id = ?1)
             )
             SELECT coalesce(m.number, (SELECT min(disc_number) FROM tracks WHERE album_id=m.id AND present=1), 1),
                    a.folder, EXISTS(SELECT 1 FROM albums other WHERE other.folder=a.folder AND other.is_release=1
                      AND other.root_id=a.root_id AND other.id NOT IN (SELECT id FROM members)
                      AND EXISTS(SELECT 1 FROM tracks t WHERE t.album_id=other.id AND t.present=1))
             FROM members m JOIN albums a ON a.id=m.id
             WHERE a.root_id IS NOT NULL AND a.is_release=1 ORDER BY 1 LIMIT 257"
        )?;
        let rows = stmt.query_map([album], |r| {
            Ok((
                r.get(0)?,
                PathBuf::from(r.get::<_, String>(1)?),
                r.get::<_, bool>(2)?,
            ))
        })?;
        let mut folders = Vec::new();
        for row in rows {
            let (n, path, ambiguous) = row?;
            anyhow::ensure!(!ambiguous, "Several editions share this artwork directory");
            folders.push((n, path));
        }
        Ok(folders)
    }

    pub(crate) fn picture_sources(&self, member: super::AlbumId) -> Result<PictureSources> {
        self.owner_picture_sources(member, super::musical_owners::OwnerKind::Release)
    }
    pub(crate) fn owner_picture_sources(
        &self,
        member: super::AlbumId,
        kind: super::musical_owners::OwnerKind,
    ) -> Result<PictureSources> {
        use super::musical_owners::{CURRENT_MEMBERS, current_owner};
        let owner = current_owner(&self.db, member, kind)?;
        let sql=format!("SELECT DISTINCT f.id,f.path FROM ({CURRENT_MEMBERS}) m JOIN tracks t ON t.id=m.track_id
            JOIN files f ON f.id=t.source WHERE m.owner_id=?1 AND f.present=1 ORDER BY f.id LIMIT 513");
        let mut stmt = self.db.prepare_cached(&sql)?;
        let mut files = stmt
            .query_map([owner], |r| {
                Ok(PictureSource {
                    id: r.get(0)?,
                    path: PathBuf::from(r.get::<_, String>(1)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = files.len() > 512;
        files.truncate(512);
        Ok(PictureSources { files, more })
    }

    pub(crate) fn artwork_disc_number(&self, member: super::AlbumId) -> Result<u32> {
        Ok(self.db.query_row(
            "SELECT coalesce((SELECT number FROM release_discs WHERE album_id=?1),
            min(disc_number),1) FROM tracks WHERE album_id=?1 AND present=1",
            [member],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn artwork_owner_id(
        &self,
        member: super::AlbumId,
        kind: super::musical_owners::OwnerKind,
    ) -> Result<Option<i64>> {
        super::musical_owners::current_owner(&self.db, member, kind)
    }

    pub(crate) fn picture_association(
        &self,
        owner: i64,
        file: i64,
    ) -> Result<crate::release::artwork::Owner> {
        use crate::release::artwork::Owner;
        let sql = format!("SELECT min(n),max(n) FROM (SELECT coalesce(d.number,t.disc_number,1) AS n
            FROM ({}) m JOIN tracks t ON t.id=m.track_id
            LEFT JOIN release_discs d ON d.album_id=t.album_id WHERE m.owner_id=?1 AND t.source=?2)", super::musical_owners::CURRENT_MEMBERS);
        let numbers: (Option<u32>, Option<u32>) = self
            .db
            .prepare_cached(&sql)?
            .query_row(params![owner, file], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(match numbers {
            (Some(first), Some(last)) if first == last => Owner::Disc(first),
            _ => Owner::Unresolved,
        })
    }
    pub(crate) fn picture_source(
        &self,
        member: super::AlbumId,
        kind: super::musical_owners::OwnerKind,
        file: i64,
    ) -> Result<Option<PathBuf>> {
        use super::musical_owners::{CURRENT_MEMBERS, current_owner};
        use rusqlite::OptionalExtension;
        let owner = current_owner(&self.db, member, kind)?;
        let sql=format!("SELECT f.path FROM files f WHERE f.id=?1 AND f.present=1 AND EXISTS(
             SELECT 1 FROM ({CURRENT_MEMBERS}) m JOIN tracks t ON t.id=m.track_id WHERE m.owner_id=?2 AND t.source=f.id)");
        Ok(self
            .db
            .prepare_cached(&sql)?
            .query_row(params![file, owner], |r| {
                Ok(PathBuf::from(r.get::<_, String>(0)?))
            })
            .optional()?)
    }

    /// Path membership alone survives a same-path replacement until the next
    /// scan. Compare the bytes of the handle that supplied the descriptors.
    pub(crate) fn check_picture_source(
        &self,
        member: super::AlbumId,
        kind: super::musical_owners::OwnerKind,
        file: i64,
        source: &media_core::VerifiedSource,
    ) -> Result<()> {
        check_picture_source(&self.db, member, kind, file, source)
    }

    pub(crate) fn artwork_parent(
        &self,
        album: super::AlbumId,
        folder: &std::path::Path,
    ) -> Result<Option<PathBuf>> {
        let Some(parent) = crate::release::artwork::single_disc_parent(folder) else {
            return Ok(None);
        };
        let (root, registered): (i64, String) = self.db.query_row(
            "SELECT r.id,r.path FROM albums a JOIN roots r ON r.id=a.root_id WHERE a.id=?1",
            [album],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if !crate::library::within(parent, std::path::Path::new(&registered)) {
            return Ok(None);
        }
        let base = super::path_key(parent);
        let sep = std::path::MAIN_SEPARATOR;
        let prefix = format!("{}{sep}", base.trim_end_matches(sep));
        let end = format!(
            "{}{}",
            base.trim_end_matches(sep),
            char::from(sep as u8 + 1)
        );
        let other: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM albums a WHERE a.root_id=?1 AND a.id<>?2 AND
            ((substr(a.sort_key,1,instr(a.sort_key,char(1))-1) >= ?3
              AND substr(a.sort_key,1,instr(a.sort_key,char(1))-1) < ?4)
             OR substr(a.sort_key,1,instr(a.sort_key,char(1))-1)=?5)
            AND EXISTS(SELECT 1 FROM tracks t WHERE t.album_id=a.id AND t.present=1))",
            params![root, album, prefix, end, base],
            |r| r.get(0),
        )?;
        Ok((!other).then(|| parent.to_owned()))
    }

    /// Each playlist's candidates, or only `only`'s, in entry order. A
    /// release is represented by its first present entry; entries whose
    /// recording is missing are passed over until they return.
    pub fn playlist_artwork(
        &self,
        only: Option<PlaylistId>,
    ) -> Result<Vec<(PlaylistId, Vec<ReleaseCoverCandidate>)>> {
        // A separate statement for one playlist lets SQLite use its index.
        let filter = if only.is_some() {
            "AND e.playlist_id = ?2"
        } else {
            "AND ?2 IS NULL"
        };
        let mut stmt = self.db.prepare_cached(&format!(
            "WITH firsts AS (
                SELECT e.playlist_id AS p, e.track_id AS track,
                    min(e.position * 4294967296 + e.id) AS at
                FROM playlist_entries e JOIN tracks t ON t.id = e.track_id
                LEFT JOIN release_discs rd ON rd.album_id = t.album_id
                WHERE t.present = 1 {filter}
                GROUP BY e.playlist_id, coalesce(rd.first_id, t.album_id, -t.id)
             ), picks AS (
                SELECT p, track, row_number() OVER (PARTITION BY p ORDER BY at) AS n
                FROM firsts
             )
             SELECT picks.p, coalesce(rd.first_id, t.album_id), s.path
             FROM picks JOIN tracks t ON t.id = picks.track
             JOIN files s ON s.id = t.source
             LEFT JOIN release_discs rd ON rd.album_id = t.album_id
             WHERE picks.n <= ?1 ORDER BY picks.p, picks.n"
        ))?;
        // SQLite takes `track` from the row that holds the minimum.
        let rows = stmt.query_map(params![CANDIDATES as i64, only], |r| {
            Ok((
                r.get(0)?,
                ReleaseCoverCandidate {
                    member: r.get(1)?,
                    recording: r.get::<_, String>(2)?.into(),
                },
            ))
        })?;
        grouped(rows)
    }

    /// Every collection's candidates, in folder order: the first disc of
    /// each release, represented by its first present recording.
    pub fn collection_artwork(&self) -> Result<Vec<(RootId, Vec<ReleaseCoverCandidate>)>> {
        let mut stmt = self.db.prepare_cached(
            "WITH discs AS (
                SELECT al.root_id AS r, al.id, al.sort_key,
                    row_number() OVER (
                        PARTITION BY al.root_id, coalesce(rd.first_id, al.id)
                        ORDER BY al.sort_key, al.id) AS k
                FROM albums al LEFT JOIN release_discs rd ON rd.album_id = al.id
                WHERE al.root_id IS NOT NULL AND EXISTS (
                    SELECT 1 FROM tracks t WHERE t.album_id = al.id AND t.present = 1)
             ), picks AS (
                SELECT r, id, row_number() OVER (PARTITION BY r ORDER BY sort_key, id) AS n
                FROM discs WHERE k = 1
             )
             SELECT picks.r, picks.id, s.path
             FROM picks JOIN tracks t ON t.id = (
                SELECT id FROM tracks WHERE album_id = picks.id AND present = 1
                ORDER BY ordinal, id LIMIT 1)
             JOIN files s ON s.id = t.source
             WHERE picks.n <= ?1 ORDER BY picks.r, picks.n",
        )?;
        let rows = stmt.query_map([CANDIDATES as i64], |r| {
            Ok((
                r.get(0)?,
                ReleaseCoverCandidate {
                    member: r.get(1)?,
                    recording: r.get::<_, String>(2)?.into(),
                },
            ))
        })?;
        grouped(rows)
    }
}

pub(super) fn check_picture_source(
    db: &rusqlite::Connection,
    member: super::AlbumId,
    kind: super::musical_owners::OwnerKind,
    file: i64,
    source: &media_core::VerifiedSource,
) -> Result<()> {
    use super::musical_owners::{CURRENT_MEMBERS, current_owner};
    let owner = current_owner(db, member, kind)?;
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM files f WHERE f.id=?1 AND f.present=1 AND
        (f.verified_container=?2 OR (f.audio_scheme=?3 AND f.verified_audio=?4)) AND EXISTS(
        SELECT 1 FROM ({CURRENT_MEMBERS}) m JOIN tracks t ON t.id=m.track_id
        WHERE m.owner_id=?5 AND t.source=f.id))"
    );
    let current: bool = db.prepare_cached(&sql)?.query_row(
        params![
            file,
            source.revision().as_bytes(),
            source.audio_revision().scheme(),
            source.audio_revision().as_bytes(),
            owner
        ],
        |r| r.get(0),
    )?;
    anyhow::ensure!(current, super::artwork_edits::PinState::Changed);
    Ok(())
}
