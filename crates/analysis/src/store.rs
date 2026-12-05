#[cfg(any(test, feature = "test-fixtures"))]
use crate::Member;
use crate::{Output, RequestId, Status, Target, target::path_bytes};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(crate) const APP_ID: u32 = 0x444b414e; // DKAN
pub(crate) const SINGLE_PRODUCT_VERSION: u32 = 3;
pub(crate) const VERSION: u32 = 4;
pub(crate) const MEMBER_STATUS: &str = include_str!("member_status.sql");

pub(crate) fn open(profile: &Path) -> Result<Connection> {
    let mut db = Connection::open(profile.join("analysis.sqlite3"))?;
    // Binding repeats a few statements per track. Preparing one compiles the
    // observation triggers it fires, so keep them prepared.
    db.set_prepared_statement_cache_capacity(64);
    db.pragma_update(None, "foreign_keys", true)?;
    db.pragma_update(None, "recursive_triggers", true)?;
    let tx = db.transaction()?;
    let version: u32 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let app: u32 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
    if version == 0 && app == 0 {
        let empty: bool =
            tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                r.get(0)
            })?;
        ensure!(empty, "Unrecognized analysis database");
        tx.execute_batch(include_str!("schema.sql"))?;
        tx.pragma_update(None, "application_id", APP_ID)?;
    } else {
        ensure!(
            app == APP_ID && matches!(version, SINGLE_PRODUCT_VERSION | VERSION),
            "Unsupported analysis database"
        );
    }
    // Additive execution preferences for existing analysis stores. This singleton
    // also makes a released request relinquish its scheduling preference.
    tx.execute_batch("CREATE TABLE IF NOT EXISTS execution_policy(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1), paused INTEGER NOT NULL,
        parallel INTEGER NOT NULL, next_request INTEGER REFERENCES requests(id) ON DELETE SET NULL
    ) STRICT;
    INSERT OR IGNORE INTO execution_policy VALUES(1,0,0,NULL);
    CREATE TABLE IF NOT EXISTS request_batches(request INTEGER PRIMARY KEY REFERENCES requests ON DELETE CASCADE, batch INTEGER NOT NULL) STRICT;
    CREATE INDEX IF NOT EXISTS batch_requests ON request_batches(batch,request);
    CREATE TABLE IF NOT EXISTS request_retries(request INTEGER PRIMARY KEY REFERENCES requests ON DELETE CASCADE) STRICT;
    CREATE TABLE IF NOT EXISTS request_labels(request INTEGER PRIMARY KEY REFERENCES requests(id) ON DELETE CASCADE, label TEXT NOT NULL) STRICT;
    CREATE TABLE IF NOT EXISTS request_reuse(request INTEGER PRIMARY KEY REFERENCES requests(id) ON DELETE CASCADE, tracks INTEGER NOT NULL) STRICT;
    CREATE TABLE IF NOT EXISTS storage_denials(job INTEGER PRIMARY KEY REFERENCES jobs ON DELETE CASCADE,
        bytes INTEGER NOT NULL CHECK(bytes>0)) STRICT;
    CREATE TEMP TRIGGER storage_job_reactivated AFTER UPDATE OF state ON jobs
        WHEN old.state='failed' AND new.state<>'failed' BEGIN DELETE FROM storage_denials WHERE job=new.id; END;
    CREATE INDEX IF NOT EXISTS requests_by_scope ON requests(catalog,scope,product,id);")?;
    tx.execute_batch(
        "DELETE FROM request_reuse WHERE request IN (SELECT id FROM requests WHERE sealed=0);
        DELETE FROM members WHERE request IN (SELECT id FROM requests WHERE sealed=0);
        UPDATE requests SET generation=generation+1 WHERE sealed=0;",
    )?;
    tx.execute(
        "UPDATE jobs SET state='queued',completed=0,total=NULL WHERE state='running'",
        [],
    )?;
    tx.execute_batch(
        "CREATE TEMP TABLE current_engines(name TEXT PRIMARY KEY,producer TEXT NOT NULL)",
    )?;
    for engine in crate::ENGINES {
        tx.execute(
            "INSERT INTO current_engines VALUES(?,?)",
            params![engine.name, engine.producer()],
        )?;
    }
    // A changed prerequisite producer changes every downstream recipe, even
    // when the consuming adapter's own version is unchanged.
    tx.execute_batch("WITH RECURSIVE retired(id) AS (
        SELECT id FROM jobs j WHERE NOT EXISTS (SELECT 1 FROM current_engines e WHERE e.name=j.engine AND e.producer=j.producer)
        UNION SELECT d.job FROM job_dependencies d JOIN retired ON retired.id=d.prerequisite
    ) UPDATE jobs SET obsolete=(id IN retired);
    UPDATE jobs SET state='outdated',detail='Engine revision changed' WHERE obsolete")?;
    tx.execute_batch(
        "DROP INDEX IF EXISTS spectral_by_audio;
         CREATE INDEX IF NOT EXISTS manifest_by_audio ON jobs(
            json_extract(spec,'$.stream.scheme'),json_extract(spec,'$.stream.audio')
         ) WHERE obsolete=0 AND json_valid(spec)
           AND json_extract(spec,'$.explicit_stream') IS NULL",
    )?;
    // Older executors must refuse the store: they cannot honor linked controls
    // or a pending sealed retry. All v3 payloads and owners keep their keys.
    if version != VERSION {
        tx.pragma_update(None, "user_version", VERSION)?;
    }
    tx.commit()?;
    // Exact aggregate reads use a second connection without blocking executor
    // writes. Only accepted analysis stores reach this journal-mode change.
    let journal: String = db.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    ensure!(
        journal == "wal",
        "Analysis observation requires a writable WAL store"
    );
    db.execute_batch(include_str!("interests.sql"))?;
    db.execute_batch(include_str!("session.sql"))?;
    db.execute_batch(MEMBER_STATUS)?;
    crate::observation::install(&db)?;
    crate::requests::retire_priority(&db)?;
    Ok(db)
}

