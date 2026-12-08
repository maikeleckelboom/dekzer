//! The one-time conversion of a historical Dekzer profile into the clean
//! persistence generation (docs/engineering/persistence.md).
//!
//! It reads a closed historical profile and writes a new profile directory;
//! it never modifies the original. Each historical store is first copied
//! with SQLite's backup API into a private staging area and checked. The
//! staging copies are normalized by the recorded conversion rules below,
//! and their canonical views are read. The new stores are then created by
//! their own migration chains and filled from the staging copies, and their
//! views must equal the staging views exactly.
//!
//! Supported inputs: library schema 8 or 9 (no application ID), identity
//! store schema 2, analysis store `DKAN` schema 3 or 4. Anything else is
//! refused. A schema-6 library has no `catalog_identity`.
//!
//! Conversion rules:
//! - Identities join the library; authored images move to `Library/Artwork/`.
//! - An image row with no recorded digest records the digest of its file.
//!   An unreferenced image whose file is missing is marked reclaimed.
//! - Cover choices an earlier build kept in `workspace-v1.json` are adopted
//!   for subjects without a choice, unless the identity store records that
//!   it adopted that file; the workspace file then omits them.
//! - The workspace file's `dekzer.locations` panel key becomes `dekzer.files`.
//! - Derived projections (search indexes, listening totals and groups) are
//!   rebuilt by the new store's triggers and must equal the historical ones.
//! - Analysis products keep their recipe keys and producers: every historical
//!   product was decoded at decode revision 1.
//! - An analysis job an earlier build failed for storage, without the denial
//!   record that lets a larger budget requeue it, is queued again.
//! - `Cache/`, locks and SQLite sidecars are not copied; every other file
//!   is, and is verified by digest.
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags, params};
use schema_migrations::view::View;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fmt::Write as _,
    path::{Path, PathBuf},
};

const LIBRARY: &str = "library.sqlite3";
const IDENTITIES: &str = "identities.sqlite3";
const ANALYSIS: &str = "analysis.sqlite3";
const WORKSPACE: &str = "workspace-v1.json";
const HISTORICAL_ANALYSIS_ID: u32 = 0x444B_414E; // DKAN

/// What a conversion read, wrote and verified.
#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub library_schema: u32,
    pub identity_schema: Option<u32>,
    pub analysis_schema: Option<u32>,
    pub personal: Vec<Section>,
    pub intent: Vec<Section>,
    pub products: Vec<Section>,
    pub rules: Vec<String>,
    pub images: usize,
    /// Other profile files, relative to the profile, with their SHA-256.
    pub files: Vec<(String, String)>,
    /// Analysis requests of another catalog than the library's.
    pub foreign_requests: u64,
}

#[derive(Debug, Serialize)]
pub struct Section {
    pub name: &'static str,
    pub rows: u64,
    pub digest: String,
}

fn sections(view: &View) -> Vec<Section> {
    view.0
        .iter()
        .map(|s| Section {
            name: s.name,
            rows: s.rows,
            digest: s.digest.clone(),
        })
        .collect()
}

/// Converts the closed historical profile at `historical` into a new
/// profile at `destination`, which must not exist or be empty.
pub fn convert(historical: &Path, destination: &Path) -> Result<Report> {
    let historical = historical
        .canonicalize()
        .context("The historical profile does not exist")?;
    ensure!(
        historical.join(LIBRARY).is_file(),
        "{} has no {LIBRARY}",
        historical.display()
    );
    if destination.exists() {
        ensure!(
            std::fs::read_dir(destination)?.next().is_none(),
            "The destination {} is not empty",
            destination.display()
        );
    }
    std::fs::create_dir_all(destination)?;
    let destination = destination.canonicalize()?;
    ensure!(
        !destination.starts_with(&historical) && !historical.starts_with(&destination),
        "The destination must be outside the historical profile"
    );
    let staging = destination.join(".conversion");
    std::fs::create_dir(&staging)?;
    let result = convert_staged(&historical, &destination, &staging);
    std::fs::remove_dir_all(&staging)?;
    if result.is_err() {
        // Leave nothing that could be mistaken for a converted profile.
        for entry in std::fs::read_dir(&destination)? {
            let path = entry?.path();
            if path.is_dir() {
                std::fs::remove_dir_all(path)?;
            } else {
                std::fs::remove_file(path)?;
            }
        }
    }
    result
}

