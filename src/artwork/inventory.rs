//! Explicit release inspection for direct and indexed browsing. Automatic UI
//! browsing never starts an inventory or hashes a collection.
use crate::{
    collection::{Discs, Shelf},
    discovery, library,
    release::artwork::{self, Budget, Conventions, Manifest, Scope},
    store::{AlbumId, Store},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    cell::Cell,
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

/// Use the same enriched tracks, program deduplication and release grouping as
/// direct browsing. Reject a partial musical scope before interpreting its artwork.
pub(crate) fn direct_scope(root: &Path, active: &dyn Fn() -> bool) -> Result<Scope> {
    let root = std::path::absolute(root)?;
    let mut tracks = Vec::new();
    let mut issue = None;
    let folders = Cell::new(0);
    let entries = Cell::new(0);
    let exhausted = Cell::new(false);
    let alive = || active() && !exhausted.get();
    discovery::scan_with(
        &root,
        true,
        None,
        &alive,
        &mut |batch| {
            if let Some(notice) = batch.notice {
                issue.get_or_insert(notice);
            }
            if !batch.incomplete.is_empty() || !batch.failed_sheets.is_empty() {
                issue.get_or_insert("Incomplete musical structure".into());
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
            library::browse_while(folder, None, || {
                entries.set(entries.get() + 1);
                if entries.get() > 65_536 {
                    exhausted.set(true);
                }
                alive()
            })
        },
    );
    ensure!(alive(), "Release discovery canceled or over budget");
    if let Some(issue) = issue {
        bail!(issue)
    }
    let discs = Discs::group(tracks.iter().flatten(), &HashMap::new(), &root);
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
    let folders = members.iter().map(|d| {
        let number = d
            .release
            .as_ref()
            .map(|r| r.number)
            .or_else(|| d.tracks.first().and_then(|t| t.disc_number))
            .unwrap_or(1);
        (number, d.id.folder().expect("direct disc").to_owned())
    });
    Scope::from_discs(folders).map_err(anyhow::Error::msg)
}
pub(crate) fn indexed_scope(store: &Store, member: AlbumId) -> Result<Scope> {
    Scope::from_discs(store.artwork_folders(member)?).map_err(anyhow::Error::msg)
}
pub(crate) fn inspect(args: impl IntoIterator<Item = OsString>) -> Result<Manifest> {
    let mut args = args.into_iter();
    let mode = args.next().context("Expected folder or catalog")?;
    let path = PathBuf::from(
        args.next()
            .context("Expected a release folder or library database")?,
    );
    let scope = if mode == "folder" {
        direct_scope(&path, &|| true)?
    } else if mode == "catalog" {
        let member = args
            .next()
            .context("Expected a catalog disc ID")?
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid disc ID"))?
            .parse()?;
        indexed_scope(&Store::open_inventory_reader(&path)?, member)?
    } else {
        bail!("Expected folder or catalog")
    };
    ensure!(
        args.next().is_none(),
        "Unexpected artwork inventory argument"
    );
    Ok(artwork::inventory(
        &scope,
        &Conventions::default(),
        Budget::default(),
        || true,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{release::artwork::Role, store::index_root};
    use std::fs;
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
        assert_eq!(direct, observe(indexed_scope(&store, album).unwrap()));
        assert!(direct.issues.is_empty());
        assert_eq!(direct.assets.len(), 2);
        assert!(direct.assets.iter().any(|a| a.role == Role::DiscReverse));
    }
}
