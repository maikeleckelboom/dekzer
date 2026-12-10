use anyhow::{Context, Result};
use media_core::is_music_path;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

pub type TrackList = std::sync::Arc<[std::sync::Arc<Track>]>;

/// A size in bytes as Windows Explorer reads it: binary multiples, named
/// KB, MB and GB, with three significant figures.
pub fn byte_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut value = bytes as f64 / 1024.;
    let mut unit = 0;
    while value >= 1000. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    let digits = if value >= 100. {
        0
    } else if value >= 10. {
        1
    } else {
        2
    };
    format!("{value:.digits$} {}", UNITS[unit])
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    /// Identity in the currently open library. Saved queues can also be
    /// restored alongside a rebuilt database, so persist the locator only.
    #[serde(skip)]
    pub library_id: Option<crate::store::TrackId>,
    pub source: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_format: Option<String>,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    /// Original fields when the container supplies more than one ordered value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artist_values: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub album_artist_values: Vec<String>,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub duration: Option<f64>,
    /// The tagged track number of a file. A CUE chapter uses its sheet number.
    #[serde(default)]
    pub number: Option<u32>,
    /// The CUE interval this Track exposes, when a sheet authored it.
    #[serde(default)]
    pub cue: Option<CueSlice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc_number: Option<u32>,
}

/// The part of an audio source a CUE sheet exposes as one Track: an
/// authored TRACK, or the pre-track audio before a source's first INDEX 01
/// (`number` 0). Bounds are CUE ticks of 1/75 second on the source's
/// timeline; `end_tick` is `None` when the slice runs to the end of the
/// source.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CueSlice {
    pub sheet: PathBuf,
    pub number: u8,
    pub start_tick: u64,
    pub end_tick: Option<u64>,
}

/// Only a deliberately selected disc can supply the context missing from a recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiscContext {
    #[default]
    Inferred,
    Selected,
}
impl DiscContext {
    pub fn allows(self, track: &Track) -> bool {
        self == Self::Selected || track.has_disc_context()
    }
}

/// A reference to a disc: an authored CUE program, a group of tagged files
/// sharing a folder, album title and disc number, or an indexed disc of a
/// registered collection. Two identically titled rips in different folders
/// remain distinct. Not the stable catalog owner of a disc or release.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DiscRef {
    Cue(PathBuf),
    Album(PathBuf, String, Option<u32>),
    /// An indexed disc of a registered collection.
    Library(crate::store::DiscId),
}
impl DiscRef {
    pub fn of(t: &Track) -> Self {
        match &t.cue {
            Some(d) => Self::Cue(d.sheet.clone()),
            None => Self::Album(
                t.source.parent().unwrap_or(Path::new("")).into(),
                t.album.clone(),
                t.disc_number,
            ),
        }
    }
    pub fn contains(&self, t: &Track) -> bool {
        match (self, &t.cue) {
            (Self::Cue(p), Some(d)) => p == &d.sheet,
            (Self::Album(p, album, n), None) => {
                t.source.parent() == Some(p) && album == &t.album && *n == t.disc_number
            }
            _ => false,
        }
    }
    pub fn indexed(&self) -> Option<crate::store::DiscId> {
        match self {
            Self::Library(id) => Some(*id),
            _ => None,
        }
    }
    pub fn folder(&self) -> Option<&Path> {
        match self {
            Self::Cue(sheet) => sheet.parent(),
            Self::Album(folder, ..) => Some(folder),
            Self::Library(_) => None,
        }
    }
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Cue(a), Self::Cue(b)) => crate::store::same_path(a, b),
            (Self::Album(a, title, number), Self::Album(b, other_title, other_number)) => {
                title == other_title && number == other_number && crate::store::same_path(a, b)
            }
            _ => self == other,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TagRead {
    Complete,
    Incomplete,
}

impl Track {
    pub fn analysis_span(&self) -> analysis_core::CueSpan {
        self.cue
            .as_ref()
            .map_or_else(Default::default, |d| analysis_core::CueSpan {
                start: d.start_tick,
                end: d.end_tick,
            })
    }

