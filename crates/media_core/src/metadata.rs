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
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub number: Option<u32>,
    pub disc: Option<u32>,
    pub year: Option<u32>,
    pub cover: Option<Vec<u8>>,
}
struct Budget {
    file: File,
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
pub fn read_tags(path: &Path, cover: bool) -> io::Result<MediaTags> {
    const COVER_LIMIT: usize = 12 * 1024 * 1024;
    let reader = Budget {
        file: File::open(path)?,
        remaining: COVER_LIMIT + 256 * 1024,
    };
    let file = Probe::new(BufReader::new(reader))
        .guess_file_type()?
        .options(
            ParseOptions::new()
                .read_properties(false)
                .read_cover_art(cover),
        )
        .read()
        .map_err(|e| crate::invalid(e.to_string()))?;
    let mut tags = MediaTags::default();
    if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
        tags.title = tag.title().map(|v| v.into_owned());
        tags.album = tag.album().map(|v| v.into_owned());
        tags.artist = tag.artist().map(|v| v.trim().to_owned());
        tags.album_artist = tag
            .get_string(lofty::tag::ItemKey::AlbumArtist)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        tags.year = tag.date().map(|d| u32::from(d.year));
        tags.number = tag.track();
        tags.disc = tag.disk();
    }
    if cover {
        let mut pictures = file.tags().iter().flat_map(|t| t.pictures());
        tags.cover = pictures
            .clone()
            .find(|p| p.pic_type() == PictureType::CoverFront)
            .or_else(|| pictures.next())
            .filter(|p| p.data().len() <= COVER_LIMIT)
            .map(|p| p.data().to_vec());
    }
    Ok(tags)
}
