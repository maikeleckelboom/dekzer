//! Resolve only corroborated, local single-image CUE references. Parsed FILE
//! paths remain authoritative for multi-file programs and explicit locations.
use crate::library::Track;
use anyhow::{Result, ensure};
use std::{
    collections::HashMap,
    fs,
    io::{self, Seek},
    path::{Path, PathBuf},
};

type SiblingNames = HashMap<(String, String), Option<PathBuf>>;

/// A directory listing is shared by all sheets in one visit and discarded
/// afterwards. Revisit the evidence on every new request, including warm reads.
pub(crate) struct SheetReader<'a> {
    folder: &'a Path,
    names: Option<SiblingNames>,
}

pub(crate) struct SheetProgram {
    pub tracks: Vec<Track>,
    pub notice: Option<String>,
}

impl<'a> SheetReader<'a> {
    pub fn new(folder: &'a Path) -> Self {
        Self {
            folder,
            names: None,
        }
    }

    pub fn read(&mut self, sheet: &Path, alive: &dyn Fn() -> bool) -> Result<SheetProgram> {
        self.read_from(
            sheet,
            fs::File::open(sheet)?,
            |candidate| fs::File::open(candidate),
            alive,
        )
    }

    pub fn read_from(
        &mut self,
        sheet: &Path,
        input: impl io::Read,
        mut open_candidate: impl FnMut(&Path) -> io::Result<fs::File>,
        alive: &dyn Fn() -> bool,
    ) -> Result<SheetProgram> {
        let super::Declared {
            mut tracks,
            local_image,
        } = super::read_declared(sheet, input)?;
        let notice = self.resolve(sheet, &mut tracks, local_image, &mut open_candidate, alive)?;
        Ok(SheetProgram { tracks, notice })
    }