fn convert_staged(historical: &Path, destination: &Path, staging: &Path) -> Result<Report> {
    let mut report = Report::default();
    let library = stage(&historical.join(LIBRARY), &staging.join(LIBRARY))?;
    report.library_schema = version(&library)?;
    ensure!(
        application_id(&library)? == 0 && matches!(report.library_schema, 8 | 9),
        "Library schema {} is not a supported historical library (8 or 9)",
        report.library_schema
    );
    complete(&library, &fresh_library()?)?;
    stage_identities(historical, staging, &library, &mut report)?;
    adopt_workspace(historical, &library, &mut report)?;
    let before = library_core::schema::verify::verify_personal(&library)?;
    report.personal = sections(&before);
    drop(library);

    let new = destination.join(library_core::schema::FILE_NAME);
    let mut db = Connection::open(&new)?;
    library_core::schema::SCHEMA.open(&mut db, env!("CARGO_PKG_VERSION"))?;
    db.execute(
        "ATTACH DATABASE ?1 AS old",
        [staging.join(LIBRARY).to_string_lossy()],
    )?;
    copy_library(&mut db)?;
    let after = library_core::schema::verify::verify_personal(&db)?;
    let differences = before.differences(&after);
    ensure!(
        differences.is_empty(),
        "The converted library differs: {differences:?}"
    );
    for (projection, order) in [
        ("listening_totals", "track_id"),
        ("listening_groups", "kind, key, label"),
    ] {
        ensure!(
            projection_view(&db, "old", projection, order)?
                == projection_view(&db, "main", projection, order)?,
            "The rebuilt {projection} differ from the historical ones"
        );
    }
    db.execute_batch("DETACH DATABASE old")?;
    report.images = copy_artwork(historical, destination, &db)?;
    library_core::schema::verify::verify_artwork(&db, &library_core::schema::artwork(destination))?;
    let catalog: Vec<u8> =
        db.query_row("SELECT instance FROM catalog_identity", [], |r| r.get(0))?;
    checked(&db)?;
    drop(db);

    convert_analysis(historical, destination, staging, &catalog, &mut report)?;
    copy_files(historical, destination, &mut report)?;
    Ok(report)
}

/// Copies a closed store with SQLite's backup API and checks the copy.
fn stage(source: &Path, staged: &Path) -> Result<Connection> {
    let source = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("Open {}", source.display()))?;
    source.backup(
        rusqlite::MAIN_DB,
        staged,
        None::<fn(rusqlite::backup::Progress)>,
    )?;
    drop(source);
    let db = Connection::open(staged)?;
    checked(&db)?;
    Ok(db)
}

fn checked(db: &Connection) -> Result<()> {
    let integrity: String = db.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    ensure!(integrity == "ok", "Integrity check failed: {integrity}");
    let violations: i64 =
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })?;
    ensure!(violations == 0, "{violations} foreign key violations");
    Ok(())
}

fn version(db: &Connection) -> Result<u32> {
    Ok(db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? as u32)
}

fn application_id(db: &Connection) -> Result<u32> {
    Ok(db.pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0))? as u32)
}

fn fresh_library() -> Result<Connection> {
    let mut db = Connection::open_in_memory()?;
    library_core::schema::SCHEMA.open(&mut db, "conversion")?;
    Ok(db)
}

fn fresh_analysis() -> Result<Connection> {
    let mut db = Connection::open_in_memory()?;
    analysis_core::schema::SCHEMA.open(&mut db, "conversion")?;
    Ok(db)
}

