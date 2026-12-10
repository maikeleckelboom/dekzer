//! Worker-facing inspection and edit entry points. Enumerating an edition reads
//! names. Verifying one occurrence opens that file and returns its exact digest.
use super::inventory::{direct_release, indexed_scope};
use crate::release::artwork::{self, Budget, Conventions, FolderRule, Manifest, Scope};
use anyhow::{Context, Result, bail, ensure};
use library_core::store::{
    DiscId, Store,
    artwork_edits::{Binding, Edit, EditRequest, OwnerKind, hex},
};
use media_core::VerifiedSource;
use serde::Serialize;
use std::{
    ffi::OsString,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

pub(super) fn policy(path: Option<&Path>) -> Result<Conventions> {
    let Some(path) = path else {
        return Ok(Conventions::default());
    };
    let mut file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Conventions::default()),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::new();
    (&mut file).take(131_073).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 131_072,
        "Artwork convention file exceeds 128 KiB"
    );
    let rules: Vec<FolderRule> =
        serde_json::from_slice(&bytes).context("Invalid artwork conventions")?;
    Conventions::from_rules(rules).map_err(anyhow::Error::msg)
}

fn verified(scope: &Scope, manifest: &Manifest, path: &Path) -> Result<VerifiedSource> {
    ensure!(
        manifest.assets.iter().any(|a| a.path == path),
        "Artwork location is outside this inventory"
    );
    open_scoped(scope.root(), path)
}

pub(super) fn open_scoped(root: &Path, path: &Path) -> Result<VerifiedSource> {
    open_scoped_with_limit(root, path, u64::MAX, &|| true)
}

pub(super) fn open_scoped_while(
    root: &Path,
    path: &Path,
    active: &dyn Fn() -> bool,
) -> Result<VerifiedSource> {
    open_scoped_with_limit(root, path, artwork_image::ENCODED_LIMIT, active)
}

pub(super) fn open_scoped_with_limit(
    root: &Path,
    path: &Path,
    limit: u64,
    active: &dyn Fn() -> bool,
) -> Result<VerifiedSource> {
    let full = scoped_path(root, path)?;
    let source = VerifiedSource::open_bounded_while(&full, limit, active)?;
    ensure!(
        full.canonicalize()?.starts_with(root.canonicalize()?),
        "Artwork source left the release"
    );
    source.revalidate_while(active)?;
    Ok(source)
}

/// A release-relative artwork path made absolute, refusing links and
/// junctions on the way, so nothing outside the release is reached.
pub(super) fn scoped_path(root: &Path, path: &Path) -> Result<std::path::PathBuf> {
    ensure!(
        root.is_absolute() && !path.as_os_str().is_empty(),
        "Missing artwork scope"
    );
    fn ordinary(path: &Path) -> Result<()> {
        let meta = path.symlink_metadata()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                "Linked artwork is outside inventory scope"
            );
        }
        ensure!(
            !meta.is_symlink(),
            "Linked artwork is outside inventory scope"
        );
        Ok(())
    }
    let mut full = root.to_path_buf();
    ordinary(&full)?;
    for component in path.components() {
        let Component::Normal(name) = component else {
            bail!("Expected a release-relative artwork path")
        };
        full.push(name);
        ordinary(&full)?;
    }
    Ok(full)
}

