//! Which release an artwork reader shows, and opening its gallery on a
//! worker. A catalog release opens its owner, so saved covers, roles and
//! booklet order apply and can be edited. A folder that no registered
//! collection holds is read as it is: browsing never imports it.
use super::{
    edition::Edition,
    gallery::{DeliveryKind, Gallery},
};
use crate::release::artwork::Scope;
use anyhow::{Context, Result, bail, ensure};
use library_core::library::Track;
use library_core::store::{AlbumId, Store, artwork_edits::OwnerKind};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// A release, as a reader saves it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Subject {
    /// A catalog release, by any of its discs.
    Catalog(AlbumId),
    /// A release read directly from its folders.
    Folder(Arc<Scope>),
}

/// What a reader was asked to show.
#[derive(Clone)]
pub(crate) enum Request {
    Subject(Subject),
    /// The release of a recording shown or playing. A disc of a registered
    /// collection opens its catalog owner, even when browsed as a folder.
    /// Otherwise its folders are observed, or `scope` when the caller
    /// already knows them.
    Track {
        track: Arc<Track>,
        scope: Option<Arc<Scope>>,
    },
}

pub(crate) struct Opened {
    pub subject: Subject,
    pub edition: Edition,
    pub title: Option<String>,
}

/// The folder a recording's disc lives in: its sheet's, or its own.
pub(crate) fn anchor(track: &Track) -> Option<&Path> {
    track
        .disc
        .as_ref()
        .map_or(track.source.as_path(), |disc| disc.sheet.as_path())
        .parent()
}

pub(crate) fn catalog_edition(
    member: AlbumId,
    selected: Option<&Path>,
    picture_file: Option<i64>,
    active: &dyn Fn() -> bool,
) -> Result<Edition> {
    let path =
        crate::platform::profile::library_database().context("The Library is unavailable")?;
    let gallery = Gallery::open(&path, member, OwnerKind::Release, active)?;
    let gallery = match picture_file {
        Some(file) => gallery.with_pictures(file, active)?,
        None => with_embedded(gallery, selected, active)?,
    };
    Edition::new(Arc::new(gallery), active)
}

pub(crate) fn open(
    request: Request,
    selected: Option<&Path>,
    active: &dyn Fn() -> bool,
) -> Result<Opened> {
    let database = crate::platform::profile::library_database();
    let catalog = |member: AlbumId, title: Option<String>| -> Result<Opened> {
        Ok(Opened {
            subject: Subject::Catalog(member),
            title,
            edition: catalog_edition(member, selected, None, active)?,
        })
    };
    let folder = |scope: Arc<Scope>, title: Option<String>| -> Result<Opened> {
        let gallery = Gallery::open_folder(&scope, active)?;
        Ok(Opened {
            subject: Subject::Folder(scope),
            title,
            edition: Edition::new(Arc::new(gallery), active)?,
        })
    };
    match request {
        Request::Subject(Subject::Catalog(member)) => catalog(member, None),
        Request::Subject(Subject::Folder(scope)) => folder(scope, None),
        Request::Track { track, scope } => {
            let registered = database
                .as_deref()
                .and_then(|path| Store::open_inventory_reader(path).ok())
                .and_then(|store| store.registered_disc_for(&track.as_ref().into()).ok())
                .flatten();
            if let Some(disc) = registered {
                return catalog(
                    disc.album,
                    Some(disc.release.map_or(disc.title, |r| r.title)),
                );
            }
            ensure!(active(), "Artwork request canceled");
            let (scope, title) = match scope {
                Some(scope) => (scope, None),
                None => {
                    if !track.has_disc_context() {
                        bail!("This recording belongs to no release");
                    }
                    let folder: PathBuf = anchor(&track)
                        .context("This recording has no folder")?
                        .to_owned();
                    let (scope, title) =
                        super::inventory::playing_release(&folder, &track, active)?;
                    (scope, Some(title))
                }
            };
            folder(scope, title)
        }
    }
}

/// Restore a selected embedded occurrence, or try one FLAC when the release
/// has no external images. Other sources open individually from the reader.
fn with_embedded(
    gallery: Gallery,
    selected: Option<&Path>,
    active: &dyn Fn() -> bool,
) -> Result<Gallery> {
    let selected = selected.and_then(|path| {
        library_core::store::PictureLocator::parse(path)
            .ok()
            .flatten()
    });
    let file = selected
        .filter(|p| gallery.picture_files().any(|f| f.id == Some(p.file)))
        .map(|p| p.file)
        .or_else(|| {
            if gallery
                .assets
                .iter()
                .any(|a| matches!(a.delivery, DeliveryKind::Image))
            {
                return None;
            }
            gallery.picture_files().next()?.id
        });
    let expanded = file.and_then(|id| gallery.clone().with_pictures(id, active).ok());
    ensure!(active(), "Artwork request canceled");
    Ok(expanded.unwrap_or(gallery))
}
