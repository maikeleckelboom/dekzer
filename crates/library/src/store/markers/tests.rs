use super::*;
use crate::{
    library::{DiscContext, Track},
    store::index_root,
};
use media_core::fixtures::stereo_wav as fixture;
use std::{fs, sync::Arc};

fn program(track: Track) -> Result<Program> {
    Program::resolve(&Arc::new(track), DiscContext::Inferred, None)
}

fn create(store: &mut Store, p: &Program, index: usize, frame: usize) -> Result<()> {
    let rows = store.program_markers(p, &|| true)?;
    let binding = rows.segments[index].as_ref().context("missing binding")?;
    store
        .edit_marker(
            &p.segments[index],
            binding,
            MarkerEdit::Create {
                frame,
                label: Some(("Break".into(), 0x4267AF)),
            },
            &|| true,
        )
        .map(|_| ())
}

#[test]
fn cue_points_round_trip_in_mixed_rate_programs_and_keep_their_track_owner() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.wav");
    let b = dir.path().join("b.wav");
    fixture(&a, 32000, 64000);
    fixture(&b, 44100, 88200);
    let sheet = dir.path().join("program.cue");
    let cue = "FILE a.wav WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 00:00:01\nFILE b.wav WAVE\nTRACK 03 AUDIO\nINDEX 01 00:00:00";
    fs::write(&sheet, cue)?;
    let p = program(crate::cue::read(&sheet)?.remove(1))?;
    assert_eq!(p.segments.len(), 3);
    let database = dir.path().join("trial").join(crate::schema::FILE_NAME);
    let mut store = Store::open(&database)?;
    let baseline = store.program_markers(&p, &|| true)?;
    assert!(
        baseline
            .segments
            .iter()
            .all(|b| b.as_ref().unwrap().track_id.is_none())
    );
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM tracks", [], |r| r.get::<_, i64>(0))?,
        0
    );
    assert!(create(&mut store, &p, 0, 427).is_err());
    create(&mut store, &p, 1, 427)?;
    create(&mut store, &p, 2, 1)?;
    drop(store);
    let mut store = Store::open(&database)?;
    let rows = store.program_markers(&p, &|| true)?;
    assert_eq!(rows.markers.len(), 2);
    let first = &rows.markers[0];
    let binding = rows.segments[1].as_ref().unwrap();
    assert_eq!(p.locate(first.time), Some((1, 427)));
    assert_eq!(p.locate(rows.markers[1].time), Some((2, 1)));
    assert_eq!(first.marker.name, "Break");
    let saved = first.marker.clone();
    let edit = MarkerEdit::Update {
        expected: saved.clone(),
        frame: 429,
        name: "Return".into(),
        color: 0x102030,
    };
    store.edit_marker(&p.segments[1], binding, edit.clone(), &|| true)?;
    assert!(
        store
            .edit_marker(&p.segments[1], binding, edit, &|| true)
            .is_err()
    );
    assert!(
        store
            .verify_marker(&p.segments[1], binding, &saved, &|| true)
            .is_err()
    );
    let edited = store
        .program_markers(&p, &|| true)?
        .markers
        .remove(0)
        .marker;
    assert_eq!(
        (edited.id, edited.frame, edited.color, edited.name.as_str()),
        (saved.id, 429, 0x102030, "Return")
    );
    store.verify_marker(&p.segments[1], binding, &edited, &|| true)?;
    let standalone = program(Track::file(a.clone()))?;
    assert!(
        store
            .program_markers(&standalone, &|| true)?
            .markers
            .is_empty()
    );
    fs::write(&sheet, cue.replace("00:00:01", "00:00:02"))?;
    assert!(
        store
            .verify_marker(&p.segments[1], binding, &edited, &|| true)
            .is_err()
    );
    let changed = program(crate::cue::read(&sheet)?.remove(1))?;
    assert_eq!(store.program_markers(&changed, &|| true)?.markers.len(), 1);
    create(&mut store, &changed, 1, 1000)?;
    fs::write(&sheet, cue)?;
    create(&mut store, &p, 1, 450)?;
    let restored = store.program_markers(&p, &|| true)?;
    assert_eq!(restored.markers[0].marker, edited);
    let removed = store.edit_marker(
        &p.segments[1],
        restored.segments[1].as_ref().unwrap(),
        MarkerEdit::Remove {
            expected: edited.clone(),
        },
        &|| true,
    )?;
    let removed = removed.unwrap();
    assert_eq!(store.program_markers(&p, &|| true)?.markers.len(), 2);
    removed.replay(&mut store, crate::store::Direction::Undo)?;
    let saved = store
        .markers_for_track(edited.track_id)?
        .into_iter()
        .find(|m| m.id == edited.id)
        .unwrap();
    assert_eq!(
        (saved.frame, saved.name.as_str(), saved.color),
        (edited.frame, "Return", edited.color)
    );
    assert!(saved.revision > edited.revision);
    removed.replay(&mut store, crate::store::Direction::Redo)?;
    assert_eq!(store.program_markers(&p, &|| true)?.markers.len(), 2);
    fs::write(&sheet, cue.replace("00:00:01", "00:00:02"))?;
    assert!(
        removed
            .replay(&mut store, crate::store::Direction::Undo)
            .is_err()
    );
    Ok(())
}

