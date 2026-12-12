//! A playlist membership edit replaces one ordered range of occurrences.
//! Neighboring occurrence IDs identify the gap when replay inserts entries.
use super::{Direction, EntryId, PlaylistId, Store, playlists::Occurrence};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Clone, PartialEq, Eq)]
struct Header {
    name: String,
    created: i64,
    modified: i64,
}

#[derive(Default)]
pub(super) struct Snapshot {
    header: Option<Header>,
    entries: Vec<Occurrence>,
    home: Option<super::organization::FolderId>,
}

impl Snapshot {
    pub fn read(store: &Store, id: PlaylistId) -> Result<Self> {
        let header = store
            .db
            .query_row(
                "SELECT name,created_at,modified_at FROM playlists WHERE id=?1",
                [id],
                |r| {
                    Ok(Header {
                        name: r.get(0)?,
                        created: r.get(1)?,
                        modified: r.get(2)?,
                    })
                },
            )
            .optional()?;
        let entries = store.playlist_occurrences(id)?;
        Ok(Self {
            header,
            entries,
            home: store.organization()?.homes.get(&id).copied(),
        })
    }
}

pub(super) struct PlaylistDelta {
    id: PlaylistId,
    headers: (Option<Header>, Option<Header>),
    entries: (Vec<Occurrence>, Vec<Occurrence>),
    homes: (
        Option<super::organization::FolderId>,
        Option<super::organization::FolderId>,
    ),
    left: Option<EntryId>,
    right: Option<EntryId>,
}

impl PlaylistDelta {
    pub fn between(id: PlaylistId, before: Snapshot, after: Snapshot) -> Option<Self> {
        let a = before.entries;
        let b = after.entries;
        let prefix = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
        let suffix = a[prefix..]
            .iter()
            .rev()
            .zip(b[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let old = &a[prefix..a.len() - suffix];
        let new = &b[prefix..b.len() - suffix];
        // A modified timestamp alone is bookkeeping, not an authored edit.
        if old.is_empty()
            && new.is_empty()
            && before.home == after.home
            && before.header.as_ref().map(|h| &h.name) == after.header.as_ref().map(|h| &h.name)
        {
            return None;
        }
        Some(Self {
            id,
            headers: (before.header, after.header),
            homes: (before.home, after.home),
            entries: (old.to_vec(), new.to_vec()),
            left: prefix.checked_sub(1).map(|i| a[i].id),
            right: a.get(a.len() - suffix).map(|e| e.id),
        })
    }

    pub fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + (self.entries.0.len() + self.entries.1.len()) * std::mem::size_of::<Occurrence>()
            + self
                .headers
                .0
                .iter()
                .chain(&self.headers.1)
                .map(|h| h.name.len())
                .sum::<usize>()
    }

    pub fn removed(&self, dir: Direction) -> Vec<EntryId> {
        let (old, new) = dir.values(&self.entries.0, &self.entries.1);
        let kept: std::collections::HashSet<_> = new.iter().map(|e| e.id).collect();
        old.iter()
            .map(|e| e.id)
            .filter(|id| !kept.contains(id))
            .collect()
    }

    pub fn apply(&self, store: &Store, dir: Direction) -> Result<()> {
        let current = Snapshot::read(store, self.id)?;
        let (expected, target) = dir.values(&self.headers.0, &self.headers.1);
        let db = &store.db;
        let conflict = "The playlist has changed since the edit.";
        match (&current.header, expected, target) {
            (None, None, Some(to)) => {
                db.execute(
                    "INSERT INTO playlists(id,name,created_at,modified_at) VALUES(?1,?2,?3,?4)",
                    params![self.id, to.name, to.created, to.modified],
                )?;
            }
            (Some(now), Some(from), to) => {
                ensure!(now.created == from.created, conflict);
                if let Some(to) = to {
                    ensure!(from.name == to.name || now.name == from.name, conflict);
                    let name = if from.name == to.name {
                        &now.name
                    } else {
                        &to.name
                    };
                    let modified = if now.modified == from.modified {
                        to.modified
                    } else {
                        now.modified
                    };
                    db.execute(
                        "UPDATE playlists SET name=?2,modified_at=?3 WHERE id=?1",
                        params![self.id, name, modified],
                    )?;
                } else {
                    ensure!(now.name == from.name, conflict);
                }
            }
            _ => anyhow::bail!(conflict),
        }
        let (old, new) = dir.values(&self.entries.0, &self.entries.1);
        if !old.is_empty() || !new.is_empty() {
            self.replace_range(db, &current.entries, old, new)?;
        }
        if target.is_none() {
            let removed = db.execute("DELETE FROM playlists WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM playlist_entries WHERE playlist_id=?1)",[self.id])?;
            ensure!(removed == 1, conflict);
        }
        let (expected_home, target_home) = dir.values(&self.homes.0, &self.homes.1);
        // Creating or deleting a playlist changes ownership of the entire
        // row, even when both captured snapshots placed it at the top level.
        if expected.is_none() || target.is_none() || expected_home != target_home {
            ensure!(
                &current.home == expected_home,
                "The playlist folder has changed."
            );
        }
        if expected_home != target_home {
            let before = store.organization()?;
            let mut next = before.clone();
            if let Some(id) = target_home {
                ensure!(
                    next.folder(*id).is_some(),
                    "The playlist folder was removed."
                );
                next.homes.insert(self.id, *id);
            } else {
                next.homes.remove(&self.id);
            }
            store.replace_organization(&before, &next)?;
        }
        Ok(())
    }

    fn replace_range(
        &self,
        db: &Connection,
        current: &[Occurrence],
        old: &[Occurrence],
        new: &[Occurrence],
    ) -> Result<()> {
        let conflict = "The playlist order has changed since the edit.";
        let position = |id| {
            current
                .iter()
                .position(|e| e.id == id)
                .ok_or_else(|| anyhow::anyhow!(conflict))
        };
        // Restoring removed occurrences needs the original gap at both ends,
        // including bulk removals with surviving occurrences between them.
        let start = if new.len() > old.len() {
            let at = match self.left {
                Some(id) => position(id)? + 1,
                None => 0,
            };
            ensure!(
                current.get(at + old.len()).map(|e| e.id) == self.right,
                conflict
            );
            at
        } else {
            position(old[0].id)?
        };
        let end = start + old.len();
        ensure!(current.get(start..end) == Some(old), conflict);
        let mut delete =
            db.prepare_cached("DELETE FROM playlist_entries WHERE playlist_id=?1 AND id=?2")?;
        for entry in old {
            delete.execute(params![self.id, entry.id])?;
        }
        let shift = new.len() as i64 - old.len() as i64;
        if shift != 0 && end < current.len() {
            db.execute("UPDATE playlist_entries SET position=position+?3 WHERE playlist_id=?1 AND position>=?2", params![self.id,end as i64,shift])?;
        }
        let mut insert = db.prepare_cached("INSERT INTO playlist_entries(id,playlist_id,track_id,position,added_at) VALUES(?1,?2,?3,?4,?5)")?;
        for (offset, entry) in new.iter().enumerate() {
            insert.execute(params![
                entry.id,
                self.id,
                entry.track,
                (start + offset) as i64,
                entry.added
            ])?;
        }
        Ok(())
    }
}
