//! Representative cover policy. Owner lookup and name discovery run once per
//! visible group and listing. Embedded pictures use the same plan, with their
//! own bounded thumbnail request only if the owner choices do not resolve.
use super::{DECODERS, ThumbnailSource, inspection, inventory, picture};
use crate::catalog::discs::FolderCover;
use crate::release::artwork::{self, Budget, Owner, Role, Scope};
use anyhow::Result;
use gpui_kit::Asset;
use library_core::library::Track;
use library_core::store::{
    DiscId, Store, TrackLookup,
    artwork_edits::{Binding, Edit, OwnerKind, hex},
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Eq, Hash, PartialEq)]
pub(crate) enum Subject {
    CatalogAlbum(DiscId),
    Folder {
        track: TrackLookup,
        cover: Option<FolderCover>,
    },
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(crate) enum View {
    Track,
    Disc,
    Release,
}

#[derive(Clone, Eq, Hash, PartialEq)]
pub(crate) struct CoverQuery {
    pub subject: Subject,
    pub view: View,
    pub revision: u64,
}

#[derive(Default)]
pub(crate) struct Plan {
    pub explicit: Vec<ThumbnailSource>,
    pub automatic: Vec<ThumbnailSource>,
    pub alternate: Option<ThumbnailSource>,
    pub representative: Option<PathBuf>,
    pub picture_roles: Vec<PictureRole>,
    /// A disc's own label picture, the printed face of the disc. Only a disc
    /// view looks for one.
    pub label: Option<ThumbnailSource>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct CoverPin {
    database: PathBuf,
    member: DiscId,
    binding: Binding,
    pub root: PathBuf,
    pub location: PathBuf,
    pub digest: String,
    pub picture_source: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct PictureRole {
    pub pin: CoverPin,
    pub front: bool,
}

impl CoverPin {
    pub fn owner_kind(&self) -> OwnerKind {
        self.binding.kind
    }

    pub fn open(&self, active: &dyn Fn() -> bool) -> Result<library_core::store::VerifiedImage> {
        let store = Store::open_inventory_reader(&self.database)?;
        anyhow::ensure!(self.current(&store)?, "Cover owner changed");
        let source =
            if let Some(locator) = library_core::store::PictureLocator::parse(&self.location)? {
                let path = self
                    .picture_source
                    .as_ref()
                    .ok_or(library_core::store::artwork_edits::PinState::Unavailable)?;
                let image = library_core::store::VerifiedImage::embedded_while(
                    path,
                    &locator,
                    &self.digest,
                    active,
                )?;
                store.check_picture_source(
                    self.member,
                    self.binding.kind,
                    locator.file,
                    image.source(),
                )?;
                image
            } else {
                library_core::store::VerifiedImage::external(inspection::open_scoped_while(
                    &self.root,
                    &self.location,
                    active,
                )?)
            };
        anyhow::ensure!(
            hex(source.digest()) == self.digest && active(),
            "Cover content changed"
        );
        Ok(source)
    }

    pub fn thumbnail(
        &self,
        edge: u32,
        active: &dyn Fn() -> bool,
        cache: Option<&mut library_core::cache::Cache>,
    ) -> Option<image::DynamicImage> {
        let image = picture::thumbnail(&self.open(active).ok()?, edge, active, cache)?;
        let store = Store::open_inventory_reader(&self.database).ok()?;
        (active() && self.current(&store).ok()?).then_some(image)
    }

    fn current(&self, store: &Store) -> Result<bool> {
        Ok(store
            .observed_artwork_binding(self.member, self.binding.kind)?
            .as_ref()
            == Some(&self.binding))
    }
}

impl Asset for CoverQuery {
    type Source = Self;
    type Output = Option<Arc<Plan>>;

    fn load(
        key: Self,
        _: &mut gpui_kit::App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        key.load_plan()
    }
}

impl CoverQuery {
    async fn load_plan(self) -> Option<Arc<Plan>> {
        let _permit = DECODERS.acquire().await;
        let database = crate::platform::profile::library_database();
        let store = database
            .as_deref()
            .and_then(|path| Store::open_inventory_reader(path).ok());
        self.resolve(database.as_deref(), store.as_ref(), &|| true, Plan::default)
            .map(Arc::new)
    }

    fn resolve(
        &self,
        database: Option<&Path>,
        store: Option<&Store>,
        active: &dyn Fn() -> bool,
        detached: impl FnOnce() -> Plan,
    ) -> Option<Plan> {
        let indexed = store.zip(database);
        let indexed_disc = |store, database, member| {
            album_plan(store, database, member, self.view, self.revision, active)
                .unwrap_or_default()
        };
        match &self.subject {
            Subject::CatalogAlbum(member) => {
                indexed.map(|(store, database)| indexed_disc(store, database, *member))
            }
            Subject::Folder { track, cover } => {
                if let Some((store, database)) = indexed
                    && let Some(disc) = store.registered_disc_for(track).ok()?
                {
                    return Some(indexed_disc(store, database, disc.disc));
                }
                Some(cover.as_ref().map_or_else(detached, |cover| {
                    folder_plan(cover, database, self.view, active)
                }))
            }
        }
    }
}

impl Plan {
    fn for_view(view: View, release: OwnerCover, disc: OwnerCover) -> Self {
        if view == View::Release {
            Self {
                explicit: release.selection.into_iter().collect(),
                automatic: [release.front, disc.selection, disc.front]
                    .into_iter()
                    .flatten()
                    .collect(),
                ..Self::default()
            }
        } else {
            Self {
                explicit: [disc.selection, release.selection]
                    .into_iter()
                    .flatten()
                    .collect(),
                automatic: [disc.front, release.front].into_iter().flatten().collect(),
                ..Self::default()
            }
        }
    }

    /// Explicit disc and release choices lead for a track or disc. A
    /// release view tries its own front before the canonical first disc.
    pub fn candidates<'a>(
        &'a self,
        embedded: Option<ThumbnailSource>,
    ) -> impl Iterator<Item = ThumbnailSource> + 'a {
        self.explicit
            .iter()
            .cloned()
            .chain(embedded)
            .chain(self.automatic.iter().cloned())
    }

