//! Explicit release inspection for direct and indexed browsing. Automatic UI
//! browsing never starts an inventory or hashes a collection.
use crate::{
    collection::{Discs, Shelf},
    discovery, library,
    release::artwork::Scope,
    store::{AlbumId, Store},
};
use anyhow::{Context, Result, bail, ensure};
use std::{cell::Cell, path::Path};

/// Use the same enriched tracks, program deduplication and release grouping as
/// direct browsing. Reject a partial musical scope before interpreting its artwork.
pub(crate) struct DirectRelease {
    pub scope: Scope,
    pub notices: Vec<String>,
    pub picture_sources: crate::store::PictureSources,
}

pub(crate) fn direct_release(root: &Path, active: &dyn Fn() -> bool) -> Result<DirectRelease> {
    observe_release(root, true, active).map(|(release, _)| release)
}

pub(crate) fn direct_disc_cover(
    root: &Path,
    track: &library::Track,
    active: &dyn Fn() -> bool,
) -> Result<super::cover::FolderCover> {
    let (_, discs) = observe_release(root, false, active)?;
    discs
        .iter()
        .find(|disc| disc.id.contains(track))
        .and_then(|disc| disc.folder_cover.clone())
        .context("No unambiguous artwork owner for the track")
}

/// A playing track can arrive without its browser's release scope. A disc
/// folder suggests where to look. Only the ordinary release grouping may
/// admit its shared packaging, and the playing disc must be a member.
pub(crate) fn playing_release(
    folder: &Path,
    track: &library::Track,
    active: &dyn Fn() -> bool,
) -> Result<(std::sync::Arc<Scope>, String)> {
    let numbered = folder
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(crate::release::disc_folder)
        .is_some();
    if let Some(parent) = crate::release::artwork::single_disc_parent(folder)
        .or_else(|| folder.parent().filter(|_| numbered))
        && parent.parent().is_some()
        && let Ok((release, discs)) = observe_release(parent, true, active)
        && release.scope.root() == parent
        && let Some(disc) = discs.iter().find(|disc| disc.id.contains(track))
    {
        return Ok((release.scope.into(), disc.release_title().to_owned()));
    }
    ensure!(active(), "Artwork request canceled");
    let (release, discs) = observe_release(folder, false, active)?;
    let disc = discs
        .iter()
        .find(|disc| disc.id.contains(track))
        .context("No artwork owner for the track")?;
    Ok((release.scope.into(), disc.release_title().to_owned()))
}

