//! Verify each distinct physical source and derive member intervals on its selected stream.
use super::PAGE;
use analysis_core::{BoundSource, CueSpan, Member, Output, ResolvedMember, Scope};
use anyhow::{Result, ensure};
use media_core::VerifiedSource;
use rusqlite::Connection;
use std::{collections::HashSet, io, path::Path};

#[derive(Clone, Debug)]
pub(crate) enum BindingIssue {
    Unavailable(String),
    Outdated(String),
    Failed(String),
}

impl std::fmt::Display for BindingIssue {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(self.detail())
    }
}

impl std::error::Error for BindingIssue {}

impl BindingIssue {
    fn detail(&self) -> &str {
        match self {
            Self::Unavailable(s) | Self::Outdated(s) | Self::Failed(s) => s,
        }
    }

    fn member(&self, recording: i64) -> ResolvedMember {
        // A filesystem diagnostic can include a very long path.
        let detail = self.detail();
        let detail = detail[..detail.floor_char_boundary(detail.len().min(4096))].to_owned();
        match self {
            Self::Unavailable(_) => ResolvedMember::Unavailable { recording, detail },
            Self::Outdated(_) => ResolvedMember::Outdated { recording, detail },
            Self::Failed(_) => ResolvedMember::Failed { recording, detail },
        }
    }
    fn io(error: anyhow::Error) -> Self {
        if let Some(io) = error.downcast_ref::<io::Error>()
            && (matches!(
                io.kind(),
                io::ErrorKind::NotFound
                    | io::ErrorKind::PermissionDenied
                    | io::ErrorKind::WouldBlock
            ) || matches!(io.raw_os_error(), Some(21 | 32 | 33)))
        {
            return Self::Unavailable(error.to_string());
        }
        Self::Failed(error.to_string())
    }
}

type Binding<T> = std::result::Result<T, BindingIssue>;
type Chapter = (String, i64, u64, Option<u64>);

struct Stream {
    verified: VerifiedSource,
    binding: BoundSource,
}

struct Locator {
    recording: i64,
    source: Option<i64>,
    path: Option<String>,
    audio: Option<[u8; 32]>,
    scheme: Option<String>,
    anchor: Option<i64>,
    sheet: Option<String>,
    sheet_revision: Option<[u8; 32]>,
    part: Option<i64>,
    start: Option<u64>,
    end: Option<u64>,
    available: bool,
    registered: bool,
    container: Option<[u8; 32]>,
}
impl Locator {
    fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let tick = |index| -> rusqlite::Result<Option<u64>> {
            r.get::<_, Option<i64>>(index)?
                .map(|n| {
                    u64::try_from(n).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, n))
                })
                .transpose()
        };
        Ok(Self {
            recording: r.get(0)?,
            source: r.get(1)?,
            path: r.get(2)?,
            audio: r.get(3)?,
            scheme: r.get(4)?,
            anchor: r.get(5)?,
            sheet: r.get(6)?,
            sheet_revision: r.get(7)?,
            part: r.get(8)?,
            start: tick(9)?,
            end: tick(10)?,
            available: r.get(11)?,
            registered: r.get(13)?,
            container: r.get(12)?,
        })
    }

    fn bind_source(&self, alive: &dyn Fn() -> bool) -> Binding<Stream> {
        if self.container.is_none() && self.audio.is_none() {
            return Err(BindingIssue::Outdated(
                "The catalog has no verified media revision for the track. Rescan the collection."
                    .into(),
            ));
        }
        crate::diagnostics::stage(
            crate::diagnostics::begin_stage(),
            "analysis_source_bind",
            1,
            0,
        );
        let path = Path::new(self.path.as_deref().unwrap());
        let source =
            VerifiedSource::open_while(path, alive).map_err(|e| BindingIssue::io(e.into()))?;
        let audio = source.audio_revision();
        let equivalent_audio = self.scheme.as_deref() == Some(audio.scheme())
            && self.audio.as_ref() == Some(audio.as_bytes());
        if self.container.as_ref() != Some(source.revision().as_bytes()) && !equivalent_audio {
            return Err(BindingIssue::Outdated(
                "Audio source differs from its indexed revision. Rescan the collection.".into(),
            ));
        }
        let binding = BoundSource::from_verified(&source, None, alive).map_err(BindingIssue::io)?;
        Ok(Stream {
            verified: source,
            binding,
        })
    }

    fn bind_sheet(
        &self,
        audio: &VerifiedSource,
        alive: &dyn Fn() -> bool,
    ) -> Binding<HashSet<Chapter>> {
        let sheet = Path::new(self.sheet.as_deref().unwrap());
        let verified =
            VerifiedSource::open_while(sheet, alive).map_err(|e| BindingIssue::io(e.into()))?;
        if self.sheet_revision.as_ref() != Some(verified.revision().as_bytes()) {
            return Err(BindingIssue::Outdated(
                "CUE sheet differs from its indexed revision. Rescan the collection.".into(),
            ));
        }
        let program = crate::cue::SheetReader::new(sheet.parent().unwrap_or(Path::new("")))
            .read_from(
                sheet,
                verified.reader().map_err(|e| BindingIssue::io(e.into()))?,
                |candidate| {
                    if crate::store::path_key(candidate) != crate::store::path_key(audio.path()) {
                        return Err(io::Error::new(
                            io::ErrorKind::NotFound,
                            "CUE candidate differs from the indexed track",
                        ));
                    }
                    audio.reader()
                },
                alive,
            )
            .map_err(BindingIssue::io)?;
        let mut next = 0;
        let mut chapters = HashSet::new();
        for row in program.tracks.into_iter().rev() {
            let d = row.disc.expect("parsed CUE track");
            let part = if d.number == 0 {
                -next
            } else {
                next = i64::from(d.number);
                next
            };
            chapters.insert((crate::store::path_key(&row.source), part, d.start, d.end));
        }
        verified
            .revalidate_while(alive)
            .map_err(|e| BindingIssue::io(e.into()))?;
        Ok(chapters)
    }
}