    pub fn file(path: PathBuf) -> Self {
        Self {
            library_id: None,
            title: name(&path),
            source: path,
            detected_format: None,
            artist: String::new(),
            album_artist: None,
            artist_values: Vec::new(),
            album_artist_values: Vec::new(),
            album: String::new(),
            duration: None,
            number: None,
            cue: None,
            year: None,
            disc_number: None,
        }
    }
    /// The number shown in a track list: the CUE track, or the tagged number.
    pub fn display_number(&self) -> Option<u32> {
        match &self.cue {
            Some(d) => (d.number > 0).then_some(u32::from(d.number)),
            None => self.number,
        }
    }
    pub fn has_disc_context(&self) -> bool {
        self.cue.is_some()
            || !self.album.trim().is_empty()
            || self.disc_number.is_some_and(|n| n > 0)
            || folder_disc_number(&self.source).is_some()
    }
    pub fn format(&self) -> String {
        if let Some(format) = &self.detected_format {
            return format.clone();
        }
        self.source
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_uppercase()
    }
    pub fn same_item(&self, other: &Self) -> bool {
        match (self.library_id, other.library_id) {
            (Some(a), Some(b)) => a == b,
            _ => self.source == other.source && self.cue == other.cue,
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn read_tags(&mut self) -> bool {
        self.read_tags_while(&|| true).is_ok()
    }
    pub fn read_tags_while(&mut self, alive: &dyn Fn() -> bool) -> std::io::Result<TagRead> {
        use std::io::{Error, ErrorKind};
        let mut source =
            media_core::MediaSource::from_file_while(fs::File::open(&self.source)?, alive)?;
        let id = source.default_stream_id();
        let stream = source
            .streams()
            .find(|s| Some(s.id) == id)
            .ok_or_else(|| Error::new(ErrorKind::Unsupported, "No audio stream"))?;
        let codec = stream.codec;
        let format = match source.container() {
            "wave" => Some("WAV"),
            "aiff" => Some("AIFF"),
            _ => codec,
        };
        let tags = source.probed_tags();
        // Catalog durations are advisory. The selected reader owns all frame boundaries.
        self.duration = if source.container() == "flac"
            || (source.container() == "matroska" && codec == Some("opus"))
        {
            stream.estimated_seconds
        } else {
            let reader = source.select_with_cache(
                id,
                Some(crate::playback_reader::preparation_cache()),
                alive,
            )?;
            match reader.length() {
                media_core::FrameLength::Declared(n)
                | media_core::FrameLength::Measured(n)
                | media_core::FrameLength::Estimated(n) => {
                    Some(n as f64 / f64::from(reader.sample_rate()))
                }
                media_core::FrameLength::Unknown => stream.estimated_seconds,
            }
        };
        self.detected_format = format.map(str::to_ascii_uppercase);
        if !alive() {
            return Err(ErrorKind::Interrupted.into());
        }
        let tags = match tags
            .map(Ok)
            .unwrap_or_else(|| media_core::read_tags_while(&self.source, false, alive))
        {
            Ok(tags) => tags,
            Err(e) if e.kind() == ErrorKind::Interrupted => return Err(e),
            Err(e) if e.kind() == ErrorKind::Unsupported => return Ok(TagRead::Complete),
            Err(_) => return Ok(TagRead::Incomplete),
        };
        if let Some(title) = tags.title {
            self.title = title;
        }
        self.artist = tags.artist.unwrap_or_default();
        self.album_artist = tags.album_artist;
        self.artist_values = tags.artist_values;
        self.album_artist_values = tags.album_artist_values;
        self.album = tags.album.unwrap_or_default();
        self.number = tags.number;
        self.disc_number = tags.disc;
        self.year = tags.year;
        Ok(TagRead::Complete)
    }
}

/// A numbered disc directory, such as `CD1` or `Disc 2 - Live`, supplies
/// context when ordinary files have no tags.
pub fn folder_disc_number(file: &Path) -> Option<u32> {
    release_structure::disc_folder(file.parent()?.file_name()?.to_str()?).map(|(n, _)| n)
}

pub fn name(path: &Path) -> String {
    path.file_stem()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
pub fn probe_explicit(path: &Path, alive: &dyn Fn() -> bool) -> std::io::Result<()> {
    media_core::MediaSource::from_file_while(fs::File::open(path)?, alive)?
        .select_with_cache(
            None,
            Some(crate::playback_reader::preparation_cache()),
            alive,
        )
        .map(drop)
}

pub fn folder_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
pub struct Folder {
    /// Audio files and sheets enumerated directly in this folder.
    pub media_files: usize,
    pub dirs: Vec<PathBuf>,
    pub tracks: Vec<Track>,
    pub notices: Vec<String>,
    /// False when an entry of the folder could not be read.
    pub complete: bool,
    /// Sheets that exist but could not be interpreted.
    pub failed_sheets: Vec<PathBuf>,
}
impl Default for Folder {
    fn default() -> Self {
        Self {
            dirs: vec![],
            media_files: 0,
            tracks: vec![],
            notices: vec![],
            complete: true,
            failed_sheets: vec![],
        }
    }
}
#[cfg(any(test, feature = "test-support"))]
pub fn browse(path: &Path) -> Result<Folder> {
    browse_while(path, || true)
}
pub fn browse_while(path: &Path, current: impl Fn() -> bool) -> Result<Folder> {
    let mut reader = crate::cue::SheetReader::new(path);
    browse_with(path, &current, |sheet| reader.read(sheet, &current))
}

pub(crate) fn browse_with(
    path: &Path,
    current: &dyn Fn() -> bool,
    read_sheet: impl FnMut(&Path) -> Result<crate::cue::SheetProgram>,
) -> Result<Folder> {
    let mut folder = Folder::default();
    let mut files = Vec::new();
    let mut discs: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(path).with_context(|| format!("Cannot open {}", path.display()))? {
        anyhow::ensure!(current(), "Folder changed");
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                folder.notices.push(e.to_string());
                folder.complete = false;
                continue;
            }
        };
        let p = entry.path();
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(e) => {
                folder.notices.push(e.to_string());
                folder.complete = false;
                continue;
            }
        };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            if !hidden(&entry) {
                folder.dirs.push(p);
            }
        } else if !kind.is_file() {
            continue;
        } else if is_music_path(&p) {
            files.push(p);
        } else if p.extension().is_some_and(|s| s.eq_ignore_ascii_case("cue")) {
            discs.push(p);
        }
    }
    folder.media_files = files.len() + discs.len();
    sort_by_name(&mut folder.dirs, folder_name);
    discs.sort();
    browse_files(
        read_sheet,
        folder,
        files,
        &discs,
        &discs,
        HashSet::new(),
        current,
    )
}

