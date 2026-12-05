//! The host supplies live catalog membership. Durable owners and temporary
//! playback leases are checked before recovery, execution and publication.
use crate::TrackKey;
use anyhow::Result;
use rusqlite::{Connection, functions::FunctionFlags};
use std::{path::Path, sync::Arc};

pub trait LibraryMembership: Send + Sync {
    fn contains(&self, track: TrackKey) -> Result<bool>;
    fn admits(
        &self,
        track: TrackKey,
        target: &crate::Target,
        region: Option<std::ops::Range<u64>>,
    ) -> Result<bool>;
    fn includes_source(&self, path: &Path) -> Result<bool>;
}

// Standalone engine fixtures supply their own catalog. The executor always
// runs the same admission, recovery and publication checks.
#[cfg(any(test, feature = "test-fixtures"))]
pub(super) struct FixtureCatalog;
#[cfg(any(test, feature = "test-fixtures"))]
impl LibraryMembership for FixtureCatalog {
    fn contains(&self, _: TrackKey) -> Result<bool> {
        Ok(true)
    }
    fn admits(
        &self,
        _: TrackKey,
        _: &crate::Target,
        _: Option<std::ops::Range<u64>>,
    ) -> Result<bool> {
        Ok(true)
    }
    fn includes_source(&self, _: &Path) -> Result<bool> {
        Ok(true)
    }
}

pub(super) fn install(db: &mut Connection, policy: Arc<dyn LibraryMembership>) -> Result<()> {
    db.create_scalar_function(
        "analysis_registered",
        2,
        FunctionFlags::SQLITE_UTF8,
        move |args| {
            let key = TrackKey {
                catalog: args.get(0)?,
                track: args.get(1)?,
            };
            policy
                .contains(key)
                .map_err(|error| rusqlite::Error::UserFunctionError(error.into()))
        },
    )?;
    let tx = db.transaction()?;
    withdraw(&tx, None)?;
    tx.commit()?;
    Ok(())
}

// An absent prerequisite can be owned through a dependent. Withdraw only
// unfinished bindings. Other members keep their execution and retention pins.
pub(super) fn withdraw(db: &Connection, job: Option<i64>) -> Result<bool> {
    let affected = "WITH RECURSIVE affected(id) AS (
        SELECT ?1 UNION SELECT d.job FROM affected a JOIN job_dependencies d ON d.prerequisite=a.id
    )";
    let clause = if job.is_some() {
        "job IN affected"
    } else {
        "?1 IS NULL"
    };
    let members = db.prepare_cached(&format!("{affected} UPDATE members AS m
        SET job=NULL,binding_state='unavailable',binding_detail='Register this track in the Library to prepare it'
        WHERE m.job IS NOT NULL AND m.canceled=0 AND {clause}
        AND EXISTS(SELECT 1 FROM requests r WHERE r.id=m.request AND r.control<>'canceled'
          AND NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=m.job AND a.product=r.product)
          AND NOT analysis_registered(r.catalog,m.recording))"))?.execute([job])?;
    let leases = db
        .prepare_cached(&format!(
            "{affected} DELETE FROM leases
        WHERE {clause} AND NOT analysis_registered(catalog,recording)"
        ))?
        .execute([job])?;
    Ok(members + leases > 0)
}
