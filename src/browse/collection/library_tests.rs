//! Discs grouped from folder reading and from the indexed catalog.

use library_core::{
    library,
    testing::discovery::{collect, sheet_text, tagged_mix},
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

#[test]
#[ignore = "creates a 100,089-track synthetic collection for scale measurements"]
fn six_figure_collection_projection() {
    // An opt-in retained fixture lets the native player exercise the exact measured catalog.
    let keep_in = std::env::var_os("DEKZER_SCALE_FIXTURES");
    let dir = match &keep_in {
        Some(parent) => tempfile::tempdir_in(parent),
        None => tempfile::tempdir(),
    }
    .unwrap();
    let media = dir.path().join("Discs");
    fs::create_dir(&media).unwrap();
    let mut lines = String::new();
    for i in 1..=99 {
        let minute = i - 1;
        lines.push_str(&format!(
            "TRACK {i:02} AUDIO\nTITLE \"Track {i}\"\nINDEX 01 {minute:02}:00:00\n"
        ));
    }
    for i in 0..1011 {
        let disc = media.join(i.to_string());
        fs::create_dir(&disc).unwrap();
        fs::write(disc.join("disc.wav"), []).unwrap();
        fs::write(
            disc.join("disc.cue"),
            format!("TITLE \"Volume {i}\"\nFILE disc.wav WAVE\n{lines}"),
        )
        .unwrap();
    }
    let start = Instant::now();
    let (rows, notices) = collect(&media, true, None);
    let scan = start.elapsed();
    assert!(notices.is_empty());
    assert_eq!(rows.len(), 100089);
    let start = Instant::now();
    let groups = crate::catalog::discs::group(&rows, &media);
    let grouping = start.elapsed();
    assert_eq!(groups.len(), 1011);
    let start = Instant::now();
    let terms = library_core::store::Term::parse("format:wav album:777");
    let found = rows
        .iter()
        .filter(|t| crate::browse::collection::matches(t, &terms, Default::default))
        .count();
    assert_eq!(found, 99);
    eprintln!(
        "Synthetic: {} tracks; discovery {:?}, grouping {:?}, query {:?}",
        rows.len(),
        scan,
        grouping,
        start.elapsed()
    );
    let mut store =
        library_core::store::Store::open(&dir.path().join(library_core::schema::FILE_NAME))
            .unwrap();
    let root = store.add_root(&media).unwrap();
    let indexed =
        library_core::store::index_root(&mut store, root, None, &|| true, &mut |_| {}).unwrap();
    assert_eq!(indexed.tracks, 100089);
    for term in ["Volume 777", "Track 99", "Track"] {
        let start = Instant::now();
        let results = store.search_library(term, 5, 0).unwrap();
        assert!(results.more);
        assert!(
            results
                .hits
                .iter()
                .any(|h| matches!(h.target, library_core::store::search::Target::Track(_)))
        );
        eprintln!(
            "Catalog search {term:?}: {:?} ({} grouped hits)",
            start.elapsed(),
            results.hits.len()
        );
    }
    drop(store);
    if keep_in.is_some() {
        eprintln!("Scale fixture profile: {}", dir.keep().display());
    }
}

#[test]
#[ignore = "reads the four-disc reference release from DEKZER_FLAT_CUE_FIXTURE"]
fn flat_cue_reference_release() {
    let path = PathBuf::from(std::env::var_os("DEKZER_FLAT_CUE_FIXTURE").unwrap());
    let temp = tempfile::tempdir().unwrap();
    // The native journey can reuse exactly the catalog that this test qualifies.
    let profile = std::env::var_os("DEKZER_FLAT_CUE_PROFILE").map(PathBuf::from);
    if let Some(profile) = &profile {
        fs::create_dir(profile).expect("Qualification profile must be a new directory");
    }
    check_flat_release(&path, 4, 24, profile.as_deref().unwrap_or(temp.path()));
}

fn check_flat_release(path: &Path, disc_count: usize, chapter_count: usize, profile: &Path) {
    let (rows, notices) = collect(path, false, None);
    let discs = crate::catalog::discs::group(&rows, path);
    let mut store =
        library_core::store::Store::open(&profile.join(library_core::schema::FILE_NAME)).unwrap();
    let root = store.add_root(path).unwrap();
    let summary =
        library_core::store::index_root(&mut store, root, None, &|| true, &mut |_| {}).unwrap();
    let indexed = store.discs(Some(root), "").unwrap();
    eprintln!(
        "{} direct rows in {} discs, {} indexed tracks in {} discs, notices {notices:?}",
        rows.len(),
        discs.len(),
        summary.tracks,
        indexed.len()
    );
    assert!(summary.complete);
    assert_eq!(rows.len(), disc_count * chapter_count);
    assert_eq!(summary.tracks, rows.len());
    assert_eq!(discs.len(), disc_count);
    assert_eq!(indexed.len(), disc_count);
    for (i, disc) in discs.iter().enumerate() {
        let member = disc.release.as_ref().unwrap();
        assert_eq!(member.key, discs[0].id);
        assert_eq!(member.number as usize, i + 1);
        assert_eq!(disc.tracks.len(), chapter_count);
        for (j, row) in disc.tracks.iter().enumerate() {
            assert_eq!(usize::from(row.disc.as_ref().unwrap().number), j + 1);
            assert!(row.source.is_file());
        }
        let target = &disc.tracks[chapter_count / 2];
        let playback =
            library_core::timeline::Program::resolve(target, library::DiscContext::Inferred, None)
                .unwrap();
        assert!(playback.resolved_program, "{:?}", playback.limitation);
        assert_eq!(playback.segments.len(), chapter_count);
        assert_eq!(playback.index(target), Some(chapter_count / 2));
        let stored = indexed
            .iter()
            .find(|row| row.disc_number == Some(member.number))
            .unwrap();
        assert_eq!(stored.title, disc.title);
        assert_eq!(stored.count, chapter_count);
        assert_eq!(stored.cue_image.as_ref(), Some(&disc.tracks[0].source));
        let stored_member = stored.release.as_ref().unwrap();
        assert_eq!(stored_member.title, member.title);
        assert_eq!(stored_member.number, member.number);
    }
}

#[test]
fn flat_cue_sources_match_in_folder_and_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path();
    for number in 1..=4 {
        let title = format!("Harbor CD{number} (100% Transit - In Motion)");
        let file = format!("{number}01-harbor_cd{number}_(100_transit-in_motion)");
        let declared = format!("{number}01-HARBOR_CD{number}_(100%_Transit_-_In_Motion).wav");
        let sheet = file.replace("in_motion", "in._motion");
        tagged_mix(&folder.join(format!("{file}.wav")), &title, number);
        let title = if number == 1 {
            format!("{title}.wav")
        } else {
            title
        };
        fs::write(
            folder.join(format!("{sheet}.cue")),
            sheet_text(&title, &declared),
        )
        .unwrap();
    }
    check_flat_release(folder, 4, 2, tempfile::tempdir().unwrap().path());
}
