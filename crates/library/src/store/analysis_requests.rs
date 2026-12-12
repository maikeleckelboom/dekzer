//! Catalog scope snapshots for explicit analysis. Materialize only locators in
//! SQLite's file-backed TEMP database, then release the catalog snapshot before
//! touching media. Consecutive members reuse one verified stream and CUE sheet.
pub(super) mod bindings;

use super::catalog_owners::{self, OwnerKind};
use analysis_core::{Control, Coordinator, Limits, RequestId, Scope, Submission};
use anyhow::{Context, Result, ensure};
use bindings::resolve;
use rusqlite::{Connection, params};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const PAGE: usize = 128;

// A detached playlist/history identity is still a catalog track. Both the
// logical track and its physical audio must belong to registered collections.
pub(super) const REGISTERED_TRACKS: &str = "CREATE TEMP VIEW IF NOT EXISTS registered_tracks AS
    SELECT t.id,t.source,t.present AND s.present AND a.present AS available
    FROM tracks t JOIN files s ON s.id=t.source JOIN files a ON a.id=t.anchor
    WHERE t.root_id IS NOT NULL AND s.root_id IS NOT NULL";

struct MembershipReader {
    profile: PathBuf,
    reader: Mutex<Option<Connection>>,
}

impl MembershipReader {
    fn check(&self, query: impl FnOnce(&Connection) -> Result<bool>) -> Result<bool> {
        let mut reader = self.reader.lock().unwrap();
        if reader.is_none() {
            if !crate::schema::database(&self.profile).try_exists()? {
                return Ok(false);
            }
            *reader = Some(catalog(&self.profile)?.0);
        }
        query(reader.as_ref().unwrap())
    }
}

impl analysis_core::LibraryMembership for MembershipReader {
    fn contains(&self, key: analysis_core::TrackKey) -> Result<bool> {
        self.check(|db| {
            Ok(db.prepare_cached("SELECT 1 FROM registered_tracks g, catalog_identity WHERE g.id=? AND instance=? AND g.available")?
                .exists(params![key.track, key.catalog])?)
        })
    }

    fn admits(
        &self,
        key: analysis_core::TrackKey,
        target: &analysis_core::Target,
        region: Option<std::ops::Range<u64>>,
    ) -> Result<bool> {
        self.check(|db| {
            let mut query = db.prepare_cached("SELECT s.verified_container,s.audio_scheme,s.verified_audio,t.start_tick,t.end_tick
                FROM registered_tracks g JOIN files s ON s.id=g.source JOIN tracks t ON t.id=g.id, catalog_identity
                WHERE g.id=? AND instance=? AND s.path_key=? AND g.available")?;
            let mut rows = query.query(params![key.track, key.catalog, super::path_key(target.path())])?;
            let Some(row) = rows.next()? else {
                return Ok(false);
            };
            let span = analysis_core::CueSpan {
                start: u64::try_from(row.get::<_, Option<i64>>(3)?.unwrap_or(0))?,
                end: row.get::<_, Option<i64>>(4)?.map(u64::try_from).transpose()?,
            };
            Ok(target.matches_catalog(
                row.get(0)?,
                row.get::<_, Option<String>>(1)?.as_deref(),
                row.get(2)?,
                span,
                region,
            ))
        })
    }

    fn includes_source(&self, path: &Path) -> Result<bool> {
        self.check(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT 1 FROM files f JOIN registered_tracks g ON g.source=f.id
                     WHERE f.path_key=? AND g.available",
                )?
                .exists([super::path_key(path)])?)
        })
    }
}

/// Open the analysis coordinator with library membership checks.
pub fn executor(
    profile: &Path,
    limits: impl FnOnce() -> Result<Limits>,
    busy: bool,
) -> Result<Coordinator> {
    let membership = MembershipReader {
        profile: profile.to_owned(),
        reader: Mutex::default(),
    };
    Coordinator::open_with_membership(profile, limits, busy, Arc::new(membership))
}

