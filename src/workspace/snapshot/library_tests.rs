//! A workspace restored beside the library, cache and analysis databases.

use library_core::{library::Track, testing::rusqlite};
use media_core::fixtures::stereo_wav as fixture;
use std::{fs, sync::Arc};

#[test]
fn waveform_cache_transition_rebuilds_only_measurements_and_reuses_valid_records() {
    use crate::workspace::snapshot::WorkspaceSnapshot;
    use audio_core::queue::{Queue, SavedQueue};
    use library_core::{
        listening::{Evidence, Occurrence},
        store::{Locator, Store},
    };
    let profile = tempfile::tempdir().unwrap();
    let root = profile.path();
    let cache_path = root.join("Cache");
    let library_path = root.join(library_core::schema::FILE_NAME);
    let workspace = root.join("workspace-v1.json");
    let audio = root.join("original.wav");
    fixture(&audio, 32_000, 32_003);
    let track = Arc::new(Track::file(audio));
    let mut queue = Queue::default();
    queue.replace([track.clone(), track.clone()].into_iter().collect(), 1);
    let queue_ids: Vec<_> = queue.entries.iter().map(|entry| entry.id).collect();
    let snapshot_bytes = serde_json::to_vec(&WorkspaceSnapshot {
        queue: Some(SavedQueue {
            queue,
            position: 0.25,
        }),
        show_full_program: true,
        ..Default::default()
    })
    .unwrap();
    fs::write(&workspace, &snapshot_bytes).unwrap();
    let (track_id, marks, totals) = {
        let mut store = Store::open(&library_path).unwrap();
        let ids = store.resolve(std::slice::from_ref(&track)).unwrap();
        let id = ids[0];
        store.set_rating(&ids, 4).unwrap();
        store.set_liked(&ids, true).unwrap();
        let evidence = Evidence {
            track: track.clone(),
            source: library_core::cache::Stamp::read(&track.source),
            source_object: library_core::store::NativeFile::of(
                &fs::File::open(&track.source).unwrap(),
            ),
            sheet: None,
            sheet_object: None,
        };
        let at = 1_700_000_000_000_000;
        let mut play = Occurrence::new(evidence, at);
        let checkpoint = play.credit(Some(10.), at, 6_000_000).unwrap();
        store.checkpoint_listening(&checkpoint).unwrap();
        let totals = store.listening_totals(id).unwrap();
        assert_eq!(totals.credited_us, 6_000_000);
        (id, store.marks_for(&ids).unwrap(), totals)
    };
    fs::create_dir(&cache_path).unwrap();
    let database = cache_path.join("music-cache-v1.sqlite3");
    {
        let db = rusqlite::Connection::open(&database).unwrap();
        db.execute_batch("CREATE TABLE wave_evidence_v3(path BLOB, requested BLOB, size INTEGER,
                modified INTEGER, volume INTEGER, object INTEGER, data BLOB, UNIQUE(path, requested));
            INSERT INTO wave_evidence_v3 VALUES (x'01', x'02', 19, 20, NULL, NULL, x'0304');
            CREATE TABLE tags(path BLOB PRIMARY KEY, bytes INTEGER, modified INTEGER, data BLOB) WITHOUT ROWID;
            INSERT INTO tags VALUES (x'41', 19, 20, x'42');").unwrap();
    }

    // Exercise the current durable artifact store alongside the historical
    // rebuildable database and personal library, using the same profile.
    let coordinator = analysis_core::Coordinator::open(root, Default::default()).unwrap();
    let target = analysis_core::Target::bind(&track.source, None, Default::default()).unwrap();
    let read = || {
        let lease = coordinator
            .lease(&target, analysis_core::Output::WaveformOverview)
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        loop {
            if let Some(page) = lease.poll_overview().unwrap() {
                break page;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "Overview did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let expected = read();
    let artifacts =
        rusqlite::Connection::open(root.join(analysis_core::schema::FILE_NAME)).unwrap();
    assert_eq!(
        artifacts
            .execute(
                "UPDATE artifacts SET data=x'00' WHERE product=?1",
                [analysis_core::Output::WaveformOverview as i64]
            )
            .unwrap(),
        1
    );
    assert!(coordinator.overview(&target).is_err());
    assert_eq!(read(), expected);
    assert_eq!(
        rusqlite::Connection::open_with_flags(
            &database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
        )
        .unwrap()
        .query_row("SELECT data FROM tags WHERE path=x'41'", [], |r| r
            .get::<_, Vec<u8>>(0))
        .unwrap(),
        b"B"
    );

    assert_eq!(fs::read(&workspace).unwrap(), snapshot_bytes);
    let (snapshot, warning) = crate::workspace::snapshot::restore(&workspace).unwrap();
    assert!(warning.is_none());
    assert!(snapshot.show_full_program);
    let saved = snapshot.queue.unwrap();
    assert_eq!(
        saved
            .queue
            .entries
            .iter()
            .map(|entry| entry.id)
            .collect::<Vec<_>>(),
        queue_ids
    );
    assert_eq!(saved.queue.current, Some(1));
    assert_eq!(saved.position, 0.25);
    let library = Store::open(&library_path).unwrap();
    assert_eq!(library.find(&Locator::of(&track)).unwrap(), Some(track_id));
    assert_eq!(library.marks_for(&[track_id]).unwrap(), marks);
    assert_eq!(library.listening_totals(track_id).unwrap(), totals);
}
