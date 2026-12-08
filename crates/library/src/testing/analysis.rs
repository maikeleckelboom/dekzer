//! A registered profile with two CUE discs for analysis requests.

use crate::store::{Store, index_root};
use anyhow::Result;
use std::{fs, path::PathBuf};

pub struct Fixture {
    pub temp: tempfile::TempDir,
    pub profile: PathBuf,
    pub media: PathBuf,
    pub store: Store,
    pub root: i64,
    pub tracks: Vec<i64>,
    pub albums: Vec<i64>,
}

pub fn fixture(count: usize) -> Result<Fixture> {
    let temp = tempfile::tempdir()?;
    let profile = temp.path().join("profile");
    let media = temp.path().join("set");
    for n in 1..=2 {
        let dir = media.join(format!("CD{n}"));
        fs::create_dir_all(&dir)?;
        let mut sheet = format!("TITLE \"Program (CD{n})\"\nFILE image.wav WAVE\n");
        media_core::fixtures::stereo_wav(&dir.join("image.wav"), 32000, 64000);
        for at in 0..count {
            use std::fmt::Write;
            writeln!(
                &mut sheet,
                "TRACK {:02} AUDIO\nINDEX 01 00:00:{at:02}",
                at + 1
            )?;
        }
        fs::write(dir.join("disc.cue"), sheet)?;
    }
    let mut store = Store::open(&profile.join(crate::schema::FILE_NAME))?;
    let root = store.add_root(&media)?;
    let scan = index_root(&mut store, root, None, &|| true, &mut |_| {})?;
    assert_eq!(scan.tracks, 2 * count);
    let tracks = store
        .db
        .prepare("SELECT id FROM tracks WHERE present ORDER BY id")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let albums = store
        .albums(Some(root), "")?
        .into_iter()
        .map(|row| row.id)
        .collect();
    Ok(Fixture {
        temp,
        profile,
        media,
        store,
        root,
        tracks,
        albums,
    })
}
