//! Discs and releases as the library and folders hold them: a disc has an
//! authored CUE program or a tagged album in one folder, and numbered discs
//! form a release. Two identically titled rips in different folders remain
//! distinct.
use crate::catalog::Page;
use crate::release::artwork::Scope;
use library_core::library::{self, DiscRef, Track};
use library_core::store::{DiscRow, PlaylistId, RootId};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Where a disc's folder artwork lives and which disc of its scope it is.
#[derive(Clone, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FolderCover {
    pub scope: Arc<Scope>,
    pub number: u32,
    pub representative: PathBuf,
    pub release_representative: PathBuf,
}

/// A disc's place in a release of several discs.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Membership {
    /// The release's first disc, which identifies it.
    pub key: DiscRef,
    pub title: String,
    pub number: u32,
    /// What this disc adds to the release title, such as `Filthy Kicks`.
    pub subtitle: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Disc {
    pub tracks: Vec<Arc<Track>>,
    pub id: DiscRef,
    pub root: Option<RootId>,
    pub title: String,
    pub(crate) album_artist: Option<String>,
    pub folder: PathBuf,
    pub(crate) folder_cover: Option<FolderCover>,
    pub(crate) cue_image: Option<PathBuf>,
    pub(crate) year: Option<u32>,
    pub(crate) heading_year: Option<u32>,
    pub(crate) number: Option<u32>,
    pub(crate) format: String,
    pub count: usize,
    pub(crate) duration: f64,
    /// Every included Track's duration is known, so `duration` is their whole
    /// total. Says nothing about whether the original release is complete.
    pub(crate) duration_complete: bool,
    pub release: Option<Arc<Membership>>,
}

/// The discs of the release whose first disc is `key`, in disc order.
pub fn release_discs(discs: &[Arc<Disc>], key: &DiscRef) -> Vec<Arc<Disc>> {
    let mut found: Vec<_> = discs
        .iter()
        .filter(|d| d.release.as_ref().is_some_and(|m| m.key.same(key)))
        .cloned()
        .collect();
    found.sort_by_key(|d| d.release.as_ref().map(|m| m.number));
    found
}

/// Which programs supply rows for this physical folder projection.
pub fn folder_discs(programs: &[Arc<Disc>], page: Option<&Page>, grouped: bool) -> Vec<Arc<Disc>> {
    match page {
        Some(Page::Disc(id)) => programs.iter().filter(|d| d.id.same(id)).cloned().collect(),
        Some(Page::Release(key)) => release_discs(programs, key),
        None if grouped => crate::release::ordered(
            programs
                .iter()
                .map(|d| d.release.as_ref().map(|m| (&m.key, m.number))),
        )
        .iter()
        .flat_map(|group| group.indices())
        .map(|&i| programs[i].clone())
        .collect(),
        None if is_single_disc(programs) => programs.to_vec(),
        None => vec![],
    }
}

pub fn is_single_disc(programs: &[Arc<Disc>]) -> bool {
    programs.len() == 1
        && programs[0]
            .tracks
            .first()
            .is_some_and(|t| t.has_disc_context())
}

fn agreed_credit<'a>(credits: impl IntoIterator<Item = Option<&'a str>>) -> Option<String> {
    let mut present = credits.into_iter().flatten();
    let name = present.next()?;
    let key = name.to_lowercase();
    present
        .all(|credit| credit.to_lowercase() == key)
        .then(|| name.to_owned())
}

