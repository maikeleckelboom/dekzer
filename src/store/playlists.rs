//! Ordered personal playlists. Each occurrence has its own entry ID.
use super::{EntryId, Playlist, PlaylistId, Store, TrackId, now};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Occurrence {
    pub id: EntryId,
    pub track: TrackId,
    pub added: i64,
}

impl Store {
    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT p.id, p.name, count(e.id), sum(t.duration), count(t.duration)
             FROM playlists p LEFT JOIN playlist_entries e ON e.playlist_id = p.id
             LEFT JOIN tracks t ON t.id = e.track_id
             GROUP BY p.id ORDER BY p.name COLLATE NOCASE, p.id",
        )?;
        let rows = stmt.query_map([], |r| {
            let entries = r.get::<_, i64>(2)?;
            let timed = r.get::<_, i64>(4)?;
            Ok(Playlist {
                id: r.get(0)?,
                name: r.get(1)?,
                entries: entries as usize,
                duration: (entries > 0 && timed == entries)
                    .then(|| r.get::<_, f64>(3))
                    .transpose()?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    /// The highest ids issued so far, from SQLite's AUTOINCREMENT record.
    pub(super) fn subject_bounds(&self) -> Result<super::SubjectBounds> {
        let bound = |table: &str| -> Result<i64> {
            Ok(self
                .db
                .prepare_cached(
                    "SELECT coalesce(max(seq), 0) FROM sqlite_sequence WHERE name = ?1",
                )?
                .query_row([table], |r| r.get(0))?)
        };
        Ok(super::SubjectBounds {
            playlists: bound("playlists")?,
            collections: bound("roots")?,
        })
    }
    pub fn create_playlist(&mut self, name: &str, tracks: &[TrackId]) -> Result<PlaylistId> {
        self.create_playlist_with_id(None, name, tracks)
    }
    fn create_playlist_with_id(
        &mut self,
        id: Option<PlaylistId>,
        name: &str,
        tracks: &[TrackId],
    ) -> Result<PlaylistId> {
        let name = clean_name(name)?;
        let tx = self.db.savepoint()?;
        let at = now();
        tx.execute(
            "INSERT INTO playlists(id,name, created_at, modified_at) VALUES(?3,?1, ?2, ?2)",
            params![name, at, id],
        )?;
        let id = tx.last_insert_rowid();
        insert_entries(&tx, id, tracks, 0)?;
        tx.commit()?;
        Ok(id)
    }
    pub fn rename_playlist(&mut self, id: PlaylistId, name: &str) -> Result<()> {
        let changed = self.db.execute(
            "UPDATE playlists SET name = ?2, modified_at = CASE WHEN name = ?2 THEN modified_at ELSE ?3 END WHERE id = ?1",
            params![id, clean_name(name)?, now()],
        )?;
        ensure!(changed == 1, "The playlist no longer exists");
        Ok(())
    }
    pub fn delete_playlist(&mut self, id: PlaylistId) -> Result<()> {
        ensure!(
            self.db
                .execute("DELETE FROM playlists WHERE id = ?1", [id])?
                == 1,
            "The playlist no longer exists"
        );
        Ok(())
    }
    /// Reserve an AUTOINCREMENT ID durably before publishing across the
    /// identity and catalog databases. A failed copy can leave a gap only.
    pub(crate) fn reserve_playlist_copy(&self, source: PlaylistId) -> Result<PlaylistId> {
        ensure!(
            self.db.is_autocommit(),
            "A playlist copy needs a durable ID reservation"
        );
        Ok(self.db.query_row("UPDATE sqlite_sequence SET seq=seq+1 WHERE name='playlists' AND seq<9223372036854775807
             AND EXISTS (SELECT 1 FROM playlists WHERE id=?1) RETURNING seq",[source],|r|r.get(0))?)
    }
    pub fn duplicate_playlist(&mut self, id: PlaylistId, copy: PlaylistId) -> Result<PlaylistId> {
        let source: String =
            self.db
                .query_row("SELECT name FROM playlists WHERE id=?1", [id], |row| {
                    row.get(0)
                })?;
        let name = self.unique_playlist_name(&format!("{source} Copy"))?;
        let tracks: Vec<TrackId> = self
            .entries(id)?
            .into_iter()
            .map(|(_, track)| track)
            .collect();
        self.create_playlist_with_id(Some(copy), &name, &tracks)
    }
    /// Entry ids and their tracks, in playlist order.
    pub fn entries(&self, id: PlaylistId) -> Result<Vec<(EntryId, TrackId)>> {
        Ok(self
            .playlist_occurrences(id)?
            .into_iter()
            .map(|e| (e.id, e.track))
            .collect())
    }

    pub(super) fn playlist_occurrences(&self, id: PlaylistId) -> Result<Vec<Occurrence>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT id,track_id,added_at,position FROM playlist_entries WHERE playlist_id=?1 ORDER BY position,id"
        )?;
        let mut rows = stmt.query([id])?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            ensure!(
                row.get::<_, i64>(3)? == entries.len() as i64,
                "The playlist has invalid occurrence positions."
            );
            entries.push(Occurrence {
                id: row.get(0)?,
                track: row.get(1)?,
                added: row.get(2)?,
            });
        }
        Ok(entries)
    }
    /// Inserts tracks at `at` (the end by default). A track may occur in a
    /// playlist more than once.
    pub fn add_entries(
        &mut self,
        id: PlaylistId,
        tracks: &[TrackId],
        at: Option<usize>,
    ) -> Result<Vec<EntryId>> {
        let tx = self.db.savepoint()?;
        let Some(at) = at else {
            let first: i64 = tx.query_row("SELECT coalesce(max(position) + 1, 0) FROM playlist_entries WHERE playlist_id = ?1", [id], |r| r.get(0))?;
            let added = insert_entries(&tx, id, tracks, first.try_into()?)?;
            tx.commit()?;
            return Ok(added);
        };
        let order = ordered_entries(&tx, id)?;
        let at = at.min(order.len());
        let new = insert_entries(&tx, id, tracks, order.len())?;
        let mut order = order;
        order.splice(at..at, new.iter().copied());
        renumber(&tx, id, &order)?;
        tx.commit()?;
        Ok(new)
    }
    pub fn remove_entries(&mut self, id: PlaylistId, entries: &[EntryId]) -> Result<()> {
        let tx = self.db.savepoint()?;
        {
            let mut delete = tx.prepare_cached(
                "DELETE FROM playlist_entries WHERE playlist_id = ?1 AND id = ?2",
            )?;
            for e in entries {
                ensure!(
                    delete.execute(params![id, e])? == 1,
                    "The playlist selection changed."
                );
            }
        }
        if !entries.is_empty() {
            let order = ordered_entries(&tx, id)?;
            renumber(&tx, id, &order)?;
        }
        tx.commit()?;
        Ok(())
    }
    /// Moves entries, keeping their relative order, so they sit before the
    /// destination entry (or at the end).
    pub fn move_entries(
        &mut self,
        id: PlaylistId,
        entries: &[EntryId],
        before_entry: Option<EntryId>,
    ) -> Result<()> {
        let tx = self.db.savepoint()?;
        let order = ordered_entries(&tx, id)?;
        let entries: std::collections::HashSet<_> = entries.iter().copied().collect();
        let to = match before_entry {
            Some(entry) => order
                .iter()
                .position(|e| *e == entry)
                .ok_or_else(|| anyhow::anyhow!("The destination entry no longer exists"))?,
            None => order.len(),
        };
        let before = order[..to].iter().filter(|e| entries.contains(e)).count();
        let original = order.clone();
        let (moving, mut rest): (Vec<EntryId>, Vec<EntryId>) =
            order.into_iter().partition(|e| entries.contains(e));
        ensure!(
            moving.len() == entries.len(),
            "The playlist selection changed. Select the entries again."
        );
        let at = to - before;
        rest.splice(at..at, moving);
        if rest != original {
            renumber(&tx, id, &rest)?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn unique_playlist_name(&self, base: &str) -> Result<String> {
        let base = clean_name(base)?;
        let mut names = self.db.prepare_cached("SELECT name FROM playlists")?;
        let taken = names
            .query_map([], |r| Ok(r.get::<_, String>(0)?.to_ascii_lowercase()))?
            .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
        if !taken.contains(&base.to_ascii_lowercase()) {
            return Ok(base);
        }
        Ok((2..)
            .map(|i| {
                let suffix = format!(" {i}");
                let mut candidate: String =
                    base.chars().take(MAX_NAME_LENGTH - suffix.len()).collect();
                candidate.push_str(&suffix);
                candidate
            })
            .find(|name| !taken.contains(&name.to_ascii_lowercase()))
            .unwrap())
    }
}

const MAX_NAME_LENGTH: usize = 200;

fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    ensure!(!name.is_empty(), "A playlist needs a name");
    Ok(name.chars().take(MAX_NAME_LENGTH).collect())
}

fn ordered_entries(tx: &Connection, id: PlaylistId) -> Result<Vec<EntryId>> {
    let mut stmt = tx.prepare_cached(
        "SELECT id FROM playlist_entries WHERE playlist_id = ?1 ORDER BY position, id",
    )?;
    let rows = stmt.query_map([id], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn insert_entries(
    tx: &Connection,
    id: PlaylistId,
    tracks: &[TrackId],
    first: usize,
) -> Result<Vec<EntryId>> {
    let mut insert = tx.prepare_cached(
        "INSERT INTO playlist_entries(playlist_id, track_id, position, added_at) VALUES(?1, ?2, ?3, ?4)",
    )?;
    let at = now();
    let mut ids = Vec::with_capacity(tracks.len());
    for (i, track) in tracks.iter().enumerate() {
        insert.execute(params![id, track, (first + i) as i64, at])?;
        ids.push(EntryId::from_key(tx.last_insert_rowid()));
    }
    if !tracks.is_empty() {
        tx.execute(
            "UPDATE playlists SET modified_at = ?2 WHERE id = ?1",
            params![id, at],
        )?;
    }
    Ok(ids)
}

fn renumber(tx: &Connection, id: PlaylistId, order: &[EntryId]) -> Result<()> {
    let mut update = tx.prepare_cached(
        "UPDATE playlist_entries SET position = ?3 WHERE playlist_id = ?1 AND id = ?2 AND position != ?3",
    )?;
    for (i, e) in order.iter().enumerate() {
        update.execute(params![id, e, i as i64])?;
    }
    tx.execute(
        "UPDATE playlists SET modified_at = ?2 WHERE id = ?1",
        params![id, now()],
    )?;
    Ok(())
}