pub fn playback_rows(
    profile: &Path,
    program: &crate::timeline::Program,
) -> Result<([u8; 16], Vec<Option<super::Row>>)> {
    let (db, catalog) = catalog(profile)?;
    let store = super::Store { db };
    let tx = store.db.unchecked_transaction()?;
    let mut rows = Vec::with_capacity(program.segments.len());
    for page in program.segments.chunks(PAGE) {
        let tracks: Vec<_> = page.iter().map(|s| s.track.clone()).collect();
        rows.extend(store.preview_rows(&tracks)?);
    }
    tx.commit()?;
    Ok((catalog, rows))
}

fn catalog(profile: &Path) -> Result<(Connection, [u8; 16])> {
    let db = crate::schema::open_reader(&crate::schema::database(profile))
        .context("Open the existing library for analysis")?;
    db.execute_batch("PRAGMA temp_store=FILE")?;
    db.execute_batch(REGISTERED_TRACKS)?;
    let id = crate::schema::catalog_instance(&db)?;
    Ok((db, id))
}

pub fn catalog_instance(profile: &Path) -> Result<[u8; 16]> {
    Ok(catalog(profile)?.1)
}

/// Capture a human-readable label for a command-line request against the same
/// catalog identity that will own its work. A detached target keeps the generic
/// scope label and goes through the normal membership checks.
pub fn scope_label(profile: &Path, expected: [u8; 16], scope: &Scope) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    let (db, actual) = catalog(profile)?;
    ensure!(actual == expected, "The Library changed");
    let (sql, id) = match scope {
        Scope::Track(id) | Scope::Region { track: id, .. } => {
            ("SELECT title FROM tracks WHERE id=?1", *id)
        }
        Scope::Selection(ids) if ids.len() == 1 => ("SELECT title FROM tracks WHERE id=?1", ids[0]),
        Scope::Collection(id) => ("SELECT name FROM roots WHERE id=?1", *id),
        Scope::Playlist(id) => ("SELECT name FROM playlists WHERE id=?1", *id),
        Scope::Disc(id) | Scope::Release(id) => {
            let release = matches!(scope, Scope::Release(_));
            let kind = if release {
                OwnerKind::Release
            } else {
                OwnerKind::Disc
            };
            let Some(disc) = catalog_owners::current_disc(&db, *id, kind)? else {
                return Ok(None);
            };
            let sql = if release {
                "SELECT coalesce(r.title,d.title) FROM discs d LEFT JOIN release_discs r ON r.disc_id=d.id WHERE d.id=?1"
            } else {
                "SELECT title FROM discs WHERE id=?1"
            };
            (sql, disc)
        }
        _ => return Ok(None),
    };
    Ok(db.query_row(sql, [id], |r| r.get(0)).optional()?)
}

pub fn owner(profile: &Path, album: i64, release: bool) -> Result<i64> {
    owner_in_catalog(profile, catalog_instance(profile)?, album, release)
}

pub fn owner_in_catalog(
    profile: &Path,
    expected: [u8; 16],
    album: i64,
    release: bool,
) -> Result<i64> {
    let (db, id) = catalog(profile)?;
    ensure!(id == expected, "The Library changed");
    catalog_owners::current_owner(
        &db,
        album,
        if release {
            OwnerKind::Release
        } else {
            OwnerKind::Disc
        },
    )?
    .context("No current owner for this catalog album")
}

impl super::Store {
    pub fn analysis_titles(
        &self,
        catalog: [u8; 16],
        ids: &[i64],
    ) -> Result<std::collections::HashMap<i64, String>> {
        ensure!(
            ids.len() <= analysis_core::REQUEST_OBSERVATION_PAGE,
            "Analysis track page is too large"
        );
        let tx = self.db.unchecked_transaction()?;
        ensure!(
            crate::schema::catalog_instance(&tx)? == catalog,
            "The Library changed"
        );
        let mut query = tx.prepare_cached("SELECT id,title FROM tracks WHERE id=?")?;
        let mut titles = std::collections::HashMap::new();
        for id in ids {
            use rusqlite::OptionalExtension;
            if let Some((id, title)) = query
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?
            {
                titles.insert(id, title);
            }
        }
        Ok(titles)
    }
}

