//! Representative cover policy. Owner lookup and name discovery run once per
//! visible group and listing. Recording pictures use the same plan, with their
//! own bounded thumbnail request only if the owner choices do not resolve.
use super::{DECODERS, ThumbnailSource, inspection, inventory, picture};
use crate::{
    library::Track,
    release::artwork::{self, Budget, Owner, Role, Scope},
    store::{
        AlbumId, Locator, Store,
        artwork_edits::{Binding, Edit, OwnerKind, hex},
    },
};
use anyhow::Result;
use gpui_kit::Asset;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FolderCover {
    pub scope: Arc<Scope>,
    pub number: u32,
    pub representative: PathBuf,
    pub release_representative: PathBuf,
}

#[derive(Clone, Eq, Hash, PartialEq)]
pub(crate) enum Subject {
    Indexed(AlbumId),
    Folder {
        locator: Locator,
        cover: Option<FolderCover>,
    },
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(crate) enum View {
    Recording,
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
    pub representative: Option<PathBuf>,
    pub picture_roles: Vec<PictureRole>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct CoverPin {
    database: PathBuf,
    member: AlbumId,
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

    pub fn open(&self, active: &dyn Fn() -> bool) -> Result<picture::VerifiedImage> {
        let store = Store::open_inventory_reader(&self.database)?;
        anyhow::ensure!(self.current(&store)?, "Cover owner changed");
        let source = if let Some(locator) = picture::PictureLocator::parse(&self.location)? {
            let path = self
                .picture_source
                .as_ref()
                .ok_or(crate::store::artwork_edits::PinState::Unavailable)?;
            let image =
                picture::VerifiedImage::embedded_while(path, &locator, &self.digest, active)?;
            store.check_picture_source(
                self.member,
                self.binding.kind,
                locator.file,
                image.source(),
            )?;
            image
        } else {
            picture::VerifiedImage::external(inspection::open_scoped_while(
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

    pub fn thumbnail(&self, edge: u32, active: &dyn Fn() -> bool) -> Option<image::DynamicImage> {
        let image = self.open(active).ok()?.thumbnail(edge)?;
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
    type Output = Arc<Plan>;

    fn load(
        key: Self,
        _: &mut gpui_kit::App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        key.load_plan()
    }
}

impl CoverQuery {
    async fn load_plan(self) -> Arc<Plan> {
        let _permit = DECODERS.acquire().await;
        Arc::new(self.resolve(&|| true))
    }

    fn resolve(&self, active: &dyn Fn() -> bool) -> Plan {
        let database = Store::location();
        let store = database
            .as_deref()
            .and_then(|path| Store::open_inventory_reader(path).ok());
        match (&self.subject, store.as_ref().zip(database.as_deref())) {
            (Subject::Indexed(member), Some((store, database))) => {
                indexed_plan(store, database, *member, self.view, self.revision, active)
                    .unwrap_or_default()
            }
            (Subject::Folder { locator, cover }, indexed) => {
                if let Some((store, database)) = indexed
                    && let Ok(Some(member)) = store.cover_member(locator)
                {
                    return indexed_plan(store, database, member, self.view, self.revision, active)
                        .unwrap_or_default();
                }
                cover.as_ref().map_or_else(Plan::default, |cover| {
                    folder_plan(cover, database.as_deref(), self.view, active)
                })
            }
            _ => Plan::default(),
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

    /// Explicit disc and release choices lead for a recording or disc. A
    /// release view tries its own front before the canonical first disc.
    pub fn candidates<'a>(
        &'a self,
        recording: Option<ThumbnailSource>,
    ) -> impl Iterator<Item = ThumbnailSource> + 'a {
        self.explicit
            .iter()
            .cloned()
            .chain(recording)
            .chain(self.automatic.iter().cloned())
    }

    pub fn embedded(&self, path: &Path, revision: u64) -> ThumbnailSource {
        let roles =
            self.picture_roles
                .iter()
                .filter(|role| {
                    role.pin.picture_source.as_deref().is_some_and(|source| {
                        source == path || crate::places::same_path(source, path)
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
    fn load(store: &Store, member: AlbumId, kind: OwnerKind) -> Result<Self> {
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
    member: AlbumId,
    scope: &'a Scope,
    revision: u64,
}

impl IndexedCovers<'_> {
    fn pin(&self, binding: &Binding, edit: &Edit) -> Option<CoverPin> {
        let picture_source = match picture::PictureLocator::parse(&edit.path).ok()? {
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
                (found.role == Role::FrontCover || *role == Role::FrontCover)
                    .then_some((edit, role))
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
        let front = names.front_with(owner, |a| {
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
        if let Some((_, pin)) = corrected.remove(front.path.as_path()) {
            return Some(ThumbnailSource::pinned(pin, self.revision));
        }
        ThumbnailSource::scoped(self.scope.root(), &front.path)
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
                picture::PictureLocator::parse(&edit.path).ok()??;
                Some(PictureRole {
                    pin: self.pin(binding, edit)?,
                    front: *role == Role::FrontCover,
                })
            })
            .collect()
    }
}

pub(super) fn indexed_plan(
    store: &Store,
    database: &Path,
    member: AlbumId,
    view: View,
    revision: u64,
    active: &dyn Fn() -> bool,
) -> Result<Plan> {
    let snapshot = store.artwork_snapshot()?;
    let member = if view == View::Release {
        store.release_discs(member)?[0]
    } else {
        member
    };
    let representative = if view == View::Recording {
        None
    } else {
        store.representative_recording(member)?
    };
    let Ok(scope) = inventory::indexed_scope(store, member) else {
        return Ok(Plan {
            representative,
            ..Plan::default()
        });
    };
    let number = store.artwork_disc_number(member)?;
    let disc = OwnerEdits::load(store, member, OwnerKind::Disc)?;
    let release = OwnerEdits::load(store, member, OwnerKind::Release)?;
    snapshot.commit()?;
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
    plan.representative = representative;
    plan.picture_roles.extend(contexts.picture_roles(&release));
    plan.picture_roles.extend(contexts.picture_roles(&disc));
    Ok(plan)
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
    if view != View::Recording {
        plan.representative = Some(if view == View::Release {
            cover.release_representative.clone()
        } else {
            cover.representative.clone()
        });
    }
    plan
}

pub(super) fn playing_plan(track: &Track, active: &dyn Fn() -> bool) -> Plan {
    let database = Store::location();
    let locator = Locator::of(track);
    if let Some(path) = database.as_deref()
        && let Ok(store) = Store::open_inventory_reader(path)
        && let Ok(Some(member)) = store.cover_member(&locator)
    {
        return indexed_plan(&store, path, member, View::Recording, 0, active).unwrap_or_default();
    }
    let anchor = track
        .disc
        .as_ref()
        .map_or(track.source.as_path(), |disc| disc.sheet.as_path());
    if !track.has_disc_context() {
        return Plan::default();
    }
    anchor
        .parent()
        .and_then(|folder| inventory::direct_disc_cover(folder, track, active).ok())
        .map_or_else(Plan::default, |cover| {
            folder_plan(&cover, database.as_deref(), View::Recording, active)
        })
}
