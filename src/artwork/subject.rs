//! Which release an artwork reader shows, and opening its gallery on a
//! worker. A catalog release opens its owner, so saved covers, roles and
//! booklet order apply and can be edited. A folder that no registered
//! collection holds is read as it is: browsing never imports it.
use super::{
    edition::Edition,
    gallery::{DeliveryKind, Gallery},
};
use crate::{
    library::Track,
    release::artwork::Scope,
    store::{AlbumId, Store, artwork_edits::OwnerKind},
};
use anyhow::{Context, Result, bail, ensure};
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
}

/// The folder a recording's disc lives in: its sheet's, or its own.
pub(crate) fn anchor(track: &Track) -> Option<&Path> {
    track
        .disc
        .as_ref()
        .map_or(track.source.as_path(), |disc| disc.sheet.as_path())
        .parent()
}

pub(crate) fn open(request: Request, active: &dyn Fn() -> bool) -> Result<Opened> {
    let database = Store::location();
    let catalog = |member: AlbumId| -> Result<Opened> {
        let database = database.as_deref().context("The Library is unavailable")?;
        let gallery = Gallery::open(database, member, OwnerKind::Release, active)?;
        Ok(Opened {
            subject: Subject::Catalog(member),
            edition: Edition::new(Arc::new(with_embedded(gallery, active)?)),
        })
    };
    let folder = |scope: Arc<Scope>| -> Result<Opened> {
        let gallery = Gallery::open_folder(&scope, active)?;
        Ok(Opened {
            subject: Subject::Folder(scope),
            edition: Edition::new(Arc::new(gallery)),
        })
    };
    match request {
        Request::Subject(Subject::Catalog(member)) => catalog(member),
        Request::Subject(Subject::Folder(scope)) => folder(scope),
        Request::Track { track, scope } => {
            let registered = database
                .as_deref()
                .and_then(|path| Store::open_inventory_reader(path).ok())
                .and_then(|store| store.registered_disc_for(&track.as_ref().into()).ok())
                .flatten();
            if let Some(disc) = registered {
                return catalog(disc.album);
            }
            ensure!(active(), "Artwork request canceled");
            let scope = match scope {
                Some(scope) => scope,
                None => {
                    if !track.has_disc_context() {
                        bail!("This recording belongs to no release");
                    }
                    let folder: PathBuf = anchor(&track)
                        .context("This recording has no folder")?
                        .to_owned();
                    super::inventory::direct_disc_cover(&folder, &track, active)?.scope
                }
            };
            folder(scope)
        }
    }
}

/// A catalog release without external images can still show the pictures
/// embedded in its first file. Others stay unopened until asked for.
fn with_embedded(gallery: Gallery, active: &dyn Fn() -> bool) -> Result<Gallery> {
    let images = gallery
        .assets
        .iter()
        .any(|a| matches!(a.delivery, DeliveryKind::Image));
    match gallery.picture_sources.files.first().and_then(|f| f.id) {
        // An unreadable file leaves the release with its other artwork.
        Some(file) if !images => Ok(gallery
            .clone()
            .with_pictures(file, active)
            .unwrap_or(gallery)),
        _ => Ok(gallery),
    }
}
