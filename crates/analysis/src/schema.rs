//! The analysis store's identity and migration chain.
//!
//! The store holds durable intent beside its products, so it evolves by
//! numbered migrations like personal data. A store this build cannot open,
//! including one from before the clean baseline, is refused unchanged.
use schema_migrations::{Migration, Schema};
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
/// the execution policy. Read from a closed store, before recovery renews
/// interrupted requests.
const INTENT: &[(&str, &str)] = &[
    (
        "analysis requests",
        "SELECT id, token, catalog, product, scope, sealed, resolution_error, snapshot_millis, control
         FROM requests ORDER BY id",
    ),
    (
        "analysis members",
        "SELECT request, recording, canceled FROM members ORDER BY request, recording",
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

/// Retained products, by recipe key and product, with their digests.
const PRODUCTS: &[(&str, &str)] = &[
    (
        "analysis products",
        "SELECT j.key, j.producer, a.product, a.digest FROM artifacts a JOIN jobs j ON j.id = a.job
         ORDER BY j.key, a.product",
    ),
    (
        "analysis stem chunks",
        "SELECT j.key, c.first, c.end, c.digest FROM stem_chunks c JOIN jobs j ON j.id = c.job
         ORDER BY j.key, c.first",
    ),
];

/// The canonical view of the store's durable intent.
pub fn verify_intent(db: &rusqlite::Connection) -> anyhow::Result<schema_migrations::view::View> {
    schema_migrations::view::View::read(db, INTENT)
}

/// The canonical view of the store's retained products.
pub fn verify_products(db: &rusqlite::Connection) -> anyhow::Result<schema_migrations::view::View> {
    schema_migrations::view::View::read(db, PRODUCTS)
}
