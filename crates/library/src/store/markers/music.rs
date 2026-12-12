//! Personal musical interpretations use the same media and CUE lease as cue points.
use super::{MarkerBinding, MarkerLease, Segment, Store, TrackId};
use crate::store::Direction;
use analysis_core::{
    Coordinator, Target, TrackSummary,
    musical::{Analysis, Corrections, Frame},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Interpretation {
    pub target: Target,
    pub automatic: Option<Analysis>,
    pub embedded_key: Option<String>,
    pub corrections: Corrections,
    pub suspended: bool,
    owner: Owner,
}

#[derive(Clone, Debug)]
struct Owner {
    segment: Segment,
    binding: MarkerBinding,
    track: TrackId,
    identity: [u8; 32],
}

fn read(db: &Connection, track: TrackId, identity: [u8; 32]) -> Result<Corrections> {
    let raw: Option<String> = db
        .prepare_cached(
            "SELECT interpretation FROM musical_corrections WHERE track_id=? AND binding=?",
        )?
        .query_row(params![track, identity], |r| r.get(0))
        .optional()?;
    Ok(raw
        .map(|s| serde_json::from_str(&s))
        .transpose()?
        .unwrap_or_default())
}

pub fn apply_corrections(
    profile: &Path,
    catalog: [u8; 16],
    rows: &mut [TrackSummary],
) -> Result<()> {
    if !rows.iter().any(|r| r.music.is_some()) {
        return Ok(());
    }
    let db = crate::schema::open_reader(&crate::schema::database(profile))?;
    let tx = db.unchecked_transaction()?;
    ensure!(
        crate::schema::catalog_instance(&tx)? == catalog,
        "Musical catalog changed"
    );
    for row in rows {
        if let Some(summary) = &mut row.music {
            let edits = read(&tx, TrackId::from_key(row.key.track), summary.binding)?;
            edits.validate(summary.rate, summary.range.clone())?;
            summary.authored_key = edits.key;
            if let Some(grid) = edits.grid {
                summary.bpm = grid.tempo();
                summary.authored_timing = true;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

impl Store {
    pub fn interpretation(
        &self,
        coordinator: &Coordinator,
        segment: &Segment,
        binding: &MarkerBinding,
        alive: &dyn Fn() -> bool,
    ) -> Result<Interpretation> {
        let (lease, _) = MarkerLease::open(segment, binding, alive)?;
        let track = self.check_owner(binding, segment, &lease)?;
        let source = lease.verified();
        let stream = match coordinator.retained_stream(source)? {
            Some(stream) => stream,
            None => analysis_core::BoundSource::from_verified(source, None, alive)?,
        };
        let f = lease.frames();
        ensure!(
            stream.sample_rate() == f.rate
                && stream.stream_id() == f.stream
                && stream.frame_count() == f.length as u64,
            "Playback stream changed"
        );
        let target = stream.target(segment.track.analysis_span())?;
        check_interval(segment, &target)?;
        let identity = target.music_identity()?;
        let automatic = coordinator.music(&target)?;
        let embedded_key = media_core::read_tags_from_file_while(source.reader()?, false, alive)
            .ok()
            .and_then(|tags| tags.initial_key);
        let corrections = read(&self.db, track, identity)?;
        corrections.validate(f.rate, Frame(f.first as u64)..Frame(f.end as u64))?;
        let suspended = self
            .db
            .prepare_cached("SELECT 1 FROM musical_corrections WHERE track_id=? AND binding<>?")?
            .exists(params![track, identity])?;
        lease.validate(alive)?;
        let mut binding = binding.clone();
        binding.frames = Some(f.clone());
        Ok(Interpretation {
            target,
            automatic,
            embedded_key,
            corrections,
            suspended,
            owner: Owner {
                segment: segment.clone(),
                binding,
                track,
                identity,
            },
        })
    }

    fn check_owner(
        &self,
        binding: &MarkerBinding,
        segment: &Segment,
        lease: &MarkerLease,
    ) -> Result<TrackId> {
        ensure!(
            self.catalog_instance()? == binding.catalog,
            "Musical catalog changed"
        );
        let track = self
            .marker_owner(&binding.locator, lease.audio(), segment.track.library_id)?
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
            owner: expected.owner.clone(),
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
            store.check_owner(binding, segment, &lease)? == *track,
            "Musical Track changed"
        );
        ensure!(
            read(&tx, *track, *identity)? == *expected,
            "Musical corrections changed since the edit"
        );
        if *desired == Corrections::default() {
            tx.execute(
                "DELETE FROM musical_corrections WHERE track_id=? AND binding=?",
                params![track, identity],
            )?;
        } else {
            tx.execute("INSERT INTO musical_corrections(track_id,binding,interpretation) VALUES(?,?,?) ON CONFLICT(track_id,binding) DO UPDATE SET interpretation=excluded.interpretation",params![track,identity,serde_json::to_string(desired)?])?;
        }
        lease.validate(&|| true)?;
        tx.commit()?;
        Ok(())
    }
}