/// A row in a browser directory.
#[derive(Clone, Serialize, Deserialize)]
pub enum Shelf {
    Disc(Arc<Disc>),
    Release(Arc<Release>),
    Link(ShelfLink, String),
    /// An artist credit in the artist credits list.
    #[serde(rename = "Artist")]
    ArtistCredit(Arc<library_core::store::ArtistCreditRow>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShelfLink {
    Collection(RootId),
    Playlist(PlaylistId),
}
impl ShelfLink {
    pub fn location(self) -> crate::catalog::Location {
        use crate::catalog::Location;
        match self {
            Self::Collection(id) => Location::Library(Some(id)),
            Self::Playlist(id) => Location::Playlist(id),
        }
    }
    pub fn subject(self) -> library_core::store::Subject {
        use library_core::store::Subject;
        match self {
            Self::Collection(id) => Subject::Collection(id),
            Self::Playlist(id) => Subject::Playlist(id),
        }
    }
}

/// The discs of one release as the Releases list shows them.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Release {
    pub key: DiscRef,
    pub title: String,
    pub discs: Vec<Arc<Disc>>,
    pub(crate) folder: PathBuf,
    pub(crate) album_artist: Option<String>,
    pub(crate) year: Option<u32>,
    pub(crate) format: String,
    pub(crate) count: usize,
    pub(crate) duration: f64,
    /// Every included Track's duration is known, so `duration` is their whole
    /// total. Says nothing about whether the original release is complete.
    pub(crate) duration_complete: bool,
}

fn folder_artwork_scope(
    members: &[usize],
    folders: &[PathBuf],
    counts: &HashMap<&Path, usize>,
    discs: &[Disc],
    root: &Path,
) -> Option<Arc<crate::release::artwork::Scope>> {
    use crate::release::artwork::Scope;
    let mut scope = Scope::from_discs(members.iter().enumerate().map(|(n, &i)| {
        let number = if members.len() == 1 {
            discs[i].number.unwrap_or(1)
        } else {
            n as u32 + 1
        };
        (number, folders[i].clone())
    }))
    .ok()?;
    if discs.len() == 1 {
        scope.include_exclusive_parent(root);
    }
    if members.iter().any(|&i| counts[folders[i].as_path()] != 1)
        || (counts.contains_key(scope.root())
            && !members.iter().any(|&i| folders[i] == scope.root()))
    {
        return None;
    }
    Some(Arc::new(scope))
}

/// Reconcile releases from indexed candidates belonging to this branch.
pub(crate) fn tree_releases(discs: &mut [Arc<Disc>]) {
    let candidates = discs
        .iter()
        .map(|d| crate::release::Candidate {
            folder: &d.folder,
            title: &d.title,
            number: d.number,
        })
        .collect::<Vec<_>>();
    let releases = crate::release::releases(&candidates);
    for release in releases {
        let key = discs[release.discs[0]].id.clone();
        let year = crate::release::agreed_year(release.discs.iter().map(|&i| discs[i].year));
        for (i, (at, subtitle)) in release.discs.into_iter().zip(release.subtitles).enumerate() {
            let disc = Arc::get_mut(&mut discs[at]).expect("fresh projection");
            disc.heading_year = year;
            disc.release = Some(Arc::new(Membership {
                key: key.clone(),
                title: release.title.clone(),
                number: i as u32 + 1,
                subtitle,
            }));
        }
    }
}

impl Disc {
    /// Registered discs resolve the active recording through the catalog's
    /// index. Folder discs already hold their actual track list.
    pub(crate) fn owns_playback(&self, track: &Track, catalog: &crate::catalog::Catalog) -> bool {
        match self.id {
            DiscRef::Library(id) => catalog
                .playing_disc(track)
                .is_some_and(|disc| disc.disc == id),
            _ => self.id.contains(track) && self.tracks.iter().any(|t| t.same_item(track)),
        }
    }
    fn add(&mut self, t: &Arc<Track>) {
        self.tracks.push(t.clone());
        self.count += 1;
        self.duration += t.duration.unwrap_or(0.);
        self.duration_complete &= t.duration.is_some();
        if self.format != "Mixed" && self.format != t.format() {
            self.format = "Mixed".into();
        }
    }
    /// A disc of a collection view. Reads the cover's file stamp, so it is
    /// built off the interface thread.
    pub fn from_row(row: DiscRow) -> Self {
        Self {
            tracks: Vec::new(),
            id: DiscRef::Library(row.id),
            root: row.root,
            title: row.title,
            album_artist: row.album_artist,
            folder: row.folder,
            folder_cover: None,
            cue_image: row.cue_image,
            year: row.year,
            heading_year: row.heading_year,
            number: row.disc_number,
            format: row.format,
            count: row.count,
            duration: row.duration,
            duration_complete: row.duration_complete,
            release: row.release.map(|r| {
                Arc::new(Membership {
                    key: DiscRef::Library(r.first),
                    title: r.title,
                    number: r.number,
                    subtitle: r.subtitle,
                })
            }),
        }
    }
    /// How a disc is named beneath its release: `Disc 2`, and its subtitle.
    pub fn member_label(&self) -> Option<(String, &str)> {
        let m = self.release.as_ref()?;
        Some((format!("Disc {}", m.number), m.subtitle.as_str()))
    }
    /// The name a release gives this disc, or its own title.
    pub fn release_title(&self) -> &str {
        self.release.as_ref().map_or(&self.title, |m| &m.title)
    }
    pub fn album_artist(&self) -> Option<&str> {
        self.album_artist.as_deref()
    }
    pub fn year(&self) -> Option<u32> {
        self.year
    }
    pub fn format(&self) -> &str {
        &self.format
    }
    pub fn has_known_duration(&self) -> bool {
        self.duration_complete
    }
    /// The disc's name within its release, such as `Disc 2`. A disc without
    /// a number is named by its title.
    pub fn disc_label(&self) -> String {
        match self.release.as_ref().map(|m| m.number).or(self.number) {
            Some(number) => format!("Disc {number}"),
            None => self.title.clone(),
        }
    }
    pub fn duration(&self) -> f64 {
        self.duration
    }
}

/// Top-level albums and releases. Each release owns its numbered discs.
pub fn releases(discs: Vec<Arc<Disc>>) -> Vec<Shelf> {
    let order = crate::release::ordered(
        discs
            .iter()
            .map(|d| d.release.as_ref().map(|m| (&m.key, m.number))),
    );
    let mut rows = Vec::with_capacity(discs.len());
    for item in order {
        let indices = match item {
            crate::release::Ordered::Disc(index) => {
                rows.push(Shelf::Disc(discs[index].clone()));
                continue;
            }
            crate::release::Ordered::Release(indices) => indices,
        };
        let found: Vec<_> = indices
            .into_iter()
            .map(|index| discs[index].clone())
            .collect();
        let first = &found[0];
        let m = first.release.as_ref().expect("release member");
        rows.push(Shelf::Release(Arc::new(Release {
            key: m.key.clone(),
            title: m.title.clone(),
            album_artist: agreed_credit(found.iter().map(|disc| disc.album_artist.as_deref())),
            folder: first
                .folder
                .ancestors()
                .find(|dir| found.iter().all(|d| d.folder.starts_with(dir)))
                .unwrap_or(Path::new(""))
                .to_owned(),
            year: first.heading_year,
            format: if found.iter().all(|d| d.format == first.format) {
                first.format.clone()
            } else {
                "Mixed".into()
            },
            count: found.iter().map(|d| d.count).sum(),
            duration: found.iter().map(|d| d.duration).sum(),
            duration_complete: found.iter().all(|d| d.duration_complete),
            discs: found,
        })));
    }
    rows
}
/// Resolve musical membership for an explicit folder request on a worker.
/// Both release navigation and artwork inspection require a complete scan.
pub(crate) fn inspect_folder(
    root: &Path,
    recursive: bool,
    active: &dyn Fn() -> bool,
) -> anyhow::Result<(Vec<Arc<Disc>>, Vec<String>)> {
    use anyhow::{bail, ensure};
    use std::cell::Cell;
    let root = std::path::absolute(root)?;
    let mut tracks = Vec::new();
    let mut issue = None;
    let mut notices = Vec::new();
    let folders = Cell::new(0);
    let entries = Cell::new(0);
    let exhausted = Cell::new(false);
    let alive = || active() && !exhausted.get();
    library_core::discovery::scan_with(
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
    let discs = group(tracks.iter().flatten(), &root);
    Ok((discs, notices))
}

pub fn group<'a>(rows: impl IntoIterator<Item = &'a Arc<Track>>, root: &Path) -> Vec<Arc<Disc>> {
    let mut positions = HashMap::new();
    let mut items: Vec<Disc> = Vec::new();
    let mut folders: Vec<PathBuf> = Vec::new();
    let mut last: Option<usize> = None;
    for t in rows {
        // A disc's tracks arrive together, so most rows belong to the
        // disc before them and need no key of their own.
        if let Some(i) = last.filter(|&i| items[i].id.contains(t)) {
            items[i].add(t);
            continue;
        }
        let id = DiscRef::of(t);
        let i = *positions.entry(id.clone()).or_insert_with(|| {
            let folder = t
                .cue
                .as_ref()
                .map_or(&t.source, |d| &d.sheet)
                .parent()
                .unwrap_or(Path::new(""));
            let title = if !t.album.is_empty() {
                t.album.clone()
            } else if let Some(d) = &t.cue {
                library::name(&d.sheet)
            } else {
                library::folder_name(folder)
            };
            let i = items.len();
            folders.push(folder.to_owned());
            items.push(Disc {
                tracks: Vec::new(),
                id,
                root: None,
                title,
                album_artist: None,
                folder: folder.strip_prefix(root).unwrap_or(folder).into(),
                folder_cover: None,
                cue_image: None,
                year: t.year,
                heading_year: t.year,
                number: t.disc_number,
                format: t.format(),
                count: 0,
                duration: 0.,
                duration_complete: true,
                release: None,
            });
            i
        });
        items[i].add(t);
        last = Some(i);
    }
    let candidates: Vec<_> = items
        .iter()
        .zip(&folders)
        .map(|(d, folder)| crate::release::Candidate {
            folder,
            title: &d.title,
            number: d.number,
        })
        .collect();
    let releases = crate::release::releases(&candidates);
    drop(candidates);
    let mut folder_counts = HashMap::new();
    for folder in &folders {
        *folder_counts.entry(folder.as_path()).or_insert(0) += 1;
    }
    let mut grouped = vec![false; items.len()];
    for g in releases {
        let key = items[g.discs[0]].id.clone();
        let release_representative = items[g.discs[0]].tracks[0].source.clone();
        let year = crate::release::agreed_year(g.discs.iter().map(|&i| items[i].year));
        let scope = folder_artwork_scope(&g.discs, &folders, &folder_counts, &items, root);
        for (n, &i) in g.discs.iter().enumerate() {
            grouped[i] = true;
            items[i].heading_year = year;
            items[i].release = Some(Arc::new(Membership {
                key: key.clone(),
                title: g.title.clone(),
                number: n as u32 + 1,
                subtitle: g.subtitles[n].clone(),
            }));
            if let Some(scope) = &scope {
                items[i].folder_cover = Some(FolderCover {
                    scope: scope.clone(),
                    number: n as u32 + 1,
                    representative: items[i].tracks[0].source.clone(),
                    release_representative: release_representative.clone(),
                });
            }
        }
    }
    for i in 0..items.len() {
        if !grouped[i]
            && items[i].tracks.iter().any(|t| t.has_disc_context())
            && let Some(scope) = folder_artwork_scope(&[i], &folders, &folder_counts, &items, root)
        {
            let representative = items[i].tracks[0].source.clone();
            items[i].folder_cover = Some(FolderCover {
                scope,
                number: items[i].number.unwrap_or(1),
                release_representative: representative.clone(),
                representative,
            });
        }
    }
    // Discs keep the order their first tracks were found in, which is
    // folder order. Discs found later are added below the ones on screen
    // rather than among them, and arriving tags never reorder the list.
    items
        .into_iter()
        .map(|mut disc| {
            disc.album_artist = agreed_credit(
                disc.tracks
                    .iter()
                    .map(|track| track.album_artist.as_deref()),
            );
            if matches!(disc.id, DiscRef::Album(..)) {
                disc.tracks.sort_by_key(|t| t.number.unwrap_or(u32::MAX));
            } else if let Some(first) = disc.tracks.first()
                && disc.tracks.iter().all(|t| t.source == first.source)
            {
                disc.cue_image = Some(first.source.clone());
            }
            Arc::new(disc)
        })
        .collect()
}
