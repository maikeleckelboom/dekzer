//! Optional descriptive tags and embedded artwork. Tag parser failures never
//! alter the selected decoder or presentation timeline.
use lofty::{config::ParseOptions, picture::PictureType, prelude::*, probe::Probe};
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

#[derive(Default, Debug)]
pub struct MediaTags {
    pub title: Option<String>,
    pub initial_key: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub artist_values: Vec<String>,
    pub album_artist_values: Vec<String>,
    pub album: Option<String>,
    pub number: Option<u32>,
    pub disc: Option<u32>,
    pub year: Option<u32>,
    pub embedded_picture: Option<Vec<u8>>,
}
struct Budget {
    file: crate::input::Input,
    remaining: usize,
}
impl Read for Budget {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 && !buf.is_empty() {
            return Err(crate::invalid("Tag read budget exhausted"));
        }
        let count = buf.len().min(self.remaining);
        let n = self.file.read(&mut buf[..count])?;
        self.remaining -= n;
        Ok(n)
    }
}
impl Seek for Budget {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}
pub fn read_tags(path: &Path, pictures: bool) -> io::Result<MediaTags> {
    read_tags_while(path, pictures, &|| true)
}
pub fn read_tags_while(
    path: &Path,
    pictures: bool,
    alive: &dyn Fn() -> bool,
) -> io::Result<MediaTags> {
    crate::check_active(alive)?;
    read_tags_from_file_while(File::open(path)?, pictures, alive)
}

/// Read descriptive tags from the caller's opened source or verified snapshot.
pub fn read_tags_from_file_while(
    mut file: File,
    pictures: bool,
    alive: &dyn Fn() -> bool,
) -> io::Result<MediaTags> {
    crate::input::run(alive, || {
        file.rewind()?;
        read(file, pictures)
    })
}

fn read(file: File, pictures: bool) -> io::Result<MediaTags> {
    const PICTURE_LIMIT: usize = 12 * 1024 * 1024;
    let reader = Budget {
        file: crate::input::Input(file),
        remaining: PICTURE_LIMIT + 256 * 1024,
    };
    let probe = Probe::new(BufReader::new(reader)).guess_file_type()?;
    if probe.file_type().is_none() {
        return Err(crate::unsupported("No tag reader for this format"));
    }
    let file = probe
        .options(
            ParseOptions::new()
                .read_properties(false)
                .read_cover_art(pictures),
        )
        .read()
        .map_err(|e| crate::invalid(e.to_string()))?;
    let mut tags = MediaTags::default();
    if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
        tags.initial_key = tag
            .get_string(ItemKey::InitialKey)
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.len() <= 64 && !v.chars().any(char::is_control))
            .map(str::to_owned);
        tags.title = tag.title().map(|v| v.into_owned());
        tags.album = tag.album().map(|v| v.into_owned());
        tags.artist_values = tag
            .get_strings(ItemKey::TrackArtist)
            .map(str::to_owned)
            .collect();
        tags.album_artist_values = tag
            .get_strings(ItemKey::AlbumArtist)
            .map(str::to_owned)
            .collect();
        tags.finish_credits();
        tags.year = tag.date().map(|d| u32::from(d.year));
        tags.number = tag.track();
        tags.disc = tag.disk();
    }
    if pictures {
        let mut pictures = file.tags().iter().flat_map(|t| t.pictures());
        tags.embedded_picture = pictures
            .clone()
            .find(|p| p.pic_type() == PictureType::CoverFront)
            .or_else(|| pictures.next())
            .filter(|p| p.data().len() <= PICTURE_LIMIT)
            .map(|p| p.data().to_vec());
    }
    Ok(tags)
}

impl MediaTags {
    // Repeated tags supply order but no printed joining phrase.
    fn finish_credits(&mut self) {
        fn finish(values: &mut Vec<String>) -> Option<String> {
            match values.len() {
                0 => None,
                1 => values.pop(),
                _ => Some(values.join("; ")),
            }
        }
        self.artist = finish(&mut self.artist_values);
        self.album_artist = finish(&mut self.album_artist_values);
    }
}

impl crate::MediaSource {
    /// Native FLAC already supplies its Vorbis comments while probing.
    /// Other containers may need a separate descriptive tag reader.
    pub fn probed_tags(&mut self) -> Option<MediaTags> {
        use symphonia::core::meta::StandardTag::*;
        let crate::Source::Standard(s) = &mut self.inner else {
            return None;
        };
        if s.container() != "flac" {
            return None;
        }
        let metadata = s.reader.metadata();
        let revision = metadata.current()?;
        if !metadata.is_latest() {
            return None;
        }
        let mut result = MediaTags::default();
        for tag in revision
            .media
            .tags
            .iter()
            .filter_map(|tag| tag.std.as_ref())
        {
            match tag {
                TrackTitle(v) => {
                    result.title.get_or_insert_with(|| v.to_string());
                }
                Album(v) => {
                    result.album.get_or_insert_with(|| v.to_string());
                }
                Artist(v) => {
                    result.artist_values.push(v.to_string());
                }
                AlbumArtist(v) => {
                    result.album_artist_values.push(v.to_string());
                }
                TrackNumber(n) => {
                    result.number = result.number.or((*n).try_into().ok());
                }
                DiscNumber(n) => {
                    result.disc = result.disc.or((*n).try_into().ok());
                }
                RecordingDate(v) | ReleaseDate(v) => {
                    result.year = result.year.or_else(|| v.get(..4)?.parse().ok());
                }
                _ => {}
            }
        }
        result.finish_credits();
        Some(result)
    }
}