/// Builds a folder’s track listing from its media files. Only `sheets`
/// contribute CUE programs, while every sheet in `claims` and every file in
/// `claimed` (canonical paths) is omitted from the standalone files.
pub(crate) fn browse_files(
    mut read_sheet: impl FnMut(&Path) -> Result<crate::cue::SheetProgram>,
    mut folder: Folder,
    mut files: Vec<PathBuf>,
    sheets: &[PathBuf],
    claims: &[PathBuf],
    claimed: HashSet<PathBuf>,
    current: impl Fn() -> bool,
) -> Result<Folder> {
    let mut covered = claimed;
    let mut tracks: Vec<Track> = Vec::new();
    let mut absent = Vec::new();
    for sheet in claims {
        anyhow::ensure!(current(), "Folder changed");
        let shown = sheets.contains(sheet);

        match read_sheet(sheet) {
            Ok(result) => {
                if shown && let Some(notice) = result.notice {
                    folder
                        .notices
                        .push(format!("{} · {notice}", folder_name(sheet)));
                }
                let program = result.tracks;
                let sources = program
                    .iter()
                    .map(|t| t.source.as_path())
                    .collect::<HashSet<_>>();
                let present = sources
                    .iter()
                    .filter_map(|&path| match path.canonicalize() {
                        Ok(canonical) => Some((path.to_owned(), canonical)),
                        Err(e) => {
                            if shown && e.kind() != std::io::ErrorKind::NotFound {
                                folder.failed_sheets.push(sheet.clone());
                            }
                            None
                        }
                    })
                    .collect::<std::collections::HashMap<_, _>>();
                covered.extend(present.values().cloned());
                if !shown {
                    continue;
                }
                if present.is_empty() {
                    absent.push((sheet.clone(), program));
                    continue;
                }
                if present.len() < sources.len() {
                    folder.notices.push(format!(
                        "{} · some source files are unavailable",
                        folder_name(sheet)
                    ));
                }
                tracks.extend(
                    program
                        .into_iter()
                        .filter(|t| present.contains_key(&t.source)),
                );
            }
            Err(error) if shown => {
                folder
                    .notices
                    .push(format!("{} · {error}", folder_name(sheet)));
                folder.failed_sheets.push(sheet.clone());
            }
            Err(_) => {}
        }
    }
    for (sheet, program) in absent {
        // EAC collections often retain a second sheet for an absent WAV rip.
        // Suppress it only when its complete track program matches a present edition.
        let duplicate = tracks.windows(program.len()).any(|candidate| {
            candidate.iter().zip(&program).all(|(a, b)| {
                a.title == b.title
                    && a.album == b.album
                    && a.artist == b.artist
                    && a.source.file_stem() == b.source.file_stem()
                    && a.cue.as_ref().zip(b.cue.as_ref()).is_some_and(|(a, b)| {
                        (a.number, a.start_tick, a.end_tick) == (b.number, b.start_tick, b.end_tick)
                    })
            })
        });
        if !duplicate {
            folder
                .notices
                .push(format!("{} · source file unavailable", folder_name(&sheet)));
        }
    }
    sort_by_name(&mut files, name);
    tracks.extend(
        files
            .into_iter()
            .filter(|p| {
                covered.is_empty() || !p.canonicalize().is_ok_and(|key| covered.contains(&key))
            })
            .map(Track::file),
    );
    folder.tracks = tracks;
    Ok(folder)
}

