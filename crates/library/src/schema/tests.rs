use super::{verify::verify_personal, *};
use crate::store::Store;

#[test]
fn the_current_baselines_are_independent() {
    assert_eq!((SCHEMA.version(), SCHEMA.application_id), (1, 0x445A_4C32));
    let analysis = &analysis_core::schema::SCHEMA;
    assert_eq!(
        (analysis.version(), analysis.application_id),
        (1, 0x445A_414E)
    );
    assert_ne!(
        SCHEMA.migrations[0].digest(),
        analysis.migrations[0].digest()
    );
}

fn objects(db: &Connection) -> Vec<(String, String, Option<String>)> {
    db.prepare(
        "SELECT type, name, sql FROM sqlite_schema
         WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
    )
    .unwrap()
    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

#[test]
fn a_fresh_store_equals_the_declared_schema() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&database(dir.path())).unwrap();
    let declared = Connection::open_in_memory().unwrap();
    for migration in SCHEMA.migrations {
        declared.execute_batch(migration.sql).unwrap();
    }
    let mut created = objects(&store.db);
    created.retain(|(_, name, _)| name != "schema_history");
    assert_eq!(created, objects(&declared));
    let id: i64 = store
        .db
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .unwrap();
    assert_eq!(id as u32, APPLICATION_ID);
    assert_eq!(SCHEMA.inspect(&store.db).unwrap(), State::Current);
}