// Request IDs shown by the live executor must never be reassigned to another
// request after Release. Older profiles retain their existing IDs.
pub(crate) fn next_request_id(tx: &Transaction<'_>) -> Result<i64> {
    Ok(tx.query_row(
        "UPDATE request_ids SET last=last+1 RETURNING last",
        [],
        |r| r.get(0),
    )?)
}

pub(crate) use crate::dependencies::{bind_computation, dependency_payload, recipe_key};

pub(crate) fn job(tx: &Transaction<'_>, target: &Target, output: Output) -> Result<i64> {
    let spec = &target.spec;
    let producer = output.engine().producer();
    let key = recipe_key(spec, output)?;
    let source = spec.source_key()?;
    // Keep selection provenance outside the recipe. A default and explicit
    // selection of the same stream still name one computation.
    let spec_json = serde_json::to_string(spec)?;
    tx.prepare_cached(
        "INSERT INTO jobs(key,source,spec,engine,producer) VALUES(?1,?2,
            CASE WHEN ?6 THEN ?3 ELSE json_set(?3,'$.explicit_stream',1) END,?4,?5)
         ON CONFLICT(key) DO UPDATE SET spec=excluded.spec
         WHERE ?6 AND json_extract(jobs.spec,'$.explicit_stream') IS NOT NULL",
    )?
    .execute(params![
        key,
        source,
        spec_json,
        output.engine().name,
        producer,
        target.default_stream
    ])?;
    let id = tx
        .prepare_cached("SELECT id FROM jobs WHERE key=?")?
        .query_row([key], |r| r.get(0))?;
    for &product in output.engine().dependencies {
        let prerequisite = job(tx, target, product)?;
        tx.prepare_cached("INSERT INTO job_dependencies(job,product,prerequisite) VALUES(?,?,?) ON CONFLICT(job,product) DO NOTHING")?
            .execute(params![id, product as i64, prerequisite])?;
    }
    tx.prepare_cached("INSERT INTO locations(source,path,container) VALUES(?,?,?) ON CONFLICT(source,path) DO UPDATE SET container=excluded.container")?
        .execute(params![source, path_bytes(&target.path), target.container])?;
    tx.prepare_cached("UPDATE jobs SET state='queued',detail=NULL WHERE id=? AND state IN ('unavailable','outdated') AND producer=?")?
        .execute(params![id, producer])?;
    if let Err(reason) = output.validate(target) {
        tx.execute(
            "UPDATE jobs SET state='failed',detail=? WHERE id=?",
            params![reason.to_string(), id],
        )?;
    }
    Ok(id)
}

