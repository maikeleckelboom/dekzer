//! Personal musical interpretations use the same media and CUE lease as cue points.
use super::{Locator, MarkerBinding, MarkerLease, Segment, Store, TrackId, media::ProgramMedia};
use crate::store::Direction;
use analysis_core::{
    Coordinator, Target, TrackSummary,
    musical::{Analysis, Corrections, Frame},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::path::Path;

// Keep the verified stream dimensions with the personal edit. Never require
// a machine product (or its job) to identify an authored interpretation.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    stream: (u32, u32, u64),
    #[serde(flatten)]
    edits: Corrections,
}

#[derive(Clone, Debug)]
pub struct Interpretation {
    pub target: Target,
    pub automatic: Option<Analysis>,
    pub embedded_key: Option<String>,
    pub corrections: Corrections,
    pub suspended: bool,
    registered: bool,
    identity: [u8; 32],
    owner: Option<Owner>,
}

impl Interpretation {
    /// Stable source and chapter identity across playback occurrences and producer revisions.
    pub fn binding(&self) -> [u8; 32] {
        self.identity
    }

    pub fn preparation(&self) -> Option<analysis_core::TrackKey> {
        if !self.registered
            || self.automatic.is_some()
            || (self.corrections.grid.is_some() && self.corrections.key.is_some())
        {
            return None;
        }
        let owner = self.owner.as_ref()?;
        Some(analysis_core::TrackKey {
            catalog: owner.binding.catalog,
            track: owner.track.get(),
        })
    }

    pub fn timeline(&self) -> Option<&analysis_core::musical::Timeline> {
        self.corrections
            .grid
            .as_ref()
            .or_else(|| self.automatic.as_ref().map(|a| &a.timeline))
    }

    pub fn extent(&self) -> std::ops::Range<Frame> {
        let range = self.target.interval();
        Frame(range.start)..Frame(range.end)
    }
}

#[derive(Clone, Debug)]
struct Owner {
    segment: Segment,
    binding: MarkerBinding,
    track: TrackId,
    identity: [u8; 32],
}

fn read(
    db: &Connection,
    track: TrackId,
    identity: [u8; 32],
    frames: &super::FrameBinding,
) -> Result<Corrections> {
    let raw: Option<String> = db
        .prepare_cached(
            "SELECT interpretation FROM musical_corrections WHERE track_id=? AND binding=?",
        )?
        .query_row(params![track, identity], |r| r.get(0))
        .optional()?;
    let Some(raw) = raw else {
        return Ok(Corrections::default());
    };
    let saved: Saved = serde_json::from_str(&raw)?;
    ensure!(
        saved.stream == (frames.stream, frames.rate, frames.length as u64),
        "Musical stream changed"
    );
    saved.edits.validate(
        frames.rate,
        Frame(frames.first as u64)..Frame(frames.end as u64),
    )?;
    Ok(saved.edits)
}

pub fn apply_corrections(
    profile: &Path,
    catalog: [u8; 16],
    tracks: &[(i64, Option<analysis_core::CatalogPreview>)],
    rows: &mut [TrackSummary],
    alive: &dyn Fn() -> bool,
) -> Result<()> {
    ensure!(tracks.len() == rows.len(), "Musical viewport changed");
    if rows.is_empty() {
        return Ok(());
    }
    let db = crate::schema::open_reader(&crate::schema::database(profile))?;
    let tx = db.unchecked_transaction()?;
    ensure!(
        crate::schema::catalog_instance(&tx)? == catalog,
        "Musical catalog changed"
    );
    for ((id, preview), row) in tracks.iter().zip(rows) {
        ensure!(
            row.key.catalog == catalog && row.key.track == *id,
            "Musical Track changed"
        );
        let track = TrackId::from_key(*id);
        ensure!(alive(), super::super::Canceled);
        let Some(key) = preview else { continue };
        let mut query = tx.prepare_cached(
            "SELECT binding, interpretation FROM musical_corrections WHERE track_id=?",
        )?;
        let mut candidates = query.query([track])?;
        while let Some(candidate) = candidates.next()? {
            ensure!(alive(), super::super::Canceled);
            let digest: [u8; 32] = candidate.get(0)?;
            if row.music.as_ref().is_some_and(|m| m.binding != digest) {
                continue;
            }
            let saved: Saved = serde_json::from_str(&candidate.get::<_, String>(1)?)?;
            let (stream, rate, len) = saved.stream;
            let Some(basis) = key
                .music_basis(stream, rate, len)?
                .filter(|m| m.binding == digest)
            else {
                continue;
            };
            let summary = row.music.get_or_insert(basis);
            let edits = saved.edits;
            edits.validate(summary.rate, summary.range.clone())?;
            summary.authored_key = edits.key;
            if edits.grid.is_some() {
                summary.bpm = edits.tempo();
                summary.alternate_bpm = None;
                summary.authored_timing = true;
            }
            break;
        }
    }
    tx.commit()?;
    Ok(())
}