fn observe_release(
    root: &Path,
    recursive: bool,
    active: &dyn Fn() -> bool,
) -> Result<(DirectRelease, Vec<std::sync::Arc<crate::collection::Disc>>)> {
    let root = std::path::absolute(root)?;
    let mut tracks = Vec::new();
    let mut issue = None;
    let mut notices = Vec::new();
    let folders = Cell::new(0);
    let entries = Cell::new(0);
    let exhausted = Cell::new(false);
    let alive = || active() && !exhausted.get();
    discovery::scan_with(
        &root,
        recursive,
        None,
        &alive,
        &mut |batch| {
            if let Some(path) = batch.incomplete.first().or(batch.failed_sheets.first()) {
                issue.get_or_insert_with(|| {
                    format!("Incomplete musical structure at {}", path.display())
                });
            }
            for (index, track) in batch.rows {
                if index >= library::GROUPED_FILES {
                    exhausted.set(true);
                    return false;
                }
                if index == tracks.len() {
                    tracks.push(track)
                } else {
                    tracks[index] = track
                }
            }
            true
        },
        &mut |folder| {
            folders.set(folders.get() + 1);
            if folders.get() > 256 {
                exhausted.set(true);
                bail!("Too many folders for one release");
            }
            let listing = library::browse_while(folder, || {
                entries.set(entries.get() + 1);
                if entries.get() > 65_536 {
                    exhausted.set(true);
                }
                alive()
            })?;
            notices.extend(listing.notices.iter().take(256 - notices.len()).cloned());
            Ok(listing)
        },
    );
    ensure!(alive(), "Release discovery canceled or over budget");
    if let Some(issue) = issue {
        bail!(issue)
    }
    let discs = Discs::group(tracks.iter().flatten(), &root);
    let mut releases = Discs::releases(discs).into_iter().filter_map(|s| match s {
        Shelf::Release(r) => Some(r.discs.clone()),
        Shelf::Disc(d) if d.tracks.iter().any(|t| t.has_disc_context()) => Some(vec![d]),
        _ => None,
    });
    let members = releases
        .next()
        .context("No authored release in this folder")?;
    ensure!(
        releases.next().is_none(),
        "Several editions share this scope. Inspect a single disc folder or a catalog member."
    );
    let scope = members[0]
        .folder_cover
        .as_ref()
        .context("Several editions share this artwork directory")?
        .scope
        .as_ref()
        .clone();
    let source_paths = members
        .iter()
        .flat_map(|d| d.tracks.iter().map(|t| t.source.clone()))
        .collect::<std::collections::BTreeSet<_>>();
    let more = source_paths.len() > 512;
    let files = source_paths
        .into_iter()
        .take(512)
        .map(|path| crate::store::PictureSource { id: None, path })
        .collect();
    Ok((
        DirectRelease {
            scope,
            notices,
            picture_sources: crate::store::PictureSources { files, more },
        },
        members,
    ))
}
#[cfg(test)]
fn direct_scope(root: &Path, active: &dyn Fn() -> bool) -> Result<Scope> {
    Ok(direct_release(root, active)?.scope)
}
pub(crate) fn indexed_scope(store: &Store, member: AlbumId) -> Result<Scope> {
    let mut scope =
        Scope::from_discs(store.artwork_folders(member)?).map_err(anyhow::Error::msg)?;
    if let Some(parent) = store.artwork_parent(member, scope.root())? {
        scope.include_exclusive_parent(&parent);
    }
    Ok(scope)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        release::artwork::{self, Budget, Conventions, Role},
        store::index_root,
    };
    use std::fs;

    #[test]
    fn recovered_sheet_keeps_its_notice_and_release_artwork_scope() -> Result<()> {
        use lofty::{
            config::WriteOptions,
            prelude::*,
            tag::{Tag, TagType},
        };
        let music = tempfile::tempdir()?;
        let audio = music.path().join("harbor_mix.wav");
        crate::audio::tests::fixture(&audio, 32000, 64000);
        let mut tags = Tag::new(TagType::Id3v2);
        tags.set_title("Harbor Mix".into());
        tags.save_to_path(&audio, WriteOptions::default())?;
        let sheet = music.path().join("harbor_mix.cue");
        fs::write(
            &sheet,
            "TITLE \"Harbor Mix\"\nFILE \"Harbor - Mix.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n",
        )?;
        let release = direct_release(music.path(), &|| true)?;
        assert_eq!(release.scope.root(), music.path());
        assert!(
            release
                .notices
                .iter()
                .any(|message| message.contains("Matched missing FILE"))
        );
        fs::remove_file(audio)?;
        assert!(direct_release(music.path(), &|| true).is_err());
        Ok(())
    }
    #[test]
    fn direct_and_indexed_release_inventory_match_for_nonlocal_cue_sources() {
        let temp = tempfile::tempdir().unwrap();
        let music = temp.path().join("release");
        let audio = temp.path().join("audio");
        fs::create_dir(&audio).unwrap();
        for n in 1..=2 {
            let folder = music.join(format!("CD{n}"));
            fs::create_dir_all(&folder).unwrap();
            fs::write(audio.join(format!("disc{n}.flac")), format!("fixture {n}")).unwrap();
            fs::write(folder.join("disc.cue"),format!("TITLE \"Volume (CD{n})\"\nFILE \"../../audio/disc{n}.flac\" WAVE\nTRACK 01 AUDIO\n TITLE \"One\"\n INDEX 01 00:00:00\n")).unwrap();
        }
        fs::write(audio.join("front.jpg"), []).unwrap();
        fs::create_dir(music.join("Covers")).unwrap();
        fs::write(music.join("Covers/CD2 Back.jpg"), []).unwrap();
        fs::write(music.join("collection-proof.jpg"), []).unwrap();
        let mut store = Store::memory();
        let root = store.add_root(&music).unwrap();
        index_root(&mut store, root, None, &|| true, &mut |_| {}).unwrap();
        let album = store.albums(Some(root), "").unwrap().remove(0).id;
        let observe =
            |scope| artwork::inventory(&scope, &Conventions::default(), Budget::default(), || true);
        let direct = observe(direct_scope(&music, &|| true).unwrap());
        let disc = music.join("CD2");
        let track = library::browse(&disc).unwrap().tracks.remove(0);
        let (scope, title) = playing_release(&disc, &track, &|| true).unwrap();
        assert_eq!(scope.root(), music);
        assert_eq!(title, "Volume");
        assert_eq!(direct, observe(indexed_scope(&store, album).unwrap()));
        assert!(direct.issues.is_empty());
        assert_eq!(direct.assets.len(), 2);
        assert!(direct.assets.iter().any(|a| a.role == Role::DiscReverse));
        // A second edition in the parent removes its shared authority.
        crate::audio::tests::fixture(&music.join("unrelated.wav"), 32000, 64000);
        fs::write(music.join("unrelated.cue"),
            "TITLE \"Unrelated\"\nFILE \"unrelated.wav\" WAVE\nTRACK 01 AUDIO\n INDEX 01 00:00:00\n").unwrap();
        assert_eq!(
            playing_release(&disc, &track, &|| true).unwrap().0.root(),
            disc
        );
    }
    /// Explicit Windows acceptance against a supplied release. All generated
    /// catalog state belongs to this test and media are only opened for reading.
    #[test]
    #[ignore = "requires DEKZER_ARTWORK_RELEASE to identify a local release"]
    fn read_only_release_inventory_matches_disposable_catalog() {
        let path = std::path::PathBuf::from(
            std::env::var_os("DEKZER_ARTWORK_RELEASE").expect("release folder"),
        );
        let direct = direct_scope(&path, &|| true).unwrap();
        let mut store = Store::memory();
        let root = store.add_root(&path).unwrap();
        let result = index_root(&mut store, root, None, &|| true, &mut |_| {}).unwrap();
        assert!(result.complete);
        let albums = store.albums(Some(root), "").unwrap();
        let indexed = indexed_scope(&store, albums[0].id).unwrap();
        let scan = |scope: &Scope| {
            artwork::inventory(scope, &Conventions::default(), Budget::default(), || true)
        };
        let a = scan(&direct);
        let b = scan(&indexed);
        assert!(a.issues.is_empty());
        assert_eq!(a, b);
        println!(
            "{} members, {} candidates, {} proof images",
            albums.len(),
            a.assets.len(),
            a.assets.iter().filter(|a| a.role == Role::Proof).count()
        );
    }
}
