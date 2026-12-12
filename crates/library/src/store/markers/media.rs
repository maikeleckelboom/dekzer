//! Worker-owned pins for projecting and editing personal cue points.
use super::{FrameBinding, MarkerBinding};
use crate::{
    playback_reader::PlaybackReader,
    store::Locator,
    timeline::{FileChange, Segment, Source},
};
use anyhow::{Result, ensure};
use media_core::{AudioRevision, VerifiedSource};
use std::{
    collections::HashSet,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

struct Audio {
    pin: VerifiedSource,
    reader: PlaybackReader,
}

impl Audio {
    fn open(source: &Source, alive: &dyn Fn() -> bool) -> Result<Self> {
        ensure!(source.available, "Audio source unavailable");
        let pin = VerifiedSource::open_while(&source.path, alive)?;
        ensure!(
            pin.object() == source.object && source.unchanged(),
            "Playback source changed"
        );
        // Match the exact stream and trimmed frame count used by playback. Never trust a
        // timestamp-keyed preparation cache to describe a newly verified revision.
        let reader = PlaybackReader::from_file_while(
            &crate::library::Track::file(source.path.clone()),
            None,
            pin.reader()?,
            None,
            alive,
        )?;
        ensure!(
            reader.sample_rate() == source.rate
                && reader.frames() == source.frames
                && reader.stream_key == source.stream_key,
            "Playback timeline changed"
        );
        Ok(Self { pin, reader })
    }

    fn frames(&self, segment: &Segment) -> FrameBinding {
        let audio = self.pin.audio_revision();
        FrameBinding {
            scheme: audio.scheme().into(),
            audio: *audio.as_bytes(),
            stream: self.reader.stream_id(),
            rate: self.reader.sample_rate(),
            length: self.reader.frames(),
            first: segment.frames.start,
            end: segment.frames.end,
        }
    }
}

struct Sheet {
    pin: VerifiedSource,
    tracks: HashSet<Locator>,
}

impl Sheet {
    fn open(path: &Path, audio: &VerifiedSource, alive: &dyn Fn() -> bool) -> Result<Self> {
        let pin = VerifiedSource::open_bounded_while(path, crate::cue::MAX_SHEET_BYTES, alive)?;
        let program = crate::cue::SheetReader::new(path.parent().unwrap_or(Path::new("")))
            .read_from(
                path,
                pin.reader()?,
                |candidate| {
                    if crate::store::path_key(candidate) == crate::store::path_key(audio.path()) {
                        audio.reader()
                    } else {
                        Err(std::io::Error::other(
                            "CUE candidate differs from the playback source",
                        ))
                    }
                },
                alive,
            )?;
        Ok(Self {
            pin,
            tracks: program.tracks.iter().map(Locator::of).collect(),
        })
    }
}

/// Retain the verified destination through transport execution. On Windows both
/// leases exclude writes and replacement. No active playback callback needs to hash.
#[derive(Clone)]
pub struct MarkerLease(Arc<VerifiedMarker>);

struct VerifiedMarker {
    source: VerifiedSource,
    sheet: Option<VerifiedSource>,
    sheet_stamp: Option<crate::cache::Stamp>,
    frames: FrameBinding,
}

impl fmt::Debug for MarkerLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("MarkerLease")
            .field(&self.0.source.path())
            .finish()
    }
}
impl PartialEq for MarkerLease {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl MarkerLease {
    pub(super) fn verified(&self) -> &VerifiedSource {
        &self.0.source
    }
    pub fn sheet_identity(
        &self,
    ) -> (
        Option<crate::cache::Stamp>,
        Option<crate::store::NativeFile>,
    ) {
        (
            self.0.sheet_stamp.clone(),
            self.0.sheet.as_ref().and_then(|s| s.object()),
        )
    }

    pub fn reopen_reader(
        &self,
        source: &Source,
        current: &dyn Fn() -> bool,
    ) -> Result<PlaybackReader> {
        PlaybackReader::from_file_while(
            &crate::library::Track::file(source.path.clone()),
            None,
            self.0.source.reader()?,
            None,
            current,
        )
    }

    pub(super) fn audio(&self) -> AudioRevision {
        self.0.source.audio_revision()
    }

    pub(super) fn frames(&self) -> &FrameBinding {
        &self.0.frames
    }

    pub(super) fn open(
        segment: &Segment,
        binding: &MarkerBinding,
        alive: &dyn Fn() -> bool,
    ) -> Result<(Self, PlaybackReader)> {
        ensure!(
            binding.locator == Locator::of(&segment.track),
            "Cue point track changed"
        );
        let audio = Audio::open(&segment.source, alive)?;
        let frames = audio.frames(segment);
        ensure!(
            binding.source_change == segment.source_change
                && binding
                    .source_change
                    .is_none_or(|old| FileChange::read(&segment.source.path) == Some(old))
                && binding.frames.as_ref().is_none_or(|old| *old == frames),
            "Marker source or interval changed"
        );
        let sheet = segment
            .track
            .cue
            .as_ref()
            .map(|disc| -> Result<_> {
                let sheet = Sheet::open(&disc.sheet, &audio.pin, alive)?;
                ensure!(
                    sheet.tracks.contains(&binding.locator),
                    "CUE chapter changed"
                );
                Ok(sheet.pin)
            })
            .transpose()?;
        let lease = Self(Arc::new(VerifiedMarker {
            source: audio.pin,
            sheet_stamp: sheet
                .as_ref()
                .and_then(|s| crate::cache::Stamp::read(s.path())),
            sheet,
            frames,
        }));
        lease.validate(alive)?;
        Ok((lease, audio.reader))
    }

    pub(super) fn validate(&self, alive: &dyn Fn() -> bool) -> Result<()> {
        self.0.source.revalidate_while(alive)?;
        if let Some(sheet) = &self.0.sheet {
            sheet.revalidate_while(alive)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct ProgramMedia {
    audio: Option<(PathBuf, Result<Audio, String>)>,
    sheet: Option<(PathBuf, Result<Sheet, String>)>,
}

/// Contiguous chapters reuse the same pinned input or the same failure. Drop
/// the previous pin before opening the next physical file.
fn reuse<'a, T>(
    cache: &'a mut Option<(PathBuf, Result<T, String>)>,
    path: &Path,
    open: impl FnOnce() -> Result<T>,
) -> Result<&'a T> {
    if cache.as_ref().is_none_or(|(current, _)| current != path) {
        cache.take();
        *cache = Some((path.into(), open().map_err(|error| error.to_string())));
    }
    cache
        .as_ref()
        .unwrap()
        .1
        .as_ref()
        .map_err(|message| anyhow::anyhow!("{message}"))
}

impl ProgramMedia {
    pub(super) fn bind(
        &mut self,
        segment: &Segment,
        locator: &Locator,
        alive: &dyn Fn() -> bool,
    ) -> Result<(AudioRevision, FrameBinding)> {
        let audio = reuse(&mut self.audio, &segment.source.path, || {
            Audio::open(&segment.source, alive)
        })?;
        ensure!(
            segment
                .source_change
                .is_none_or(|old| FileChange::read(&segment.source.path) == Some(old)),
            "Playback source changed"
        );
        if let Some(disc) = &segment.track.cue {
            let sheet = reuse(&mut self.sheet, &disc.sheet, || {
                Sheet::open(&disc.sheet, &audio.pin, alive)
            })?;
            ensure!(sheet.tracks.contains(locator), "CUE chapter changed");
            sheet.pin.revalidate_while(alive)?;
        }
        audio.pin.revalidate_while(alive)?;
        Ok((audio.pin.audio_revision(), audio.frames(segment)))
    }
}