/// One worker read across consecutive chapters. Keep only the current
/// verified audio and sheet, and resolve its stream and tags once.
pub struct MusicReader<'a> {
    store: &'a Store,
    coordinator: &'a Coordinator,
    media: ProgramMedia,
    current: Option<(
        std::path::PathBuf,
        analysis_core::BoundSource,
        Option<String>,
    )>,
}

impl MusicReader<'_> {
    pub fn chapter(
        &mut self,
        segment: &Segment,
        binding: &MarkerBinding,
        alive: &dyn Fn() -> bool,
    ) -> Result<Interpretation> {
        ensure!(alive(), super::super::Canceled);
        ensure!(
            binding.locator == Locator::of(&segment.track)
                && binding.source_change == segment.source_change,
            "Musical chapter changed"
        );
        let path = &segment.source.path;
        if self.current.as_ref().is_some_and(|(p, ..)| p != path) {
            self.current = None;
        }
        let (source, f) = self.media.bind(segment, &binding.locator, alive)?;
        ensure!(
            binding.frames.as_ref().is_none_or(|old| *old == f),
            "Musical source changed"
        );
        let track = if binding.track_id.is_some() {
            Some(
                self.store
                    .check_owner(binding, segment, source.audio_revision())?,
            )
        } else {
            ensure!(
                self.store.catalog_instance()? == binding.catalog
                    && segment.track.library_id.is_none(),
                "Musical catalog changed"
            );
            None
        };
        if self.current.is_none() {
            self.store
                .db
                .execute_batch(crate::store::analysis_requests::REGISTERED_TRACKS)?;
            let stream = match self.coordinator.retained_stream(source)? {
                Some(stream) => stream,
                None => analysis_core::BoundSource::from_verified(source, None, alive)?,
            };
            let key = media_core::read_tags_from_file_while(source.reader()?, false, alive)
                .ok()
                .and_then(|tags| tags.initial_key);
            self.current = Some((path.clone(), stream, key));
        }
        let (_, stream, embedded_key) = self.current.as_ref().unwrap();
        ensure!(
            stream.sample_rate() == f.rate
                && stream.stream_id() == f.stream
                && stream.frame_count() == f.length as u64,
            "Playback stream changed"
        );
        let target = stream.target(segment.track.analysis_span())?;
        check_interval(segment, &target)?;
        let identity = target.music_identity()?;
        let automatic = self.coordinator.music(&target)?;
        let (corrections, suspended) = if let Some(track) = track {
            let corrections = read(&self.store.db, track, identity, &f)?;
            let suspended = self
                .store
                .db
                .prepare_cached(
                    "SELECT 1 FROM musical_corrections WHERE track_id=? AND binding<>?",
                )?
                .exists(params![track, identity])?;
            (corrections, suspended)
        } else {
            (Corrections::default(), false)
        };
        // Files playback and personal cues can own a Track row without
        // collection membership. Only registered audio may acquire a job.
        let registered = match track {
            Some(id) => self
                .store
                .db
                .prepare_cached("SELECT 1 FROM registered_tracks WHERE id=? AND available")?
                .exists([id])?,
            None => false,
        };
        source.revalidate_while(alive)?;
        let mut binding = binding.clone();
        binding.frames = Some(f.clone());
        Ok(Interpretation {
            target,
            automatic,
            embedded_key: embedded_key.clone(),
            corrections,
            suspended,
            registered,
            identity,
            owner: track.map(|track| Owner {
                segment: segment.clone(),
                binding,
                track,
                identity,
            }),
        })
    }
}

