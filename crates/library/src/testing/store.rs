//! A small registered collection of CUE programs and loose files.

use crate::store::{Query, RootId, Row, Scope, Store, Summary, TrackId, index_root};
use std::{fs, path::Path};

pub const ALBUM_A: &str = "TITLE \"Album A\"\nPERFORMER \"Artist\"\nFILE \"a.flac\" WAVE\n\
    TRACK 01 AUDIO\nTITLE \"One\"\nINDEX 01 00:02:00\n\
    TRACK 02 AUDIO\nTITLE \"Two\"\nINDEX 01 01:00:00\n\
    TRACK 03 AUDIO\nTITLE \"Three\"\nINDEX 01 02:00:00\n";

pub fn index(s: &mut Store, root: RootId) -> Summary {
    index_root(s, root, None, &|| true, &mut |_| {}).unwrap()
}

pub fn all(s: &Store, scope: Scope) -> Vec<Row> {
    let q = Query {
        scope,
        search: String::new(),
        order: None,
    };
    s.rows(scope, &s.keys(&q).unwrap()).unwrap()
}

pub fn chapter<'a>(rows: &'a [Row], sheet: &str, n: u8) -> &'a Row {
    rows.iter()
        .find(|r| {
            r.track.cue.as_ref().is_some_and(|d| {
                d.number == n && d.sheet.file_name().unwrap().to_str() == Some(sheet)
            })
        })
        .unwrap()
}

pub fn titled<'a>(rows: &'a [Row], title: &str) -> &'a Row {
    rows.iter().find(|r| r.track.title == title).unwrap()
}

/// A single-image CUE disc with pre-track audio, a multi-file CUE disc
/// and two standalone files: 8 logical tracks.
pub fn collection(root: &Path) {
    let a = root.join("Album A");
    let b = root.join("Album B");
    let singles = root.join("Singles");
    for d in [&a, &b, &singles] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(a.join("a.cue"), ALBUM_A).unwrap();
    media_core::fixtures::stereo_wav(&a.join("a.flac"), 8000, 121 * 8000);
    fs::write(
        b.join("b.cue"),
        "TITLE \"Album B\"\nFILE \"b1.wav\" WAVE\nTRACK 01 AUDIO\nTITLE \"B1\"\nINDEX 01 00:00:00\n\
         FILE \"b2.wav\" WAVE\nTRACK 02 AUDIO\nTITLE \"B2\"\nINDEX 01 00:00:00\n",
    )
    .unwrap();
    media_core::fixtures::stereo_wav(&b.join("b1.wav"), 8000, 8000);
    media_core::fixtures::stereo_wav(&b.join("b2.wav"), 8000, 8500);
    fs::write(
        singles.join("x.mp3"),
        include_bytes!("../../../media_core/tests/fixtures/headerless.mp3"),
    )
    .unwrap();
    fs::write(
        singles.join("y.flac"),
        include_bytes!("../../../media_core/tests/fixtures/impulses.flac"),
    )
    .unwrap();
}

/// Two two-disc volumes side by side and a single disc: discs of one volume
/// form a release, the volumes and the single stay apart.
pub fn releases(root: &Path) {
    for (folder, title) in [
        ("Vol I/CD1", "Vol I (CD1)"),
        ("Vol I/CD2", "Vol I (CD2)"),
        ("Vol II/CD1", "Vol II (CD1)"),
        ("Vol II/CD2", "Vol II (CD2)"),
        ("Single/CD", "Single"),
    ] {
        let dir = root.join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("disc.cue"),
            format!(
                "TITLE \"{title}\"\nFILE \"disc.flac\" WAVE\nTRACK 01 AUDIO\nTITLE \"{title} one\"\n\
                 INDEX 01 00:00:00\nTRACK 02 AUDIO\nTITLE \"{title} two\"\nINDEX 01 01:00:00\n"
            ),
        )
        .unwrap();
        media_core::fixtures::stereo_wav(&dir.join("disc.flac"), 8000, 61 * 8000);
    }
}