#[test]
fn other_stores_are_refused_without_changing_them() {
    let dir = tempfile::tempdir().unwrap();
    let analysis = |db: &Connection| {
        db.execute_batch("CREATE TABLE jobs(id INTEGER PRIMARY KEY); PRAGMA application_id=1146831182; PRAGMA user_version=4;")
    };
    type Make = dyn Fn(&Connection) -> rusqlite::Result<()>;
    let cases: [(&str, &Make); 6] = [
        ("previous development generation", &|db| {
            db.execute_batch(
            "CREATE TABLE playlists(id INTEGER PRIMARY KEY,name TEXT); INSERT INTO playlists VALUES(1,'Kept');
             PRAGMA application_id=0x445A4C42; PRAGMA user_version=1;")
        }),
        // The historical library: schema 9 without an application ID.
        ("historical library", &|db| {
            db.execute_batch("CREATE TABLE playlists(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO playlists VALUES(1, 'Kept'); PRAGMA user_version=9;")
        }),
        ("historical identities", &|db| {
            db.execute_batch(
                "CREATE TABLE identities(kind, subject, identity, image); PRAGMA user_version=2;",
            )
        }),
        ("historical analysis", &analysis),
        ("newer library", &|db| {
            db.execute_batch(&format!(
                "CREATE TABLE later(x); PRAGMA application_id={APPLICATION_ID}; PRAGMA user_version=2;"
            ))
        }),
        ("unversioned", &|db| {
            db.execute_batch("CREATE TABLE notes(x); INSERT INTO notes VALUES('kept');")
        }),
    ];
    for (name, make) in cases {
        let path = dir.path().join(format!("{name}.sqlite3"));
        make(&Connection::open(&path).unwrap()).unwrap();
        let original = std::fs::read(&path).unwrap();
        let error = Store::open(&path).err().expect(name).to_string();
        assert!(error.contains("left unchanged"), "{name}: {error}");
        assert_eq!(std::fs::read(&path).unwrap(), original, "{name}");
        assert!(!path.with_extension("sqlite3-wal").exists(), "{name}");
    }
}

#[test]
fn rows_with_user_data_cannot_be_deleted() {
    let store = Store::memory();
    let db = &store.db;
    db.execute_batch(
        "INSERT INTO files(id, path, path_key, name, kind, size, modified) VALUES(1, 'a', 'a', 'a', 0, 1, 1);
         INSERT INTO tracks(id, anchor, part, source, title, artist, album, format, title_key, artist_key, album_key, search, added_at)
             VALUES(1, 1, 0, 1, 't', '', '', 'FLAC', 't', '', '', 't', 0);
         INSERT INTO playlists VALUES(1, 'Mix', 0, 0);
         INSERT INTO playlist_entries VALUES(1, 1, 1, 0, 0);",
    )
    .unwrap();
    assert!(db.execute("DELETE FROM tracks WHERE id = 1", []).is_err());
    assert!(db.execute("DELETE FROM files WHERE id = 1", []).is_err());
}

/// A library holding one of every personal datum.
pub(crate) fn personal_fixture(db: &Connection) {
    db.execute_batch(
        "UPDATE catalog_identity SET instance = zeroblob(16);
         INSERT INTO roots(id, path, path_key, name, added_at) VALUES(1, 'D:\\Music', 'd:/music', 'Music', 10);
         INSERT INTO files(id, path, path_key, name, kind, root_id, size, modified, audio_scheme, verified_audio)
             VALUES(1, 'D:\\Music\\a.flac', 'd:/music/a.flac', 'a.flac', 0, 1, 1, 1, 'flac-audio-sha256-v2', zeroblob(32)),
                   (2, 'D:\\Music\\b.flac', 'd:/music/b.flac', 'b.flac', 0, 1, 1, 1, 'flac-audio-sha256-v2', zeroblob(32));
         INSERT INTO discs(id, key, root_id, title, folder, sort_key) VALUES(1, 'a', 1, 'Album', 'D:\\Music', 'album');
         INSERT INTO tracks(id, anchor, part, source, root_id, disc_id, title, artist, album, format, title_key, artist_key, album_key, search, added_at)
             VALUES(1, 1, 0, 1, 1, 1, 'One', 'Artist', 'Album', 'FLAC', 'one', 'artist', 'album', 'one', 0),
                   (2, 2, 0, 2, 1, 1, 'Two', 'Artist', 'Album', 'FLAC', 'two', 'artist', 'album', 'two', 0);
         INSERT INTO artists(id,name) VALUES(5,'Canonical'),(7,'Second artist');
         INSERT INTO artists(id,name,provisional_key) VALUES(6,'Stage name','stage name');
         INSERT INTO artist_links(source,target) VALUES(6,7);
         INSERT INTO artist_credits(id,name,name_key,origin) VALUES(4,'Artist','artist','literal'),(5,'Artist','artist','authored');
         INSERT INTO artist_credit_members VALUES(5,0,5,'Artist','');
         INSERT INTO track_artist_edits VALUES(1,4,5);
         UPDATE tracks SET performer_credit_id=5 WHERE id=1;
         INSERT INTO likes VALUES(1, 100);
         INSERT INTO ratings VALUES(2, 4, 101);
         INSERT INTO playlists VALUES(1, 'Mix', 1, 2);
         INSERT INTO playlist_entries VALUES(1, 1, 2, 0, 3), (2, 1, 1, 1, 4), (3, 1, 2, 2, 5);
         INSERT INTO listening_occurrences(id, token, track_id, title, artist, artist_key, album, release_key, snapshot,
             started_at, activity_at, ended_at, reason, credited_us, qualified_at, checkpoint)
             VALUES(1, 't1', 1, 'One', 'Artist', 'artist', 'Album', 'r', '{}', 60000000, 90000000, 90000000, 'completed', 30000000, 70000000, 1);
         INSERT INTO listening_minutes VALUES(1, 60000000, 30000000);
         INSERT INTO musical_markers(id, track_id, audio_scheme, audio_digest, stream_id, sample_rate, source_frames, first_frame, end_frame, frame, name, color)
             VALUES(1, 1, 'flac-audio-sha256-v2', zeroblob(32), 0, 44100, 1000, 0, 1000, 500, 'Drop', 255);
         INSERT INTO musical_corrections VALUES(1, zeroblob(32), '{\"stream\":[0,44100,1000],\"key\":null,\"grid\":null}');
         INSERT INTO catalog_owners(id, root_id, kind, disc, generation) VALUES(1, 1, 'release', 1, 1);
         INSERT INTO catalog_owner_witnesses VALUES(1, 1);
         INSERT INTO artwork_edits VALUES(1, 'cover.jpg', zeroblob(32), 'front', 1);
         INSERT INTO artwork_booklet_order VALUES(1, 'cover.jpg', zeroblob(32), 0);
         INSERT INTO images(id, file, digest) VALUES(1, 'abc-1.png', 'abc');
         INSERT INTO identities VALUES(0, 1, '{\"kind\":\"image\"}', 'abc-1.png'), (1, 1, '{\"kind\":\"symbol\"}', NULL);",
    )
    .unwrap();
}

#[test]
fn verification_detects_every_lost_or_changed_datum() {
    let store = Store::memory();
    personal_fixture(&store.db);
    let original = verify_personal(&store.db).unwrap();
    assert!(original.0.iter().all(|s| s.rows > 0), "{original:?}");
    // Changes that leave no personal datum different are not differences.
    store
        .db
        .execute_batch(
            "UPDATE tracks SET title = 'Retitled', search = 'retitled' WHERE id = 1;
             UPDATE files SET size = 2 WHERE id = 1;",
        )
        .unwrap();
    assert_eq!(verify_personal(&store.db).unwrap(), original);

    let mutations = [
        (
            "catalog identity",
            "UPDATE catalog_identity SET instance = randomblob(16)",
        ),
        (
            "registered collections",
            "UPDATE roots SET name = 'Renamed'",
        ),
        ("favorites", "DELETE FROM likes"),
        ("ratings", "UPDATE ratings SET stars = 5"),
        ("playlists", "UPDATE playlists SET name = 'Other'"),
        (
            "playlist entries",
            "UPDATE playlist_entries SET position = 3 - position WHERE id IN (1, 3)",
        ),
        (
            "playlist entries",
            "DELETE FROM playlist_entries WHERE id = 3",
        ),
        (
            "listening occurrences",
            "UPDATE listening_occurrences SET credited_us = 1",
        ),
        ("listening minutes", "DELETE FROM listening_minutes"),
        (
            "referenced tracks",
            "UPDATE files SET verified_audio = randomblob(32) WHERE id = 2",
        ),
        ("cue points", "UPDATE musical_markers SET frame = 501"),
        ("musical corrections", "DELETE FROM musical_corrections"),
        ("catalog owners", "UPDATE catalog_owners SET conflict = 1"),
        (
            "catalog owner witnesses",
            "DELETE FROM catalog_owner_witnesses",
        ),
        (
            "release artwork choices",
            "UPDATE artwork_edits SET role = 'back'",
        ),
        (
            "booklet order",
            "UPDATE artwork_booklet_order SET position = 7",
        ),
        ("authored identities", "UPDATE images SET digest = 'abe'"),
        ("linked artists", "DELETE FROM artist_links"),
        (
            "confirmed artists",
            "UPDATE artists SET name='Corrected' WHERE id=5",
        ),
        (
            "artist aliases",
            "UPDATE artist_aliases SET key='changed' WHERE artist=5",
        ),
        (
            "authored credits",
            "UPDATE artist_credit_members SET join_phrase='!' WHERE credit=5",
        ),
        // Damage the schema's own rules refuse, made by another writer.
        (
            "authored identities",
            "DROP TRIGGER image_reclaim; UPDATE images SET reclaimed = 1",
        ),
        (
            "authored identities",
            "DELETE FROM identities WHERE kind = 1",
        ),
    ];
    for (section, mutation) in mutations {
        let copy = Store::memory();
        personal_fixture(&copy.db);
        copy.db
            .execute_batch(&format!(
                "PRAGMA foreign_keys = OFF; {mutation}; PRAGMA foreign_keys = ON;"
            ))
            .unwrap();
        let changed = verify_personal(&copy.db).unwrap();
        let differences = original.differences(&changed);
        assert_eq!(differences.len(), 1, "{mutation}: {differences:?}");
        assert!(
            differences[0].starts_with(section),
            "{mutation}: {differences:?}"
        );
    }
}

#[test]
fn artwork_verification_requires_every_referenced_image() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&database(dir.path())).unwrap();
    let bytes = b"authored image";
    let digest = crate::identities::store::digest(bytes);
    let file = format!("{digest}-1.png");
    store
        .db
        .execute_batch(&format!(
            "INSERT INTO images(id, file, digest) VALUES(1, '{file}', '{digest}');
             INSERT INTO identities VALUES(0, 1, '{{}}', '{file}');"
        ))
        .unwrap();
    let artwork = artwork(dir.path());
    assert!(verify::verify_artwork(&store.db, &artwork).is_err());
    std::fs::create_dir_all(&artwork).unwrap();
    std::fs::write(artwork.join(&file), b"other bytes").unwrap();
    assert!(verify::verify_artwork(&store.db, &artwork).is_err());
    std::fs::write(artwork.join(&file), bytes).unwrap();
    verify::verify_artwork(&store.db, &artwork).unwrap();
    // A matching file does not stand in for a registration.
    for broken in [
        "DROP TRIGGER image_reclaim; UPDATE images SET reclaimed = 1",
        "PRAGMA defer_foreign_keys = ON; DELETE FROM images",
    ] {
        store.db.execute_batch("SAVEPOINT broken").unwrap();
        store.db.execute_batch(broken).unwrap();
        assert!(
            verify::verify_artwork(&store.db, &artwork).is_err(),
            "{broken}"
        );
        store
            .db
            .execute_batch("ROLLBACK TO broken; RELEASE broken")
            .unwrap();
    }
    verify::verify_artwork(&store.db, &artwork).unwrap();
}

