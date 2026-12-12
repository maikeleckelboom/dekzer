//! Authored listening time. Frame zero is the decoder's trimmed source origin.
mod file_change;
use crate::{
    cache::{Cache, CueSource, Revision, Stamp},
    library::{DiscContext, Track, TrackList},
    playback_reader::{PlaybackReader, cue_tick_frame},
};
use anyhow::{Context, Result, ensure};
pub(crate) use file_change::FileChange;
use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const SECOND: u64 = 1_000_000_000;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProgramKind {
    Album,
    Cd,
    Disc,
    Recording,
    Other,
}
impl ProgramKind {
    fn of(track: &Track, has_sibling_disc: bool) -> Self {
        let anchor = track.cue.as_ref().map_or(&track.source, |d| &d.sheet);
        let folder = anchor
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str());
        if folder.is_some_and(|name| {
            release_structure::disc_folder(name).is_some() && release_structure::names_cd(name)
        }) || (track.cue.is_some()
            && anchor
                .file_stem()
                .and_then(|n| n.to_str())
                .is_some_and(release_structure::names_cd))
        {
            Self::Cd
        } else if track.cue.is_some() {
            Self::Recording
        } else if folder.is_some_and(|name| release_structure::disc_folder(name).is_some())
            || has_sibling_disc
            || track.disc_number.is_some_and(|n| n > 1)
        {
            Self::Disc
        } else if !track.album.trim().is_empty() {
            Self::Album
        } else {
            Self::Other
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Album => "Album",
            Self::Cd => "Full CD",
            Self::Disc => "Disc",
            Self::Recording => "Full Recording",
            Self::Other => "Full Program",
        }
    }
}

/// The larger waveform perspective, including the disabled state while a
/// known program is being resolved or could not be built.
#[derive(Clone, Copy, Debug)]
pub struct Overview {
    pub label: &'static str,
    pub enabled: bool,
}
impl Overview {
    pub fn for_track(track: &Track, program: Option<&Program>) -> Option<Self> {
        let kind = program.map_or_else(|| ProgramKind::of(track, false), |p| p.kind);
        let authored = track.cue.is_some();
        let enabled =
            program.is_some_and(|p| p.resolved_program && (authored || p.segments.len() > 1));
        let single = program.is_some_and(|p| p.resolved_program && p.segments.len() == 1);
        (enabled || authored || (!single && kind != ProgramKind::Other)).then_some(Self {
            label: kind.label(),
            enabled,
        })
    }

    pub fn unavailable_tip(self, reason: Option<&str>, checking: bool) -> String {
        let label = self.label;
        match reason {
            Some(reason) => format!("{label} timeline unavailable. {reason}"),
            None if checking => format!("Checking {label} timeline availability"),
            None => format!("{label} timeline unavailable"),
        }
    }
}
/// Nanoseconds from the start of a source to `frame`, rounded to nearest.
pub fn frame_nanos(frame: usize, rate: u32) -> u64 {
    ((frame as u128 * u128::from(SECOND) + u128::from(rate / 2)) / u128::from(rate)) as u64
}
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct Source {
    pub path: PathBuf,
    pub stamp: Stamp,
    pub object: Option<crate::store::NativeFile>,
    pub rate: u32,
    pub frames: usize,
    pub stream_key: Option<u32>,
    pub available: bool,
}

impl Source {
    pub fn playable(&self, track: &Track) -> Option<Range<usize>> {
        let cue = track.cue.as_ref();
        let first = cue.map_or(0, |d| cue_tick_frame(d.start_tick, self.rate));
        let end = cue
            .and_then(|d| d.end_tick)
            .map_or(self.frames, |e| cue_tick_frame(e, self.rate));
        (self.path == track.source && first < end && end <= self.frames).then_some(first..end)
    }

    pub fn unchanged(&self) -> bool {
        if !self.available {
            return Stamp::read(&self.path).is_none();
        }
        let Ok(file) = std::fs::File::open(&self.path) else {
            return false;
        };
        file.metadata()
            .ok()
            .and_then(|m| Stamp::from_metadata(&m))
            .as_ref()
            == Some(&self.stamp)
            && self
                .object
                .is_none_or(|known| crate::store::NativeFile::of(&file) == Some(known))
    }
}
#[derive(Clone, Debug)]
pub struct Segment {
    pub track: Arc<Track>,
    pub source: Arc<Source>,
    pub(crate) source_change: Option<FileChange>,
    pub frames: Range<usize>,
    /// Program time in nanoseconds.
    pub nanos: Range<u64>,
}
#[derive(Debug)]
pub struct RevisionChanged;
impl std::fmt::Display for RevisionChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Playback audio changed during preparation")
    }
}
impl std::error::Error for RevisionChanged {}

