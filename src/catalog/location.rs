//! Where the library is browsed: a folder on disk or a view of the library,
//! and a page within a collection.
use super::Catalog;
use library_core::library::DiscRef;
use library_core::store::{PlaylistId, RootId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// A folder on disk, read as it is, or a view of the persistent library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Location {
    Folder(PathBuf),
    /// One registered collection, or all of them.
    Library(Option<RootId>),
    /// One indexed disc of a collection.
    Disc {
        root: Option<RootId>,
        id: library_core::store::DiscId,
        title: String,
    },
    /// Every disc of an indexed release, identified by its first disc.
    Release {
        root: Option<RootId>,
        id: library_core::store::DiscId,
        title: String,
    },
    Liked,
    RecentlyPlayed,
    Playlist(PlaylistId),
    Collections,
    Playlists,
    /// Every artist credit in the library.
    #[serde(rename = "Artists")]
    ArtistCredits,
    /// One artist credit: the Tracks with that performer credit and the
    /// releases it appears on.
    #[serde(rename = "Artist")]
    ArtistCredit {
        id: library_core::store::ArtistCreditId,
        name: String,
    },
    Artwork {
        root: Option<RootId>,
        release: Option<(library_core::store::DiscId, String)>,
    },
    /// Every release of the library.
    Releases,
}
impl Location {
    pub fn artwork() -> Self {
        Self::Artwork {
            root: None,
            release: None,
        }
    }
    pub fn is_folder(&self) -> bool {
        matches!(self, Self::Folder(_))
    }
    /// A list of other destinations rather than of music.
    pub fn is_directory(&self) -> bool {
        matches!(
            self,
            Self::Collections | Self::Playlists | Self::ArtistCredits
        )
    }
    pub(crate) fn unavailable(&self, catalog: &Catalog) -> Option<&'static str> {
        if !catalog.loaded {
            return None;
        }
        match *self {
            Self::Library(Some(r))
            | Self::Disc { root: Some(r), .. }
            | Self::Release { root: Some(r), .. }
                if catalog.collection(r).is_none() =>
            {
                Some("This collection is no longer in the Library.")
            }
            Self::Playlist(p) if catalog.playlist(p).is_none() => {
                Some("This playlist was removed.")
            }
            _ => None,
        }
    }
}

/// A page within a collection: one disc, or every disc of a release.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Page {
    Disc(DiscRef),
    /// Identified by its first disc.
    Release(DiscRef),
}