    pub fn embedded(&self, path: &Path, revision: u64) -> ThumbnailSource {
        let roles = self
            .picture_roles
            .iter()
            .filter(|role| {
                role.pin.picture_source.as_deref().is_some_and(|source| {
                    source == path || library_core::store::same_path(source, path)
                })
            })
            .cloned()
            .collect();
        ThumbnailSource::embedded(path.to_owned(), revision, roles)
    }
}

#[derive(Default)]
struct OwnerCover {
    selection: Option<ThumbnailSource>,
    front: Option<ThumbnailSource>,
}

#[derive(Default)]
struct OwnerEdits {
    binding: Option<Binding>,
    edits: Vec<Edit>,
}

impl OwnerEdits {
    fn load(store: &Store, member: DiscId, kind: OwnerKind) -> Result<Self> {
        let binding = store.observed_artwork_binding(member, kind)?;
        let mut edits = binding
            .as_ref()
            .map(|b| store.artwork_edits(b))
            .transpose()?
            .unwrap_or_default();
        edits.retain(|edit| edit.is_cover || edit.role.is_some());
        Ok(Self { binding, edits })
    }
}

struct IndexedCovers<'a> {
    store: &'a Store,
    database: &'a Path,
    member: DiscId,
    scope: &'a Scope,
    revision: u64,
}

