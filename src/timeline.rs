//! Authored listening time. Frame zero is the decoder's trimmed source origin.
mod file_change;
use crate::{
    cache::{Cache, Revision, Stamp},
    library::{DiscContext, Track, TrackList},
    playback_reader::{PlaybackReader, disc_frame},
};
use anyhow::{Context, Result, ensure};
pub(crate) use file_change::FileChange;
use kira::sound::streaming::Decoder;
use rusqlite::params;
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
        let anchor = track.disc.as_ref().map_or(&track.source, |d| &d.sheet);
        let folder = anchor
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str());
        if folder.is_some_and(|name| {
            crate::release::disc_folder(name).is_some() && crate::release::names_cd(name)
        }) || (track.disc.is_some()
            && anchor
                .file_stem()
                .and_then(|n| n.to_str())
                .is_some_and(crate::release::names_cd))
        {
            Self::Cd
        } else if track.disc.is_some() {
            Self::Recording
        } else if folder.is_some_and(|name| crate::release::disc_folder(name).is_some())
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
        let authored = track.disc.is_some();
        let enabled = program.is_some_and(|p| p.full_cd && (authored || p.segments.len() > 1));
        let single = program.is_some_and(|p| p.full_cd && p.segments.len() == 1);
        (enabled || authored || (!single && kind != ProgramKind::Other)).then_some(Self {
            label: kind.label(),
            enabled,
        })
    }

    pub fn unavailable_tip(self, reason: Option<&str>, checking: bool) -> String {
        let label = self.label;
        match reason {
            Some(reason) => format!("{label} timeline unavailable · {reason}"),
            None if checking => format!("Checking {label} timeline availability"),
            None => format!("{label} timeline unavailable"),
        }
    }
}
pub fn frame_time(frame: usize, rate: u32) -> u64 {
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
        let disc = track.disc.as_ref();
        let first = disc.map_or(0, |d| disc_frame(d.start, self.rate));
        let end = disc
            .and_then(|d| d.end)
            .map_or(self.frames, |e| disc_frame(e, self.rate));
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
    pub time: Range<u64>,
}
impl Segment {
    pub fn timeline_label(&self) -> String {
        let start = crate::library::clock(self.time.start as f64 / SECOND as f64);
        let end = crate::library::clock(self.time.end as f64 / SECOND as f64);
        let mut label = match self.track.display_number() {
            Some(n) => format!("{n:02} · {}", self.track.title),
            None => self.track.title.clone(),
        };
        label.push_str(&format!(" · {start}–{end}"));
        if !self.source.available {
            label.push_str(" · Source file unavailable");
        }
        label
    }

    pub fn at(&self, frame: usize) -> u64 {
        self.time.start
            + (frame_time(
                frame.clamp(self.frames.start, self.frames.end),
                self.source.rate,
            ) - frame_time(self.frames.start, self.source.rate))
    }
    /// Program time at a fractional source `frame`, for positions between
    /// frames such as an interpolated playhead. Agrees with [`Self::at`] at
    /// whole frames to within a nanosecond.
    pub fn at_fractional(&self, frame: f64) -> f64 {
        let (start, end) = (self.frames.start as f64, self.frames.end as f64);
        self.time.start as f64
            + (frame.clamp(start, end) - start) * SECOND as f64 / f64::from(self.source.rate)
    }
    pub fn elapsed_frame(&self, elapsed: f64) -> usize {
        self.frames.start
            + ((elapsed.max(0.) * f64::from(self.source.rate)).round() as usize)
                .min(self.frames.len())
    }
    fn frame_at(&self, time: u64) -> usize {
        let ns = time - self.time.start + frame_time(self.frames.start, self.source.rate);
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
    pub duration: u64,
    pub full_cd: bool,
    pub limitation: Option<String>,
    pub sheet: Option<(PathBuf, Revision)>,
    kind: ProgramKind,
    watch: Vec<(PathBuf, Option<Stamp>)>,
}
impl Program {
    /// Directory and sheet discovery only know locators. Preserve the active
    /// queue recording when a program is discovered or reused across chapters.
    pub(crate) fn bind_queue_recording(
        program: &mut Arc<Self>,
        index: usize,
        track: &Track,
    ) -> bool {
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
            .position(|s| s.track.source == t.source && s.track.disc == t.disc)
    }
    pub fn locate(&self, time: u64) -> Option<(usize, usize)> {
        let i = self.segments.partition_point(|s| s.time.end <= time);
        let seg = self.segments.get(i)?;
        Some((i, seg.frame_at(time)))
    }
    #[cfg(test)]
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
            let (tracks, sheet): (TrackList, _) = if let Some(d) = &track.disc {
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
                    && (track.disc.is_some() || track.has_disc_context() || tracks.len() > 1),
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
        full_cd: bool,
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
                    frame_time(frames.end, source.rate) - frame_time(frames.start, source.rate),
                )
                .context("Program duration overflow")?;
            segments.push(Segment {
                track: t.clone(),
                source,
                source_change,
                frames,
                time: start..duration,
            });
        }
        ensure!(duration > 0, "Empty program");
        Ok(Self {
            segments,
            duration,
            full_cd,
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
pub(crate) fn describe(
    path: &Path,
    sheet: Option<&(PathBuf, Revision)>,
    cache: Option<&Cache>,
    current: &dyn Fn() -> bool,
) -> Result<Source> {
    let key = path.as_os_str().as_encoded_bytes();
    let source = if let Some(revision) = Revision::read(path) {
        let stamp = revision.stamp.clone();
        let reader = PlaybackReader::open_while(&Track::file(path.into()), None, current)?;
        let rate = reader.sample_rate();
        let frames = reader.num_frames();
        ensure!(
            reader.stamp.as_ref() == Some(&stamp)
                && reader.object == revision.object
                && Revision::read(path).as_ref() == Some(&revision),
            "Media source changed"
        );
        // Keep a verified length tied to the authored sheet revision for offline files.
        if let (Some(c), Some((p, s))) = (cache, sheet) {
            let _ = c.0.execute(
                "INSERT OR REPLACE INTO disc_sources(sheet,sheet_bytes,sheet_modified,path,bytes,modified,rate,frames,stream) VALUES(?,?,?,?,?,?,?,?,?)",
                params![
                    p.as_os_str().as_encoded_bytes(),
                    s.stamp.bytes,
                    s.stamp.modified,
                    key,
                    stamp.bytes,
                    stamp.modified,
                    rate,
                    frames as i64,
                    reader.stream_key
                ],
            );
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
        let known=cache.zip(sheet).and_then(|(c,(p,s))|c.0.query_row(
            "SELECT bytes,modified,rate,frames,stream FROM disc_sources WHERE sheet=? AND sheet_bytes=? AND sheet_modified=? AND path=?",
            params![p.as_os_str().as_encoded_bytes(),s.stamp.bytes,s.stamp.modified,key],|r|Ok(Source{path:path.into(),stamp:Stamp{bytes:r.get(0)?,modified:r.get(1)?},object:None,stream_key:r.get(4)?,rate:r.get(2)?,frames:r.get::<_,i64>(3)? as usize,available:false})).ok());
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
