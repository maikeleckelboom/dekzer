//! The analysis store's identity and migration chain.
//!
//! The store holds durable intent beside its products, so it evolves by
//! numbered migrations like personal data. A store this build cannot open is
//! refused unchanged.
use anyhow::{Result, ensure};
use rusqlite::Connection;
use schema_migrations::{Migration, Schema, view::View};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The store's permanent file name in a profile directory.
pub const FILE_NAME: &str = "dekzer-analysis.sqlite3";
/// `DZAN`.
pub const APPLICATION_ID: u32 = 0x445A_414E;

pub const SCHEMA: Schema = Schema {
    store: "analysis",
    application_id: APPLICATION_ID,
    migrations: &[Migration {
        version: 1,
        name: "initial",
        sql: include_str!("../migrations/0001_initial.sql"),
        rebuilds: false,
    }],
};

/// The analysis store in a profile directory.
pub fn database(profile: &Path) -> PathBuf {
    profile.join(FILE_NAME)
}

/// Durable intent: requests and their members, labels, batches, retries and
/// the execution policy. A member bound to a job means that job's target and
/// recipe, so the binding is read as the recipe key, the source, the target
/// specification (stream and frame interval) and the engine. Read from a
/// closed store, before recovery renews interrupted requests.
const INTENT: &[(&str, &str)] = &[
    (
        "analysis requests",
        "SELECT id, token, catalog, product, scope, sealed, resolution_error, snapshot_millis, control
         FROM requests ORDER BY id",
    ),
    (
        "analysis members",
        "SELECT m.request, m.track, m.canceled, j.key, j.source, j.spec, j.engine
         FROM members m LEFT JOIN jobs j ON j.id = m.job ORDER BY m.request, m.track",
    ),
    (
        "analysis labels",
        "SELECT request, label FROM request_labels ORDER BY request",
    ),
    (
        "analysis batches",
        "SELECT request, batch FROM request_batches ORDER BY request",
    ),
    (
        "analysis retries",
        "SELECT request FROM request_retries ORDER BY request",
    ),
    (
        "execution policy",
        "SELECT paused, parallel, next_request FROM execution_policy ORDER BY singleton",
    ),
];

/// Retained products, by recipe and product, with their digests. A recipe is
/// its key and what the key was computed from: source, target specification,
/// engine and producer.
const PRODUCTS: &[(&str, &str)] = &[
    (
        "analysis products",
        "SELECT j.key, j.source, j.spec, j.engine, j.producer, a.product, a.digest
         FROM artifacts a JOIN jobs j ON j.id = a.job ORDER BY j.key, a.product",
    ),
    (
        "analysis center/residual chunks",
        "SELECT j.key, c.first, c.end, c.digest FROM center_residual_chunks c JOIN jobs j ON j.id = c.job
         ORDER BY j.key, c.first",
    ),
];

/// The canonical view of the store's durable intent.
pub fn verify_intent(db: &Connection) -> Result<View> {
    View::read(db, INTENT)
}

/// The canonical view of the store's retained products, after checking that
/// every product's and center/residual chunk's bytes have the digest recorded for them.
pub fn verify_products(db: &Connection) -> Result<View> {
    for (table, name) in [
        ("artifacts", "product"),
        ("center_residual_chunks", "center/residual chunk"),
    ] {
        let mut rows = db.prepare(&format!("SELECT rowid, data, digest FROM {table}"))?;
        let mut rows = rows.query([])?;
        while let Some(row) = rows.next()? {
            let (id, data, digest): (i64, Vec<u8>, Vec<u8>) =
                (row.get(0)?, row.get(1)?, row.get(2)?);
            ensure!(
                Sha256::digest(&data).as_slice() == digest,
                "The analysis {name} {id} does not match its recorded digest"
            );
        }
    }
    View::read(db, PRODUCTS)
}