impl IndexedCovers<'_> {
    fn pin(&self, binding: &Binding, edit: &Edit) -> Option<CoverPin> {
        let picture_source = match library_core::store::PictureLocator::parse(&edit.path).ok()? {
            Some(picture) => Some(
                self.store
                    .picture_source(self.member, binding.kind, picture.file)
                    .ok()??,
            ),
            None => None,
        };
        Some(CoverPin {
            database: self.database.to_owned(),
            member: self.member,
            binding: binding.clone(),
            root: self.scope.root().into(),
            location: edit.path.clone(),
            digest: edit.digest.clone(),
            picture_source,
        })
    }

    fn selected(&self, edits: &OwnerEdits, names: &artwork::Manifest) -> Option<ThumbnailSource> {
        let edit = edits.edits.iter().find(|edit| edit.is_cover)?;
        let pin = self.pin(edits.binding.as_ref()?, edit)?;
        if pin.picture_source.is_none() && !names.assets.iter().any(|a| a.path == pin.location) {
            return None;
        }
        Some(ThumbnailSource::pinned(pin, self.revision))
    }

    fn front(
        &self,
        names: &artwork::Manifest,
        owner: &Owner,
        edits: &OwnerEdits,
        active: &dyn Fn() -> bool,
    ) -> Option<ThumbnailSource> {
        self.resolve(names, owner, edits, &Role::FrontCover, active)
    }

    /// The owner's one picture in the `wanted` role after its verified role
    /// corrections: a correction can give an image the role or take it
    /// away, and a corrected image is shown from its verified pin. A
    /// picture chosen as a cover is never resolved automatically.
    fn resolve(
        &self,
        names: &artwork::Manifest,
        owner: &Owner,
        edits: &OwnerEdits,
        wanted: &Role,
        active: &dyn Fn() -> bool,
    ) -> Option<ThumbnailSource> {
        let mut corrected = std::collections::HashMap::new();
        if names.issues.is_empty()
            && let Some(binding) = edits.binding.as_ref()
        {
            let relevant = edits.edits.iter().filter_map(|edit| {
                let role = edit.role.as_ref()?;
                let found = names
                    .assets
                    .iter()
                    .find(|a| a.owner == *owner && a.path == edit.path)?;
                (found.role == *wanted || role == wanted).then_some((edit, role))
            });
            for (index, (edit, role)) in relevant.enumerate() {
                if index == 32 {
                    // Bound render-time verification even for heavily edited galleries.
                    return None;
                }
                if let Some(pin) = self.pin(binding, edit)
                    && pin.open(active).is_ok()
                {
                    corrected.insert(edit.path.as_path(), (role, pin));
                }
            }
        }
        let found = names.role_with(owner, wanted, |a| {
            if edits
                .edits
                .iter()
                .any(|edit| edit.is_cover && edit.path == a.path)
            {
                return None;
            }
            Some(
                corrected
                    .get(a.path.as_path())
                    .map_or(&a.role, |entry| entry.0),
            )
        })?;
        if let Some((_, pin)) = corrected.remove(found.path.as_path()) {
            return Some(ThumbnailSource::pinned(pin, self.revision));
        }
        ThumbnailSource::scoped(self.scope.root(), &found.path)
    }

    fn picture_roles(&self, edits: &OwnerEdits) -> Vec<PictureRole> {
        let Some(binding) = edits.binding.as_ref() else {
            return Vec::new();
        };
        edits
            .edits
            .iter()
            .filter_map(|edit| {
                let role = edit.role.as_ref()?;
                library_core::store::PictureLocator::parse(&edit.path).ok()??;
                Some(PictureRole {
                    pin: self.pin(binding, edit)?,
                    front: *role == Role::FrontCover,
                })
            })
            .collect()
    }
}

pub(super) fn album_plan(
    store: &Store,
    database: &Path,
    member: DiscId,
    view: View,
    revision: u64,
    active: &dyn Fn() -> bool,
) -> Result<Plan> {
    /// What one read transaction found.
    enum Found {
        Detached(Option<library_core::store::Row>),
        Unindexed(Option<PathBuf>),
        Indexed {
            member: DiscId,
            representative: Option<PathBuf>,
            scope: crate::release::artwork::Scope,
            number: u32,
            disc: OwnerEdits,
            release: OwnerEdits,
        },
    }
    let found = store.snapshot(|store| {
        let member = if view == View::Release {
            store.release_discs(member)?[0]
        } else {
            member
        };
        let representative = store.representative_track(member)?;
        if let Some(track) = representative
            .as_ref()
            .filter(|track| track.disc_root.is_none())
        {
            let row = store
                .rows(library_core::store::Scope::Library(None), &[track.id.get()])?
                .pop();
            return Ok(Found::Detached(row));
        }
        let representative = if view == View::Track {
            None
        } else {
            representative.map(|track| track.source)
        };
        let Ok(scope) = inventory::indexed_scope(store, member) else {
            return Ok(Found::Unindexed(representative));
        };
        Ok(Found::Indexed {
            member,
            representative,
            scope,
            number: store.artwork_disc_number(member)?,
            disc: OwnerEdits::load(store, member, OwnerKind::Disc)?,
            release: OwnerEdits::load(store, member, OwnerKind::Release)?,
        })
    })?;
    let (member, representative, scope, number, disc, release) = match found {
        Found::Detached(row) => {
            return Ok(row.map_or_else(Plan::default, |row| {
                detached_plan(&row.track, Some(database), view, active)
            }));
        }
        Found::Unindexed(representative) => {
            return Ok(Plan {
                representative,
                ..Plan::default()
            });
        }
        Found::Indexed {
            member,
            representative,
            scope,
            number,
            disc,
            release,
        } => (member, representative, scope, number, disc, release),
    };
    let contexts = IndexedCovers {
        store,
        database,
        member,
        scope: &scope,
        revision,
    };
    let edited = disc
        .edits
        .iter()
        .chain(&release.edits)
        .map(|edit| edit.path.as_path())
        .collect::<HashSet<_>>();
    let names = names(&scope, Some(database), active, &edited);
    let owner = |owner, edits| OwnerCover {
        selection: contexts.selected(edits, &names),
        front: contexts.front(&names, &owner, edits, active),
    };
    let mut plan = Plan::for_view(
        view,
        owner(Owner::Release, &release),
        owner(Owner::Disc(number), &disc),
    );
    plan.alternate = alternate(&names, scope.root(), number, view);
    plan.representative = representative;
    if view == View::Disc {
        plan.label = contexts.resolve(
            &names,
            &Owner::Disc(number),
            &disc,
            &Role::DiscLabel,
            active,
        );
    }
    plan.picture_roles.extend(contexts.picture_roles(&release));
    plan.picture_roles.extend(contexts.picture_roles(&disc));
    Ok(plan)
}