#[derive(Default)]
pub(crate) struct Bindings {
    source: Option<(i64, Binding<Stream>)>,
    sheet: Option<(i64, Binding<HashSet<Chapter>>)>,
}

impl Bindings {
    /// Playback uses the same indexed audio and CUE verifier as explicit preparation.
    pub(crate) fn playback_target(
        &mut self,
        row: &crate::store::Row,
        alive: &dyn Fn() -> bool,
    ) -> Result<(analysis_core::Target, &VerifiedSource, &BoundSource)> {
        let disc = row.track.disc.as_ref();
        let locator = Locator {
            recording: row.id.get(),
            source: Some(row.source_id),
            path: row.track.source.to_str().map(str::to_owned),
            audio: row.audio,
            scheme: row.audio_scheme.clone(),
            anchor: Some(row.anchor_id),
            sheet: disc.and_then(|disc| disc.sheet.to_str()).map(str::to_owned),
            sheet_revision: row.sheet_revision,
            part: Some(row.part),
            start: disc.map(|disc| disc.start),
            end: disc.and_then(|disc| disc.end),
            available: row.available,
            registered: row.registered_id().is_some(),
            container: row.container,
        };
        ensure!(
            locator.path.is_some() && (disc.is_none() || locator.sheet.is_some()),
            "Invalid catalog path"
        );
        let target = self.target(
            &locator,
            &Scope::Track(row.id.get()),
            Output::WaveformOverview,
            alive,
        )?;
        let source = self
            .source
            .as_ref()
            .unwrap()
            .1
            .as_ref()
            .map_err(Clone::clone)?;
        Ok((target, &source.verified, &source.binding))
    }