#[derive(Serialize)]
pub(crate) struct OwnerEdits {
    binding: Binding,
    edits: Vec<Edit>,
}
#[derive(Serialize)]
pub(crate) struct Report {
    pub folder: PathBuf,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub discovery_notices: Vec<String>,
    pub manifest: Manifest,
    pub owners: Vec<OwnerEdits>,
    pub picture_sources: library_core::store::PictureSources,
    pub verified_sha256: Option<String>,
}
pub(crate) fn inspect(args: impl IntoIterator<Item = OsString>) -> Result<Report> {
    let mut args = args.into_iter();
    let mode = args.next().context("Expected folder or catalog")?;
    let path = PathBuf::from(
        args.next()
            .context("Expected a release folder or library database")?,
    );
    let mut owners = Vec::new();
    let mut discovery_notices = Vec::new();
    let picture_sources;
    let (scope, rule_path) = if mode == "folder" {
        let direct = direct_release(&path, &|| true)?;
        discovery_notices = direct.notices;
        picture_sources = direct.picture_sources;
        (
            direct.scope,
            crate::platform::profile::directory().map(|p| p.join("artwork-conventions.json")),
        )
    } else if mode == "catalog" {
        let member = disc_id(args.next())?;
        let store = Store::open_inventory_reader(&path)?;
        let (scope, sources) = store.snapshot(|store| {
            for kind in [OwnerKind::Release, OwnerKind::Disc] {
                let binding = store.artwork_binding(member, kind)?;
                owners.push(OwnerEdits {
                    edits: store.artwork_edits(&binding)?,
                    binding,
                });
            }
            Ok((
                indexed_scope(store, member)?,
                store.picture_sources(member)?,
            ))
        })?;
        picture_sources = sources;
        (scope, Some(path.with_file_name("artwork-conventions.json")))
    } else {
        bail!("Expected folder or catalog")
    };
    let rules = policy(rule_path.as_deref())?;
    let manifest = artwork::inventory(&scope, &rules, Budget::default(), || true);
    let verified_sha256 = if let Some(location) = args.next() {
        let source = verified(&scope, &manifest, Path::new(&location))?;
        Some(hex(source.revision().as_bytes()))
    } else {
        None
    };
    ensure!(
        args.next().is_none(),
        "Unexpected artwork inventory argument"
    );
    Ok(Report {
        folder: scope.root().into(),
        manifest,
        owners,
        discovery_notices,
        picture_sources,
        verified_sha256,
    })
}

pub(super) fn disc_id(value: Option<OsString>) -> Result<DiscId> {
    value
        .context("Expected a catalog disc ID")?
        .into_string()
        .map_err(|_| anyhow::anyhow!("Invalid disc ID"))?
        .parse()
        .context("Invalid disc ID")
}

pub(crate) fn edit(args: impl IntoIterator<Item = OsString>) -> Result<()> {
    let mut args = args.into_iter();
    let db = PathBuf::from(args.next().context("Expected a library database")?);
    let member = disc_id(args.next())?;
    let json = args
        .next()
        .context("Expected an artwork edit request")?
        .into_string()
        .map_err(|_| anyhow::anyhow!("Invalid artwork edit request"))?;
    ensure!(
        args.next().is_none() && json.len() <= 16_384,
        "Invalid artwork edit request"
    );
    let request: EditRequest = serde_json::from_str(&json)?;
    if request.change.location().is_none() {
        return Store::open_artwork_writer(&db)?
            .apply_artwork_change(member, &request, None)
            .map(|_| ());
    }
    let mut gallery = super::gallery::Gallery::open(&db, member, request.binding.kind, &|| true)?;
    if let Some((path, _)) = request.change.location()
        && let Some(locator) = library_core::store::PictureLocator::parse(path)?
        && gallery
            .picture_sources
            .files
            .iter()
            .any(|f| f.id == Some(locator.file))
    {
        gallery = gallery.with_pictures(locator.file, &|| true)?;
    }
    gallery.commit(&request, &|| true).map(|_| ())
}
#[cfg(test)]
mod tests {
    use super::*;
    use library_core::store::VerifiedImage;
    use library_core::store::{
        artwork_edits::{Change, OwnerKind},
        index_root,
    };
    use std::{fs, io::Write};