/// Folders that browsing and recursive discovery pass over: hidden and system
/// folders such as `$RECYCLE.BIN`, links, and dot-folders such as `.git` or
/// `.cache`, which tools create without the hidden attribute on Windows. Any
/// of them still opens when the listener navigates to it directly.
fn hidden(entry: &fs::DirEntry) -> bool {
    if entry.file_name().to_string_lossy().starts_with('.') {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 0x2;
        const SYSTEM: u32 = 0x4;
        const REPARSE_POINT: u32 = 0x400;
        entry
            .metadata()
            .is_ok_and(|m| m.file_attributes() & (HIDDEN | SYSTEM | REPARSE_POINT) != 0)
    }
    #[cfg(not(windows))]
    false
}
/// The visible subfolders of a folder, sorted by name.
pub fn subfolders(path: &Path) -> Vec<PathBuf> {
    try_subfolders(path).unwrap_or_default()
}

pub fn try_subfolders(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let dir = fs::read_dir(path)?;
    let mut dirs: Vec<PathBuf> = dir
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && !hidden(e))
        .map(|e| e.path())
        .collect();
    sort_by_name(&mut dirs, folder_name);
    Ok(dirs)
}

/// A folder entry's name in the order Explorer shows it, so `CD 2`
/// precedes `CD 10`. Names that compare equal fall back to their exact
/// spelling, so every listing has one total order to resume from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameKey {
    name: String,
    #[cfg(windows)]
    wide: Vec<u16>,
}

impl NameKey {
    pub fn new(name: String) -> Self {
        Self {
            #[cfg(windows)]
            wide: name.encode_utf16().chain([0]).collect(),
            name,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.name
    }
    fn logical_cmp(&self, other: &Self) -> std::cmp::Ordering {
        #[cfg(windows)]
        {
            use windows::{Win32::UI::Shell::StrCmpLogicalW, core::PCWSTR};
            // Both keys are NUL-terminated and outlive the call.
            unsafe { StrCmpLogicalW(PCWSTR(self.wide.as_ptr()), PCWSTR(other.wide.as_ptr())) }
                .cmp(&0)
        }
        #[cfg(not(windows))]
        {
            self.name.to_lowercase().cmp(&other.name.to_lowercase())
        }
    }
}

impl Ord for NameKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.logical_cmp(other)
            .then_with(|| self.name.cmp(&other.name))
    }
}

impl PartialOrd for NameKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// The first `limit` entries after a resume point, kept while a directory
/// streams past. Memory stays proportional to `limit`, whatever the size of
/// the directory.
struct Window {
    after: Option<NameKey>,
    inclusive: bool,
    limit: usize,
    kept: std::collections::BinaryHeap<(NameKey, PathBuf)>,
    /// Entries after the resume point, including those not kept.
    seen: usize,
}

impl Window {
    fn new(after: Option<&str>, limit: usize) -> Self {
        Self {
            after: after.map(|name| NameKey::new(name.to_owned())),
            inclusive: false,
            limit,
            kept: Default::default(),
            seen: 0,
        }
    }

    fn offer(&mut self, key: NameKey, path: PathBuf) {
        if self.after.as_ref().is_some_and(|after| {
            if self.inclusive {
                key.logical_cmp(after).is_lt()
            } else {
                key <= *after
            }
        }) {
            return;
        }
        self.seen += 1;
        if self.kept.len() < self.limit {
            self.kept.push((key, path));
        } else if self.kept.peek().is_some_and(|(largest, _)| key < *largest) {
            self.kept.pop();
            self.kept.push((key, path));
        }
    }