/// Ordinary tables of `db`'s main schema, without search index shadows.
fn tables(db: &Connection, schema: &str) -> Result<BTreeSet<String>> {
    let virtual_tables: Vec<String> = db
        .prepare(&format!(
            "SELECT name FROM {schema}.sqlite_schema WHERE type='table' AND sql LIKE 'CREATE VIRTUAL%'"
        ))?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(db
        .prepare(&format!(
            "SELECT name FROM {schema}.sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'
             AND sql NOT LIKE 'CREATE VIRTUAL%'"
        ))?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter(|name| {
            name != "schema_history"
                && !virtual_tables
                    .iter()
                    .any(|v| name.starts_with(&format!("{v}_")))
        })
        .collect())
}

/// Creates, empty, the tables the current schema has and the staging copy
/// lacks, so the canonical views read both alike.
fn complete(staged: &Connection, fresh: &Connection) -> Result<()> {
    let present = tables(staged, "main")?;
    for name in tables(fresh, "main")?.difference(&present) {
        let sql: String = fresh.query_row(
            "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?1",
            [name],
            |r| r.get(0),
        )?;
        staged.execute_batch(&sql)?;
    }
    Ok(())
}

fn columns(db: &Connection, schema: &str, table: &str) -> Result<Vec<String>> {
    Ok(db
        .prepare("SELECT name FROM pragma_table_info(?1, ?2)")?
        .query_map(params![table, schema], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Copies the columns both schemas have, preserving every row identity.
fn copy_table(db: &Connection, table: &str) -> Result<()> {
    let old = columns(db, "old", table)?;
    if old.is_empty() {
        return Ok(());
    }
    let shared: Vec<String> = columns(db, "main", table)?
        .into_iter()
        .filter(|c| old.contains(c))
        .map(|c| format!("\"{c}\""))
        .collect();
    let list = shared.join(", ");
    db.execute_batch(&format!(
        "INSERT INTO main.\"{table}\"({list}) SELECT {list} FROM old.\"{table}\";"
    ))
    .with_context(|| format!("Copy {table}"))
}

/// Tables filled by the new store's own triggers, compared afterwards.
const LIBRARY_DERIVED: &[&str] = &["listening_totals", "listening_groups"];
/// Singletons the new store creates and the conversion overwrites.
const LIBRARY_SINGLETONS: &[&str] = &["catalog_identity", "artwork_publication"];
/// Personal data and the index, in an order that satisfies foreign keys.
const LIBRARY_COPIED: &[&str] = &[
    "roots",
    "files",
    "artists",
    "albums",
    "release_discs",
    "tracks",
    "likes",
    "ratings",
    "playlists",
    "playlist_entries",
    "artwork_owners",
    "artwork_witnesses",
    "artwork_edits",
    "listening_occurrences",
    "listening_minutes",
    "listening_release_evidence",
    "musical_markers",
    "artwork_booklet_order",
    "images",
    "identities",
];

fn copy_library(db: &mut Connection) -> Result<()> {
    // Every table of the new schema must have a conversion rule.
    for table in tables(db, "main")? {
        ensure!(
            LIBRARY_COPIED.contains(&table.as_str())
                || LIBRARY_DERIVED.contains(&table.as_str())
                || LIBRARY_SINGLETONS.contains(&table.as_str()),
            "The library table {table} has no conversion rule"
        );
    }
    let tx = db.transaction()?;
    for table in LIBRARY_COPIED {
        copy_table(&tx, table)?;
    }
    tx.execute_batch(
        "UPDATE main.catalog_identity SET instance = (SELECT instance FROM old.catalog_identity WHERE id = 1);
         UPDATE main.artwork_publication SET revision = coalesce(
             (SELECT revision FROM old.artwork_publication WHERE id = 1), revision);
         UPDATE main.sqlite_sequence SET seq = max(seq,
             coalesce((SELECT o.seq FROM old.sqlite_sequence o WHERE o.name = main.sqlite_sequence.name), 0));",
    )?;
    tx.commit()?;
    Ok(())
}

fn projection_view(db: &Connection, schema: &str, table: &str, order: &str) -> Result<View> {
    let sql = format!("SELECT * FROM {schema}.{table} ORDER BY {order}");
    View::read(db, &[("projection", sql.as_str())])
}

/// Copies the identity store's rows into the staged library and fills in
/// the digests it did not record.
fn stage_identities(
    historical: &Path,
    staging: &Path,
    library: &Connection,
    report: &mut Report,
) -> Result<()> {
    let path = historical.join(IDENTITIES);
    if !path.is_file() {
        return Ok(());
    }
    let identities = stage(&path, &staging.join(IDENTITIES))?;
    let schema = version(&identities)?;
    ensure!(
        schema == 2,
        "Identity store schema {schema} is not supported (2)"
    );
    report.identity_schema = Some(schema);
    drop(identities);
    library.execute(
        "ATTACH DATABASE ?1 AS ident",
        [staging.join(IDENTITIES).to_string_lossy()],
    )?;
    library.execute_batch(
        "INSERT INTO main.images(id, file, digest, reclaimed) SELECT id, file, digest, reclaimed FROM ident.images;
         INSERT INTO main.identities SELECT kind, subject, identity, image FROM ident.identities;
         CREATE TEMP TABLE adopted AS SELECT source FROM ident.adopted;
         DETACH DATABASE ident;",
    )?;
    let artwork = historical.join("Artwork");
    let unrecorded: Vec<(i64, String)> = library
        .prepare("SELECT id, file FROM images WHERE reclaimed = 0 AND digest = '' ORDER BY id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, file) in unrecorded {
        if let Ok(bytes) = std::fs::read(artwork.join(&file)) {
            library.execute(
                "UPDATE images SET digest = ?1 WHERE id = ?2",
                params![library_core::identities::store::digest(&bytes), id],
            )?;
            report
                .rules
                .push(format!("Recorded the digest of the authored image {file}"));
        }
    }
    let missing: Vec<(i64, String, bool)> = library
        .prepare(
            "SELECT id, file, EXISTS(SELECT 1 FROM identities i WHERE i.image = images.file)
             FROM images WHERE reclaimed = 0 ORDER BY id",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter(|(_, file, _)| !artwork.join(file).is_file())
        .collect();
    for (id, file, referenced) in missing {
        ensure!(!referenced, "The authored image {file} is missing");
        library.execute("UPDATE images SET reclaimed = 1 WHERE id = ?1", [id])?;
        report.rules.push(format!(
            "Marked the unreferenced, missing image {file} reclaimed"
        ));
    }
    Ok(())
}

/// Adopts cover choices kept in the historical workspace file, unless the
/// identity store already adopted them.
fn adopt_workspace(historical: &Path, library: &Connection, report: &mut Report) -> Result<()> {
    let Ok(text) = std::fs::read_to_string(historical.join(WORKSPACE)) else {
        return Ok(());
    };
    let workspace: serde_json::Value =
        serde_json::from_str(&text).context("Read the historical workspace file")?;
    let Some(choices) = workspace.get("identities") else {
        return Ok(());
    };
    // The identity store, when there is one, records the workspace files
    // whose choices it already adopted.
    let identity_store: bool = library.query_row(
        "SELECT EXISTS(SELECT 1 FROM temp.sqlite_schema WHERE name = 'adopted')",
        [],
        |r| r.get(0),
    )?;
    let adopted = identity_store
        && library.query_row(
            "SELECT EXISTS(SELECT 1 FROM temp.adopted WHERE source = ?1)",
            [WORKSPACE],
            |r| r.get(0),
        )?;
    if adopted {
        report
            .rules
            .push("The workspace's cover choices were already adopted".into());
        return Ok(());
    }
    let choices: library_core::identities::Choices =
        serde_json::from_value(choices.clone()).context("Read the workspace's cover choices")?;
    let tx = library.unchecked_transaction()?;
    let count = library_core::identities::store::adopt_workspace_choices(
        &tx,
        &choices,
        &historical.join("Artwork"),
    )?;
    tx.commit()?;
    report.rules.push(format!(
        "Adopted {count} cover choices from the workspace file"
    ));
    Ok(())
}

fn copy_artwork(historical: &Path, destination: &Path, db: &Connection) -> Result<usize> {
    let target = library_core::schema::artwork(destination);
    std::fs::create_dir_all(&target)?;
    let files: Vec<(String, String)> = db
        .prepare("SELECT file, digest FROM images WHERE reclaimed = 0 ORDER BY file")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (file, digest) in &files {
        let bytes = std::fs::read(historical.join("Artwork").join(file))
            .with_context(|| format!("Read the authored image {file}"))?;
        ensure!(
            library_core::identities::store::digest(&bytes) == *digest,
            "The authored image {file} does not match its recorded digest"
        );
        std::fs::write(target.join(file), &bytes)?;
    }
    Ok(files.len())
}

/// Tables filled by the converted store's own creation or recovery.
const ANALYSIS_SINGLETONS: &[&str] = &["execution_policy"];
const ANALYSIS_COPIED: &[&str] = &[
    "jobs",
    "job_dependencies",
    "locations",
    "requests",
    "members",
    "artifacts",
    "stem_chunks",
    "request_batches",
    "request_retries",
    "request_labels",
    "request_reuse",
    "storage_denials",
];

fn convert_analysis(
    historical: &Path,
    destination: &Path,
    staging: &Path,
    catalog: &[u8],
    report: &mut Report,
) -> Result<()> {
    let path = historical.join(ANALYSIS);
    if !path.is_file() {
        return Ok(());
    }
    let staged = stage(&path, &staging.join(ANALYSIS))?;
    let schema = version(&staged)?;
    ensure!(
        application_id(&staged)? == HISTORICAL_ANALYSIS_ID && matches!(schema, 3 | 4),
        "Analysis store schema {schema} is not supported (DKAN 3 or 4)"
    );
    report.analysis_schema = Some(schema);
    // A schema-3 store has none of the later workload tables yet.
    complete(&staged, &fresh_analysis()?)?;
    staged.execute_batch("INSERT OR IGNORE INTO execution_policy VALUES(1,0,0,NULL);")?;
    // Earlier builds failed a job for storage without recording the denial
    // that lets a larger budget requeue it.
    let requeued = staged.execute(
        "UPDATE jobs SET state = 'queued', detail = NULL
         WHERE state = 'failed' AND detail = ?1 AND NOT obsolete
           AND id NOT IN (SELECT job FROM storage_denials)",
        [analysis_core::STORAGE_EXHAUSTED],
    )?;
    if requeued > 0 {
        report.rules.push(format!(
            "Requeued {requeued} analysis jobs an earlier build failed for storage without recording the denial"
        ));
    }
    let intent = analysis_core::schema::verify_intent(&staged)?;
    let products = analysis_core::schema::verify_products(&staged)?;
    report.intent = sections(&intent);
    report.products = sections(&products);
    report.foreign_requests = staged.query_row(
        "SELECT count(*) FROM requests WHERE catalog <> ?1",
        [catalog],
        |r| r.get::<_, i64>(0),
    )? as u64;
    drop(staged);

    let mut db = Connection::open(analysis_core::schema::database(destination))?;
    analysis_core::schema::SCHEMA.open(&mut db, env!("CARGO_PKG_VERSION"))?;
    db.execute(
        "ATTACH DATABASE ?1 AS old",
        [staging.join(ANALYSIS).to_string_lossy()],
    )?;
    for table in tables(&db, "main")? {
        ensure!(
            ANALYSIS_COPIED.contains(&table.as_str())
                || ANALYSIS_SINGLETONS.contains(&table.as_str()),
            "The analysis table {table} has no conversion rule"
        );
    }
    let tx = db.transaction()?;
    tx.execute_batch("PRAGMA defer_foreign_keys = ON;")?;
    for table in ANALYSIS_COPIED {
        copy_table(&tx, table)?;
    }
    tx.execute_batch(
        "UPDATE main.execution_policy SET (paused, parallel, next_request) =
            (SELECT paused, parallel, next_request FROM old.execution_policy WHERE singleton = 1);",
    )?;
    tx.commit()?;
    db.execute_batch("DETACH DATABASE old")?;
    for (name, before, after) in [
        ("intent", intent, analysis_core::schema::verify_intent(&db)?),
        (
            "products",
            products,
            analysis_core::schema::verify_products(&db)?,
        ),
    ] {
        let differences = before.differences(&after);
        ensure!(
            differences.is_empty(),
            "The converted analysis {name} differs: {differences:?}"
        );
    }
    checked(&db)?;
    Ok(())
}

fn sha256(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Copies every other profile file, rewriting the workspace file, and
/// verifies each copy by digest.
fn copy_files(historical: &Path, destination: &Path, report: &mut Report) -> Result<()> {
    fn skipped(relative: &Path) -> bool {
        let name = relative.to_string_lossy().to_lowercase();
        let first = relative
            .components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .unwrap_or_default();
        matches!(first.as_str(), "cache" | "artwork")
            || [LIBRARY, IDENTITIES, ANALYSIS]
                .iter()
                .any(|store| name.starts_with(store))
            || name.ends_with(".lock")
            || name == WORKSPACE
    }
    fn visit(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let relative = path.strip_prefix(root)?.to_path_buf();
            if skipped(&relative) {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_dir() {
                visit(root, &path, out)?;
            } else if kind.is_file() {
                out.push(relative);
            } else {
                bail!("{} is a link; copy its target deliberately", path.display());
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    visit(historical, historical, &mut files)?;
    files.sort();
    for relative in files {
        let bytes = std::fs::read(historical.join(&relative))?;
        let target = destination.join(&relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, &bytes)?;
        let digest = sha256(&bytes);
        ensure!(
            sha256(&std::fs::read(&target)?) == digest,
            "The copy of {} differs",
            relative.display()
        );
        report
            .files
            .push((relative.to_string_lossy().replace('\\', "/"), digest));
    }
    if let Ok(text) = std::fs::read_to_string(historical.join(WORKSPACE)) {
        let mut workspace: serde_json::Value = serde_json::from_str(&text)?;
        if let Some(object) = workspace.as_object_mut()
            && object.remove("identities").is_some()
        {
            report
                .rules
                .push("The workspace file no longer records cover choices".into());
        }
        let renamed = rename_panel_keys(&mut workspace);
        if renamed > 0 {
            report.rules.push(format!(
                "Renamed {renamed} dekzer.locations panel keys to dekzer.files"
            ));
        }
        std::fs::write(
            destination.join(WORKSPACE),
            serde_json::to_vec_pretty(&workspace)?,
        )?;
    }
    Ok(())
}

/// The rename an earlier build made when it read the workspace: the
/// Files panel's layout entries and closed-panel records. Only names are
/// renamed; each panel's own state is kept as it was saved.
fn rename_panel_keys(workspace: &mut serde_json::Value) -> usize {
    fn visit(value: &mut serde_json::Value) -> usize {
        match value {
            serde_json::Value::Object(object) => {
                let mut renamed = 0;
                if let Some(name) = object.get_mut("panel_name")
                    && name == "dekzer.locations"
                {
                    *name = "dekzer.files".into();
                    renamed += 1;
                }
                for (key, child) in object.iter_mut() {
                    if key != "info" {
                        renamed += visit(child);
                    }
                }
                renamed
            }
            serde_json::Value::Array(items) => items.iter_mut().map(visit).sum(),
            _ => 0,
        }
    }
    let mut renamed = workspace.get_mut("layout").map_or(0, visit);
    if let Some(closed) = workspace
        .pointer_mut("/workspace/closed")
        .and_then(|c| c.as_array_mut())
    {
        for record in closed {
            if let Some(key) = record.get_mut("key")
                && key == "dekzer.locations"
            {
                *key = "dekzer.files".into();
                renamed += 1;
            }
        }
    }
    renamed
}

#[cfg(test)]
mod tests;
