//! Worker-facing edition inventory. A view owns one name scan and one owner's
//! edit projection. Only requested FLAC files and occurrences with saved edits
//! need byte verification. No reader or decoded image is retained by the view.
use super::{
    inspection::{disc_id, policy},
    inventory::indexed_scope,
    picture::{self, Descriptor},
};
use crate::release::artwork::{self, Budget, Issue, Owner, Role, Scope};
use anyhow::{Context, Result, bail, ensure};
use library_core::store::{
    AlbumId, PictureSources, Store,
    artwork_edits::{ArtworkDelta, Binding, Change, Edit, EditRequest, OwnerKind, PinState, hex},
};
use library_core::store::{PictureLocator, VerifiedImage};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    path::{Path, PathBuf},
};
#[cfg(test)]
mod tests;

/// The stable occurrence key is the catalog and owner from the binding plus
/// the relative path or the catalog FLAC locator. A digest identifies bytes.
#[derive(Clone, Serialize)]
pub(crate) struct Asset {
    pub path: PathBuf,
    pub inferred_owner: Owner,
    pub inferred_role: Role,
    pub mime: String,
    pub delivery: DeliveryKind,
    pub encoded_length: Option<u64>,
    pub picture: Option<Descriptor>,
    pub edit: Option<Edit>,
}

