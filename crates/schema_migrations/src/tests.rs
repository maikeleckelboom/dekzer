use super::*;
use rusqlite::Connection;
use std::path::Path;

const ID: u32 = 0x445A_5453; // DZTS

const FIRST: Migration = Migration {
    version: 1,
    name: "initial",
    sql: "CREATE TABLE parents(id INTEGER PRIMARY KEY, name TEXT NOT NULL) STRICT;
          CREATE TABLE children(id INTEGER PRIMARY KEY,
              parent INTEGER NOT NULL REFERENCES parents ON DELETE RESTRICT) STRICT;",
    rebuilds: false,
};
const SECOND: Migration = Migration {
    version: 2,
    name: "parent_notes",
    sql: "ALTER TABLE parents ADD COLUMN notes TEXT;",
    rebuilds: false,
};
// Rebuilds the referenced table, which SQLite allows only with foreign keys
// disabled outside the transaction.
const REBUILD: Migration = Migration {
    version: 3,
    name: "parents_without_notes",
    sql: "CREATE TABLE new_parents(id INTEGER PRIMARY KEY, name TEXT NOT NULL) STRICT;
          INSERT INTO new_parents SELECT id, name FROM parents;
          DROP TABLE parents;
          ALTER TABLE new_parents RENAME TO parents;",
    rebuilds: true,
};
const BROKEN: Migration = Migration {
    version: 2,
    name: "broken",
    sql: "ALTER TABLE parents ADD COLUMN notes TEXT; THIS IS NOT SQL;",
    rebuilds: false,
};
const ORPHANING: Migration = Migration {
    version: 2,
    name: "orphaning",
    sql: "DELETE FROM parents;",
    rebuilds: true,
};

type Prepare = dyn Fn(&mut Connection);

fn schema(migrations: &'static [Migration]) -> Schema {
    Schema {
        store: "test",
        application_id: ID,
        migrations,
    }
}

fn open(path: &Path) -> Connection {
    Connection::open(path).unwrap()
}

fn history(db: &Connection) -> Vec<(u32, String, String)> {
    db.prepare("SELECT version, name, digest FROM schema_history ORDER BY version")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn a_fresh_store_runs_every_migration_and_records_it() {
    let chain = schema(&[FIRST, SECOND]);
    let mut db = Connection::open_in_memory().unwrap();
    assert_eq!(chain.inspect(&db).unwrap(), State::Empty);
    chain.open(&mut db, "test").unwrap();
    assert_eq!(chain.inspect(&db).unwrap(), State::Current);
    let id: i64 = db
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .unwrap();
    assert_eq!(id as u32, ID);
    assert_eq!(
        history(&db),
        vec![
            (1, "initial".into(), FIRST.digest()),
            (2, "parent_notes".into(), SECOND.digest())
        ]
    );
    db.execute("INSERT INTO parents(name, notes) VALUES('a', 'b')", [])
        .unwrap();
    // Opening a current store changes nothing.
    chain.open(&mut db, "test").unwrap();
    assert_eq!(history(&db).len(), 2);
}

#[test]
fn refusals_leave_the_file_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let cases: [(&str, &Prepare); 5] = [
        ("older", &|db| schema(&[FIRST]).open(db, "old").unwrap()),
        ("newer", &|db| {
            schema(&[FIRST, SECOND, REBUILD]).open(db, "new").unwrap()
        }),
        ("foreign", &|db| {
            db.execute_batch("CREATE TABLE t(x); PRAGMA application_id=1; PRAGMA user_version=2;")
                .unwrap()
        }),
        ("historical", &|db| {
            // A store from before the clean baseline: a version, no identity.
            db.execute_batch("CREATE TABLE playlists(name TEXT); INSERT INTO playlists VALUES('Kept'); PRAGMA user_version=9;")
                .unwrap()
        }),
        ("unversioned", &|db| {
            db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES(1);")
                .unwrap()
        }),
    ];
    let chain = schema(&[FIRST, SECOND]);
    for (name, make) in cases {
        let path = dir.path().join(format!("{name}.sqlite3"));
        make(&mut open(&path));
        let original = std::fs::read(&path).unwrap();
        let mut db = open(&path);
        let state = chain.inspect(&db).unwrap();
        assert!(!matches!(state, State::Empty | State::Current), "{name}");
        let error = chain.open(&mut db, "test").unwrap_err().to_string();
        assert!(error.contains("left unchanged"), "{name}: {error}");
        drop(db);
        assert_eq!(std::fs::read(&path).unwrap(), original, "{name}");
    }
}