#[test]
fn marks_survive_disconnection_relocation_and_tags_but_never_attach_to_replacements() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("music");
    fs::create_dir(&folder)?;
    let original = folder.join("source.wav");
    fixture(&original, 48000, 96000);
    let mut store = Store::open(&dir.path().join("trial").join(crate::schema::FILE_NAME))?;
    let root = store.add_root(&folder)?;
    let scan = |s: &mut Store| index_root(s, root, None, &|| true, &mut |_| {});
    scan(&mut store)?;
    let p = program(Track::file(original.clone()))?;
    create(&mut store, &p, 0, 95999)?;
    let list = store.program_markers(&p, &|| true)?;
    let bound = list.segments[0].as_ref().unwrap();
    let marker = &list.markers[0].marker;
    let owner = bound.track_id.unwrap();
    let moved = folder.join("renamed.wav");
    fs::rename(&original, &moved)?;
    assert_eq!(scan(&mut store)?.relocated, 1);
    let p = program(Track::file(moved.clone()))?;
    assert_eq!(
        store.program_markers(&p, &|| true)?.markers[0].marker,
        *marker
    );
    let offline = dir.path().join("retained.wav");
    fs::rename(&moved, &offline)?;
    scan(&mut store)?;
    assert_eq!(
        store.markers_for_track(owner)?,
        std::slice::from_ref(marker)
    );
    fs::rename(&offline, &moved)?;
    scan(&mut store)?;
    // An ordinary PCM WAVE can change metadata independently of sample content.
    let mut wave = fs::read(&moved)?;
    wave.extend_from_slice(b"JUNK\x04\x00\x00\x00tags");
    let riff_size = u32::try_from(wave.len() - 8)?;
    wave[4..8].copy_from_slice(&riff_size.to_le_bytes());
    fs::write(&moved, wave)?;
    scan(&mut store)?;
    let p = program(Track::file(moved.clone()))?;
    let refreshed = store.program_markers(&p, &|| true)?;
    assert_eq!(refreshed.markers[0].marker, *marker);
    let bound = refreshed.segments[0].as_ref().unwrap();
    let modified = fs::metadata(&moved)?.modified()?;
    let mut other = fs::read(&moved)?;
    other[275001] ^= 0x55;
    fs::write(&moved, other)?;
    fs::File::options()
        .write(true)
        .open(&moved)?
        .set_modified(modified)?;
    assert!(
        store
            .verify_marker(&p.segments[0], bound, marker, &|| true)
            .is_err()
    );
    assert!(
        store
            .edit_marker(
                &p.segments[0],
                bound,
                MarkerEdit::Remove {
                    expected: marker.clone()
                },
                &|| true
            )
            .is_err()
    );
    scan(&mut store)?;
    assert!(store.program_markers(&p, &|| true)?.markers.is_empty());
    store.unregister_folder(root, None)?;
    assert_eq!(
        store.markers_for_track(owner)?,
        std::slice::from_ref(marker)
    );
    Ok(())
}