impl super::Store {
    /// Present tracks in registered collections: the Library scope.
    pub fn analysis_library_tracks(&self, catalog: [u8; 16]) -> Result<u64> {
        let tx = self.db.unchecked_transaction()?;
        ensure!(
            crate::schema::catalog_instance(&tx)? == catalog,
            "The Library changed"
        );
        tx.execute_batch(REGISTERED_TRACKS)?;
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM registered_tracks g JOIN tracks t ON t.id=g.id WHERE t.present=1",
            [],
            |r| r.get(0),
        )?;
        Ok(count as u64)
    }
}

enum Membership<'a> {
    Scope(&'a Scope),
    Retry(&'a Coordinator, RequestId),
}

fn seed(db: &Connection, membership: Membership<'_>, alive: &dyn Fn() -> bool) -> Result<()> {
    let mut add = db.prepare("INSERT OR IGNORE INTO temp.selected(id) VALUES(?1)")?;
    let scope = match membership {
        Membership::Scope(scope) => scope,
        Membership::Retry(coordinator, id) => {
            for id in coordinator.workload_requests(id)? {
                let mut cursor = None;
                loop {
                    ensure!(alive(), "Analysis resolution interrupted");
                    let page = coordinator.activity(id, cursor, PAGE)?;
                    let Some(last) = page.last() else {
                        break;
                    };
                    cursor = Some(last.track);
                    for member in page {
                        if member.needs_reconciliation {
                            add.execute([member.track])?;
                        }
                    }
                }
            }
            return Ok(());
        }
    };
    match scope {
        Scope::BoundMembers => anyhow::bail!("Already-bound membership has no catalog scope"),
        Scope::Track(id) | Scope::Region { track: id, .. } => {
            add.execute([id])?;
        }
        Scope::Selection(ids) => {
            for id in ids {
                add.execute([id])?;
            }
        }
        Scope::Library => {
            db.execute("INSERT INTO temp.selected SELECT t.id FROM registered_tracks g JOIN tracks t ON t.id=g.id WHERE t.present=1", [])?;
        }
        Scope::Collection(root) => {
            ensure!(
                db.prepare("SELECT 1 FROM roots WHERE id=?1")?
                    .exists([root])?,
                "The collection is no longer registered"
            );
            db.execute(
                "INSERT INTO temp.selected SELECT t.id FROM registered_tracks g JOIN tracks t ON t.id=g.id WHERE t.root_id=?1 AND t.present=1",
                [root],
            )?;
        }
        Scope::Playlist(id) => {
            ensure!(
                db.prepare("SELECT 1 FROM playlists WHERE id=?1")?
                    .exists([id])?,
                "The playlist is no longer available"
            );
            db.execute("INSERT OR IGNORE INTO temp.selected SELECT track_id FROM playlist_entries WHERE playlist_id=?1", [id])?;
        }
        Scope::Release(id) | Scope::Disc(id) => {
            let kind = if matches!(scope, Scope::Release(_)) {
                OwnerKind::Release
            } else {
                OwnerKind::Disc
            };
            ensure!(
                catalog_owners::current_disc(db, *id, kind)?.is_some(),
                "The release or disc owner is no longer current"
            );
            let members = catalog_owners::CURRENT_MEMBERS;
            db.execute(
                &format!("INSERT INTO temp.selected SELECT track_id FROM ({members}) WHERE owner_id=?1 AND kind=?2"),
                params![id, kind.sql()],
            )?;
        }
    }
    Ok(())
}

fn snapshot(
    db: &mut Connection,
    membership: Membership<'_>,
    alive: &dyn Fn() -> bool,
) -> Result<()> {
    db.execute_batch(
        "CREATE TEMP TABLE selected(id INTEGER PRIMARY KEY);
        PRAGMA temp.cache_size=-2048;
        PRAGMA temp.max_page_count=65536;",
    )?;
    let tx = db.transaction()?;
    seed(&tx, membership, alive)?;
    tx.execute_batch(
        "CREATE TEMP TABLE locators AS SELECT q.id AS track,
          t.source,s.path AS source_path,s.verified_audio,s.audio_scheme,
          t.anchor,a.path AS sheet_path,a.verified_container AS sheet_revision,
          t.part,t.start_tick,t.end_tick,s.verified_container AS source_revision,
          coalesce(t.present AND a.present AND s.present,0) AS available,
          EXISTS(SELECT 1 FROM registered_tracks g WHERE g.id=t.id) AS registered
        FROM temp.selected q LEFT JOIN tracks t ON t.id=q.id
        LEFT JOIN files s ON s.id=t.source LEFT JOIN files a ON a.id=t.anchor;
        DROP TABLE temp.selected;",
    )?;
    tx.commit()?;
    db.execute(
        "CREATE INDEX temp.locators_order ON locators(source,anchor,track)",
        [],
    )?;
    Ok(())
}

/// Independently resolve a small qualification fixture without consulting
/// retained results or submitting work. Only the declared offline Track may fail.
#[cfg(feature = "qualification")]
pub fn qualification_members(
    profile: &Path,
    scope: &Scope,
    missing: Option<i64>,
) -> Result<([u8; 16], Vec<analysis_core::Member>)> {
    use analysis_core::{Member, Output, ResolvedMember};
    let (mut db, catalog) = catalog(profile)?;
    snapshot(&mut db, Membership::Scope(scope), &|| true)?;
    let mut members = Vec::new();
    let mut offline = None;
    resolve(
        &db,
        scope,
        Output::SpectralPreview,
        &|| true,
        |_| Ok(Vec::new()),
        |page| {
            for row in page {
                match row {
                    ResolvedMember::Bound(m) => members.push(Member {
                        track: m.track,
                        target: m.target.clone(),
                    }),
                    ResolvedMember::Unavailable { track, .. } if Some(*track) == missing => {
                        offline = Some(*track)
                    }
                    _ => anyhow::bail!("Could not verify the current Track binding"),
                }
            }
            Ok(())
        },
    )?;
    ensure!(
        offline == missing && catalog_instance(profile)? == catalog,
        "Fixture membership changed"
    );
    Ok((catalog, members))
}

fn fill(
    profile: &Path,
    coordinator: &Coordinator,
    info: &analysis_core::RequestInfo,
    submission: Submission,
    alive: &dyn Fn() -> bool,
) -> Result<()> {
    let (mut db, current) = catalog(profile)?;
    ensure!(
        current == info.catalog,
        "The request belongs to a different catalog"
    );
    snapshot(&mut db, Membership::Scope(&info.scope), alive)?;
    let discovered: i64 = db.query_row("SELECT count(*) FROM locators", [], |r| r.get(0))?;
    coordinator.note_discovered(submission, discovered as u64)?;
    resolve(
        &db,
        &info.scope,
        info.output,
        alive,
        |observed| coordinator.append_retained(submission, observed, alive),
        |page| coordinator.append_page(submission, page),
    )?;
    ensure!(
        catalog_instance(profile)? == info.catalog,
        "Catalog replaced during analysis resolution"
    );
    coordinator.seal(submission)?;
    Ok(())
}

#[cfg(any(test, feature = "test-support"))]
pub fn submit(
    profile: &Path,
    coordinator: &Coordinator,
    token: &str,
    scope: Scope,
    output: analysis_core::Output,
    alive: &dyn Fn() -> bool,
) -> Result<RequestId> {
    let catalog_id = catalog_instance(profile)?;
    submit_in_catalog(
        profile,
        coordinator,
        (catalog_id, token),
        scope,
        output,
        alive,
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn submit_in_catalog(
    profile: &Path,
    coordinator: &Coordinator,
    (catalog_id, token): ([u8; 16], &str),
    scope: Scope,
    output: analysis_core::Output,
    alive: &dyn Fn() -> bool,
) -> Result<RequestId> {
    ensure!(
        catalog_instance(profile)? == catalog_id,
        "The Library changed"
    );
    let submission = coordinator.begin_scope(token, catalog_id, scope, output)?;
    complete(profile, coordinator, submission, alive)?;
    Ok(submission.id)
}

pub fn resume(
    profile: &Path,
    coordinator: &Coordinator,
    info: &analysis_core::RequestInfo,
    alive: &dyn Fn() -> bool,
) -> Result<()> {
    coordinator.control(info.id, Control::Resume)?;
    if !info.sealed && !coordinator.paused() {
        let submission = coordinator.restart_resolution(&coordinator.request(info.id)?)?;
        complete(profile, coordinator, submission, alive)?;
    }
    Ok(())
}

pub fn complete(
    profile: &Path,
    coordinator: &Coordinator,
    submission: Submission,
    alive: &dyn Fn() -> bool,
) -> Result<()> {
    if submission.sealed {
        return Ok(());
    }
    let info = coordinator.request(submission.id)?;
    if let Err(error) = fill(profile, coordinator, &info, submission, alive) {
        if alive() {
            let detail = error.to_string();
            coordinator.resolution_error(
                submission,
                &detail[..detail.floor_char_boundary(detail.len().min(4096))],
            )?;
        }
        return Err(error.context(format!("Resolve analysis request {}", submission.id.0)));
    }
    Ok(())
}

pub fn retry(
    profile: &Path,
    coordinator: &Coordinator,
    id: RequestId,
    alive: &dyn Fn() -> bool,
) -> Result<()> {
    let info = coordinator.request(id)?;
    ensure!(
        catalog_instance(profile)? == info.catalog,
        "The request belongs to a different catalog"
    );
    coordinator.queue_retry(id)?;
    if coordinator.paused() {
        return Ok(());
    }
    let current = coordinator.request(id)?;
    if current.sealed {
        reconcile_pending(profile, coordinator, &current, alive)
    } else {
        let submission = coordinator.restart_resolution(&current)?;
        complete(profile, coordinator, submission, alive)
    }
}

pub fn reconcile_pending(
    profile: &Path,
    coordinator: &Coordinator,
    info: &analysis_core::RequestInfo,
    alive: &dyn Fn() -> bool,
) -> Result<()> {
    ensure!(alive(), "Analysis retry interrupted");
    let (mut db, catalog_id) = catalog(profile)?;
    ensure!(info.catalog == catalog_id, "The Library changed");
    let id = info.id;
    if info.scope != Scope::BoundMembers {
        snapshot(&mut db, Membership::Retry(coordinator, id), alive)?;
        resolve(
            &db,
            &info.scope,
            info.output,
            alive,
            |_| Ok(Vec::new()),
            |page| {
                ensure!(
                    catalog_instance(profile)? == catalog_id,
                    "Catalog replaced during analysis retry"
                );
                for id in coordinator.workload_requests(id)? {
                    ensure!(alive(), "Analysis retry interrupted");
                    coordinator.reconcile_if_current(id, catalog_id, page, info.generation)?;
                }
                Ok(())
            },
        )?;
    }
    ensure!(alive(), "Analysis retry interrupted");
    coordinator.finish_retry(id, info.generation)
}

pub fn recover_pending(
    profile: &Path,
    coordinator: &Coordinator,
    alive: &dyn Fn() -> bool,
) -> Result<()> {
    let mut catalog_id = None;
    let mut cursor = None;
    let mut first_error = None;
    loop {
        ensure!(alive(), "Analysis resolution interrupted");
        let page = coordinator.requests(cursor, PAGE)?;
        let Some(last) = page.last() else {
            return first_error.map_or(Ok(()), Err);
        };
        cursor = Some(last.id);
        for info in page {
            if info.batch.is_some_and(|id| id != info.id)
                || (info.sealed && !info.retry_pending)
                || info.control != "active"
                || info.resolution_error.is_some()
            {
                continue;
            }
            if catalog_id.is_none() {
                catalog_id = Some(catalog_instance(profile)?);
            }
            if Some(info.catalog) == catalog_id
                && let Err(error) = if info.sealed {
                    reconcile_pending(profile, coordinator, &info, alive)
                } else {
                    let submission = coordinator.restart_resolution(&info)?;
                    complete(profile, coordinator, submission, alive)
                }
            {
                first_error.get_or_insert(error);
            }
        }
    }
}

#[cfg(test)]
mod tests;