/// Use an owner's solitary picture after the normal cover choices have
/// failed. A disc and its release keep their own visual identities.
fn alternate(
    names: &artwork::Manifest,
    root: &Path,
    number: u32,
    view: View,
) -> Option<ThumbnailSource> {
    let owners = if view == View::Release {
        [Owner::Release, Owner::Disc(number)]
    } else {
        [Owner::Disc(number), Owner::Release]
    };
    owners
        .iter()
        .find_map(|owner| ThumbnailSource::scoped(root, names.lone_image(owner)?))
}

fn names(
    scope: &Scope,
    database: Option<&Path>,
    active: &dyn Fn() -> bool,
    edited: &HashSet<&Path>,
) -> artwork::Manifest {
    let rules = database.map(|db| db.with_file_name("artwork-conventions.json"));
    let Ok(rules) = inspection::policy(rules.as_deref()) else {
        // An invalid convention file leaves auto discovery unavailable. Pins
        // for embedded occurrences can still use the current catalog owner.
        return artwork::Manifest::default();
    };
    artwork::cover_inventory(scope, &rules, Budget::default(), active, edited)
}

fn folder_plan(
    cover: &FolderCover,
    database: Option<&Path>,
    view: View,
    active: &dyn Fn() -> bool,
) -> Plan {
    let names = names(&cover.scope, database, active, &HashSet::new());
    let number = if view == View::Release {
        cover.scope.first_disc()
    } else {
        cover.number
    };
    let front = |owner| OwnerCover {
        front: names
            .front(&owner)
            .and_then(|candidate| ThumbnailSource::scoped(cover.scope.root(), &candidate.path)),
        ..OwnerCover::default()
    };
    let mut plan = Plan::for_view(view, front(Owner::Release), front(Owner::Disc(number)));
    plan.alternate = alternate(&names, cover.scope.root(), number, view);
    if view == View::Disc {
        plan.label = names
            .disc_label(&Owner::Disc(number))
            .and_then(|label| ThumbnailSource::scoped(cover.scope.root(), &label.path));
    }
    if view != View::Track {
        plan.representative = Some(if view == View::Release {
            cover.release_representative.clone()
        } else {
            cover.representative.clone()
        });
    }
    plan
}

fn detached_plan(
    track: &Track,
    database: Option<&Path>,
    view: View,
    active: &dyn Fn() -> bool,
) -> Plan {
    let anchor = track
        .cue
        .as_ref()
        .map_or(track.source.as_path(), |disc| disc.sheet.as_path());
    if track.has_disc_context()
        && let Some(folder) = anchor.parent()
        && let Ok(cover) = inventory::direct_disc_cover(folder, track, active)
    {
        return folder_plan(&cover, database, view, active);
    }
    Plan {
        representative: (view != View::Track).then(|| track.source.clone()),
        ..Plan::default()
    }
}

pub(super) fn playing_plan(
    track: &Track,
    database: Option<&Path>,
    active: &dyn Fn() -> bool,
) -> Option<(Plan, PathBuf)> {
    let store = database.and_then(|path| Store::open_inventory_reader(path).ok());
    // Resolve the current track by ID before using its media or disc context.
    // A former locator may now belong to another track.
    let known = match track.library_id {
        Some(id) => {
            let row = store
                .as_ref()?
                .rows(library_core::store::Scope::Library(None), &[id.get()])
                .ok()?
                .pop()?;
            if !row.available {
                return None;
            }
            Some(row.track)
        }
        None => None,
    };
    let track = known.as_deref().unwrap_or(track);
    let subject = Subject::Folder {
        track: track.into(),
        cover: None,
    };
    let plan = CoverQuery {
        subject,
        view: View::Track,
        revision: 0,
    }
    .resolve(database, store.as_ref(), active, || {
        detached_plan(track, database, View::Track, active)
    })?;
    Some((plan, track.source.clone()))
}