#[test]
fn an_older_store_upgrades_only_when_asked() {
    let mut db = Connection::open_in_memory().unwrap();
    schema(&[FIRST]).open(&mut db, "old").unwrap();
    db.execute("INSERT INTO parents(name) VALUES('kept')", [])
        .unwrap();
    let chain = schema(&[FIRST, SECOND]);
    assert_eq!(chain.inspect(&db).unwrap(), State::Older(1));
    assert!(chain.open(&mut db, "new").is_err());
    chain.upgrade(&mut db, "new").unwrap();
    assert_eq!(chain.inspect(&db).unwrap(), State::Current);
    let name: String = db
        .query_row("SELECT name FROM parents", [], |r| r.get(0))
        .unwrap();
    assert_eq!(name, "kept");
    let versions: Vec<u32> = history(&db).into_iter().map(|h| h.0).collect();
    assert_eq!(versions, [1, 2]);
}

#[test]
fn a_failed_migration_leaves_the_previous_version() {
    let mut db = Connection::open_in_memory().unwrap();
    schema(&[FIRST]).open(&mut db, "old").unwrap();
    db.execute("INSERT INTO parents(name) VALUES('kept')", [])
        .unwrap();
    let broken = schema(&[FIRST, BROKEN]);
    assert!(broken.upgrade(&mut db, "new").is_err());
    assert_eq!(broken.inspect(&db).unwrap(), State::Older(1));
    // The partial change was rolled back with its transaction.
    let columns: i64 = db
        .query_row(
            "SELECT count(*) FROM pragma_table_info('parents') WHERE name='notes'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(columns, 0);
    assert_eq!(history(&db).len(), 1);
}

#[test]
fn a_rebuild_keeps_foreign_keys_and_refuses_violations() {
    let mut db = Connection::open_in_memory().unwrap();
    schema(&[FIRST, SECOND]).open(&mut db, "old").unwrap();
    db.execute_batch(
        "INSERT INTO parents(id, name) VALUES(1, 'p'); INSERT INTO children VALUES(1, 1);",
    )
    .unwrap();
    schema(&[FIRST, SECOND, REBUILD])
        .upgrade(&mut db, "new")
        .unwrap();
    let on: bool = db
        .pragma_query_value(None, "foreign_keys", |r| r.get(0))
        .unwrap();
    assert!(on, "foreign keys are enabled again after a rebuild");
    assert!(db.execute("DELETE FROM parents", []).is_err());

    // A migration that would orphan a referenced row fails its check.
    let mut db = Connection::open_in_memory().unwrap();
    schema(&[FIRST]).open(&mut db, "old").unwrap();
    db.execute_batch(
        "INSERT INTO parents(id, name) VALUES(1, 'p'); INSERT INTO children VALUES(1, 1);",
    )
    .unwrap();
    let error = schema(&[FIRST, ORPHANING])
        .upgrade(&mut db, "new")
        .unwrap_err();
    assert!(format!("{error:#}").contains("foreign key"), "{error:#}");
    let parents: i64 = db
        .query_row("SELECT count(*) FROM parents", [], |r| r.get(0))
        .unwrap();
    assert_eq!(parents, 1);
}

#[test]
fn concurrent_creation_applies_each_migration_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.sqlite3");
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let path = path.clone();
            std::thread::spawn(move || {
                let mut db = open(&path);
                db.busy_timeout(std::time::Duration::from_secs(10)).unwrap();
                schema(&[FIRST, SECOND]).open(&mut db, "test")
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap().unwrap();
    }
    assert_eq!(history(&open(&path)).len(), 2);
}

/// Connections that open a new file at once all switch it to write-ahead
/// logging. Before the switch was retried, most rounds lost a connection
/// to an immediate `SQLITE_BUSY`.
#[test]
fn concurrent_file_opens_create_one_store() {
    for _ in 0..20 {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.sqlite3");
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    start.wait();
                    schema(&[FIRST, SECOND]).open_file(&path, "test").unwrap()
                });
            }
        });
        assert_eq!(history(&open(&path)).len(), 2);
    }
}