#[test]
fn files_personal_track_identity_does_not_authorize_grid_preparation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("unregistered.wav");
    fixture(&path, 48000, 64000);
    let p = program(Track::file(path))?;
    let profile = dir.path().join("trial");
    let mut store = Store::open(&profile.join(crate::schema::FILE_NAME))?;
    let coordinator = analysis_core::Coordinator::open(&profile, Default::default())?;
    for personal in [false, true] {
        let snapshot = store.program_markers(&p, &|| true)?;
        let binding = snapshot.segments[0].as_ref().unwrap();
        assert_eq!(binding.track_id.is_some(), personal);
        let data = store.interpretation(&coordinator, &p.segments[0], binding, &|| true)?;
        assert!(data.preparation().is_none());
        if !personal {
            store.edit_marker(
                &p.segments[0],
                binding,
                MarkerEdit::Create {
                    frame: 100,
                    label: None,
                },
                &|| true,
            )?;
        }
    }
    Ok(())
}

#[test]
fn first_marker_rechecks_the_file_captured_before_the_action() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("unregistered.wav");
    fixture(&path, 48000, 64000);
    let p = program(Track::file(path.clone()))?;
    let mut store = Store::memory();
    let snapshot = store.program_markers(&p, &|| true)?;
    let binding = snapshot.segments[0].as_ref().unwrap();
    if p.segments[0].source_change.is_some() {
        assert!(binding.frames.is_none());
    }
    let modified = fs::metadata(&path)?.modified()?;
    let mut changed = fs::read(&path)?;
    changed[65555] ^= 0x7f;
    fs::write(&path, changed)?;
    fs::File::options()
        .write(true)
        .open(&path)?
        .set_modified(modified)?;
    let create = MarkerEdit::Create {
        frame: 100,
        label: Some(("Break".into(), 0)),
    };
    assert!(
        store
            .edit_marker(&p.segments[0], binding, create, &|| true)
            .is_err()
    );
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM tracks", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn retained_indexed_queue_track_cannot_read_or_edit_the_replacement_owners_markers() -> Result<()> {
    for cue in [false, true] {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("music");
        fs::create_dir(&folder)?;
        let audio = folder.join("disc.wav");
        fixture(&audio, 32000, 64000);
        fixture(&folder.join("second.wav"), 44100, 44100);
        let track = if cue {
            let sheet = folder.join("disc.cue");
            fs::write(
                &sheet,
                "FILE disc.wav WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nFILE second.wav WAVE\nTRACK 02 AUDIO\nINDEX 01 00:00:00",
            )?;
            crate::cue::read(&sheet)?.remove(0)
        } else {
            Track::file(audio.clone())
        };
        let mut store = Store::memory();
        let root = store.add_root(&folder)?;
        let scan = |s: &mut Store| index_root(s, root, None, &|| true, &mut |_| {});
        scan(&mut store)?;
        let locator = Locator::of(&track);
        let current = |s: &Store| -> Result<_> {
            let id = s.find(&locator)?.context("missing catalog Track")?;
            Ok(
                s.rows(crate::store::Scope::Library(Some(root)), &[id.get()])?
                    .remove(0)
                    .track,
            )
        };
        let a = current(&store)?;
        let mut bytes = fs::read(&audio)?;
        bytes[80001] ^= 0x7e;
        fs::write(&audio, bytes)?;
        scan(&mut store)?;
        let b = current(&store)?;
        assert_ne!(a.library_id, b.library_id);
        let stale = Program::resolve(&a, DiscContext::Selected, None)?;
        let i = stale.index(&a).unwrap();
        assert!(stale.resolved_program);
        assert_eq!(stale.segments[i].track.library_id, a.library_id);
        assert!(store.program_markers(&stale, &|| true)?.segments[i].is_none());
        let live = Program::resolve(&b, DiscContext::Selected, None)?;
        create(&mut store, &live, i, 101)?;
        let saved = store.program_markers(&live, &|| true)?;
        let marker = &saved.markers[0].marker;
        let binding = saved.segments[i].as_ref().unwrap();
        assert!(store.program_markers(&stale, &|| true)?.markers.is_empty());
        // Even accidentally passing a fresh B binding to A cannot authorize an edit.
        assert!(
            store
                .verify_marker(&stale.segments[i], binding, marker, &|| true)
                .is_err()
        );
        assert!(
            store
                .edit_marker(
                    &stale.segments[i],
                    binding,
                    MarkerEdit::Remove {
                        expected: marker.clone()
                    },
                    &|| true
                )
                .is_err()
        );
        assert_eq!(
            store.markers_for_track(b.library_id.unwrap())?,
            std::slice::from_ref(marker)
        );
    }
    Ok(())
}

