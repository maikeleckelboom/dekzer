//! Conversion of synthetic historical profiles built from the historical
//! schemas in `tests/historical`. No personal profile is read.
use super::*;
use library_core::identities::{Identity, store::digest};
use library_core::store::Subject;
use std::collections::BTreeMap;

const LIBRARY_9: &str = include_str!("../tests/historical/library-9.sql");
const LIBRARY_8: &str = include_str!("../tests/historical/library-8.sql");
const IDENTITIES_2: &str = include_str!("../tests/historical/identities-2.sql");
const ANALYSIS_3: &str = include_str!("../tests/historical/analysis-3.sql");
const ANALYSIS_4: &str = include_str!("../tests/historical/analysis-4-additions.sql");

/// One of every personal datum a historical library holds.
const PERSONAL: &str = "
    INSERT INTO roots(id, path, path_key, name, added_at) VALUES(1, 'D:\\Music', 'd:/music', 'Music', 10);
    INSERT INTO files(id, path, path_key, name, kind, root_id, size, modified, audio_scheme, verified_audio)
        VALUES(1, 'D:\\Music\\a.flac', 'd:/music/a.flac', 'a.flac', 0, 1, 1, 1, 'flac-audio-sha256-v2', zeroblob(32)),
              (2, 'D:\\Music\\b.flac', 'd:/music/b.flac', 'b.flac', 0, 1, 1, 1, 'flac-audio-sha256-v2', zeroblob(32));
    INSERT INTO albums(id, key, root_id, title, folder, sort_key, cover) VALUES(1, 'a', 1, 'Album', 'D:\\Music', 'album', 'unused.jpg');
    INSERT INTO tracks(id, anchor, part, source, root_id, album_id, title, artist, album, format, title_key, artist_key, album_key, search, added_at)
        VALUES(1, 1, 0, 1, 1, 1, 'One', 'Artist', 'Album', 'FLAC', 'one', 'artist', 'album', 'one', 0),
              (2, 2, 0, 2, 1, 1, 'Two', 'Artist', 'Album', 'FLAC', 'two', 'artist', 'album', 'two', 0);
    INSERT INTO likes VALUES(1, 100);
    INSERT INTO ratings VALUES(2, 4, 101);
    INSERT INTO playlists VALUES(1, 'Mix', 1, 2), (2, 'Empty', 3, 4);
    INSERT INTO playlist_entries VALUES(1, 1, 2, 0, 3), (2, 1, 1, 1, 4), (3, 1, 2, 2, 5);
    INSERT INTO listening_occurrences(id, token, track_id, title, artist, artist_key, album, release_key, search, snapshot,
        started_at, activity_at, ended_at, reason, credited_us, qualified_at, checkpoint)
        VALUES(1, 't1', 1, 'One', 'Artist', 'artist', 'Album', 'r', 'one artist album', '{}', 60000000, 90000000, 90000000,
               'completed', 30000000, 70000000, 1);
    INSERT INTO listening_minutes VALUES(1, 60000000, 30000000);
    INSERT INTO artwork_owners(id, root_id, kind, album, generation) VALUES(1, 1, 'release', 1, 1);
    INSERT INTO artwork_witnesses VALUES(1, 1);
    INSERT INTO artwork_edits VALUES(1, 'cover.jpg', zeroblob(32), 'front', 1);
";
const MARKERS: &str = "
    INSERT INTO musical_markers(id, track_id, audio_scheme, audio_digest, stream_id, sample_rate, source_frames, first_frame, end_frame, frame, name, color)
        VALUES(1, 1, 'flac-audio-sha256-v2', zeroblob(32), 0, 44100, 1000, 0, 1000, 500, 'Drop', 255);
    INSERT INTO artwork_booklet_order VALUES(1, 'cover.jpg', zeroblob(32), 0);
";

struct Historical {
    dir: tempfile::TempDir,
    /// The authored image an identity refers to, without a recorded digest.
    image: String,
}

impl Historical {
    fn path(&self) -> &Path {
        self.dir.path()
    }
    /// Every file of the profile and its content, to prove it is only read.
    fn snapshot(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn visit(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    visit(&path, out);
                } else {
                    out.insert(path.clone(), std::fs::read(&path).unwrap());
                }
            }
        }
        let mut files = BTreeMap::new();
        visit(self.path(), &mut files);
        files
    }
}

fn store(path: &Path, sql: &str, version: u32, application_id: u32) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(sql).unwrap();
    db.pragma_update(None, "user_version", version).unwrap();
    db.pragma_update(None, "application_id", application_id)
        .unwrap();
}

