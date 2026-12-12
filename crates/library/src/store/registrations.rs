//! Restore registration by identity, then let a fresh verified scan establish membership.
use super::{Root, RootId, Store, now, path_key};
use anyhow::{Result, bail, ensure};
use rusqlite::{Transaction, TransactionBehavior, params};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registration {
    pub id: RootId,
    path: PathBuf,
    name: String,
    added: i64,
}

fn inside(outer: &str, inner: &str) -> bool {
    inner
        .strip_prefix(outer)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['\\', '/']))
        || outer.ends_with(['\\', '/']) && inner.starts_with(outer)
}

fn insert(tx: &Transaction, path: &Path, saved: Option<&Registration>) -> Result<Registration> {
    let text = path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("{} has an unsupported name", path.display()))?;
    let key = path_key(path);
    let registrations = {
        let mut stmt = tx.prepare("SELECT path_key, name FROM roots")?;
        stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (other, name) in registrations {
        if inside(&other, &key) {
            bail!(
                "{} is already in the library as part of {}",
                path.display(),
                name
            );
        }
        if inside(&key, &other) {
            bail!("{} contains the collection {}", path.display(), name);
        }
    }
    let name = saved.map_or_else(|| crate::library::display_name(path), |r| r.name.clone());
    let added = saved.map_or_else(now, |r| r.added);
    tx.execute(
        "INSERT INTO roots(id,path,path_key,name,added_at) VALUES(?1,?2,?3,?4,?5)",
        params![saved.map(|r| r.id), text, key, name, added],
    )?;
    let id = tx.last_insert_rowid();
    if saved.is_some() {
        // Keep stable IDs even if the session closes before the rescan.
        for table in ["tracks", "files", "discs"] {
            tx.execute(
                &format!("DELETE FROM temp.retired_{table} WHERE root=?1"),
                [id],
            )?;
        }
        tx.execute(
            "UPDATE catalog_owners SET root_id=?1,disc=NULL WHERE root_id IS NULL AND id IN
                (SELECT owner FROM temp.retired_owners WHERE root=?1)",
            [id],
        )?;
    }
    Ok(Registration {
        id,
        path: path.to_owned(),
        name,
        added,
    })
}

impl Store {
    #[cfg(any(
        test,
        feature = "test-support",
        all(windows, feature = "qualification")
    ))]
    pub fn add_root(&mut self, path: &Path) -> Result<RootId> {
        Ok(self.register_folder(path)?.0.id)
    }

    pub fn register_folder(&mut self, path: &Path) -> Result<(Registration, Vec<Root>)> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let registration = insert(&tx, path, None)?;
        let roots = self.roots()?;
        tx.commit()?;
        Ok((registration, roots))
    }

    pub fn restore_registration(&mut self, r: &Registration) -> Result<Vec<Root>> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        insert(&tx, &r.path, Some(r))?;
        let roots = self.roots()?;
        tx.commit()?;
        Ok(roots)
    }

    pub fn unregister_folder(
        &mut self,
        id: RootId,
        expected: Option<&Registration>,
    ) -> Result<(Registration, Vec<Root>)> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let registration = tx.query_row(
            "SELECT path,name,added_at FROM roots WHERE id=?1",
            [id],
            |row| {
                Ok(Registration {
                    id,
                    path: PathBuf::from(row.get::<_, String>(0)?),
                    name: row.get(1)?,
                    added: row.get(2)?,
                })
            },
        )?;
        ensure!(
            expected.is_none_or(|r| r == &registration),
            "The collection registration has changed."
        );
        self.remember_listening_releases(&tx, id)?;
        // A replay can still name detached tracks and a dormant artwork owner.
        // Keep only identifiers in SQLite's temporary database until the writer exits.
        tx.execute_batch("CREATE TEMP TABLE IF NOT EXISTS retired_roots(id INTEGER PRIMARY KEY,path_key TEXT NOT NULL);
                          CREATE TEMP TABLE IF NOT EXISTS retired_owners(owner INTEGER PRIMARY KEY,root INTEGER NOT NULL);
                          CREATE TEMP TABLE IF NOT EXISTS retired_tracks(id INTEGER PRIMARY KEY,root INTEGER NOT NULL);
                          CREATE TEMP TABLE IF NOT EXISTS retired_files(id INTEGER PRIMARY KEY,root INTEGER NOT NULL);
                          CREATE TEMP TABLE IF NOT EXISTS retired_discs(id INTEGER PRIMARY KEY,root INTEGER NOT NULL);")?;
        tx.execute(
            "INSERT OR REPLACE INTO retired_roots SELECT id,path_key FROM roots WHERE id=?1",
            [id],
        )?;
        tx.execute("INSERT OR REPLACE INTO retired_owners SELECT id,root_id FROM catalog_owners WHERE root_id=?1",[id])?;
        for table in ["tracks", "files", "discs"] {
            tx.execute(&format!("INSERT OR REPLACE INTO temp.retired_{table} SELECT id,root_id FROM {table} WHERE root_id=?1"),[id])?;
        }
        tx.execute(
            "DELETE FROM release_discs WHERE disc_id IN (SELECT id FROM discs WHERE root_id=?1)",
            [id],
        )?;
        tx.execute("DELETE FROM roots WHERE id=?1", [id])?;
        let roots = self.roots()?;
        tx.commit()?;
        Ok((registration, roots))
    }

    pub(super) fn has_retired(&self) -> Result<bool> {
        Ok(self
            .db
            .prepare("SELECT 1 FROM sqlite_temp_schema WHERE name='retired_tracks'")?
            .exists([])?)
    }

    pub fn release_retired(&mut self) -> Result<()> {
        if !self.has_retired()? {
            return Ok(());
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // A peer may have registered the same music again and exited before
        // its scan reattached the rows. A null root alone does not retire them.
        let paths = tx
            .prepare("SELECT path_key FROM roots")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut retired = tx.prepare("SELECT id,path_key FROM retired_roots")?;
        for row in retired.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
            let (id, old) = row?;
            if paths
                .iter()
                .any(|live| inside(live, &old) || inside(&old, live))
            {
                for table in ["tracks", "files", "discs"] {
                    tx.execute(
                        &format!("DELETE FROM temp.retired_{table} WHERE root=?1"),
                        [id],
                    )?;
                }
            }
        }
        drop(retired);
        tx.execute_batch("DELETE FROM tracks WHERE root_id IS NULL AND id IN (SELECT id FROM retired_tracks)
             AND id NOT IN (SELECT track_id FROM likes UNION SELECT track_id FROM ratings
                UNION SELECT track_id FROM playlist_entries UNION SELECT track_id FROM musical_markers
                UNION SELECT track_id FROM musical_corrections
                UNION SELECT track_id FROM listening_occurrences WHERE track_id IS NOT NULL
                UNION SELECT track_id FROM listening_release_evidence
                UNION SELECT track FROM track_artist_edits
                UNION SELECT track FROM catalog_owner_witnesses WHERE owner IN
                   (SELECT owner FROM artwork_edits UNION SELECT owner FROM artwork_booklet_order));
             DELETE FROM files WHERE root_id IS NULL AND id IN (SELECT id FROM retired_files)
                AND id NOT IN (SELECT anchor FROM tracks UNION SELECT source FROM tracks);
             DELETE FROM discs WHERE root_id IS NULL AND id IN (SELECT id FROM retired_discs)
                AND id NOT IN (SELECT disc_id FROM tracks WHERE disc_id IS NOT NULL);")?;
        tx.commit()?;
        Ok(())
    }
}