#[test]
fn the_schema_keeps_identities_on_live_images() {
    let store = Store::memory();
    personal_fixture(&store.db);
    let refused = |sql: &str| {
        store.db.execute_batch("SAVEPOINT attempt").unwrap();
        let result = store.db.execute_batch(sql);
        store
            .db
            .execute_batch("ROLLBACK TO attempt; RELEASE attempt")
            .unwrap();
        assert!(result.is_err(), "{sql}");
    };
    // A referenced image is neither reclaimed nor removed.
    refused("UPDATE images SET reclaimed = 1 WHERE id = 1");
    refused("DELETE FROM images WHERE id = 1");
    // A reclaimed image is never referred to again, nor revived.
    store
        .db
        .execute_batch(
            "INSERT INTO images(id, file, digest) VALUES(2, 'def-2.png', 'def');
             UPDATE images SET reclaimed = 1 WHERE id = 2;",
        )
        .unwrap();
    refused("INSERT INTO identities VALUES(0, 2, '{}', 'def-2.png')");
    refused("UPDATE identities SET image = 'def-2.png' WHERE kind = 0 AND subject = 1");
    refused("UPDATE images SET reclaimed = 0 WHERE id = 2");
    // Nor does an identity name an unregistered image, an unknown kind, or
    // hold anything but JSON.
    refused("INSERT INTO identities VALUES(0, 3, '{}', 'missing.png')");
    refused("INSERT INTO identities VALUES(2, 1, '{}', NULL)");
    refused("INSERT INTO identities VALUES(0, 4, 'not json', NULL)");
    // Strict tables refuse a value of the wrong type.
    refused("UPDATE ratings SET stars = 'four'");
}

#[test]
fn every_writer_enforces_the_connection_policy() {
    let dir = tempfile::tempdir().unwrap();
    let path = database(dir.path());
    assert!(open_existing_writer(&path).is_err(), "no store to edit yet");
    for db in [
        open_writer(&path).unwrap(),
        open_existing_writer(&path).unwrap(),
    ] {
        let pragma = |name: &str| -> String {
            db.query_row(&format!("SELECT * FROM pragma_{name}"), [], |r| {
                r.get::<_, rusqlite::types::Value>(0)
            })
            .map(|v| format!("{v:?}"))
            .unwrap()
        };
        assert_eq!(pragma("journal_mode"), "Text(\"wal\")");
        assert_eq!(pragma("foreign_keys"), "Integer(1)");
        assert_eq!(pragma("synchronous"), "Integer(2)");
    }
}