fn historical(library: u32, analysis: Option<u32>) -> Historical {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let (schema, data) = match library {
        9 => (LIBRARY_9, format!("{PERSONAL}{MARKERS}")),
        8 => (LIBRARY_8, PERSONAL.to_owned()),
        _ => unreachable!(),
    };
    store(&path.join(LIBRARY), &format!("{schema}{data}"), library, 0);

    let artwork = path.join("Artwork");
    std::fs::create_dir(&artwork).unwrap();
    let bytes = b"historical authored image";
    let image = format!("{}-1.png", digest(bytes));
    std::fs::write(artwork.join(&image), bytes).unwrap();
    let adopted = b"image chosen in the workspace";
    let workspace_image = format!("{}-9.png", digest(adopted));
    std::fs::write(artwork.join(&workspace_image), adopted).unwrap();
    store(
        &path.join(IDENTITIES),
        &format!(
            "{IDENTITIES_2}
             INSERT INTO images(id, file, digest) VALUES(1, '{image}', ''), (2, 'gone-2.png', 'aa');
             INSERT INTO identities VALUES(0, 1, '{{\"kind\":\"image\",\"file\":\"{image}\"}}', '{image}');"
        ),
        2,
        0,
    );
    std::fs::write(
        path.join(WORKSPACE),
        serde_json::json!({
            "volume": 0.5,
            "layout": {"center": {"panel_name": "TabPanel", "children": [
                {"panel_name": "dekzer.locations", "children": [],
                 "info": {"panel": {"id": 17, "name": "dekzer.locations"}}}]},
                "left_dock": {"panel": {"panel_name": "dekzer.locations", "children": []},
                              "placement": "left", "size": 212, "open": false}},
            "workspace": {"closed": [{"key": "dekzer.locations", "record": {"id": 28}, "beside": [17]}]},
            "identities": {
                "playlists": {"1": {"kind": "symbol", "symbol": "star"},
                              "2": {"kind": "image", "file": workspace_image}},
                "collections": {"1": {"kind": "artwork"}}
            }
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(path.join("workspace-session-1.json"), b"{}").unwrap();
    std::fs::create_dir_all(path.join("Recordings")).unwrap();
    std::fs::write(path.join("Recordings").join("take.wav"), b"RIFF").unwrap();
    std::fs::create_dir_all(path.join("Cache")).unwrap();
    std::fs::write(path.join("Cache").join("music-cache-v2.sqlite3"), b"cache").unwrap();
    std::fs::write(path.join("library.sessions.lock"), b"").unwrap();

    if let Some(version) = analysis {
        let additions = if version == 4 { ANALYSIS_4 } else { "" };
        store(
            &path.join(ANALYSIS),
            &format!(
                "{ANALYSIS_3}{additions}
                 INSERT INTO jobs(id, key, source, spec, engine, producer, state)
                     VALUES(1, zeroblob(32), zeroblob(32), '{{}}', 'spectral', 'wn-1', 'succeeded');
                 INSERT INTO jobs(id, key, source, spec, engine, producer, state, detail)
                     VALUES(2, x'01', zeroblob(32), '{{}}', 'spectral', 'wn-1', 'failed',
                            'Analysis storage budget exhausted');
                 INSERT INTO requests(id, token, catalog, product)
                     SELECT 7, 'library-1', instance, 1 FROM (SELECT zeroblob(16) AS instance);
                 INSERT INTO members(request, recording, job) VALUES(7, 1, 1);
                 INSERT INTO artifacts(id, job, product, digest, data) VALUES(1, 1, 1, zeroblob(32), x'01020304');"
            ),
            version,
            HISTORICAL_ANALYSIS_ID,
        );
        // The library's catalog is the one the request names.
        Connection::open(path.join(LIBRARY))
            .unwrap()
            .execute_batch("UPDATE catalog_identity SET instance = zeroblob(16)")
            .unwrap();
    }
    Historical { dir, image }
}

#[test]
fn a_historical_profile_converts_with_every_datum_verified() {
    let old = historical(9, Some(4));
    let before = old.snapshot();
    let out = tempfile::tempdir().unwrap();
    let destination = out.path().join("Dekzer");
    let report = convert(old.path(), &destination).unwrap();
    assert_eq!(
        old.snapshot(),
        before,
        "the historical profile is only read"
    );

    assert_eq!(
        (
            report.library_schema,
            report.identity_schema,
            report.analysis_schema
        ),
        (9, Some(2), Some(4))
    );
    assert!(report.personal.iter().all(|s| s.rows > 0), "{report:#?}");
    assert!(report.products.iter().any(|s| s.rows > 0));
    assert_eq!(report.foreign_requests, 0);
    assert_eq!(report.images, 2);
    let files: Vec<&str> = report.files.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(files, ["Recordings/take.wav", "workspace-session-1.json"]);
    for rule in [
        "Recorded the digest of the authored image",
        "Marked the unreferenced, missing image gone-2.png reclaimed",
        "Adopted 2 cover choices",
        "Renamed 3 dekzer.locations panel keys",
        "Requeued 1 analysis jobs",
    ] {
        assert!(
            report.rules.iter().any(|r| r.contains(rule)),
            "{rule}: {:?}",
            report.rules
        );
    }

    // The converted profile is current and holds what the runtime reads.
    let library = library_core::schema::database(&destination);
    let mut ledger = library_core::identities::store::Ledger::open(
        &library,
        library_core::schema::artwork(&destination),
    )
    .unwrap();
    let choices = ledger.load().unwrap();
    // The identity store's choice wins over the workspace's.
    assert!(matches!(
        choices.get(Subject::Playlist(1)),
        Some(Identity::Image { file }) if *file == old.image
    ));
    assert_eq!(
        choices.get(Subject::Collection(1)),
        Some(&Identity::ReleaseCovers)
    );
    assert!(matches!(
        choices.get(Subject::Playlist(2)),
        Some(Identity::Image { .. })
    ));
    let store = library_core::store::Store::open(&library).unwrap();
    drop(store);
    let mut analysis = Connection::open(analysis_core::schema::database(&destination)).unwrap();
    analysis_core::schema::SCHEMA
        .open(&mut analysis, "test")
        .unwrap();
    let requeued: (String, Option<String>) = analysis
        .query_row("SELECT state, detail FROM jobs WHERE id = 2", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(requeued, ("queued".to_owned(), None));
    assert!(!destination.join(LIBRARY).exists());
    assert!(!destination.join(IDENTITIES).exists());
    assert!(!destination.join(ANALYSIS).exists());
    assert!(!destination.join("Cache").exists());
    assert!(!destination.join(".conversion").exists());

    let workspace: serde_json::Value =
        serde_json::from_slice(&std::fs::read(destination.join(WORKSPACE)).unwrap()).unwrap();
    assert!(workspace.get("identities").is_none());
    assert_eq!(workspace["volume"], 0.5);
    assert_eq!(
        workspace
            .pointer("/layout/center/children/0/panel_name")
            .unwrap(),
        "dekzer.files"
    );
    assert_eq!(
        workspace
            .pointer("/layout/center/children/0/info/panel/name")
            .unwrap(),
        "dekzer.locations",
        "a panel's own state is kept"
    );
    assert_eq!(
        workspace
            .pointer("/layout/left_dock/panel/panel_name")
            .unwrap(),
        "dekzer.files"
    );
    assert_eq!(workspace["workspace"]["closed"][0]["key"], "dekzer.files");
}

#[test]
fn earlier_schemas_convert() {
    let old = historical(8, Some(3));
    let out = tempfile::tempdir().unwrap();
    let report = convert(old.path(), out.path()).unwrap();
    assert_eq!(
        (report.library_schema, report.analysis_schema),
        (8, Some(3))
    );
    let cue_points = report
        .personal
        .iter()
        .find(|s| s.name == "cue points")
        .unwrap();
    assert_eq!(cue_points.rows, 0);
}

#[test]
fn a_profile_without_identities_or_analysis_converts() {
    let old = historical(9, None);
    std::fs::remove_file(old.path().join(IDENTITIES)).unwrap();
    std::fs::remove_file(old.path().join(WORKSPACE)).unwrap();
    std::fs::remove_dir_all(old.path().join("Artwork")).unwrap();
    let out = tempfile::tempdir().unwrap();
    let report = convert(old.path(), out.path()).unwrap();
    assert_eq!(
        (report.identity_schema, report.analysis_schema),
        (None, None)
    );
    assert_eq!(report.images, 0);
}

#[test]
fn unsupported_or_damaged_profiles_are_refused_and_leave_nothing() {
    type Damage = dyn Fn(&Path);
    let cases: [(&str, &Damage); 5] = [
        ("library schema", &|p| {
            Connection::open(p.join(LIBRARY))
                .unwrap()
                .pragma_update(None, "user_version", 7)
                .unwrap();
        }),
        ("analysis schema", &|p| {
            Connection::open(p.join(ANALYSIS))
                .unwrap()
                .pragma_update(None, "user_version", 5)
                .unwrap();
        }),
        ("missing image", &|p| {
            let artwork = p.join("Artwork");
            for entry in std::fs::read_dir(&artwork).unwrap() {
                let path = entry.unwrap().path();
                if !path.to_string_lossy().ends_with("-9.png") {
                    std::fs::remove_file(path).unwrap();
                }
            }
        }),
        ("changed image", &|p| {
            let db = Connection::open(p.join(IDENTITIES)).unwrap();
            db.execute("UPDATE images SET digest = 'other' WHERE id = 1", [])
                .unwrap();
        }),
        ("foreign key violation", &|p| {
            let db = Connection::open(p.join(LIBRARY)).unwrap();
            db.execute_batch("PRAGMA foreign_keys = OFF; INSERT INTO likes VALUES(99, 1);")
                .unwrap();
        }),
    ];
    for (name, damage) in cases {
        let old = historical(9, Some(4));
        damage(old.path());
        let before = old.snapshot();
        let out = tempfile::tempdir().unwrap();
        assert!(convert(old.path(), out.path()).is_err(), "{name}");
        assert_eq!(old.snapshot(), before, "{name}");
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0, "{name}");
    }
}

#[test]
fn the_destination_must_be_new_and_apart() {
    let old = historical(9, None);
    let out = tempfile::tempdir().unwrap();
    std::fs::write(out.path().join("kept.txt"), b"kept").unwrap();
    assert!(convert(old.path(), out.path()).is_err());
    assert_eq!(std::fs::read(out.path().join("kept.txt")).unwrap(), b"kept");
    assert!(convert(old.path(), &old.path().join("converted")).is_err());
}