impl Segment {
    /// Protect a first, in-memory geometry prefix until the verified reader
    /// takes over. Never use this guard as a persistent revision or cache key.
    pub fn preview_guard(&self) -> Result<Option<std::fs::File>> {
        #[cfg(windows)]
        if let Some(change) = self.source_change {
            use std::os::windows::fs::OpenOptionsExt;
            let file = std::fs::File::options()
                .read(true)
                .share_mode(1) // FILE_SHARE_READ only, including across decoder opens.
                .open(&self.source.path)?;
            ensure!(
                FileChange::read(&self.source.path) == Some(change) && self.source.unchanged(),
                RevisionChanged
            );
            return Ok(Some(file));
        }
        Ok(None)
    }

    pub fn at(&self, frame: usize) -> u64 {
        self.nanos.start
            + (frame_nanos(
                frame.clamp(self.frames.start, self.frames.end),
                self.source.rate,
            ) - frame_nanos(self.frames.start, self.source.rate))
    }
    /// Program time at a fractional source `frame`, for positions between
    /// frames such as an interpolated playhead. Agrees with [`Self::at`] at
    /// whole frames to within a nanosecond.
    pub fn at_fractional(&self, frame: f64) -> f64 {
        let (start, end) = (self.frames.start as f64, self.frames.end as f64);
        self.nanos.start as f64
            + (frame.clamp(start, end) - start) * SECOND as f64 / f64::from(self.source.rate)
    }
    pub fn elapsed_frame(&self, elapsed: f64) -> usize {
        self.frames.start
            + ((elapsed.max(0.) * f64::from(self.source.rate)).round() as usize)
                .min(self.frames.len())
    }
    fn frame_at(&self, time: u64) -> usize {
        let ns = time - self.nanos.start + frame_nanos(self.frames.start, self.source.rate);
        // Invert round-to-nearest frame starts: choose the latest start <= ns.
        (((u128::from(ns) + 1) * u128::from(self.source.rate)
            - 1
            - u128::from(self.source.rate / 2))
            / u128::from(SECOND)) as usize
    }
}
#[derive(Clone, Debug)]
pub struct Program {
    pub segments: Vec<Segment>,
    /// Program length in nanoseconds.
    pub duration_nanos: u64,
    /// The program around the Track was resolved; false for the one-Track
    /// fallback.
    pub resolved_program: bool,
    pub limitation: Option<String>,
    pub sheet: Option<(PathBuf, Revision)>,
    kind: ProgramKind,
    watch: Vec<(PathBuf, Option<Stamp>)>,
}
impl Program {
    /// Directory and sheet discovery only know locators. Preserve the active
    /// queue Track when a program is discovered or reused across chapters.
    pub fn bind_queue_track(program: &mut Arc<Self>, index: usize, track: &Track) -> bool {
        if program.segments[index].track.library_id == track.library_id {
            return false;
        }
        let segment = &mut Arc::make_mut(program).segments[index];
        Arc::make_mut(&mut segment.track).library_id = track.library_id;
        true
    }

