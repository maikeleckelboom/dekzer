use crate::{Output, store, target::Spec};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, Transaction, params};
use sha2::{Digest, Sha256};

// A recipe is addressable before there are any bytes to consume. A waveform
// pass can supply two products, so each outgoing dependency names its product.
pub(crate) fn recipe_key(spec: &Spec, output: Output) -> Result<[u8; 32]> {
    let engine = output.engine();
    let mut hash = Sha256::new();
    hash.update(b"Dekzer analysis recipe v1\0");
    hash.update(serde_json::to_vec(&(engine.name, engine.producer(), spec))?);
    for &product in engine.dependencies {
        hash.update((product as i64).to_le_bytes());
        hash.update(recipe_key(spec, product)?);
    }
    Ok(hash.finalize().into())
}

type Key = [u8; 32];

/// Freeze the complete input manifest in the claim transaction before any
/// adapter code runs. Rehydrating an evicted input must reproduce these bytes.
pub(crate) fn bind_computation(tx: &Transaction<'_>, job: i64) -> Result<()> {
    let (recipe, bound): (Key, Option<Key>) =
        tx.query_row("SELECT key,computation FROM jobs WHERE id=?", [job], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let mut stmt = tx.prepare(
        "SELECT d.product,p.computation,a.digest,d.digest
        FROM job_dependencies d JOIN jobs p ON d.prerequisite=p.id
        LEFT JOIN artifacts a ON a.job=p.id AND a.product=d.product
        WHERE d.job=? ORDER BY d.product",
    )?;
    let mut rows = stmt.query([job])?;
    let mut hash = Sha256::new();
    hash.update(b"Dekzer analysis computation v1\0");
    hash.update(recipe);
    while let Some(row) = rows.next()? {
        let product: i64 = row.get(0)?;
        let upstream: Key = row.get(1)?;
        let digest: Key = row.get(2)?;
        let expected: Option<Key> = row.get(3)?;
        ensure!(
            expected.is_none_or(|value| value == digest),
            "Rebuilt prerequisite differs from the bound artifact"
        );
        hash.update(product.to_le_bytes());
        hash.update(upstream);
        hash.update(digest);
    }
    let key: Key = hash.finalize().into();
    ensure!(
        bound.is_none_or(|value| value == key),
        "Computation provenance changed"
    );
    if bound.is_none() {
        tx.execute(
            "UPDATE job_dependencies SET digest=(SELECT a.digest FROM artifacts a
            WHERE a.job=job_dependencies.prerequisite AND a.product=job_dependencies.product)
            WHERE job=?",
            [job],
        )?;
        tx.execute(
            "UPDATE jobs SET computation=? WHERE id=?",
            params![key, job],
        )?;
    }
    Ok(())
}

pub(crate) fn dependency_payload(db: &Connection, job: i64, product: Output) -> Result<Vec<u8>> {
    let (upstream, matches_manifest): (i64, bool) = db.query_row(
        "SELECT d.prerequisite,d.digest=a.digest FROM job_dependencies d
         JOIN artifacts a ON a.job=d.prerequisite AND a.product=d.product
         WHERE d.job=? AND d.product=?",
        params![job, product as i64],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(matches_manifest, "Prerequisite provenance mismatch");
    store::payload(db, upstream, product)?.context("Missing prerequisite payload")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_consumers_retain_inputs_without_scheduling_new_work() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = store::open(dir.path())?;
        db.execute_batch("INSERT INTO jobs(id,key,source,spec,engine,producer) VALUES
            (1,x'01',x'00','{}','spectral','preview'),(2,x'02',x'00','{}','spectral-summary','summary');
            INSERT INTO job_dependencies(job,prerequisite,product) VALUES(2,1,1);
            INSERT INTO leases(job,product) VALUES(2,4);
            INSERT INTO requests(id,token,catalog,product) VALUES(1,'summary',zeroblob(16),4);
            INSERT INTO members(request,recording,job) VALUES(1,7,2)")?;
        for (state, active) in [
            ("failed", false),
            ("outdated", false),
            ("unavailable", false),
            ("ready", true),
            ("queued", true),
            ("running", true),
        ] {
            db.execute("UPDATE jobs SET state=? WHERE id=2", [state])?;
            let ownership = db.query_row(
                "SELECT
                EXISTS(SELECT 1 FROM pinned WHERE job=1 AND product=1),
                EXISTS(SELECT 1 FROM runnable WHERE job=1),
                EXISTS(SELECT 1 FROM visible_runnable WHERE job=1)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            assert_eq!(ownership, (true, active, active), "{state}");
        }
        Ok(())
    }
}
