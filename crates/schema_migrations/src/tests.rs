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
const CASCADE_BASELINE: Migration = Migration {
    version: 1,
    name: "cascade_baseline",
    sql: "CREATE TABLE parents(id INTEGER PRIMARY KEY, name TEXT NOT NULL) STRICT;
          CREATE TABLE children(id INTEGER PRIMARY KEY,
              parent INTEGER NOT NULL REFERENCES parents ON DELETE CASCADE) STRICT;
          INSERT INTO parents VALUES(1, 'kept');
          INSERT INTO children VALUES(1, 1);",
    rebuilds: false,
};
// Replaces the parent under the same id. With foreign keys enforced, the
// delete cascades to the child; the parent that returns has none.
const CASCADE_REPLACE: Migration = Migration {
    version: 2,
    name: "cascade_replace",
    sql: "DELETE FROM parents WHERE id = 1; INSERT INTO parents VALUES(1, 'kept');",
    rebuilds: false,
};
const CASCADE_REBUILD: Migration = Migration {
    version: 3,
    name: "cascade_rebuild",
    sql: "CREATE TABLE new_parents(id INTEGER PRIMARY KEY, name TEXT NOT NULL) STRICT;
          INSERT INTO new_parents SELECT id, name FROM parents;
          DROP TABLE parents;
          ALTER TABLE new_parents RENAME TO parents;",
    rebuilds: true,
};

const REFINED_FIRST: Migration = Migration {
    sql: "CREATE TABLE parents(id INTEGER PRIMARY KEY, title TEXT NOT NULL) STRICT;
          CREATE TABLE children(id INTEGER PRIMARY KEY,
              parent INTEGER NOT NULL REFERENCES parents ON DELETE RESTRICT) STRICT;",
    ..FIRST
};

type Prepare = dyn Fn(&mut Connection);