/// Cues added out of time order are numbered by position. Automatic names
/// follow the number, an authored name stays as written, and each new cue
/// takes the next palette color, which stays with it.
#[test]
fn cues_added_out_of_order_take_their_chronological_numbers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("source.wav");
    fixture(&path, 48000, 96000);
    let p = program(Track::file(path))?;
    let mut store = Store::open(&dir.path().join("trial").join(crate::schema::FILE_NAME))?;
    let add = |store: &mut Store, frame| -> Result<()> {
        let rows = store.program_markers(&p, &|| true)?;
        store
            .edit_marker(
                &p.segments[0],
                rows.segments[0].as_ref().context("missing binding")?,
                MarkerEdit::Create { frame, label: None },
                &|| true,
            )
            .map(|_| ())
    };
    // After, before and between the first cue.
    for frame in [60000, 10000, 30000] {
        add(&mut store, frame)?;
    }
    let rows = store.program_markers(&p, &|| true)?;
    let shown = |rows: &ProgramMarkers| -> Vec<(usize, usize, String, bool)> {
        rows.markers
            .iter()
            .map(|r| {
                (
                    r.marker.frame,
                    r.number,
                    r.name().into_owned(),
                    r.authored(),
                )
            })
            .collect()
    };
    assert_eq!(
        shown(&rows),
        [
            (10000, 1, "Cue 1".into(), false),
            (30000, 2, "Cue 2".into(), false),
            (60000, 3, "Cue 3".into(), false),
        ]
    );
    let colors: Vec<u32> = rows.markers.iter().map(|r| r.marker.color).collect();
    assert_eq!(colors, [CUE_COLORS[1].1, CUE_COLORS[2].1, CUE_COLORS[0].1]);
    // Name the middle cue, then add one before it.
    let middle = rows.markers[1].marker.clone();
    store.edit_marker(
        &p.segments[0],
        rows.segments[0].as_ref().unwrap(),
        MarkerEdit::Update {
            frame: middle.frame,
            name: "Breakdown".into(),
            color: middle.color,
            expected: middle,
        },
        &|| true,
    )?;
    add(&mut store, 20000)?;
    assert_eq!(
        shown(&store.program_markers(&p, &|| true)?),
        [
            (10000, 1, "Cue 1".into(), false),
            (20000, 2, "Cue 2".into(), false),
            (30000, 3, "Breakdown".into(), true),
            (60000, 4, "Cue 4".into(), false),
        ]
    );
    Ok(())
}