    fn target(
        &mut self,
        row: &Locator,
        scope: &Scope,
        output: Output,
        alive: &dyn Fn() -> bool,
    ) -> Binding<analysis_core::Target> {
        let Some(id) = row.source else {
            return Err(BindingIssue::Failed("No such track in this catalog".into()));
        };
        if !row.registered {
            return Err(BindingIssue::Unavailable(
                "Register this track in the Library to prepare it".into(),
            ));
        }
        if !row.available {
            return Err(BindingIssue::Unavailable(
                "Track or audio source is unavailable in the catalog".into(),
            ));
        }
        if self
            .source
            .as_ref()
            .is_none_or(|(current, _)| *current != id)
        {
            self.source = Some((id, row.bind_source(alive)));
        }
        let source = self
            .source
            .as_ref()
            .unwrap()
            .1
            .as_ref()
            .map_err(Clone::clone)?;
        if let Some(start) = row.start {
            let anchor = row.anchor.unwrap();
            if self
                .sheet
                .as_ref()
                .is_none_or(|(current, _)| *current != anchor)
            {
                self.sheet = Some((anchor, row.bind_sheet(&source.verified, alive)));
            }
            let chapters = self
                .sheet
                .as_ref()
                .unwrap()
                .1
                .as_ref()
                .map_err(Clone::clone)?;
            if !chapters.contains(&(
                crate::store::path_key(Path::new(row.path.as_deref().unwrap())),
                row.part.unwrap(),
                start,
                row.end,
            )) {
                return Err(BindingIssue::Outdated(
                    "Track boundaries or audio source no longer match the CUE sheet".into(),
                ));
            }
        }
        let mut target = source
            .binding
            .target(CueSpan {
                start: row.start.unwrap_or(0),
                end: row.end,
            })
            .map_err(BindingIssue::io)?;
        if let Scope::Region { first, end, .. } = scope {
            let chapter = target.interval();
            if first >= end || *end > chapter.end - chapter.start {
                return Err(BindingIssue::Failed(
                    "Region exceeds the track's timeline".into(),
                ));
            }
            // Both sums are now bounded by chapter.end.
            target = source
                .binding
                .frames(chapter.start + first, chapter.start + end)
                .map_err(BindingIssue::io)?;
        }
        output.validate(&target).map_err(BindingIssue::io)?;
        Ok(target)
    }
}

pub(super) fn resolve(
    db: &Connection,
    scope: &Scope,
    output: Output,
    alive: &dyn Fn() -> bool,
    reuse: impl Fn(&[(i64, analysis_core::CatalogPreview)]) -> Result<Vec<i64>>,
    mut publish: impl FnMut(&[ResolvedMember]) -> Result<()>,
) -> Result<()> {
    let mut stmt = db.prepare(
        "SELECT recording,source,source_path,verified_audio,audio_scheme,
        anchor,sheet_path,sheet_revision,part,first_tick,last_tick,available,source_revision,registered FROM temp.locators
        ORDER BY source,anchor,recording",
    )?;
    let mut bindings = Bindings::default();
    let mut rows = stmt.query([])?;
    loop {
        let mut locators = Vec::with_capacity(PAGE);
        let mut observed = Vec::new();
        while locators.len() < PAGE
            && let Some(row) = rows.next()?
        {
            ensure!(alive(), "Analysis resolution interrupted");
            let row = Locator::row(row)?;
            if row.registered
                && row.available
                && !matches!(scope, Scope::Region { .. })
                && output != Output::RegionalStems
                && let (Some(scheme), Some(audio)) = (&row.scheme, row.audio)
            {
                observed.push((
                    row.recording,
                    analysis_core::CatalogPreview::new(
                        scheme,
                        audio,
                        CueSpan {
                            start: row.start.unwrap_or(0),
                            end: row.end,
                        },
                    ),
                ));
            }
            locators.push(row);
        }
        if locators.is_empty() {
            break;
        }
        let reused: HashSet<_> = reuse(&observed)?.into_iter().collect();
        if !reused.is_empty() {
            crate::diagnostics::stage(
                crate::diagnostics::begin_stage(),
                "analysis_retained_members",
                reused.len() as u64,
                0,
            );
        }
        let mut page = Vec::new();
        for row in locators {
            if reused.contains(&row.recording) {
                continue;
            }
            ensure!(alive(), "Analysis resolution interrupted");
            let member = match bindings.target(&row, scope, output, alive) {
                Ok(target) => ResolvedMember::Bound(Member {
                    recording: row.recording,
                    target,
                }),
                Err(issue) => issue.member(row.recording),
            };
            page.push(member);
        }
        if !page.is_empty() {
            publish(&page)?;
        }
    }
    Ok(())
}