    /// The kept entries in order, and whether more follow them.
    fn finish(self) -> (Vec<(NameKey, PathBuf)>, bool) {
        let more = self.seen > self.kept.len();
        (self.kept.into_sorted_vec(), more)
    }
}

/// Where a paged folder listing resumes: after a subfolder, or after a
/// media file once every subfolder has been listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListingCursor {
    Dirs(String),
    Files(String),
    /// An explicit file reveal begins at its exact filename.
    AtFile(String),
}

/// The files of one page of a folder listing.
pub enum ListedFiles {
    /// Every source file and CUE sheet in the folder. Small folders keep their
    /// albums and programs together.
    All {
        audio: Vec<PathBuf>,
        sheets: Vec<PathBuf>,
    },
    /// The next files by name in a folder with too many to group at once.
    /// Sheets on other pages can still reference these sources, which
    /// `claimed_sources` resolves.
    Page {
        audio: Vec<PathBuf>,
        sheets: Vec<PathBuf>,
        /// A resume point when more files follow.
        next: Option<String>,
    },
}

/// One bounded page of a folder: its next subfolders and, once they are
/// exhausted, its media files.
pub struct FolderListing {
    pub dirs: Vec<PathBuf>,
    /// A resume point when more subfolders follow.
    pub next_dir: Option<String>,
    /// Present once every subfolder is listed.
    pub files: Option<ListedFiles>,
    pub notices: Vec<String>,
    pub complete: bool,
}

/// Source files and CUE sheets a folder groups into discs and programs at once.
pub const GROUPED_FILES: usize = 4096;

/// Lists one page of `path` in a single pass over its entries. Only names
/// are held, at most `limit` of each kind beyond the resume point, so a
/// directory of any size takes bounded memory. Links, junctions, hidden and
/// system entries are skipped as in `browse_while`, so no listing can cycle.
pub fn list_page(
    path: &Path,
    after: Option<&ListingCursor>,
    limit: usize,
    group_limit: Option<usize>,
    explicit: Option<&Path>,
    current: impl Fn() -> bool,
) -> Result<FolderListing> {
    let (dirs_after, files_after) = match after {
        None => (None, None),
        Some(ListingCursor::Dirs(name)) => (Some(name.as_str()), None),
        Some(ListingCursor::Files(name) | ListingCursor::AtFile(name)) => {
            (None, Some(name.as_str()))
        }
    };
    let listing_dirs = !matches!(
        after,
        Some(ListingCursor::Files(_) | ListingCursor::AtFile(_))
    );
    let mut dirs = Window::new(dirs_after, if listing_dirs { limit } else { 0 });
    let mut files = Window::new(files_after, limit);
    files.inclusive = matches!(after, Some(ListingCursor::AtFile(_)));
    let mut all_files: Option<Vec<PathBuf>> = Some(Vec::new());
    let mut notices = Vec::new();
    let mut complete = true;
    let mut visited = 0usize;
    for entry in fs::read_dir(path).with_context(|| format!("Cannot open {}", path.display()))? {
        visited += 1;
        if visited.is_multiple_of(256) {
            anyhow::ensure!(current(), crate::store::Canceled);
        }
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                notices.push(e.to_string());
                complete = false;
                continue;
            }
        };
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(e) => {
                notices.push(e.to_string());
                complete = false;
                continue;
            }
        };
        if kind.is_symlink() {
            continue;
        }
        let p = entry.path();
        if kind.is_dir() {
            if listing_dirs && !hidden(&entry) {
                dirs.offer(NameKey::new(folder_name(&p)), p);
            }
            continue;
        }
        if !kind.is_file() || group_limit.is_none() {
            continue;
        }
        if is_sheet(&p)
            || is_music_path(&p)
            || explicit.is_some_and(|file| crate::store::same_path(file, &p))
        {
            // A CUE and its image commonly have identical stems.
            files.offer(
                NameKey::new(entry.file_name().to_string_lossy().into_owned()),
                p.clone(),
            );
            if let Some(list) = &mut all_files {
                if list.len() < group_limit.unwrap_or_default() {
                    list.push(p);
                } else {
                    all_files = None;
                }
            }
        }
    }
    anyhow::ensure!(current(), crate::store::Canceled);
    let (dirs, more_dirs) = dirs.finish();
    let next_dir = more_dirs.then(|| dirs.last().map(|(key, _)| key.as_str().to_owned()));
    let files = (!more_dirs && group_limit.is_some()).then(|| match all_files {
        Some(all) if files_after.is_none() || files.inclusive => {
            let (sheets, audio) = all.into_iter().partition(|p| is_sheet(p));
            ListedFiles::All { audio, sheets }
        }
        _ => {
            let (page, more) = files.finish();
            let next = more
                .then(|| page.last().map(|(key, _)| key.as_str().to_owned()))
                .flatten();
            let (sheets, audio) = page
                .into_iter()
                .map(|(_, p)| p)
                .partition(|p: &PathBuf| is_sheet(p));
            ListedFiles::Page {
                audio,
                sheets,
                next,
            }
        }
    });
    Ok(FolderListing {
        dirs: dirs.into_iter().map(|(_, p)| p).collect(),
        next_dir: next_dir.flatten(),
        files,
        notices,
        complete,
    })
}