#[test]
fn musical_edits_replay_across_reopen_but_refuse_a_different_chapter_or_source() -> Result<()> {
    use crate::store::Direction;
    use analysis_core::{
        Coordinator,
        musical::{Corrections, Edit, Frame, Key, Mode, Timeline},
    };
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("music");
    fs::create_dir(&folder)?;
    let source = folder.join("album.wav");
    fixture(&source, 44100, 441000);
    let sheet = folder.join("album.cue");
    let cue =
        "FILE album.wav WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 00:05:01";
    fs::write(&sheet, cue)?;
    let profile = dir.path().join("trial");
    let database = profile.join(crate::schema::FILE_NAME);
    let mut store = Store::open(&database)?;
    let root = store.add_root(&folder)?;
    index_root(&mut store, root, None, &|| true, &mut |_| {})?;
    let coordinator = Coordinator::open(&profile, Default::default())?;
    let p = program(crate::cue::read(&sheet)?.remove(1))?;
    let bindings = store.program_markers(&p, &|| true)?;
    let get = |store: &Store, i: usize| {
        store.interpretation(
            &coordinator,
            &p.segments[i],
            bindings.segments[i].as_ref().unwrap(),
            &|| true,
        )
    };
    let initial = get(&store, 1)?;
    assert!(initial.automatic.is_none());
    let f = initial.target.interval();
    let edits = Corrections {
        key: Key::new(1, Mode::Minor),
        grid: Some(Timeline::empty(44100)?.edited(
            Frame(f.start)..Frame(f.end),
            Frame(f.start + 300),
            Edit::Tempo(190000),
        )?),
    };
    let key = initial.preparation().unwrap();
    let mut interpreted = initial.clone();
    interpreted.corrections.key = edits.key;
    assert_eq!(interpreted.preparation(), Some(key));
    interpreted.corrections.grid.clone_from(&edits.grid);
    assert_eq!(interpreted.preparation(), None);
    interpreted.corrections.key = None;
    assert_eq!(interpreted.preparation(), Some(key));
    assert_eq!(interpreted.timeline(), edits.grid.as_ref());
    let change = store.edit_music(&initial, edits.clone())?;
    assert!(store.edit_music(&initial, edits.clone()).is_err());
    drop(store);
    let mut store = Store::open(&database)?;
    assert_eq!(get(&store, 1)?.corrections, edits);
    assert_eq!(get(&store, 0)?.corrections, Corrections::default());
    // No analysis job has ever existed. A retained machine product cannot
    // supply either the identity or the timing of this personal grid.
    let b = bindings.segments[1].as_ref().unwrap();
    let track = b.track_id.unwrap().get();
    let audio = media_core::VerifiedSource::open_while(&source, &|| true)?.audio_revision();
    let summarize = |span, digest| -> Result<_> {
        let preview = analysis_core::CatalogPreview::new(audio.scheme(), digest, span);
        let tracks = [(track, Some(preview))];
        let mut rows = coordinator.observe_summary(b.catalog(), &tracks)?.data;
        assert!(rows[0].retained.is_empty());
        music::apply_corrections(&profile, b.catalog(), &tracks, &mut rows, &|| true)?;
        Ok(rows.remove(0).music)
    };
    let span = p.segments[1].track.analysis_span();
    let summary = summarize(span, *audio.as_bytes())?.unwrap();
    assert!(summary.authored_timing && (summary.bpm.unwrap() - 190.).abs() < 0.01);
    assert_eq!(summary.authored_key, edits.key);
    // Pre-release records without stream dimensions cannot enter the store.
    assert!(
        store
            .db
            .execute(
                "UPDATE musical_corrections SET interpretation=? WHERE track_id=?",
                rusqlite::params![serde_json::to_string(&edits)?, track],
            )
            .is_err()
    );
    assert_eq!(summarize(span, *audio.as_bytes())?, Some(summary));
    assert!(summarize(span, [1; 32])?.is_none());
    assert!(summarize(p.segments[0].track.analysis_span(), *audio.as_bytes())?.is_none());
    change.replay(&mut store, Direction::Undo)?;
    assert!(summarize(span, *audio.as_bytes())?.is_none());
    assert_eq!(get(&store, 1)?.corrections, Corrections::default());
    change.replay(&mut store, Direction::Redo)?;
    assert!(change.replay(&mut store, Direction::Redo).is_err());
    fs::write(&sheet, cue.replace("05:01", "05:02"))?;
    assert!(change.replay(&mut store, Direction::Undo).is_err());
    fs::write(&sheet, cue)?;
    fixture(&source, 44100, 440000);
    assert!(change.replay(&mut store, Direction::Undo).is_err());
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM musical_corrections", [], |r| r
                .get::<_, i64>(0))?,
        1
    );
    Ok(())
}
