//! Connection-local capture of the authored columns participating in a catalog command.
//! Triggers share the writer transaction, including cascades and bulk renumbering.
use super::{
    PlaylistId, Store, TrackId,
    playlist_edits::{PlaylistDelta, Snapshot},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use std::sync::Arc;

/// The largest edit the library records for undo, in estimated bytes.
pub const MAX_EDIT_BYTES: usize = 16 * 1024 * 1024;

/// Which way a recorded edit is replayed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    Undo,
    Redo,
}
impl Direction {
    /// The state replay leaves and the state it restores, in that order.
    pub fn values<'a, T>(self, before: &'a T, after: &'a T) -> (&'a T, &'a T) {
        match self {
            Self::Undo => (after, before),
            Self::Redo => (before, after),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Domain {
    Marks,
    CollectionName,
    ArtistOrganization,
    Organization,
}

struct Table {
    domain: Domain,
    name: &'static str,
    columns: &'static [&'static str],
}
const TABLES: [Table; 10] = [
    Table {
        name: "personal_organization",
        domain: Domain::Organization,
        columns: &["id", "arrangement"],
    },
    Table {
        name: "artists",
        domain: Domain::ArtistOrganization,
        columns: &["id", "provisional_key", "name"],
    },
    Table {
        name: "artist_credits",
        domain: Domain::ArtistOrganization,
        columns: &["id", "name", "origin", "name_key", "tag_values"],
    },
    Table {
        name: "artist_credit_members",
        domain: Domain::ArtistOrganization,
        columns: &[
            "credit",
            "position",
            "artist",
            "credited_name",
            "join_phrase",
        ],
    },
    Table {
        name: "track_artist_edits",
        domain: Domain::ArtistOrganization,
        columns: &["track", "observed", "credit"],
    },
    Table {
        name: "tracks",
        domain: Domain::ArtistOrganization,
        columns: &["id", "performer_credit_id"],
    },
    Table {
        name: "artist_links",
        domain: Domain::ArtistOrganization,
        columns: &["source", "target"],
    },
    Table {
        name: "likes",
        domain: Domain::Marks,
        columns: &["track_id", "liked_at"],
    },
    Table {
        name: "ratings",
        domain: Domain::Marks,
        columns: &["track_id", "stars", "rated_at"],
    },
    Table {
        name: "roots",
        domain: Domain::CollectionName,
        columns: &["id", "name"],
    },
];

impl Table {
    fn image(&self, prefix: &str) -> String {
        format!(
            "json_array({})",
            self.columns
                .iter()
                .map(|c| format!("{prefix}{c}"))
                .collect::<Vec<_>>()
                .join(",")
        )
    }
    fn capture(&self, db: &Connection, index: usize) -> Result<()> {
        let old = self.image("OLD.");
        let new = self.image("NEW.");
        for (verb, before, after, guard) in [
            ("INSERT", "NULL", new.as_str(), String::new()),
            (
                "UPDATE",
                old.as_str(),
                new.as_str(),
                format!(" AND {old} != {new}"),
            ),
            ("DELETE", old.as_str(), "NULL", String::new()),
        ] {
            db.execute_batch(&format!(
                "CREATE TEMP TRIGGER edit_{index}_{verb} AFTER {verb} ON main.{}
                 WHEN EXISTS(SELECT 1 FROM edit_capture WHERE domain={}){guard}
                 BEGIN INSERT INTO edit_rows VALUES({index},{before},{after}); END;",
                self.name, self.domain as u8
            ))?;
        }
        Ok(())
    }
    fn apply(&self, db: &Connection, expected: Option<&str>, target: Option<&str>) -> Result<()> {
        let name = self.name;
        let key = self.columns[0];
        let field = |i| format!("json_extract(?2,'$[{i}]')");
        let matches = format!("{key}=json_extract(?1,'$[0]') AND {}=?1", self.image(""));
        // A later alias is an independent edit. Preserve it and report a
        // conflict if undo would cascade through it.
        let matches = if name == "artists" {
            format!(
                "{matches} AND NOT EXISTS(SELECT 1 FROM artist_aliases n WHERE n.artist=artists.id AND n.name<>artists.name)"
            )
        } else {
            matches
        };
        let changed = match (expected, target) {
            (None, Some(_)) => {
                let values = (0..self.columns.len())
                    .map(field)
                    .collect::<Vec<_>>()
                    .join(",");
                db.prepare_cached(&format!(
                    "INSERT INTO {name}({}) VALUES({values})",
                    self.columns.join(",")
                ))?
                .execute(params![expected, target])?
            }
            (Some(_), None) => db
                .prepare_cached(&format!("DELETE FROM {name} WHERE {matches}"))?
                .execute([expected])?,
            (Some(_), Some(_)) => {
                let set = self
                    .columns
                    .iter()
                    .enumerate()
                    .skip(1)
                    .map(|(i, c)| format!("{c}={}", field(i)))
                    .collect::<Vec<_>>()
                    .join(",");
                db.prepare_cached(&format!("UPDATE {name} SET {set} WHERE {matches}"))?
                    .execute(params![expected, target])?
            }
            _ => unreachable!(),
        };
        ensure!(changed == 1, "This item has changed since the edit.");
        if name == "artists"
            && expected.is_none()
            && let Some(image) = target
        {
            let fields: serde_json::Value = serde_json::from_str(image)?;
            if let (Some(id), Some(name)) = (fields[0].as_i64(), fields[2].as_str()) {
                db.execute(
                    "UPDATE artist_aliases SET key=?3 WHERE artist=?1 AND name=?2",
                    params![id, name, name.trim().to_lowercase()],
                )?;
            }
        }
        Ok(())
    }
}

struct Row {
    table: usize,
    key: i64,
    before: Option<String>,
    after: Option<String>,
}
enum Changes {
    Rows(Vec<Row>),
    Playlist(PlaylistDelta),
}
pub struct Delta {
    instance: [u8; 16],
    changes: Changes,
    pub bytes: usize,
}

impl Delta {
    pub fn mark_ids(&self) -> Vec<TrackId> {
        let Changes::Rows(rows) = &self.changes else {
            unreachable!()
        };
        rows.iter().map(|r| TrackId::from_key(r.key)).collect()
    }
    pub fn removed_entries(&self, dir: Direction) -> Vec<super::EntryId> {
        let Changes::Playlist(playlist) = &self.changes else {
            unreachable!()
        };
        playlist.removed(dir)
    }
}
/// Owns the outer write transaction while the existing store commands use nested savepoints.
struct Write<'a>(&'a mut Store);
impl Drop for Write<'_> {
    fn drop(&mut self) {
        if !self.0.db.is_autocommit() {
            let _ = self.0.db.execute_batch("ROLLBACK");
        }
    }
}