pub fn is_sheet(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("cue"))
}

/// The sources in `audio` referenced by any CUE sheet in `folder`,
/// as canonical paths. Every sheet is read in turn and only matches with
/// `audio` are kept, so a page of a folder with any number of sheets takes
/// memory bounded by the page, and no source claimed by a program is listed
/// again on its own.
pub fn claimed_sources(
    folder: &Path,
    audio: &[PathBuf],
    current: impl Fn() -> bool,
) -> Result<HashSet<PathBuf>> {
    let mut claimed = HashSet::new();
    if audio.is_empty() {
        return Ok(claimed);
    }
    let names: HashSet<String> = audio.iter().map(|p| name_key(p)).collect();
    let mut page: Option<HashSet<PathBuf>> = None;
    let mut reader = crate::cue::SheetReader::new(folder);
    let mut visited = 0usize;
    for entry in
        fs::read_dir(folder).with_context(|| format!("Cannot open {}", folder.display()))?
    {
        visited += 1;
        if visited.is_multiple_of(64) {
            anyhow::ensure!(current(), crate::store::Canceled);
        }
        let Ok(entry) = entry else { continue };
        let sheet = entry.path();
        if !is_sheet(&sheet) || !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(program) = reader.read(&sheet, &current) else {
            continue;
        };
        let mut sources: Vec<&Path> = program.tracks.iter().map(|t| t.source.as_path()).collect();
        sources.dedup();
        for source in sources {
            if !names.contains(&name_key(source)) {
                continue;
            }
            let Ok(key) = source.canonicalize() else {
                continue;
            };
            let page = page.get_or_insert_with(|| {
                audio.iter().filter_map(|p| p.canonicalize().ok()).collect()
            });
            if page.contains(&key) {
                claimed.insert(key);
            }
        }
    }
    anyhow::ensure!(current(), crate::store::Canceled);
    Ok(claimed)
}

fn name_key(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Orders paths by name as Explorer does, so `CD 2` precedes `CD 10`.
pub fn sort_by_name(paths: &mut [PathBuf], name: fn(&Path) -> String) {
    #[cfg(windows)]
    {
        let mut keyed: Vec<(Vec<u16>, PathBuf)> = paths
            .iter_mut()
            .map(|p| {
                let wide = name(p).encode_utf16().chain([0]).collect();
                (wide, std::mem::take(p))
            })
            .collect();
        keyed.sort_by(|(a, _), (b, _)| {
            use windows::{Win32::UI::Shell::StrCmpLogicalW, core::PCWSTR};
            // Both keys are NUL-terminated and outlive the call.
            let order = unsafe { StrCmpLogicalW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr())) };
            order.cmp(&0)
        });
        for (slot, (_, path)) in paths.iter_mut().zip(keyed) {
            *slot = path;
        }
    }
    #[cfg(not(windows))]
    paths.sort_by_cached_key(|p| name(p).to_lowercase());
}

/// Whether `path` is `root` or lies beneath it, ignoring case and trailing
/// separators as Windows does.
pub fn within(path: &Path, root: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    let (path, root) = (norm(path), norm(root));
    path == root
        || path
            .strip_prefix(&root)
            .is_some_and(|rest| rest.starts_with('\\'))
}

/// A short name for a folder; a drive root keeps its letter.
pub fn display_name(path: &Path) -> String {
    match path.file_name() {
        Some(n) => n.to_string_lossy().into_owned(),
        None => path
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_owned(),
    }
}

pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
