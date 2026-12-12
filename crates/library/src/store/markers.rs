//! Personal cue points on the verified, trimmed source timeline of a track.
//! All public operations that bind media run on a worker. Listing a program never adopts it.
mod media;
pub mod music;
pub use media::MarkerLease;
use media::ProgramMedia;

use super::{Locator, Store, TrackId};
use crate::timeline::{FileChange, Program, Segment};
use anyhow::{Context, Result, ensure};
use media_core::AudioRevision;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

pub const CUE_COLORS: &[(&str, u32)] = &[
    ("Amber", 0xe7ab46),
    ("Aqua", 0x54c5be),
    ("Rose", 0xe159aa),
    ("Blue", 0x73a6eb),
    ("Violet", 0xab86dd),
    ("Green", 0x91c773),
];

const PER_TRACK: usize = 256;

fn check_queue_owner(expected: Option<TrackId>, current: Option<TrackId>) -> Result<()> {
    ensure!(
        expected.is_none_or(|id| Some(id) == current),
        "The queued track no longer matches this catalog source"
    );
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FrameBinding {
    scheme: String,
    audio: [u8; 32],
    stream: u32,
    rate: u32,
    length: usize,
    first: usize,
    end: usize,
}

#[derive(Clone, Debug)]
pub struct MarkerBinding {
    catalog: [u8; 16],
    pub track_id: Option<TrackId>,
    locator: Locator,
    // An unmarked track on a filesystem with a change token binds lazily
    // on its first edit. Reading an ordinary album thus requires no audio scan.
    frames: Option<FrameBinding>,
    source_change: Option<FileChange>,
}
impl MarkerBinding {
    pub fn catalog(&self) -> [u8; 16] {
        self.catalog
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedMarker {
    catalog: [u8; 16],
    pub track_id: TrackId,
    pub id: i64,
    pub revision: i64,
    pub frame: usize,
    pub name: String,
    /// Opaque sRGB in 0xRRGGBB order.
    pub color: u32,
    frames: FrameBinding,
}

#[cfg(any(test, feature = "test-support"))]
impl SavedMarker {
    /// A row for presentation tests that never reaches storage or playback.
    pub fn fixture(id: i64, frame: usize) -> Self {
        Self {
            catalog: [0; 16],
            track_id: TrackId::from_key(1),
            id,
            revision: 1,
            frame,
            name: format!("Cue {id}"),
            color: CUE_COLORS[(id.unsigned_abs() as usize) % CUE_COLORS.len()].1,
            frames: FrameBinding {
                scheme: String::new(),
                audio: [0; 32],
                stream: 0,
                rate: 44_100,
                length: frame + 1,
                first: 0,
                end: frame + 1,
            },
        }
    }
}

/// An automatic name is the numbered form Dekzer assigns, `Cue 7`. It shows
/// the cue's current number, so it follows the cue's chronological position.
/// Any other name was authored and is shown as saved.
pub fn automatic_name(name: &str) -> bool {
    name.strip_prefix("Cue ").is_some_and(|n| {
        !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit())
    })
}

#[derive(Clone, Debug)]
pub struct ProjectedMarker {
    pub segment: usize,
    pub marker: SavedMarker,
    pub time: u64,
    /// The cue's chronological position in its own track, counted from one.
    /// Track and Full-program scope show the same number for a cue. Numbers are
    /// positions, not saved slots.
    pub number: usize,
}

impl ProjectedMarker {
    /// The name shown everywhere a cue is named. An automatic name takes the
    /// cue's number. An authored name is never rewritten.
    pub fn name(&self) -> std::borrow::Cow<'_, str> {
        if automatic_name(&self.marker.name) {
            format!("Cue {}", self.number).into()
        } else {
            self.marker.name.as_str().into()
        }
    }

    pub fn authored(&self) -> bool {
        !automatic_name(&self.marker.name)
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProgramMarkers {
    pub segments: Vec<Option<MarkerBinding>>,
    pub markers: Vec<ProjectedMarker>,
    pub unavailable: Vec<(usize, String)>,
}

#[derive(Clone, Debug)]
pub enum MarkerEdit {
    Create {
        frame: usize,
        /// None allocates an automatic name and palette color in the write transaction.
        label: Option<(String, u32)>,
    },
    Update {
        expected: SavedMarker,
        frame: usize,
        name: String,
        color: u32,
    },
    Remove {
        expected: SavedMarker,
    },
}

#[derive(Clone, Debug)]
pub struct MarkerChange {
    segment: Segment,
    binding: MarkerBinding,
    before: Option<SavedMarker>,
    after: Option<SavedMarker>,
}

impl MarkerChange {
    pub fn created_id(&self) -> Option<i64> {
        if self.before.is_none() {
            self.after.as_ref().map(|m| m.id)
        } else {
            None
        }
    }
    pub fn belongs_to(&self, program: &Program) -> bool {
        program
            .segments
            .iter()
            .any(|s| s.track.same_item(&self.segment.track))
    }

    pub fn label(&self) -> &'static str {
        match (&self.before, &self.after) {
            (None, _) => "Add Cue Point",
            (_, None) => "Delete Cue Point",
            (Some(a), Some(b)) if a.frame != b.frame => "Move Cue Point",
            _ => "Edit Cue Point",
        }
    }

    pub fn replay(&self, store: &mut Store, dir: super::Direction) -> Result<()> {
        let (expected, target) = dir.values(&self.before, &self.after);
        let (command, restore) = match expected {
            Some(expected) => {
                let current = store
                    .markers_for_track(expected.track_id)?
                    .into_iter()
                    .find(|m| m.id == expected.id)
                    .context("The cue point no longer exists.")?;
                // Older history entries can observe a newer revision issued by our own replay.
                let mut comparable = current.clone();
                comparable.revision = expected.revision;
                ensure!(
                    &comparable == expected,
                    "The cue point has changed since the edit."
                );
                match target {
                    Some(m) => (
                        MarkerEdit::Update {
                            expected: current,
                            frame: m.frame,
                            name: m.name.clone(),
                            color: m.color,
                        },
                        None,
                    ),
                    None => (MarkerEdit::Remove { expected: current }, None),
                }
            }
            None => {
                let m = target.as_ref().context("Missing cue point")?;
                (
                    MarkerEdit::Create {
                        frame: m.frame,
                        label: Some((m.name.clone(), m.color)),
                    },
                    Some(m),
                )
            }
        };
        store.write_marker(&self.segment, &self.binding, command, restore, &|| true)?;
        Ok(())
    }
}

impl Store {
    /// The catalog resolves the logical owner. Equivalent audio alone cannot
    /// attach a marker to another track sharing that media.
    fn marker_owner(
        &self,
        locator: &Locator,
        audio: AudioRevision,
        expected: Option<TrackId>,
    ) -> Result<Option<TrackId>> {
        let current = if let Some(id) = self.find(locator)? {
            self.db
                .query_row(
                    "SELECT t.id FROM tracks t JOIN files f ON f.id=t.source
             WHERE t.id=?1 AND f.audio_scheme=?2 AND f.verified_audio=?3",
                    params![id, audio.scheme(), audio.as_bytes()],
                    |r| r.get(0),
                )
                .optional()?
        } else {
            None
        };
        check_queue_owner(expected, current)?;
        Ok(current)
    }

    /// Includes offline tracks. Raw saved positions require a fresh binding
    /// before presentation or seeking. The per-track limit bounds this result.
    pub(crate) fn markers_for_track(&self, track_id: TrackId) -> Result<Vec<SavedMarker>> {
        let catalog = self.catalog_instance()?;
        Ok(self
            .db
            .prepare_cached(
                "SELECT id, revision, frame, name, color, audio_scheme, audio_digest, stream_id,
                    sample_rate, source_frames, first_frame, end_frame
             FROM musical_markers WHERE track_id=?1 ORDER BY frame,id",
            )?
            .query_map([track_id], |r| {
                Ok(SavedMarker {
                    catalog,
                    track_id,
                    id: r.get(0)?,
                    revision: r.get(1)?,
                    frame: r.get::<_, i64>(2)? as usize,
                    name: r.get(3)?,
                    color: r.get(4)?,
                    frames: FrameBinding {
                        scheme: r.get(5)?,
                        audio: r.get(6)?,
                        stream: r.get(7)?,
                        rate: r.get(8)?,
                        length: r.get::<_, i64>(9)? as usize,
                        first: r.get::<_, i64>(10)? as usize,
                        end: r.get::<_, i64>(11)? as usize,
                    },
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn program_markers(
        &self,
        program: &Program,
        alive: &dyn Fn() -> bool,
    ) -> Result<ProgramMarkers> {
        let catalog = self.catalog_instance()?;
        let mut result = ProgramMarkers::default();
        // CUE chapters usually share one file. Keep at most one audio and sheet
        // pinned while walking, independent of the number of segments.
        let mut media = ProgramMedia::default();
        for (index, segment) in program.segments.iter().enumerate() {
            ensure!(alive(), super::Canceled);
            let bind = (|| -> Result<MarkerBinding> {
                ensure!(segment.source.available, "Audio source unavailable");
                let locator = Locator::of(&segment.track);
                let row = self.find(&locator)?;
                check_queue_owner(segment.track.library_id, row)?;
                let saved = row
                    .map(|id| self.markers_for_track(id))
                    .transpose()?
                    .unwrap_or_default();
                if saved.is_empty() && segment.source_change.is_some() {
                    return Ok(MarkerBinding {
                        catalog,
                        track_id: row,
                        locator,
                        frames: None,
                        source_change: segment.source_change,
                    });
                }
                let (source, frames) = media.bind(segment, &locator, alive)?;
                let track_id =
                    self.marker_owner(&locator, source.audio_revision(), segment.track.library_id)?;
                if saved
                    .iter()
                    .any(|marker| Some(marker.track_id) != track_id || marker.frames != frames)
                {
                    result.unavailable.push((
                        index,
                        "Saved cue points refer to a different source or interval".into(),
                    ));
                }
                if let Some(id) = track_id {
                    // Saved rows arrive in frame order, so the count numbers them.
                    let mut number = 0;
                    for marker in saved {
                        if marker.track_id == id && marker.frames == frames {
                            number += 1;
                            result.markers.push(ProjectedMarker {
                                time: segment.at(marker.frame),
                                segment: index,
                                marker,
                                number,
                            });
                        }
                    }
                }
                Ok(MarkerBinding {
                    catalog,
                    track_id,
                    locator,
                    frames: Some(frames),
                    source_change: segment.source_change,
                })
            })();
            match bind {
                Ok(binding) => result.segments.push(Some(binding)),
                Err(error) => {
                    result.unavailable.push((index, error.to_string()));
                    result.segments.push(None);
                }
            }
        }
        ensure!(alive(), super::Canceled);
        Ok(result)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn verify_marker(
        &self,
        segment: &Segment,
        binding: &MarkerBinding,
        marker: &SavedMarker,
        alive: &dyn Fn() -> bool,
    ) -> Result<MarkerLease> {
        self.marker_reader(segment, binding, marker, alive)
            .map(|(lease, _)| lease)
    }

    pub fn marker_reader(
        &self,
        segment: &Segment,
        binding: &MarkerBinding,
        marker: &SavedMarker,
        alive: &dyn Fn() -> bool,
    ) -> Result<(MarkerLease, crate::playback_reader::PlaybackReader)> {
        let open = diagnostics::begin_stage();
        let (lease, reader) = MarkerLease::open(segment, binding, alive)?;
        diagnostics::stage(open, "cue_verify_media", marker.id as u64, 0);
        let check = diagnostics::begin_stage();
        let tx = self.db.unchecked_transaction()?;
        ensure!(
            self.catalog_instance()? == binding.catalog,
            "Marker catalog changed"
        );
        let track_id = self
            .marker_owner(&binding.locator, lease.audio(), segment.track.library_id)?
            .context("Cue point track is unavailable")?;
        ensure!(
            binding.track_id == Some(track_id)
                && marker.track_id == track_id
                && marker.catalog == binding.catalog
                && marker.frames == *lease.frames(),
            "Marker binding changed"
        );
        let current = tx.prepare_cached(
            "SELECT 1 FROM musical_markers WHERE id=?1 AND track_id=?2 AND revision=?3 AND frame=?4"
        )?.exists(params![marker.id, track_id, marker.revision, marker.frame as i64])?;
        ensure!(current, "Marker changed");
        lease.validate(alive)?;
        tx.commit()?;
        diagnostics::stage(check, "cue_verify_catalog", marker.id as u64, 0);
        Ok((lease, reader))
    }

    pub fn edit_marker(
        &mut self,
        segment: &Segment,
        binding: &MarkerBinding,
        edit: MarkerEdit,
        alive: &dyn Fn() -> bool,
    ) -> Result<Option<MarkerChange>> {
        self.write_marker(segment, binding, edit, None, alive)
    }

    fn write_marker(
        &mut self,
        segment: &Segment,
        binding: &MarkerBinding,
        edit: MarkerEdit,
        restore: Option<&SavedMarker>,
        alive: &dyn Fn() -> bool,
    ) -> Result<Option<MarkerChange>> {
        let frame = match &edit {
            MarkerEdit::Create { frame, .. } | MarkerEdit::Update { frame, .. } => Some(frame),
            MarkerEdit::Remove { .. } => None,
        };
        ensure!(
            frame.is_none_or(|f| segment.frames.contains(f)),
            "Marker lies outside its track"
        );
        if let MarkerEdit::Create {
            label: Some((name, color)),
            ..
        }
        | MarkerEdit::Update { name, color, .. } = &edit
        {
            ensure!(
                !name.trim().is_empty()
                    && name.chars().count() <= 128
                    && !name.chars().any(char::is_control),
                "Enter a marker name of 1 to 128 printable characters"
            );
            ensure!(*color <= 0xFFFFFF, "Invalid marker color");
        }
        let (lease, _) = MarkerLease::open(segment, binding, alive)?;
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        ensure!(
            self.catalog_instance()? == binding.catalog,
            "Marker catalog changed"
        );
        if self
            .marker_owner(&binding.locator, lease.audio(), segment.track.library_id)?
            .is_none()
        {
            ensure!(
                matches!(edit, MarkerEdit::Create { .. }),
                "Marker has no current track"
            );
            super::index::adopt(&self.db, &segment.track, |_| {}, alive)?;
        }
        let track_id = self
            .marker_owner(&binding.locator, lease.audio(), segment.track.library_id)?
            .context("Cue point track is unavailable")?;
        ensure!(
            binding.track_id.is_none_or(|old| old == track_id),
            "Cue point track changed"
        );
        if let MarkerEdit::Update { expected, .. } | MarkerEdit::Remove { expected } = &edit {
            ensure!(
                expected.catalog == binding.catalog
                    && expected.track_id == track_id
                    && expected.frames == *lease.frames(),
                "Marker binding changed"
            );
        }
        let before = match &edit {
            MarkerEdit::Update { expected, .. } | MarkerEdit::Remove { expected } => {
                Some(expected.clone())
            }
            MarkerEdit::Create { .. } => None,
        };
        let after = match edit {
            MarkerEdit::Create { frame, label } => {
                let count: i64 = tx.query_row(
                    "SELECT count(*) FROM musical_markers WHERE track_id=?1",
                    [track_id],
                    |r| r.get(0),
                )?;
                ensure!(
                    count < PER_TRACK as i64,
                    "This track already has {PER_TRACK} cue points"
                );
                let (name, color) = match label {
                    Some(label) => label,
                    None => default_label(count as usize),
                };
                let b = lease.frames();
                if let Some(m) = restore {
                    ensure!(
                        m.catalog == binding.catalog && m.track_id == track_id && m.frames == *b,
                        "Cue point source changed"
                    );
                }
                // Restored IDs get a fresh version so previously prepared actions stay stale.
                let revision = restore.map_or(1, |m| {
                    let clock = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos() as i64;
                    clock.max(m.revision.saturating_add(1))
                });
                tx.execute(
                    "INSERT INTO musical_markers(track_id,audio_scheme,audio_digest,stream_id,sample_rate,source_frames,first_frame,end_frame,frame,name,color,id,revision)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                    params![track_id, b.scheme, b.audio, b.stream, b.rate, b.length as i64, b.first as i64, b.end as i64, frame as i64, name.trim(), color, restore.map(|m|m.id),revision])?;
                Some(SavedMarker {
                    catalog: binding.catalog,
                    track_id,
                    id: tx.last_insert_rowid(),
                    revision,
                    frame,
                    name: name.trim().into(),
                    color,
                    frames: b.clone(),
                })
            }
            MarkerEdit::Update {
                expected,
                frame,
                name,
                color,
            } => {
                if expected.frame == frame
                    && expected.name == name.trim()
                    && expected.color == color
                {
                    let present = tx.prepare_cached("SELECT 1 FROM musical_markers WHERE id=?1 AND track_id=?2 AND revision=?3")?.exists(params![expected.id,track_id,expected.revision])?;
                    ensure!(present, "Marker changed");
                    return Ok(None);
                }
                let changed = tx.execute(
                    "UPDATE musical_markers SET frame=?1,name=?2,color=?3,revision=revision+1
                     WHERE id=?4 AND track_id=?5 AND revision=?6",
                    params![
                        frame as i64,
                        name.trim(),
                        color,
                        expected.id,
                        track_id,
                        expected.revision
                    ],
                )?;
                ensure!(changed == 1, "Marker changed");
                Some(SavedMarker {
                    revision: expected.revision + 1,
                    frame,
                    name: name.trim().into(),
                    color,
                    ..expected
                })
            }
            MarkerEdit::Remove { expected } => {
                let changed = tx.execute(
                    "DELETE FROM musical_markers WHERE id=?1 AND track_id=?2 AND revision=?3",
                    params![expected.id, track_id, expected.revision],
                )?;
                ensure!(changed == 1, "Marker changed");
                None
            }
        };
        lease.validate(alive)?;
        ensure!(alive(), super::Canceled);
        tx.commit()?;
        let mut binding = binding.clone();
        binding.track_id = Some(track_id);
        binding.frames = Some(lease.frames().clone());
        Ok(Some(MarkerChange {
            segment: segment.clone(),
            binding,
            before,
            after,
        }))
    }
}

/// An automatic name and the next palette color, chosen inside the write
/// transaction so sibling edits the UI has not observed yet count. The saved
/// number is immaterial: presentation shows the cue's chronological number.
/// The color stays with the cue as it moves.
fn default_label(count: usize) -> (String, u32) {
    (
        format!("Cue {}", count + 1),
        CUE_COLORS[count % CUE_COLORS.len()].1,
    )
}

#[cfg(test)]
mod tests;