#[test]
fn migrations_must_be_numbered_from_one() {
    const GAP: Migration = Migration {
        version: 3,
        ..SECOND
    };
    let mut db = Connection::open_in_memory().unwrap();
    assert!(schema(&[FIRST, GAP]).open(&mut db, "test").is_err());
}

/// Blocks a creating connection inside its transaction, between two
/// migrations, until the test releases it.
fn pausing(db: &Connection) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
    use rusqlite::functions::FunctionFlags;
    let (reached, paused) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new((reached, released));
    db.create_scalar_function("pause", 0, FunctionFlags::SQLITE_UTF8, move |_| {
        let gate = gate.lock().unwrap();
        gate.0.send(()).unwrap();
        gate.1.recv().unwrap();
        Ok(0)
    })
    .unwrap();
    (paused, release)
}

static WAITED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn note_wait(_: i32) -> bool {
    WAITED.store(true, std::sync::atomic::Ordering::SeqCst);
    std::thread::sleep(std::time::Duration::from_millis(1));
    true
}

/// A second opener arrives while the first is between two migrations of a
/// new store. It sees an empty store, waits for the write lock, finds the
/// store current and leaves it alone.
#[test]
fn a_store_is_never_seen_partly_created() {
    const PAUSE: Migration = Migration {
        version: 2,
        name: "pause",
        sql: "CREATE TABLE paused AS SELECT pause() AS x;",
        rebuilds: false,
    };
    const THIRD: Migration = Migration {
        version: 3,
        name: "parent_notes",
        ..SECOND
    };
    const CHAIN: &[Migration] = &[FIRST, PAUSE, THIRD];
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.sqlite3");
    let mut first = open(&path);
    let (paused, release) = pausing(&first);
    let creating = std::thread::spawn(move || schema(CHAIN).open(&mut first, "first"));
    paused.recv().unwrap();

    let mut second = open(&path);
    assert_eq!(schema(CHAIN).inspect(&second).unwrap(), State::Empty);
    second.busy_handler(Some(note_wait)).unwrap();
    let waiting = std::thread::spawn(move || {
        schema(CHAIN).open(&mut second, "second")?;
        Ok::<_, anyhow::Error>(second)
    });
    while !WAITED.load(std::sync::atomic::Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    release.send(()).unwrap();
    creating.join().unwrap().unwrap();
    let second = waiting.join().unwrap().unwrap();
    assert_eq!(schema(CHAIN).inspect(&second).unwrap(), State::Current);
    let applied: Vec<(u32, String)> = history(&second)
        .into_iter()
        .map(|(version, _, _)| {
            let by: String = second
                .query_row(
                    "SELECT application_version FROM schema_history WHERE version=?1",
                    [version],
                    |r| r.get(0),
                )
                .unwrap();
            (version, by)
        })
        .collect();
    assert_eq!(
        applied,
        [
            (1, "first".into()),
            (2, "first".into()),
            (3, "first".into())
        ]
    );
}

#[test]
fn an_interrupted_creation_leaves_the_store_empty() {
    let mut db = Connection::open_in_memory().unwrap();
    let broken = schema(&[FIRST, BROKEN]);
    assert!(broken.open(&mut db, "test").is_err());
    assert_eq!(broken.inspect(&db).unwrap(), State::Empty);
    // The intact chain then creates it normally.
    schema(&[FIRST, SECOND]).open(&mut db, "test").unwrap();
    assert_eq!(history(&db).len(), 2);
}

#[test]
fn a_chain_that_rebuilds_is_created_with_foreign_keys_checked() {
    let mut db = Connection::open_in_memory().unwrap();
    schema(&[FIRST, SECOND, REBUILD])
        .open(&mut db, "test")
        .unwrap();
    let on: bool = db
        .pragma_query_value(None, "foreign_keys", |r| r.get(0))
        .unwrap();
    assert!(on);
    let mut db = Connection::open_in_memory().unwrap();
    const SEEDED: Migration = Migration {
        version: 2,
        name: "orphan",
        sql: "INSERT INTO children VALUES(1, 99);",
        rebuilds: true,
    };
    let error = schema(&[FIRST, SEEDED]).open(&mut db, "test").unwrap_err();
    assert!(format!("{error:#}").contains("foreign key"), "{error:#}");
    assert_eq!(schema(&[FIRST, SEEDED]).inspect(&db).unwrap(), State::Empty);
}

fn digest(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| hex(&Sha256::digest(b)))
}
fn sidecar(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Copies a foreign database while a writer that has spilled changes into
/// it is still open, so the copy has a hot rollback journal.
fn hot_journal_copy(dir: &Path, name: &str) -> std::path::PathBuf {
    let source = dir.join("source.sqlite3");
    if !source.exists() {
        let db = open(&source);
        db.execute_batch(
            "PRAGMA journal_mode=DELETE; PRAGMA application_id=1;
             CREATE TABLE t(x); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<200)
             INSERT INTO t SELECT zeroblob(1000) FROM n;",
        )
        .unwrap();
    }
    let writer = open(&source);
    writer
        .execute_batch("PRAGMA cache_size=1; BEGIN IMMEDIATE; UPDATE t SET x=randomblob(1000);")
        .unwrap();
    let copy = dir.join(name);
    std::fs::copy(&source, &copy).unwrap();
    std::fs::copy(sidecar(&source, "-journal"), sidecar(&copy, "-journal")).unwrap();
    writer.execute_batch("ROLLBACK").unwrap();
    copy
}