/// Registers `root` and writes 100,001 recordings by 1,000 performers, one
/// release each, directly into the catalog tables.
pub fn six_figure_catalog(s: &mut Store, root: &Path) -> anyhow::Result<RootId> {
    let root = s.add_root(root)?;
    let tx = s.db.transaction()?;
    tx.execute("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<100001)
      INSERT INTO files(id,path,path_key,name,kind,root_id,size,modified)
      SELECT i,printf('music/%06d.wav',i),printf('music/%06d.wav',i),'fixture.wav',0,?1,400,1 FROM n",[root])?;
    tx.execute("INSERT INTO artists(id,provisional_key,name)
      SELECT id,printf('performer %04d',id),printf('Performer %04d',id) FROM files WHERE id <= 1000",[])?;
    tx.execute_batch("INSERT INTO artist_credits(id,name,name_key,origin) SELECT id,name,provisional_key,'literal' FROM artists; INSERT INTO artist_credit_members SELECT id,0,id,name,'' FROM artists;")?;
    tx.execute("INSERT INTO discs(id,key,root_id,title,folder,sort_key,is_release)
      SELECT id,printf('release:%04d',id),?1,printf('Release %04d',id),'music',printf('release%04d',id),1
      FROM artists",[root])?;
    tx.execute("INSERT INTO tracks(anchor,part,source,root_id,disc_id,title,artist,performer_credit_id,album,format,title_key,artist_key,album_key,search,added_at)
      SELECT f.id,0,f.id,f.root_id,a.id,f.path,p.name,p.id,a.title,'WAV',f.path,p.provisional_key,lower(a.title),f.path,1
      FROM files f JOIN artists p ON p.id = f.id % 1000 + 1 JOIN discs a ON a.id=p.id",[])?;
    tx.commit()?;
    Ok(root)
}

/// Registers `root` and writes `recordings` recordings, each with its own
/// performer and release, directly into the catalog tables.
pub fn distinct_artist_catalog(
    s: &mut Store,
    root: &Path,
    recordings: usize,
) -> anyhow::Result<RootId> {
    let root = s.add_root(root)?;
    let tx = s.db.transaction()?;
    tx.execute("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<?2)
        INSERT INTO files(id,path,path_key,name,kind,root_id,size,modified)
        SELECT i,printf('music/%06d.wav',i),printf('music/%06d.wav',i),'fixture.wav',0,?1,400,1 FROM n",
        rusqlite::params![root, recordings as i64])?;
    tx.execute_batch("INSERT INTO artists(id,provisional_key,name) SELECT id,printf('artist %06d',id),printf('Artist %06d',id) FROM files;
        INSERT INTO artist_credits(id,name,name_key,origin) SELECT id,name,provisional_key,'literal' FROM artists; INSERT INTO artist_credit_members SELECT id,0,id,name,'' FROM artists;
        INSERT INTO discs(id,key,root_id,title,folder,sort_key,is_release)
            SELECT id,path,root_id,printf('Release %06d',id),'music',path,1 FROM files;
        INSERT INTO tracks(anchor,part,source,root_id,disc_id,title,artist,performer_credit_id,album,format,title_key,artist_key,album_key,search,added_at)
            SELECT f.id,0,f.id,f.root_id,a.id,f.path,p.name,p.id,a.title,'WAV',f.path,p.provisional_key,lower(a.title),f.path,1
            FROM files f JOIN artists p ON p.id=f.id JOIN discs a ON a.id=f.id;")?;
    tx.commit()?;
    Ok(root)
}

/// Forgets the measured length of one recording, as an unread file leaves it.
pub fn forget_duration(s: &Store, track: TrackId) {
    s.db.execute("UPDATE tracks SET duration = NULL WHERE id = ?1", [track])
        .unwrap();
}