    fn resolve(
        &mut self,
        sheet: &Path,
        tracks: &mut [Track],
        local_image: bool,
        open_candidate: &mut dyn FnMut(&Path) -> io::Result<fs::File>,
        alive: &dyn Fn() -> bool,
    ) -> Result<Option<String>> {
        let first = &tracks[0];
        let declared = &first.source;
        if first.album.trim().is_empty() || tracks.iter().any(|t| t.source != *declared) {
            return Ok(None);
        }
        let title_number = release_structure::disc_marker_number(&first.album);
        match fs::symlink_metadata(declared) {
            Ok(_) => {
                // In a flat folder an authored title marker and the image's
                // disc tag together identify the ordinal. A folder already
                // supplying it requires no extra tag read.
                if first.disc_number.is_none()
                    && let Some(number) = title_number
                    && let Ok(tags) = media_core::read_tags_while(declared, false, alive)
                    && tags.disc == Some(number)
                {
                    complete_disc_tags(tracks, &tags);
                }
                return Ok(None);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Ok(None),
        }
        // Never reinterpret a missing explicit subdirectory or an alternative
        // encoding. Preserve token boundaries and every letter and digit.
        if !local_image
            || declared.parent() != Some(self.folder)
            || !media_core::is_music_path(declared)
        {
            return Ok(None);
        }
        let Some((stem, ext)) = name_key(declared) else {
            return Ok(None);
        };
        let Some(sheet_key) = name_key(sheet) else {
            return Ok(None);
        };
        if stem != sheet_key.0 {
            return Ok(None);
        }
        if self.names.is_none() {
            self.names = Some(observe_names(self.folder, alive)?);
        }
        let names = self.names.as_ref().unwrap();
        let Some(candidate) = names.get(&(stem, ext)) else {
            return Ok(None);
        };
        let Some(candidate) = candidate
            .as_deref()
            .filter(|_| names.get(&sheet_key).and_then(Option::as_deref) == Some(sheet))
        else {
            return Ok(Some(
                "The CUE reference lacks a unique local audio file and sheet".into(),
            ));
        };
        let mut file = match open_candidate(candidate) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let Ok(tags) = file
            .try_clone()
            .and_then(|reader| media_core::read_tags_from_file_while(reader, false, alive))
        else {
            return Ok(None);
        };
        if !confirms_recording(first, sheet, title_number, &tags) {
            return Ok(Some(
                "The filename match lacks corroborating recording tags".into(),
            ));
        }
        if !file
            .rewind()
            .and_then(|()| fits_timeline(file, tracks, alive))
            .unwrap_or(false)
        {
            return Ok(Some(
                "The recording timeline could not confirm the chapter boundaries".into(),
            ));
        }
        if !matches!(fs::symlink_metadata(declared), Err(e) if e.kind() == io::ErrorKind::NotFound)
        {
            return Ok(None);
        }
        let notice = format!(
            "Matched missing FILE {} to {} using its filename and recording tags",
            crate::library::folder_name(declared),
            crate::library::folder_name(candidate),
        );
        for t in tracks.iter_mut() {
            candidate.clone_into(&mut t.source);
        }
        complete_disc_tags(tracks, &tags);
        Ok(Some(notice))
    }
}

/// A label in the recording corroborates the filename observations. Conflicting
/// credits or disc ordinals veto recovery even when the titles match.
fn confirms_recording(
    track: &Track,
    sheet: &Path,
    title_number: Option<u32>,
    tags: &media_core::MediaTags,
) -> bool {
    let title = track.album.trim();
    // Some sheets give a filename as TITLE, including the original suffix.
    let title = title
        .rsplit_once('.')
        .and_then(|(name, suffix)| {
            track
                .source
                .extension()?
                .eq_ignore_ascii_case(suffix)
                .then_some(name)
        })
        .unwrap_or(title);
    let title_agrees = tags
        .title
        .as_deref()
        .is_some_and(|tag| tag.trim().eq_ignore_ascii_case(title));
    let credit_conflicts = track
        .album_artist
        .as_deref()
        .zip(tags.artist.as_deref())
        .is_some_and(|(a, b)| !a.trim().eq_ignore_ascii_case(b.trim()));
    let mut ordinals = [
        title_number,
        track.disc_number,
        tags.disc,
        release_structure::disc_marker_number(&crate::library::name(sheet)),
    ]
    .into_iter()
    .flatten();
    let disc_conflicts = ordinals.next().is_some_and(|n| ordinals.any(|m| n != m));
    title_agrees && !credit_conflicts && !disc_conflicts
}

/// Rebinding an absent FILE warrants a stronger check than ordinary
/// discovery. Use the selected stream's declared or already measured length.
fn fits_timeline(file: fs::File, tracks: &[Track], alive: &dyn Fn() -> bool) -> io::Result<bool> {
    let source = media_core::MediaSource::from_file_while(file, alive)?;
    let reader = source.select_with_cache(
        None,
        Some(crate::playback_reader::preparation_cache()),
        alive,
    )?;
    let Some(frames) = reader.length().exact() else {
        return Ok(false);
    };
    let mut previous = None;
    Ok(tracks.iter().all(|track| {
        let start = crate::playback_reader::cue_tick_frame(
            track.cue.as_ref().unwrap().start_tick,
            reader.sample_rate(),
        ) as u64;
        let ordered = previous.is_none_or(|last| last < start);
        previous = Some(start);
        ordered && start < frames
    }))
}

fn complete_disc_tags(tracks: &mut [Track], tags: &media_core::MediaTags) {
    for track in tracks {
        track.disc_number = track.disc_number.or(tags.disc);
        track.year = track.year.or(tags.year);
    }
}

fn name_key(path: &Path) -> Option<(String, String)> {
    let stem = path
        .file_stem()?
        .to_str()?
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ");
    (!stem.is_empty()).then_some((stem, path.extension()?.to_str()?.to_ascii_lowercase()))
}

fn observe_names(folder: &Path, alive: &dyn Fn() -> bool) -> Result<SiblingNames> {
    const MAX_ENTRIES: usize = 4096;
    let mut names = HashMap::new();
    let dir = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    for (index, entry) in fs::read_dir(dir)?.enumerate() {
        ensure!(alive(), crate::store::Canceled);
        if index == MAX_ENTRIES {
            // A partial survey cannot establish uniqueness.
            return Ok(HashMap::new());
        }
        let entry = entry?;
        let path = folder.join(entry.file_name());
        if (media_core::is_music_path(&path) || crate::library::is_sheet(&path))
            && let Some(key) = name_key(&path)
        {
            let file = entry.file_type()?.is_file().then_some(path);
            names
                .entry(key)
                .and_modify(|previous| *previous = None)
                .or_insert(file);
        }
    }
    Ok(names)
}