#[test]
fn refusal_never_recovers_a_hot_journal() {
    let dir = tempfile::tempdir().unwrap();
    // A writable connection would roll the journal back and change the file.
    let control = hot_journal_copy(dir.path(), "control.sqlite3");
    let before = digest(&control);
    open(&control)
        .query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))
        .unwrap();
    assert_ne!(digest(&control), before, "the fixture's journal is hot");
    assert!(!sidecar(&control, "-journal").exists());

    let path = hot_journal_copy(dir.path(), "refused.sqlite3");
    let journal = sidecar(&path, "-journal");
    let (main, log) = (digest(&path), digest(&journal));
    let error = schema(&[FIRST]).open_file(&path, "test").unwrap_err();
    assert!(format!("{error:#}").contains("left unchanged"), "{error:#}");
    assert_eq!(digest(&path), main);
    assert_eq!(digest(&journal), log);
}

/// Copies a write-ahead-log database while its log holds committed frames.
fn logged_copy(dir: &Path, name: &str, make: &str) -> std::path::PathBuf {
    let source = dir.join(format!("{name}-source"));
    let db = open(&source);
    db.execute_batch(make).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; INSERT INTO t VALUES('logged');",
    )
    .unwrap();
    let copy = dir.join(name);
    std::fs::copy(&source, &copy).unwrap();
    std::fs::copy(sidecar(&source, "-wal"), sidecar(&copy, "-wal")).unwrap();
    copy
}

#[test]
fn admission_reads_committed_log_frames_without_writing_them() {
    let dir = tempfile::tempdir().unwrap();
    let chain = schema(&[Migration {
        sql: "CREATE TABLE t(x TEXT);",
        ..FIRST
    }]);
    let foreign = logged_copy(
        dir.path(),
        "foreign.sqlite3",
        "CREATE TABLE t(x TEXT); PRAGMA application_id=1; PRAGMA user_version=3;",
    );
    let (main, log) = (digest(&foreign), digest(&sidecar(&foreign, "-wal")));
    assert!(chain.open_file(&foreign, "test").is_err());
    assert_eq!(digest(&foreign), main);
    assert_eq!(digest(&sidecar(&foreign, "-wal")), log);

    // A current store's committed frames are this store's own data.
    let source = dir.path().join("current.sqlite3-source");
    drop(chain.open_file(&source, "test").unwrap());
    let current = logged_copy(dir.path(), "current.sqlite3", "SELECT 1;");
    assert_eq!(chain.admit(&current).unwrap(), State::Current);
    let db = chain.open_file(&current, "test").unwrap();
    let kept: String = db.query_row("SELECT x FROM t", [], |r| r.get(0)).unwrap();
    assert_eq!(kept, "logged");
}