impl Asset {
    pub fn role(&self) -> &Role {
        self.edit
            .as_ref()
            .and_then(|e| e.role.as_ref())
            .unwrap_or(&self.inferred_role)
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DeliveryKind {
    Image,
    Attachment,
    LinkedPicture,
}

impl DeliveryKind {
    fn for_mime(mime: &str) -> Self {
        if mime.eq_ignore_ascii_case("image/jpeg") || mime.eq_ignore_ascii_case("image/png") {
            Self::Image
        } else if mime == "-->" {
            Self::LinkedPicture
        } else {
            Self::Attachment
        }
    }
}

fn external_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "pdf" => "application/pdf",
        "tiff" | "tif" => "image/tiff",
        _ => "application/octet-stream",
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct DetachedEdit {
    pub edit: Edit,
    pub state: PinState,
    pub reason: String,
}

#[derive(Clone, Serialize)]
pub(crate) struct DiscOwner {
    pub number: u32,
    pub member: AlbumId,
    pub owner: Option<i64>,
}

/// One release's artwork. A catalog member supplies an owner whose saved
/// covers, roles and booklet order apply. A release read directly from its
/// folders has no owner: it shows the same inventory and accepts no edits,
/// so browsing a folder never imports it.
#[derive(Clone, Serialize)]
pub(crate) struct Gallery {
    #[serde(skip)]
    database: Option<PathBuf>,
    #[serde(skip)]
    inventory: std::sync::Arc<[artwork::Candidate]>,
    #[serde(skip)]
    disc: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member: Option<AlbumId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<Binding>,
    pub folder: PathBuf,
    pub discs: Vec<DiscOwner>,
    pub assets: Vec<Asset>,
    pub issues: Vec<Issue>,
    pub picture_sources: PictureSources,
    // A caller can distinguish a source with no pictures from an unopened one.
    pub enumerated_files: Vec<i64>,
    pub detached_edits: Vec<DetachedEdit>,
    /// Ordered indexes into this snapshot's assets, including both endsheets.
    pub booklet: Vec<usize>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Observation {
    Current,
    EditsChanged,
    MembershipChanged,
    Unavailable,
}

#[derive(Debug)]
pub(crate) struct ArtworkHistory {
    database: PathBuf,
    member: AlbumId,
    binding: Binding,
    pub delta: ArtworkDelta,
}
impl ArtworkHistory {
    fn new(database: &Path, member: AlbumId, binding: &Binding, delta: ArtworkDelta) -> Self {
        Self {
            database: database.into(),
            member,
            binding: binding.clone(),
            delta,
        }
    }
    pub fn apply(&self, dir: library_core::store::Direction) -> Result<()> {
        let mut gallery = Gallery::open(&self.database, self.member, self.binding.kind, &|| true)?;
        let binding = gallery
            .binding
            .clone()
            .context("The artwork owner is unavailable.")?;
        ensure!(
            binding.catalog == self.binding.catalog && binding.owner == self.binding.owner,
            "The release's artwork owner has changed."
        );
        let (_, target) = dir.values(&self.delta.before, &self.delta.after);
        let mut images = Vec::with_capacity(target.len());
        for row in target {
            if let Some(locator) = PictureLocator::parse(&row.path)?
                && !gallery.enumerated_files.contains(&locator.file)
            {
                gallery = gallery.with_pictures(locator.file, &|| true)?;
            }
            let image = gallery.open_asset(&row.path, u64::MAX, &|| true)?;
            ensure!(hex(image.digest()) == row.digest, "Artwork content changed");
            images.push(image);
        }
        Store::open_artwork_writer(&self.database)?.restore_artwork(
            self.member,
            &binding,
            &self.delta,
            dir,
            &images,
        )
    }
}

impl Gallery {
    pub fn open(
        database: &Path,
        member: AlbumId,
        kind: OwnerKind,
        active: &dyn Fn() -> bool,
    ) -> Result<Self> {
        let store = Store::open_inventory_reader(database)?;
        let (binding, scope, disc, discs, edits, picture_sources) = store.snapshot(|store| {
            let binding = store.artwork_binding(member, kind)?;
            let discs = store
                .release_discs(member)?
                .into_iter()
                .map(|member| {
                    Ok(DiscOwner {
                        member,
                        number: store.artwork_disc_number(member)?,
                        owner: store.artwork_owner_id(member, OwnerKind::Disc)?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok((
                binding.clone(),
                indexed_scope(store, member)?,
                store.artwork_disc_number(member)?,
                discs,
                store.artwork_edits(&binding)?,
                store.owner_picture_sources(member, kind)?,
            ))
        })?;
        let rules = policy(Some(&database.with_file_name("artwork-conventions.json")))?;
        let manifest = artwork::inventory(&scope, &rules, Budget::default(), active);
        ensure!(active(), "Gallery request canceled");
        let mut gallery = Self {
            database: Some(database.into()),
            member: Some(member),
            binding: Some(binding),
            inventory: manifest.assets.into(),
            disc,
            folder: scope.root().into(),
            discs,
            assets: vec![],
            issues: manifest.issues,
            picture_sources,
            enumerated_files: vec![],
            detached_edits: vec![],
            booklet: vec![],
        };
        gallery.project(edits, active)?;
        Ok(gallery)
    }

    /// The artwork of a release read directly from its folders. Names come
    /// from the same bounded observer and the profile's conventions. Without
    /// a catalog owner there are no saved edits and nothing can be saved.
    pub fn open_folder(scope: &Scope, active: &dyn Fn() -> bool) -> Result<Self> {
        let rules =
            crate::platform::profile::directory().map(|p| p.join("artwork-conventions.json"));
        let rules = policy(rules.as_deref())?;
        let manifest = artwork::inventory(scope, &rules, Budget::default(), active);
        ensure!(active(), "Gallery request canceled");
        let mut gallery = Self {
            database: None,
            member: None,
            binding: None,
            inventory: manifest.assets.into(),
            disc: scope.first_disc(),
            folder: scope.root().into(),
            discs: vec![],
            assets: vec![],
            issues: manifest.issues,
            picture_sources: PictureSources::default(),
            enumerated_files: vec![],
            detached_edits: vec![],
            booklet: vec![],
        };
        gallery.project(vec![], active)?;
        Ok(gallery)
    }

    /// Whether this gallery has a catalog owner whose artwork can be edited.
    pub fn editable(&self) -> bool {
        self.binding.is_some()
    }

    fn kind(&self) -> OwnerKind {
        self.binding.as_ref().map_or(OwnerKind::Release, |b| b.kind)
    }

    fn catalog(&self) -> Result<(&Path, AlbumId, &Binding)> {
        match (&self.database, self.member, &self.binding) {
            (Some(database), Some(member), Some(binding)) => Ok((database, member, binding)),
            _ => bail!("Add this folder to the Library to edit its artwork"),
        }
    }

    /// A cheap catalog checkpoint, suitable for rejecting a late publication.
    /// Filesystem changes within the same scan require explicit inventory refresh.
    pub fn check_current(&self) -> Result<()> {
        ensure!(
            self.observe()? == Observation::Current,
            "Gallery binding changed"
        );
        Ok(())
    }

    pub fn observe(&self) -> Result<Observation> {
        if !self.editable() {
            // Files read directly are verified when they are opened.
            return Ok(Observation::Current);
        }
        let (database, member, current) = self.catalog()?;
        let db = Store::open_inventory_reader(database)?;
        let Some(binding) = db.observed_artwork_binding(member, current.kind)? else {
            return Ok(Observation::Unavailable);
        };
        Ok(if binding == *current {
            Observation::Current
        } else if binding.catalog == current.catalog
            && binding.owner == current.owner
            && binding.generation == current.generation
        {
            Observation::EditsChanged
        } else {
            Observation::MembershipChanged
        })
    }

    /// Refresh durable edits without reading directories again. Consume the old
    /// snapshot so failed or canceled projection cannot partially update a view.
    pub fn refresh_edits(mut self, active: &dyn Fn() -> bool) -> Result<Self> {
        if !self.editable() {
            return Ok(self);
        }
        let (database, member, current) = self.catalog()?;
        let db = Store::open_inventory_reader(database)?;
        let (binding, edits) = db.snapshot(|db| {
            let binding = db.artwork_binding(member, current.kind)?;
            ensure!(
                binding.catalog == current.catalog
                    && binding.owner == current.owner
                    && binding.generation == current.generation,
                "Gallery membership changed. Reload the inventory."
            );
            let edits = db.artwork_edits(&binding)?;
            Ok((binding, edits))
        })?;
        self.binding = Some(binding);
        self.project(edits, active)?;
        Ok(self)
    }

    /// Expand one current source on demand. A release or disc with hundreds
    /// of tracks never opens those containers as a side effect of gallery load.
    pub fn with_pictures(mut self, file: i64, active: &dyn Fn() -> bool) -> Result<Self> {
        self.check_current()?;
        if self.enumerated_files.contains(&file) {
            return Ok(self);
        }
        let source = self.picture_file(file)?;
        let (database, member, binding) = self.catalog()?;
        let db = Store::open_inventory_reader(database)?;
        let pictures = picture::enumerate(source, Some(file), None, active, |src| {
            db.check_picture_source(member, binding.kind, file, src)
        })?;
        ensure!(
            self.assets.iter().filter(|a| a.picture.is_some()).count() + pictures.len() <= 1024,
            "Gallery embedded picture limit reached"
        );
        let owner = db.picture_association(binding.owner, file)?;
        let external_count = self.assets.partition_point(|a| a.picture.is_none());
        for descriptor in pictures {
            self.assets.push(Asset {
                path: descriptor
                    .location
                    .as_ref()
                    .context("Missing catalog picture location")?
                    .into(),
                inferred_role: descriptor.inferred_role.clone(),
                inferred_owner: owner.clone(),
                mime: descriptor.mime.clone(),
                delivery: DeliveryKind::for_mime(&descriptor.mime),
                encoded_length: Some(descriptor.encoded_length.into()),
                picture: Some(descriptor),
                edit: None,
            });
        }
        self.assets[external_count..].sort_by_key(|a| {
            let picture = a.picture.as_ref().expect("embedded occurrence");
            (picture.file, picture.ordinal)
        });
        self.enumerated_files.push(file);
        self.refresh_edits(active)
    }

    pub fn picture_files(&self) -> impl Iterator<Item = &library_core::store::PictureSource> {
        self.picture_sources.files.iter().filter(|source| {
            source
                .path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("flac"))
        })
    }

    pub fn picture_thumbnail(&self, asset: &Asset) -> Option<super::ThumbnailSource> {
        let picture = asset.picture.as_ref()?;
        let (database, member, binding) = self.catalog().ok()?;
        Some(super::ThumbnailSource::GalleryPicture {
            database: database.into(),
            member,
            binding: binding.clone(),
            source: self.picture_file(picture.file?).ok()?.into(),
            location: asset.path.clone(),
        })
    }

    fn picture_file(&self, id: i64) -> Result<&Path> {
        self.picture_sources
            .files
            .iter()
            .find(|f| f.id == Some(id))
            .map(|f| f.path.as_path())
            .context("Embedded picture file is unavailable to this owner")
    }

    /// Open exactly one observed occurrence. A saved correction pins its bytes.
    pub fn verified_asset(&self, path: &Path, active: &dyn Fn() -> bool) -> Result<VerifiedImage> {
        self.open_asset(path, artwork_image::ENCODED_LIMIT, active)
    }

    pub fn edit_digest(&self, path: &Path, active: &dyn Fn() -> bool) -> Result<String> {
        Ok(hex(self.open_asset(path, u64::MAX, active)?.digest()))
    }

    fn open_asset(
        &self,
        path: &Path,
        limit: u64,
        active: &dyn Fn() -> bool,
    ) -> Result<VerifiedImage> {
        self.check_current()?;
        let asset = self
            .assets
            .iter()
            .find(|a| a.path == path)
            .context("Occurrence is outside this gallery")?;
        let image = if let Some(locator) = PictureLocator::parse(path)? {
            let (database, member, binding) = self.catalog()?;
            let image = VerifiedImage::observed_picture(
                self.picture_file(locator.file)?,
                &locator,
                active,
            )?;
            Store::open_inventory_reader(database)?.check_picture_source(
                member,
                binding.kind,
                locator.file,
                image.source(),
            )?;
            image
        } else {
            VerifiedImage::external(super::inspection::open_scoped_with_limit(
                &self.folder,
                path,
                limit,
                active,
            )?)
        };
        ensure!(
            asset
                .edit
                .as_ref()
                .is_none_or(|e| e.digest == hex(image.digest())),
            "Edited artwork content changed"
        );
        ensure!(active(), "Gallery request canceled");
        self.check_current()?;
        Ok(image)
    }

    /// A UI commits against the binding it displayed. All filesystem work
    /// precedes the short SQLite transaction and runs on the caller's worker.
    pub fn commit(
        &self,
        request: &EditRequest,
        active: &dyn Fn() -> bool,
    ) -> Result<Option<ArtworkHistory>> {
        let (database, member, binding) = self.catalog()?;
        ensure!(
            request.binding == *binding,
            "Artwork owner changed. Refresh its inventory before editing."
        );
        self.check_current()?;
        let mut change = request.change.clone();
        if let Some((path, digest)) = change.edit_location()
            && let Some(edit) = self
                .assets
                .iter()
                .find(|a| &a.path == path)
                .and_then(|a| a.edit.as_ref())
            && edit.digest == digest
        {
            path.clone_from(&edit.path);
        }
        let request = EditRequest {
            binding: request.binding.clone(),
            change,
        };
        let mut store = Store::open_artwork_writer(database)?;
        let image = if let Some((path, digest)) = request.change.location() {
            let image = if let Some(locator) = PictureLocator::parse(path)? {
                let file = store
                    .picture_source(member, binding.kind, locator.file)?
                    .context("Embedded picture source is outside the selected owner")?;
                let image = VerifiedImage::embedded_while(&file, &locator, digest, active)?;
                store.check_picture_source(member, binding.kind, locator.file, image.source())?;
                image
            } else {
                ensure!(
                    self.inventory.iter().any(|a| a.path == path),
                    "Artwork location is outside this inventory"
                );
                let limit = if matches!(request.change, Change::SetCover { .. }) {
                    artwork_image::ENCODED_LIMIT
                } else {
                    u64::MAX
                };
                VerifiedImage::external(super::inspection::open_scoped_with_limit(
                    &self.folder,
                    path,
                    limit,
                    active,
                )?)
            };
            ensure!(
                digest == hex(image.digest()),
                "Selected artwork content changed"
            );
            if matches!(request.change, Change::SetCover { .. }) {
                let _permit = super::DECODERS.acquire_blocking();
                picture::thumbnail(&image, 128, active, None)
                    .context("This image cannot be rendered as a primary cover")?;
            }
            Some(image)
        } else {
            None
        };
        ensure!(active(), "Gallery request canceled");
        Ok(store
            .apply_artwork_change(member, &request, image.as_ref())?
            .map(|delta| ArtworkHistory::new(database, member, binding, delta)))
    }

    /// The printed sequence ignores ranks while retaining role corrections.
    pub fn printed_booklet(&self) -> Vec<usize> {
        let mut pages = self.booklet.clone();
        pages.sort_by_key(|&i| (printed_page(&self.assets[i]), i));
        pages
    }

    pub fn arrange_booklet(
        &self,
        order: &[usize],
        printed: bool,
        active: &dyn Fn() -> bool,
    ) -> Result<Option<ArtworkHistory>> {
        let (database, member, binding) = self.catalog()?;
        let mut expected = self.booklet.clone();
        expected.sort_unstable();
        let mut actual = order.to_vec();
        actual.sort_unstable();
        ensure!(actual == expected, "The booklet pages changed");
        self.check_current()?;
        let mut pages = Vec::new();
        if !printed {
            for &i in order {
                let asset = &self.assets[i];
                let image = self.open_asset(&asset.path, u64::MAX, active)?;
                let key = asset.edit.as_ref().map_or(&asset.path, |edit| &edit.path);
                pages.push((key.clone(), image));
            }
        }
        ensure!(active(), "Arrangement canceled");
        Ok(Store::open_artwork_writer(database)?
            .replace_booklet_order(member, binding, &pages)?
            .map(|delta| ArtworkHistory::new(database, member, binding, delta)))
    }

    fn project(&mut self, edits: Vec<Edit>, active: &dyn Fn() -> bool) -> Result<()> {
        let embedded = self
            .assets
            .split_off(self.assets.partition_point(|a| a.picture.is_none()));
        self.assets.clear();
        let saved: HashSet<_> = edits.iter().map(|e| e.path.as_path()).collect();
        let kind = self.kind();
        self.assets.extend(
            self.inventory
                .iter()
                .filter(|a| {
                    kind == OwnerKind::Release
                        || !matches!(a.owner,Owner::Disc(n) if n!=self.disc)
                        || saved.contains(a.path.as_path())
                })
                .map(|a| {
                    let mime = external_mime(&a.path);
                    Asset {
                        mime: mime.into(),
                        delivery: DeliveryKind::for_mime(mime),
                        encoded_length: a.encoded_length,
                        path: a.path.clone(),
                        inferred_owner: a.owner.clone(),
                        inferred_role: a.role.clone(),
                        picture: None,
                        edit: None,
                    }
                }),
        );
        self.assets.extend(embedded.into_iter().map(|mut a| {
            a.edit = None;
            a
        }));
        self.detached_edits.clear();
        let rows: HashMap<_, _> = self
            .assets
            .iter()
            .enumerate()
            .map(|(i, a)| (a.path.clone(), i))
            .collect();
        let mut ambiguous = HashSet::new();
        let catalog = if edits.is_empty() {
            None
        } else {
            let (database, member, binding) = self.catalog()?;
            Some((
                Store::open_inventory_reader(database)?,
                member,
                binding.kind,
            ))
        };
        for edit in edits {
            let Some((db, member, kind)) = &catalog else {
                unreachable!("saved edits require a catalog owner")
            };
            ensure!(active(), "Gallery request canceled");
            let resolved = (|| -> Result<usize> {
                let path = if let Some(locator) = PictureLocator::parse(&edit.path)? {
                    let source = self.picture_file(locator.file)?;
                    ensure!(
                        self.enumerated_files.contains(&locator.file),
                        PinState::PendingPictures
                    );
                    let image =
                        VerifiedImage::embedded_while(source, &locator, &edit.digest, active)?;
                    db.check_picture_source(*member, *kind, locator.file, image.source())?;
                    image
                        .current_picture_location(locator.file)
                        .context("Missing picture location")?
                } else {
                    ensure!(
                        rows.contains_key(&edit.path),
                        if self.issues.is_empty() {
                            PinState::Missing
                        } else {
                            PinState::IncompleteInventory
                        }
                    );
                    let src = super::inspection::open_scoped_with_limit(
                        &self.folder,
                        &edit.path,
                        u64::MAX,
                        active,
                    )?;
                    ensure!(
                        hex(src.revision().as_bytes()) == edit.digest,
                        PinState::Changed
                    );
                    edit.path.clone()
                };
                rows.get(&path).copied().context(PinState::Missing)
            })();
            match resolved {
                Ok(i) => {
                    if let Some(previous) = self.assets[i].edit.take() {
                        ambiguous.insert(i);
                        self.detached_edits.push(DetachedEdit {
                            edit: previous,
                            state: PinState::Ambiguous,
                            reason: "Several saved edits resolve to one occurrence".into(),
                        });
                    }
                    if ambiguous.contains(&i) {
                        self.detached_edits.push(DetachedEdit {
                            edit,
                            state: PinState::Ambiguous,
                            reason: "Several saved edits resolve to one occurrence".into(),
                        });
                    } else {
                        self.assets[i].edit = Some(edit);
                    }
                }
                Err(e) => self.detached_edits.push(DetachedEdit {
                    edit,
                    state: e.downcast_ref().copied().unwrap_or(PinState::Unavailable),
                    reason: format!("{e:#}"),
                }),
            }
        }
        let mut pages: Vec<_> = self
            .assets
            .iter()
            .enumerate()
            .filter_map(|(i, a)| booklet_key(a).map(|key| (key, i)))
            .collect();
        pages.sort_unstable();
        self.booklet = pages.into_iter().map(|(_, i)| i).collect();
        ensure!(active(), "Gallery request canceled");
        self.check_current()
    }
}

// Explicit positions form an ordered prefix. Inferred entries follow in printed
// order, retaining the natural order of inventory occurrences for equal spans.
fn booklet_key(asset: &Asset) -> Option<(bool, u32, u32, u32, u32)> {
    let (kind, first, last) = printed_page(asset)?;
    let order = asset.edit.as_ref().and_then(|e| e.booklet_order);
    Some((order.is_none(), order.unwrap_or(0), kind, first, last))
}

fn printed_page(asset: &Asset) -> Option<(u32, u32, u32)> {
    Some(match asset.role() {
        Role::BookletFront => (0, 0, 0),
        Role::BookletPage { first, last } => (1, *first, *last),
        Role::BookletBack => (2, 0, 0),
        _ => return None,
    })
}

#[derive(Serialize)]
pub(crate) struct Report {
    #[serde(flatten)]
    gallery: Gallery,
    #[serde(skip_serializing_if = "Option::is_none")]
    verified_sha256: Option<String>,
}

pub(crate) fn inspect(args: impl IntoIterator<Item = OsString>) -> Result<Report> {
    let mut args = args.into_iter();
    let db = PathBuf::from(args.next().context("Expected a library database")?);
    let member = disc_id(args.next())?;
    let kind = match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("release") => OwnerKind::Release,
        Some("disc") => OwnerKind::Disc,
        _ => bail!("Expected a release or disc owner"),
    };
    let mut gallery = Gallery::open(&db, member, kind, &|| true)?;
    let mut args = args.peekable();
    if args.peek().is_some_and(|s| s != "--verify") {
        gallery = gallery.with_pictures(disc_id(args.next())?, &|| true)?;
    }
    let verified_sha256 = if let Some(option) = args.next() {
        ensure!(option == "--verify", "Expected --verify LOCATION");
        Some(gallery.edit_digest(
            &PathBuf::from(args.next().context("Expected an occurrence location")?),
            &|| true,
        )?)
    } else {
        None
    };
    ensure!(args.next().is_none(), "Unexpected gallery argument");
    Ok(Report {
        gallery,
        verified_sha256,
    })
}