impl Store {
    pub fn capture<T>(
        &mut self,
        domain: Domain,
        job: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<(T, Option<Arc<Delta>>)> {
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        let write = Write(self);
        let db = &write.0.db;
        let instance = write.0.catalog_instance()?;
        if !db
            .prepare_cached("SELECT 1 FROM sqlite_temp_schema WHERE name='edit_capture'")?
            .exists([])?
        {
            db.execute_batch(
                "CREATE TEMP TABLE edit_rows(t INTEGER, old TEXT, new TEXT);
                              CREATE TEMP TABLE edit_capture(domain INTEGER PRIMARY KEY);",
            )?;
            for (i, table) in TABLES.iter().enumerate() {
                table.capture(db, i)?;
            }
        }
        db.execute("INSERT INTO temp.edit_capture VALUES(?1)", [domain as u8])?;
        let value = job(write.0)?;
        let db = &write.0.db;
        let bytes: usize = db
            .query_row(
                "SELECT coalesce(sum(coalesce(length(CAST(old AS BLOB)),0)
                               + coalesce(length(CAST(new AS BLOB)),0) + 80),0) FROM edit_rows",
                [],
                |row| row.get::<_, i64>(0),
            )?
            .try_into()?;
        ensure!(
            bytes <= MAX_EDIT_BYTES,
            "This edit is too large to undo. Try a smaller selection."
        );
        let mut statement = db.prepare_cached(
            "SELECT t,old,new,json_extract(coalesce(old,new),'$[0]') FROM edit_rows ORDER BY rowid",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok(Row {
                    table: usize::from(row.get::<_, u8>(0)?),
                    before: row.get(1)?,
                    after: row.get(2)?,
                    key: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        db.execute_batch("DELETE FROM temp.edit_capture; DELETE FROM temp.edit_rows; COMMIT")?;
        Ok((
            value,
            (!rows.is_empty()).then(|| {
                Arc::new(Delta {
                    instance,
                    changes: Changes::Rows(rows),
                    bytes,
                })
            }),
        ))
    }

    pub fn capture_playlist<T>(
        &mut self,
        existing: Option<PlaylistId>,
        job: impl FnOnce(&mut Self) -> Result<(PlaylistId, T)>,
    ) -> Result<(T, Option<Arc<Delta>>)> {
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        let write = Write(self);
        let before = existing
            .map(|id| Snapshot::read(write.0, id))
            .transpose()?
            .unwrap_or_default();
        let (id, value) = job(write.0)?;
        ensure!(
            existing.is_none_or(|old| old == id),
            "The playlist identity changed."
        );
        let delta = PlaylistDelta::between(id, before, Snapshot::read(write.0, id)?)
            .map(|playlist| -> Result<_> {
                let bytes = playlist.bytes();
                ensure!(
                    bytes <= MAX_EDIT_BYTES,
                    "This edit is too large to undo. Try a smaller selection."
                );
                Ok(Arc::new(Delta {
                    instance: write.0.catalog_instance()?,
                    changes: Changes::Playlist(playlist),
                    bytes,
                }))
            })
            .transpose()?;
        write.0.db.execute_batch("COMMIT")?;
        Ok((value, delta))
    }

    pub fn replay<T>(
        &mut self,
        delta: &Delta,
        dir: Direction,
        read: impl FnOnce(&Self) -> Result<T>,
    ) -> Result<T> {
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        let write = Write(self);
        ensure!(
            write.0.catalog_instance()? == delta.instance,
            "This edit belongs to another library."
        );
        let apply = |row: &Row| {
            let (expected, target) = dir.values(&row.before, &row.after);
            TABLES[row.table].apply(&write.0.db, expected.as_deref(), target.as_deref())
        };
        match &delta.changes {
            Changes::Playlist(playlist) => playlist.apply(write.0, dir)?,
            Changes::Rows(rows) => match dir {
                Direction::Undo => rows.iter().rev().try_for_each(apply)?,
                Direction::Redo => rows.iter().try_for_each(apply)?,
            },
        }
        let result = read(write.0)?;
        write.0.db.execute_batch("COMMIT")?;
        Ok(result)
    }
}
