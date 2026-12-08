use super::*;
use crate::cache::Stamp;
use crate::testing::discovery::{collect, sheet_text, tagged_mix};
use std::fs;

#[test]
fn nested_programs_deduplicate_sources_and_keep_distinct_editions() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("a.wav"), []).unwrap();
    let deep = (0..45).fold(root.to_owned(), |p, _| p.join("d"));
    fs::create_dir_all(&deep).unwrap();
    let image = deep.join("b.wav");
    fs::write(&image, []).unwrap();
    let program = format!(
        "TITLE Archive\nFILE \"{}\" WAVE\nTRACK 01 AUDIO\nTITLE First\nINDEX 01 00:00:00\nFILE b.wav WAVE\nTRACK 02 AUDIO\nTITLE Second\nINDEX 01 00:00:00",
        root.join("a.wav").display()
    );
    for sheet in ["a.cue", "copy.cue"] {
        fs::write(deep.join(sheet), &program).unwrap();
    }
    fs::write(
        deep.join("edition.cue"),
        program.replace("Archive", "Alternative"),
    )
    .unwrap();
    fs::write(deep.join("broken.cue"), "TRACK 10 AUDIO").unwrap();
    assert_eq!(collect(root, false, None).0.len(), 1);
    let (first, notices) = collect(root, true, None);
    assert_eq!(first.len(), 4);
    assert!(first.iter().all(|t| t.disc.is_some()));
    assert!(!notices.is_empty());
    fs::remove_file(&image).unwrap();
    assert_eq!(collect(root, true, None).0.len(), 2);
    fs::write(&image, []).unwrap();
    let restored = collect(root, true, None).0;
    assert!(first.iter().zip(restored).all(|(a, b)| a.same_item(&b)));
    assert!(!collect(&root.join("missing"), true, None).1.is_empty());
}

#[test]
fn closing_receiver_releases_backpressured_walk() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..10 {
        let folder = dir.path().join(i.to_string());
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("song.flac"), []).unwrap();
    }
    let path = dir.path().to_owned();
    let (tx, rx) = async_channel::bounded(1);
    let (done, ack) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        scan(&path, true, None, None, &tx);
        done.send(()).unwrap();
    });
    assert!(rx.recv_blocking().unwrap().root.is_some());
    drop(rx);
    ack.recv_timeout(Duration::from_secs(3)).unwrap();
    worker.join().unwrap();
}

#[cfg(windows)]
#[test]
fn directory_junction_is_not_descended() {
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("disc");
    fs::create_dir(&child).unwrap();
    let link = child.join("again");
    let made = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/j"])
        .arg(&link)
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    assert!(library::browse(&child).unwrap().dirs.is_empty());
    fs::remove_dir(link).unwrap();
}

#[test]
fn audio_headers_invalidate_without_changing_logical_identity() {
    let dir = tempfile::tempdir().unwrap();
    let db = tempfile::tempdir().unwrap();
    let cache = Cache::open(db.path()).unwrap();
    let path = dir.path().join("music.wav");
    media_core::fixtures::stereo_wav(&path, 44100, 4410);
    let old = Stamp::read(&path).unwrap();
    let first = collect(dir.path(), true, Some(&cache)).0;
    assert!(cache.tags(&path, &old).is_some());
    media_core::fixtures::stereo_wav(&path, 44100, 8820);
    assert!(cache.tags(&path, &Stamp::read(&path).unwrap()).is_none());
    let new = collect(dir.path(), true, Some(&cache)).0;
    assert!(first[0].same_item(&new[0]));
    assert!(new[0].duration.unwrap() > first[0].duration.unwrap());
}

#[test]
fn dot_folders_are_skipped_but_open_directly() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for folder in ["Album", ".git", r".local\fixtures"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    media_core::fixtures::stereo_wav(&root.join("Album").join("song.wav"), 44100, 441);
    media_core::fixtures::stereo_wav(&root.join(r".local\fixtures\probe.wav"), 44100, 441);
    let names = |dirs: Vec<PathBuf>| {
        dirs.iter()
            .map(|p| library::folder_name(p))
            .collect::<Vec<_>>()
    };
    assert_eq!(names(library::subfolders(root)), ["Album"]);
    assert_eq!(names(library::browse(root).unwrap().dirs), ["Album"]);
    let (found, _) = collect(root, true, None);
    assert_eq!(found.len(), 1);
    assert!(found[0].source.ends_with("song.wav"));
    // Navigating straight into a dot-folder still lists it.
    assert_eq!(
        collect(&root.join(r".local\fixtures"), false, None).0.len(),
        1
    );
}

#[test]
fn folders_and_files_sort_like_explorer() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["CD 10", "cd 2", "CD 1"] {
        fs::create_dir(dir.path().join(name)).unwrap();
    }
    for name in ["10.wav", "2.wav", "1.wav"] {
        fs::write(dir.path().join(name), []).unwrap();
    }
    let folder = library::browse(dir.path()).unwrap();
    let dirs: Vec<_> = folder
        .dirs
        .iter()
        .map(|p| library::folder_name(p))
        .collect();
    assert_eq!(dirs, ["CD 1", "cd 2", "CD 10"]);
    let files: Vec<_> = folder.tracks.iter().map(|t| t.title.clone()).collect();
    assert_eq!(files, ["1", "2", "10"]);
}