#[cfg(any(test, feature = "test-fixtures"))]
pub(crate) fn submit(
    db: &mut Connection,
    token: &str,
    catalog: [u8; 16],
    members: impl IntoIterator<Item = Member>,
    output: Output,
    membership: &dyn crate::LibraryMembership,
) -> Result<RequestId> {
    ensure!(
        !token.is_empty() && token.len() <= 1024,
        "Invalid request token"
    );
    let tx = db.transaction()?;
    tx.execute("CREATE TEMP TABLE IF NOT EXISTS incoming(recording INTEGER PRIMARY KEY, job INTEGER NOT NULL)", [])?;
    for member in members {
        ensure!(
            membership.admits(
                crate::TrackKey {
                    catalog,
                    track: member.recording
                },
                &member.target,
                None
            )?,
            "The track is outside the registered Library"
        );
        let job = job(&tx, &member.target, output)?;
        let changed = tx.execute("INSERT INTO incoming VALUES(?,?) ON CONFLICT(recording) DO UPDATE SET job=excluded.job WHERE incoming.job=excluded.job", params![member.recording, job])?;
        ensure!(
            changed == 1,
            "Track has conflicting bindings in the request"
        );
    }
    let existing: Option<(i64, i64, String)> = tx
        .query_row(
            "SELECT id,product,scope FROM requests WHERE token=? AND catalog=?",
            params![token, catalog],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let id = if let Some((id, product, scope)) = existing {
        let matches: bool = tx.query_row("SELECT NOT EXISTS(SELECT recording,job FROM incoming EXCEPT SELECT recording,job FROM members WHERE request=?1)
           AND NOT EXISTS(SELECT recording,job FROM members WHERE request=?1 EXCEPT SELECT recording,job FROM incoming)", [id], |r|r.get(0))?;
        ensure!(
            product == output as i64
                && scope == serde_json::to_string(&crate::Scope::BoundMembers)?
                && matches,
            "Request token already names different members or outputs"
        );
        id
    } else {
        let id = next_request_id(&tx)?;
        tx.execute(
            "INSERT INTO requests(id,token,catalog,product) VALUES(?,?,?,?)",
            params![id, token, catalog, output as i64],
        )?;
        tx.execute(
            "INSERT INTO members(request,recording,job) SELECT ?,recording,job FROM incoming",
            [id],
        )?;
        id
    };
    tx.execute("DELETE FROM incoming", [])?;
    tx.commit()?;
    Ok(RequestId(id))
}

pub(crate) fn status(db: &Connection, id: RequestId) -> Result<Status> {
    let (control, sealed) = db
        .query_row(
            "SELECT control,sealed FROM requests WHERE id=?",
            [id.0],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .context("Unknown request")?;
    let mut status = Status {
        control,
        sealed,
        ..Default::default()
    };
    let mut query =
        db.prepare("SELECT state,count(*) FROM member_status WHERE request=? GROUP BY state")?;
    let mut rows = query.query([id.0])?;
    while let Some(row) = rows.next()? {
        let count = u64::try_from(row.get::<_, i64>(1)?)?;
        status.total += count;
        match row.get::<_, String>(0)?.as_str() {
            "resolving" => status.resolving += count,
            "fulfilled" => status.fulfilled += count,
            "queued" => status.queued += count,
            "running" => status.running += count,
            "failed" => status.failed += count,
            "unavailable" => status.unavailable += count,
            "outdated" => status.outdated += count,
            "canceled" => status.canceled += count,
            "paused" => status.paused += count,
            state => anyhow::bail!("Unknown job state {state}"),
        }
    }
    Ok(status)
}

pub(crate) fn recover_legacy_storage(db: &Connection) -> Result<()> {
    db.execute(
        "UPDATE jobs SET state='queued',detail=NULL WHERE state='failed' AND detail=?1
        AND id NOT IN (SELECT job FROM storage_denials) AND NOT obsolete",
        [crate::STORAGE_EXHAUSTED],
    )?;
    Ok(())
}

pub(crate) fn trim_cache(db: &mut Connection, cache_bytes: u64) -> Result<()> {
    let tx = db.transaction()?;
    reclaim(&tx, cache_bytes)?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn reclaim(db: &Transaction<'_>, cache_bytes: u64) -> Result<()> {
    db.execute_batch(
        "DELETE FROM reclaimable WHERE job IN (SELECT job FROM dirty);
        INSERT INTO reclaimable SELECT a.id,a.job,length(a.data) + CASE WHEN a.product=3 THEN
            coalesce((SELECT sum(length(s.data)) FROM stem_chunks s WHERE s.job=a.job),0) ELSE 0 END
            FROM artifacts a WHERE a.job IN (SELECT job FROM dirty)
            AND NOT EXISTS(SELECT 1 FROM pinned p WHERE p.job=a.job AND p.product=a.product)",
    )?;
    db.execute("DELETE FROM artifacts WHERE id IN (SELECT artifact FROM (
        SELECT artifact,sum(bytes) OVER (ORDER BY artifact DESC) AS total FROM reclaimable) WHERE total>?)",
        [i64::try_from(cache_bytes)?])?;
    // A completed regional cache entry owns its marker and all of its audio.
    // Partial checkpoints live only while a consumer can resume them. Finish an
    // in-flight writer before discarding its prefix: a fast retry may rejoin it.
    db.execute(
        "DELETE FROM stem_chunks WHERE job IN (
            SELECT d.job FROM dirty d
            WHERE EXISTS(SELECT 1 FROM stem_chunks s WHERE s.job=d.job)
              AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.id=d.job AND j.state='running')
              AND NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=d.job AND a.product=?1)
              AND NOT EXISTS(SELECT 1 FROM pinned p WHERE p.job=d.job AND p.product=?1))",
        [Output::RegionalStems as i64],
    )?;
    // Releasing a dependent may leave its last prerequisite job unreferenced.
    // The dependency deletion trigger marks that job dirty in this transaction.
    while db.execute(
        "DELETE FROM jobs WHERE id IN (SELECT job FROM dirty) AND state<>'running'
        AND NOT EXISTS(SELECT 1 FROM members WHERE job=jobs.id)
        AND NOT EXISTS(SELECT 1 FROM leases WHERE job=jobs.id)
        AND NOT EXISTS(SELECT 1 FROM artifacts WHERE job=jobs.id)
        AND NOT EXISTS(SELECT 1 FROM job_dependencies WHERE prerequisite=jobs.id)",
        [],
    )? != 0
    {}
    db.execute("DELETE FROM dirty", [])?;
    Ok(())
}

#[derive(Debug)]
pub(crate) struct ChecksumFailure;
impl std::fmt::Display for ChecksumFailure {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Artifact checksum failed")
    }
}
impl std::error::Error for ChecksumFailure {}

pub(crate) fn payload(db: &Connection, job: i64, product: Output) -> Result<Option<Vec<u8>>> {
    let entry: Option<(Vec<u8>, [u8; 32])> = db
        .query_row(
            "SELECT data,digest FROM artifacts WHERE job=? AND product=?",
            params![job, product as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((data, hash)) = entry else {
        return Ok(None);
    };
    if <[u8; 32]>::from(Sha256::digest(&data)) != hash {
        discard_payload(db, job, product)?;
        return Err(ChecksumFailure.into());
    }
    Ok(Some(data))
}

pub(crate) fn discard_payload(db: &Connection, job: i64, product: Output) -> Result<()> {
    db.execute(
        "DELETE FROM artifacts WHERE job=? AND product=?",
        params![job, product as i64],
    )?;
    db.execute(
        "UPDATE jobs SET state='queued',detail='Invalid artifact' WHERE id=? AND state<>'running'",
        [job],
    )?;
    Ok(())
}
