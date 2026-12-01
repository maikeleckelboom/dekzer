//! Worker-facing inspection and edit entry points. Enumerating an edition reads
//! names. Verifying one occurrence opens that file and returns its exact digest.
use super::inventory::{direct_scope, indexed_scope};
use crate::{
    release::artwork::{self, Budget, Conventions, FolderRule, Manifest, Scope},
    store::{
        AlbumId, Store,
        artwork_edits::{Binding, Edit, EditRequest, OwnerKind, hex},
    },
};
use anyhow::{Context, Result, bail, ensure};
use media_core::VerifiedSource;
use serde::Serialize;
use std::{
    ffi::OsString,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

fn policy(path: Option<&Path>) -> Result<Conventions> {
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
        manifest.issues.is_empty(),
        "Artwork inventory is incomplete"
    );
    ensure!(
        manifest.assets.iter().any(|a| a.path == path),
        "Artwork location is outside this inventory"
    );
    let mut full = scope.root().to_path_buf();
    for component in path.components() {
        let Component::Normal(name) = component else {
            bail!("Expected a release-relative artwork path")
        };
        full.push(name);
        let meta = full.symlink_metadata()?;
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
    }
    let source = VerifiedSource::open(&full)?;
    ensure!(
        full.canonicalize()?
            .starts_with(scope.root().canonicalize()?),
        "Artwork source left the release"
    );
    source.revalidate()?;
    Ok(source)
}

#[derive(Serialize)]
pub(crate) struct OwnerEdits {
    binding: Binding,
    edits: Vec<Edit>,
}
#[derive(Serialize)]
pub(crate) struct Report {
    pub folder: PathBuf,
    pub manifest: Manifest,
    pub owners: Vec<OwnerEdits>,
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
    let (scope, rule_path) = if mode == "folder" {
        (
            direct_scope(&path, &|| true)?,
            crate::profile::location().map(|p| p.with_file_name("artwork-conventions.json")),
        )
    } else if mode == "catalog" {
        let member = disc_id(args.next())?;
        let store = Store::open_inventory_reader(&path)?;
        let snapshot = store.artwork_snapshot()?;
        let scope = indexed_scope(&store, member)?;
        for kind in [OwnerKind::Release, OwnerKind::Disc] {
            let binding = store.artwork_binding(member, kind)?;
            owners.push(OwnerEdits {
                edits: store.artwork_edits(&binding)?,
                binding,
            });
        }
        snapshot.commit()?;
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
        verified_sha256,
    })
}

fn disc_id(value: Option<OsString>) -> Result<AlbumId> {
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
    let mut store = Store::open_artwork_writer(&db)?;
    let source = if let Some((path, _)) = request.change.location() {
        let scope = indexed_scope(&store, member)?;
        let rules = policy(Some(&db.with_file_name("artwork-conventions.json")))?;
        let manifest = artwork::inventory(&scope, &rules, Budget::default(), || true);
        Some(verified(&scope, &manifest, path)?)
    } else {
        None
    };
    store.apply_artwork_change(member, &request, source.as_ref())
}