impl Store {
    pub fn music_reader<'a>(&'a self, coordinator: &'a Coordinator) -> MusicReader<'a> {
        MusicReader {
            store: self,
            coordinator,
            media: ProgramMedia::default(),
            current: None,
        }
    }

    pub fn interpretation(
        &self,
        coordinator: &Coordinator,
        segment: &Segment,
        binding: &MarkerBinding,
        alive: &dyn Fn() -> bool,
    ) -> Result<Interpretation> {
        self.music_reader(coordinator)
            .chapter(segment, binding, alive)
    }

    fn check_owner(
        &self,
        binding: &MarkerBinding,
        segment: &Segment,
        audio: media_core::AudioRevision,
    ) -> Result<TrackId> {
        ensure!(
            self.catalog_instance()? == binding.catalog,
            "Musical catalog changed"
        );
        let track = self
            .marker_owner(&binding.locator, audio, segment.track.library_id)?
            .context("Register the Track before editing its grid")?;
        ensure!(Some(track) == binding.track_id, "Musical Track changed");
        Ok(track)
    }

    pub fn edit_music(
        &mut self,
        expected: &Interpretation,
        after: Corrections,
    ) -> Result<MusicChange> {
        let before = expected.corrections.clone();
        ensure!(before != after, "The interpretation is unchanged");
        let bytes = serde_json::to_vec(&before)?.len() + serde_json::to_vec(&after)?.len() + 2048;
        ensure!(
            bytes <= crate::store::MAX_EDIT_BYTES,
            "The edit is too large to undo"
        );
        let change = MusicChange {
            owner: expected
                .owner
                .clone()
                .context("Add this Track to the Library before editing")?,
            before,
            after,
            bytes,
        };
        change.replay(self, Direction::Redo)?;
        Ok(change)
    }
}

fn check_interval(segment: &Segment, target: &Target) -> Result<()> {
    ensure!(
        target.interval() == (segment.frames.start as u64..segment.frames.end as u64),
        "Playback interval changed"
    );
    Ok(())
}

pub struct MusicChange {
    owner: Owner,
    before: Corrections,
    after: Corrections,
    pub bytes: usize,
}

impl MusicChange {
    pub fn replay(&self, store: &mut Store, dir: Direction) -> Result<()> {
        let (expected, desired) = dir.values(&self.before, &self.after);
        let Owner {
            segment,
            binding,
            track,
            identity,
        } = &self.owner;
        let (lease, _) = MarkerLease::open(segment, binding, &|| true)?;
        let f = lease.frames();
        desired.validate(f.rate, Frame(f.first as u64)..Frame(f.end as u64))?;
        let tx = Transaction::new_unchecked(&store.db, TransactionBehavior::Immediate)?;
        ensure!(
            store.check_owner(binding, segment, lease.audio())? == *track,
            "Musical Track changed"
        );
        ensure!(
            read(&tx, *track, *identity, f)? == *expected,
            "Musical corrections changed since the edit"
        );
        if *desired == Corrections::default() {
            tx.execute(
                "DELETE FROM musical_corrections WHERE track_id=? AND binding=?",
                params![track, identity],
            )?;
        } else {
            let saved = Saved {
                stream: (f.stream, f.rate, f.length as u64),
                edits: desired.clone(),
            };
            tx.execute("INSERT INTO musical_corrections(track_id,binding,interpretation) VALUES(?,?,?) ON CONFLICT(track_id,binding) DO UPDATE SET interpretation=excluded.interpretation",params![track,identity,serde_json::to_string(&saved)?])?;
        }
        lease.validate(&|| true)?;
        tx.commit()?;
        Ok(())
    }
}