#[test]
fn unreadable_audio_is_told_apart_from_untagged_audio() {
    let dir = tempfile::tempdir().unwrap();
    media_core::fixtures::stereo_wav(&dir.path().join("untagged.wav"), 44100, 4410);
    fs::write(dir.path().join("empty.wav"), []).unwrap();
    let (tx, rx) = async_channel::unbounded();
    scan(dir.path(), false, None, None, &tx);
    drop(tx);
    let mut unreadable = vec![];
    let mut durations = std::collections::HashMap::new();
    while let Ok(batch) = rx.try_recv() {
        unreadable.extend(batch.unreadable);
        for t in batch.rows.into_iter().filter_map(|(_, t)| t) {
            durations.insert(library::name(&t.source), t.duration);
        }
    }
    assert_eq!(unreadable.len(), 1);
    assert!(unreadable[0].ends_with("empty.wav"));
    assert!(durations["untagged"].is_some_and(|d| d > 0.));
    assert_eq!(durations["empty"], None);
}

#[test]
fn loose_files_and_untagged_numbered_disc_directories_have_distinct_playback_contexts() {
    let root = Path::new("loose");
    let mut file = Track::file(root.join("single.mp3"));
    assert!(!file.has_disc_context());
    file.album = "A tagged album".into();
    assert!(file.has_disc_context());
    let cd = Track::file(root.join("Disc 2").join("track.wav"));
    assert!(cd.has_disc_context());
    assert!(!Track::file(root.join("CD samples").join("one.wav")).has_disc_context());
}

#[test]
fn explicit_file_survives_folder_playback_projection_without_automatic_import() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("selected.mp4");
    media_core::fixtures::stereo_wav(&file, 48000, 4800);
    assert!(folder_tracks(dir.path(), false, None, None, &|| true).is_empty());
    let rows = folder_tracks(dir.path(), false, Some(&file), None, &|| true);
    let track = rows[0].as_ref().unwrap();
    assert_eq!(track.source, file);
    assert_eq!(track.format(), "WAV");
    let program = local_program(
        dir.path(),
        track,
        crate::library::DiscContext::Selected,
        None,
        &|| true,
    )
    .unwrap();
    assert!(program.tracks.iter().any(|t| t.same_item(track)));
}

#[test]
fn stale_cue_binding_is_reassessed_and_ambiguous_evidence_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sheet = root.join("harbor_cd1.cue");
    let declared = root.join("Harbor - CD1.wav");
    let candidate = root.join("harbor-cd1.wav");
    let title = "Harbor CD1";
    fs::write(&sheet, sheet_text(title, "Harbor - CD1.wav")).unwrap();
    tagged_mix(&candidate, title, 1);
    let resolves = |path: &Path| {
        let tracks = crate::cue::read(&sheet).unwrap();
        assert_eq!(tracks.len(), 2);
        assert!(tracks.iter().all(|t| t.source == path), "{tracks:?}");
    };
    resolves(&candidate);

    let ambiguous = root.join("Harbor.CD1.wav");
    fs::copy(&candidate, &ambiguous).unwrap();
    resolves(&declared);
    fs::remove_file(&ambiguous).unwrap();

    // A competing sheet, conflicting tags, changed format, missing path
    // component, and distinct FILE directives each defeat inference.
    let other_sheet = root.join("harbor-cd1.cue");
    fs::copy(&sheet, &other_sheet).unwrap();
    resolves(&declared);
    fs::remove_file(other_sheet).unwrap();
    tagged_mix(&candidate, "Another Concert", 1);
    resolves(&declared);
    tagged_mix(&candidate, title, 2);
    resolves(&declared);
    tagged_mix(&candidate, title, 1);
    fs::write(
        &sheet,
        sheet_text(title, "Harbor - CD1.wav").replace("00:01:00", "01:00:00"),
    )
    .unwrap();
    resolves(&declared);
    fs::write(&sheet, sheet_text(title, "Harbor - CD1.flac")).unwrap();
    resolves(&declared.with_extension("flac"));
    fs::write(&sheet, sheet_text(title, "missing/Harbor - CD1.wav")).unwrap();
    resolves(&root.join("missing/Harbor - CD1.wav"));
    fs::write(&sheet, sheet_text(title, declared.to_str().unwrap())).unwrap();
    resolves(&declared);
    fs::write(
        &sheet,
        format!(
            "{}\nFILE b.wav WAVE\nTRACK 03 AUDIO\nINDEX 01 00:00:00",
            sheet_text(title, "Harbor - CD1.wav")
        ),
    )
    .unwrap();
    assert_eq!(crate::cue::read(&sheet).unwrap()[0].source, declared);

    fs::write(&sheet, sheet_text(title, "Harbor - CD1.wav")).unwrap();
    resolves(&candidate);
    tagged_mix(&declared, "Exact Reference", 2);
    resolves(&declared);
    assert_eq!(crate::cue::read(&sheet).unwrap()[0].disc_number, None);
}

#[test]
fn same_stamp_sheet_edit_replaces_the_declared_program() {
    let dir = tempfile::tempdir().unwrap();
    let sheet = dir.path().join("music.cue");
    let audio = dir.path().join("image.wav");
    fs::write(&audio, []).unwrap();
    let first = sheet_text("First", "image.wav");
    fs::write(&sheet, &first).unwrap();
    let mtime = fs::metadata(&sheet).unwrap().modified().unwrap();
    assert_eq!(
        library::browse(dir.path()).unwrap().tracks[0].album,
        "First"
    );
    fs::write(&sheet, first.replace("First", "Other")).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&sheet)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    assert_eq!(
        library::browse(dir.path()).unwrap().tracks[0].album,
        "Other"
    );
}