    fn image_bytes(v: u8) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(32, 16, image::Rgb([v; 3])))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let mut bytes = bytes.into_inner();
        bytes.resize(512, 0);
        bytes
    }
    #[test]
    fn incomplete_inventory_can_verify_an_observed_occurrence() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("front.png"), image_bytes(70)).unwrap();
        fs::create_dir(root.join("CD1")).unwrap();
        let scope = Scope::from_discs([(1, root.join("CD1")), (2, root.join("CD2"))]).unwrap();
        let manifest =
            artwork::inventory(&scope, &Conventions::default(), Budget::default(), || true);
        assert!(manifest.issues.iter().any(|i| i.path == Path::new("CD2")));
        assert!(manifest.front(&artwork::Owner::Release).is_none());
        assert!(verified(&scope, &manifest, Path::new("front.png")).is_ok());
        assert!(verified(&scope, &manifest, Path::new("Covers/front.png")).is_err());
    }
    #[test]
    fn chosen_proof_round_trips_as_a_verified_release_cover_and_same_stamp_replacement_is_outdated()
    {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Album");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("disc.cue"),"TITLE \"Disc\"\nFILE \"disc.wav\" WAVE\nTRACK 01 AUDIO\n TITLE \"One\"\n INDEX 01 00:00:00\n").unwrap();
        media_core::fixtures::stereo_wav(&folder.join("disc.wav"), 8000, 8000);
        let file = folder.join("album-proof.png");
        fs::write(&file, image_bytes(20)).unwrap();
        let db = temp.path().join(library_core::schema::FILE_NAME);
        let mut store = Store::open(&db).unwrap();
        let root = store.add_root(&folder).unwrap();
        index_root(&mut store, root, None, &|| true, &mut |_| {}).unwrap();
        let disc = store.discs(Some(root), "").unwrap().remove(0).id;
        let binding = store.artwork_binding(disc, OwnerKind::Release).unwrap();
        let scope = indexed_scope(&store, disc).unwrap();
        let manifest =
            artwork::inventory(&scope, &Conventions::default(), Budget::default(), || true);
        let path = Path::new("album-proof.png");
        let source = VerifiedImage::external(verified(&scope, &manifest, path).unwrap());
        let digest = hex(source.digest());
        store
            .apply_artwork_change(
                disc,
                &EditRequest {
                    binding,
                    change: Change::SetCover {
                        path: path.into(),
                        digest: digest.clone(),
                    },
                },
                Some(&source),
            )
            .unwrap();
        drop(source);
        let binding = store.artwork_binding(disc, OwnerKind::Release).unwrap();
        let source = VerifiedImage::external(verified(&scope, &manifest, path).unwrap());
        store
            .apply_artwork_change(
                disc,
                &EditRequest {
                    binding,
                    change: Change::SetRole {
                        path: path.into(),
                        digest: digest.clone(),
                        role: artwork::Role::FrontCover,
                    },
                },
                Some(&source),
            )
            .unwrap();
        drop(source);
        drop(store);
        let store = Store::open_inventory_reader(&db).unwrap();
        let plan = super::super::cover::album_plan(
            &store,
            &db,
            disc,
            super::super::cover::View::Release,
            0,
            &|| true,
        )
        .unwrap();
        let [cover] = plan.explicit.as_slice() else {
            panic!("Expected a release cover")
        };
        assert!(cover.render(128, &|| true, None).is_some());
        let original_time = file.metadata().unwrap().modified().unwrap();
        {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&file)
                .unwrap();
            f.write_all(&image_bytes(170)).unwrap();
            f.set_modified(original_time).unwrap();
        }
        assert!(cover.render(128, &|| true, None).is_none());
        let refreshed = super::super::cover::album_plan(
            &store,
            &db,
            disc,
            super::super::cover::View::Release,
            1,
            &|| true,
        )
        .unwrap();
        assert!(
            refreshed
                .candidates(None)
                .all(|cover| cover.render(128, &|| true, None).is_none())
        );
        let binding = store.artwork_binding(disc, OwnerKind::Release).unwrap();
        let edits = store.artwork_edits(&binding).unwrap();
        assert_eq!(edits[0].digest, digest);
        assert_eq!(edits[0].role, Some(artwork::Role::FrontCover));
        assert!(edits[0].is_cover);
    }
}