    pub fn index(&self, t: &Track) -> Option<usize> {
        self.segments
            .iter()
            .position(|s| s.track.source == t.source && s.track.cue == t.cue)
    }
    pub fn locate(&self, time: u64) -> Option<(usize, usize)> {
        let i = self.segments.partition_point(|s| s.nanos.end <= time);
        let seg = self.segments.get(i)?;
        Some((i, seg.frame_at(time)))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn resolve(
        track: &Arc<Track>,
        context: DiscContext,
        cache: Option<&Cache>,
    ) -> Result<Self> {
        Self::resolve_while(track, context, cache, &|| true)
    }
    pub fn resolve_while(
        track: &Arc<Track>,
        context: DiscContext,
        cache: Option<&Cache>,
        current: &dyn Fn() -> bool,
    ) -> Result<Self> {
        let mut watch = Vec::new();
        let mut fallback_sheet = None;
        let mut kind = ProgramKind::of(track, false);
        let program = (|| -> Result<Self> {
            ensure!(context.allows(track), "No program context");
            let (tracks, sheet): (TrackList, _) = if let Some(d) = &track.cue {
                let revision = Revision::read(&d.sheet);
                watch.push((d.sheet.clone(), revision.as_ref().map(|r| r.stamp.clone())));
                let revision = revision.context("CUE sheet unavailable")?;
                let list: TrackList = crate::cue::read(&d.sheet)?
                    .into_iter()
                    .map(Arc::new)
                    .collect();
                ensure!(
                    Revision::read(&d.sheet).as_ref() == Some(&revision),
                    "CUE sheet changed"
                );
                if list.iter().any(|t| t.same_item(track)) {
                    fallback_sheet = Some((d.sheet.clone(), revision.clone()));
                }
                (list, Some((d.sheet.clone(), revision)))
            } else {
                let local = crate::discovery::local_program(
                    track.source.parent().context("Missing folder")?,
                    track,
                    context,
                    cache,
                    current,
                )?;
                if let Some(actual) = local.tracks.iter().find(|t| t.same_item(track)) {
                    kind = ProgramKind::of(actual, local.has_sibling_disc);
                }
                (local.tracks, None)
            };
            for t in tracks.iter() {
                if watch.last().is_none_or(|(path, _)| path != &t.source) {
                    watch.push((t.source.clone(), Stamp::read(&t.source)));
                }
            }
            ensure!(
                !tracks.is_empty()
                    && (track.cue.is_some() || track.has_disc_context() || tracks.len() > 1),
                "No larger sequence was found"
            );
            ensure!(tracks.len() <= 256, "Program exceeds the overview limit");
            let mut p = Self::build(&tracks, sheet, cache, true, kind, current)?;
            let i = p
                .index(track)
                .context("Playing track differs from the current program")?;
            Arc::make_mut(&mut p.segments[i].track).library_id = track.library_id;
            Ok(p)
        })();
        let failure = match program {
            Ok(p) => return Ok(p),
            Err(e) => e,
        };
        let mut p = Self::build(
            std::slice::from_ref(track),
            fallback_sheet,
            cache,
            false,
            kind,
            current,
        )?;
        p.watch = watch;
        if context.allows(track) {
            p.limitation = Some(failure.to_string());
        }
        Ok(p)
    }
    fn build(
        tracks: &[Arc<Track>],
        sheet: Option<(PathBuf, Revision)>,
        cache: Option<&Cache>,
        resolved_program: bool,
        kind: ProgramKind,
        current: &dyn Fn() -> bool,
    ) -> Result<Self> {
        let mut sources = HashMap::<PathBuf, (Arc<Source>, Option<FileChange>)>::new();
        let mut segments = Vec::new();
        let mut duration = 0u64;
        for t in tracks {
            ensure!(current(), "Program preparation canceled");
            let (source, source_change) = match sources.get(&t.source) {
                Some(s) => s.clone(),
                None => {
                    let change = FileChange::read(&t.source);
                    let s = Arc::new(describe(&t.source, sheet.as_ref(), cache, current)?);
                    ensure!(
                        change == FileChange::read(&t.source),
                        "Media source changed"
                    );
                    sources.insert(t.source.clone(), (s.clone(), change));
                    (s, change)
                }
            };
            let frames = source.playable(t).context("Invalid chapter boundary")?;
            let start = duration;
            duration = duration
                .checked_add(
                    frame_nanos(frames.end, source.rate) - frame_nanos(frames.start, source.rate),
                )
                .context("Program duration overflow")?;
            segments.push(Segment {
                track: t.clone(),
                source,
                source_change,
                frames,
                nanos: start..duration,
            });
        }
        ensure!(duration > 0, "Empty program");
        Ok(Self {
            segments,
            duration_nanos: duration,
            resolved_program,
            limitation: None,
            sheet,
            kind,
            watch: Vec::new(),
        })
    }
    pub fn unchanged(&self) -> bool {
        if self.watch.iter().any(|(p, s)| Stamp::read(p) != *s) {
            return false;
        }
        if let Some((p, s)) = &self.sheet
            && Revision::read(p).as_ref() != Some(s)
        {
            return false;
        }
        let mut last = None;
        self.segments.iter().all(|seg| {
            if last == Some(&seg.source.path) {
                return true;
            }
            last = Some(&seg.source.path);
            seg.source.unchanged()
        })
    }
}
pub fn describe(
    path: &Path,
    sheet: Option<&(PathBuf, Revision)>,
    cache: Option<&Cache>,
    current: &dyn Fn() -> bool,
) -> Result<Source> {
    let source = if let Some(revision) = Revision::read(path) {
        let stamp = revision.stamp.clone();
        let reader = PlaybackReader::open_while(&Track::file(path.into()), None, current)?;
        let rate = reader.sample_rate();
        let frames = reader.frames();
        ensure!(
            reader.stamp.as_ref() == Some(&stamp)
                && reader.object == revision.object
                && Revision::read(path).as_ref() == Some(&revision),
            "Media source changed"
        );
        // Keep a verified length tied to the authored sheet revision for offline files.
        if let (Some(c), Some((p, s))) = (cache, sheet) {
            let known = CueSource {
                stamp: stamp.clone(),
                rate,
                frames,
                stream_key: reader.stream_key,
            };
            let _ = c.remember_cue_source(p, &s.stamp, path, &known);
        }
        Source {
            path: path.into(),
            stamp,
            object: reader.object,
            stream_key: reader.stream_key,
            rate,
            frames,
            available: true,
        }
    } else {
        let known = cache
            .zip(sheet)
            .and_then(|(c, (p, s))| c.cue_source(p, &s.stamp, path))
            .map(|known| Source {
                path: path.into(),
                stamp: known.stamp,
                object: None,
                stream_key: known.stream_key,
                rate: known.rate,
                frames: known.frames,
                available: false,
            });
        known.with_context(|| {
            format!(
                "Unknown duration for {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )
        })?
    };
    ensure!(
        (8000..=384000).contains(&source.rate)
            && source.frames > 0
            && source.frames as u128 * u128::from(SECOND) / u128::from(source.rate)
                < u128::from(u64::MAX),
        "Unsupported source duration"
    );
    Ok(source)
}

#[cfg(test)]
mod tests;