/// Switches a file connection to write-ahead logging, which creating a store
/// in a file requires.
fn wal(db: &mut Connection) -> &mut Connection {
    let mode: String = db
        .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    db
}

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
    let cases: [(&str, &Prepare); 6] = [
        ("older", &|db| {
            schema(&[FIRST]).open(wal(db), "old").unwrap()
        }),
        ("newer", &|db| {
            schema(&[FIRST, SECOND, REBUILD])
                .open(wal(db), "new")
                .unwrap()
        }),
        // Written by a build whose 0001 differed from this build's.
        ("diverged", &|db| {
            schema(&[REFINED_FIRST, SECOND])
                .open(wal(db), "refined")
                .unwrap()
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
            for opener in 0..4 {
                let start = &start;
                let path = &path;
                scope.spawn(move || {
                    start.wait();
                    schema(&[FIRST, SECOND])
                        .open_file(path, &format!("opener-{opener}"))
                        .unwrap()
                });
            }
        });
        let db = open(&path);
        assert_eq!(
            schema(&[FIRST, SECOND]).inspect(&db).unwrap(),
            State::Current
        );
        assert_eq!(history(&db).len(), 2);
        let versions: std::collections::HashSet<_> = history(&db)
            .into_iter()
            .map(|(version, _, _)| {
                db.query_row(
                    "SELECT application_version FROM schema_history WHERE version=?1",
                    [version],
                    |row| row.get::<_, String>(0),
                )
                .unwrap()
            })
            .collect();
        assert_eq!(versions.len(), 1, "one complete initialization must win");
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

#[test]
fn a_failed_staged_chain_leaves_the_store_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.sqlite3");
    let broken = schema(&[FIRST, BROKEN]);
    assert!(broken.open_file(&path, "test").is_err());
    assert_eq!(broken.admit(&path).unwrap(), State::Empty);
    // The intact chain then creates it normally.
    let db = schema(&[FIRST, SECOND]).open_file(&path, "test").unwrap();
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

/// Every table's definition and rows, in a canonical order, with the
/// migration history reduced to what both paths must agree on.
fn canonical(db: &Connection) -> Vec<String> {
    let tables: Vec<(String, String)> = db
        .prepare(
            "SELECT name, sql FROM sqlite_schema WHERE type IN ('table', 'index', 'trigger', 'view')
             AND sql IS NOT NULL AND name <> 'schema_history' ORDER BY type, name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let mut dump: Vec<String> = tables.iter().map(|(_, sql)| sql.clone()).collect();
    for (name, _) in &tables {
        let Ok(mut rows) = db.prepare(&format!("SELECT * FROM \"{name}\" ORDER BY rowid")) else {
            continue;
        };
        let columns = rows.column_count();
        let mut rows = rows.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let values: Vec<String> = (0..columns)
                .map(|i| format!("{:?}", row.get::<_, rusqlite::types::Value>(i).unwrap()))
                .collect();
            dump.push(format!("{name}: {}", values.join(", ")));
        }
    }
    dump.extend(history(db).into_iter().map(|h| format!("{h:?}")));
    let version: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    dump.push(format!("user_version {version}"));
    dump
}

/// 0001 creates a parent and a child that cascades from it; 0002 deletes
/// the parent and inserts it again under the same id; 0003 rebuilds the
/// parent table. Successive upgrades run 0002 with foreign keys enforced, so
/// its delete removes the child. A fresh store must reach the same data:
/// creating the chain in one transaction with foreign keys disabled kept the
/// child, and every foreign key check still passed.
#[test]
fn fresh_creation_matches_successive_upgrades_before_a_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let chain = schema(&[CASCADE_BASELINE, CASCADE_REPLACE, CASCADE_REBUILD]);
    let fresh = chain
        .open_file(&dir.path().join("fresh.sqlite3"), "test")
        .unwrap();

    let path = dir.path().join("upgraded.sqlite3");
    drop(
        schema(&[CASCADE_BASELINE])
            .open_file(&path, "test")
            .unwrap(),
    );
    let mut upgraded = open(&path);
    schema(&[CASCADE_BASELINE, CASCADE_REPLACE])
        .upgrade(&mut upgraded, "test")
        .unwrap();
    chain.upgrade(&mut upgraded, "test").unwrap();

    let expected = canonical(&fresh);
    assert!(
        expected
            .iter()
            .any(|line| line == "parents: Integer(1), Text(\"kept\")")
            && !expected.iter().any(|line| line.starts_with("children:")),
        "{expected:#?}"
    );
    assert_eq!(canonical(&upgraded), expected);

    // The rebuilt parent table keeps its referential actions in both.
    for db in [&fresh, &upgraded] {
        db.execute_batch("INSERT INTO children VALUES(2, 1); DELETE FROM parents WHERE id = 1;")
            .unwrap();
        let children: i64 = db
            .query_row("SELECT count(*) FROM children", [], |r| r.get(0))
            .unwrap();
        assert_eq!(children, 0, "deleting the parent cascades");
        assert!(
            db.execute("INSERT INTO children VALUES(3, 99)", [])
                .is_err()
        );
    }
}

/// A second opener that staged the chain while another connection created
/// the store, and then wrote to it, must leave that store alone. Calling
/// `create` on a current store reproduces the race's last step: the
/// classification under the backup's lock is the only check.
#[test]
fn publication_never_overwrites_a_store_created_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.sqlite3");
    let chain = schema(&[FIRST, SECOND]);
    let first = chain.open_file(&path, "first").unwrap();
    first
        .execute("INSERT INTO parents(name) VALUES('written')", [])
        .unwrap();

    let mut late = open(&path);
    chain.create(&mut late, "late").unwrap();

    let names: Vec<String> = first
        .prepare("SELECT name FROM parents")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(names, ["written"]);
    let by: Vec<String> = first
        .prepare("SELECT application_version FROM schema_history ORDER BY version")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(by, ["first", "first"]);
}

#[test]
fn a_file_store_is_created_only_with_write_ahead_logging() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.sqlite3");
    let mut db = open(&path);
    let error = schema(&[FIRST]).open(&mut db, "test").unwrap_err();
    assert!(
        error.to_string().contains("write-ahead logging"),
        "{error:#}"
    );
    assert_eq!(schema(&[FIRST]).inspect(&db).unwrap(), State::Empty);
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
