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

#[test]
fn migrations_must_be_numbered_from_one() {
    const GAP: Migration = Migration {
        version: 3,
        ..SECOND
    };
    let mut db = Connection::open_in_memory().unwrap();
    assert!(schema(&[FIRST, GAP]).open(&mut db, "test").is_err());
}
