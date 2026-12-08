//! Durable intent and retained products keep their meaning across a migration
//! of the store, and the runtime reuses the products afterwards.
use super::*;
use analysis_core::schema::{SCHEMA, verify_intent, verify_products};
use schema_migrations::{Migration, Schema, State};

/// A synthetic second migration that rebuilds `jobs`, the table every
/// request member, dependency and product refers to, following SQLite's
/// rebuild procedure.
const REBUILD_JOBS: Migration = Migration {
    version: 2,
    name: "rebuild_jobs",
    sql: "CREATE TABLE new_jobs (
            id INTEGER PRIMARY KEY,
            key BLOB NOT NULL UNIQUE,
            computation BLOB CHECK(length(computation)=32),
            source BLOB NOT NULL,
            spec TEXT NOT NULL,
            engine TEXT NOT NULL,
            producer TEXT NOT NULL,
            state TEXT NOT NULL DEFAULT 'queued',
            obsolete INTEGER NOT NULL DEFAULT 0,
            attempt INTEGER NOT NULL DEFAULT 0,
            completed INTEGER NOT NULL DEFAULT 0,
            total INTEGER,
            detail TEXT
          ) STRICT;
          INSERT INTO new_jobs SELECT * FROM jobs;
          DROP TABLE jobs;
          ALTER TABLE new_jobs RENAME TO jobs;
          CREATE INDEX jobs_by_state ON jobs(state,id);
          CREATE INDEX jobs_by_source ON jobs(source, engine, state);
          CREATE INDEX manifest_by_audio ON jobs(
              json_extract(spec,'$.stream.scheme'),json_extract(spec,'$.stream.audio')
          ) WHERE obsolete=0 AND json_valid(spec) AND json_extract(spec,'$.explicit_stream') IS NULL;",
    rebuilds: true,
};

/// A profile with engine-produced products: two of a whole track and one of
/// a region of it, for a second track.
fn produced(dir: &Path) -> Result<(PathBuf, Target)> {
    let path = dir.join("track.au");
    audio(&path, 48000, 5)?;
    let target = Target::bind(&path, None, CueSpan::default())?;
    let profile = dir.join("profile");
    let c = Coordinator::open(&profile, Default::default())?;
    for (token, output) in [
        ("preview", Output::SpectralPreview),
        ("overview", Output::WaveformOverview),
    ] {
        let id = submit(&c, token, 7, &target, output)?;
        wait(&c, id, |s| s.fulfilled == 1)?;
    }
    let region = BoundSource::open(&path, None)?.frames(8000, 40000)?;
    let id = submit(&c, "region", 8, &region, Output::SpectralPreview)?;
    wait(&c, id, |s| s.fulfilled == 1)?;
    Ok((profile, target))
}

fn work(db: &Connection) -> Result<(i64, i64)> {
    Ok(
        db.query_row("SELECT count(*), sum(attempt) FROM jobs", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?,
    )
}

#[test]
fn intent_and_products_survive_a_migration_and_are_reused() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (profile, target) = produced(dir.path())?;
    let path = profile.join(analysis_core::schema::FILE_NAME);
    let mut db = Connection::open(&path)?;
    let (intent, products, done) = (verify_intent(&db)?, verify_products(&db)?, work(&db)?);
    const CHAIN: &[Migration] = &[SCHEMA.migrations[0], REBUILD_JOBS];
    let chain = Schema {
        migrations: CHAIN,
        ..SCHEMA
    };
    assert_eq!(chain.inspect(&db)?, State::Older(1));
    chain.upgrade(&mut db, "test")?;
    assert_eq!(verify_intent(&db)?, intent);
    assert_eq!(verify_products(&db)?, products);
    let violations: i64 =
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })?;
    assert_eq!(violations, 0);
    // This build's runtime stands in for the build that ships migration 2;
    // the rebuild left the layout it reads unchanged.
    db.pragma_update(None, "user_version", 1)?;
    drop(db);

    let c = Coordinator::open(&profile, Default::default())?;
    assert!(c.preview(&target)?.is_some());
    assert!(c.overview(&target)?.is_some());
    let again = submit(&c, "overview again", 7, &target, Output::WaveformOverview)?;
    wait(&c, again, |s| s.fulfilled == 1)?;
    drop(c);
    assert_eq!(
        work(&Connection::open(&path)?)?,
        done,
        "nothing was recomputed"
    );
    Ok(())
}

#[test]
fn verification_detects_changed_bindings_targets_and_bytes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (profile, _) = produced(dir.path())?;
    let db = Connection::open(profile.join(analysis_core::schema::FILE_NAME))?;
    let (intent, products) = (verify_intent(&db)?, verify_products(&db)?);
    let jobs: i64 = db.query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))?;
    assert!(jobs >= 2, "two retained recipes to exchange");
    let mutations = [
        (
            "a member bound to another retained recipe",
            "UPDATE members SET job=(SELECT min(id) FROM jobs WHERE id<>members.job)
             WHERE rowid=(SELECT min(rowid) FROM members WHERE job IS NOT NULL)",
        ),
        (
            "a target's frame interval",
            "UPDATE jobs SET spec=json_set(spec,'$.end',json_extract(spec,'$.end')-1)",
        ),
        (
            "product bytes under their recorded digest",
            "UPDATE artifacts SET data=x'00' WHERE rowid=(SELECT min(rowid) FROM artifacts)",
        ),
        ("a canceled member", "UPDATE members SET canceled=1"),
        (
            "a lost product",
            "DELETE FROM artifacts WHERE rowid=(SELECT min(rowid) FROM artifacts)",
        ),
    ];
    for (name, mutation) in mutations {
        db.execute_batch(&format!("SAVEPOINT m; {mutation};"))?;
        let unchanged = verify_intent(&db)? == intent
            && verify_products(&db).is_ok_and(|view| view == products);
        db.execute_batch("ROLLBACK TO m; RELEASE m;")?;
        assert!(!unchanged, "{name} went unnoticed");
    }
    Ok(())
}
