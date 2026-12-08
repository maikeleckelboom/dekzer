//! Queue edits operate on occurrence IDs. Playback position stays with the transport.
use crate::queue::{Entry, OccurrenceId, Queue, Repeat};
use anyhow::{Result, ensure};
use library_core::store::Direction;
use std::sync::Arc;

type ShuffleOrder = Arc<Vec<OccurrenceId>>;

pub(crate) struct QueueChange {
    left: Option<OccurrenceId>,
    right: Option<OccurrenceId>,
    entries: (Vec<Entry>, Vec<Entry>),
    shuffle_order: Option<(ShuffleOrder, ShuffleOrder)>,
    repeat: (Repeat, Repeat),
    shuffle: (bool, bool),
    active: Option<OccurrenceId>,
    history: (usize, usize),
    pub bytes: usize,
}

impl QueueChange {
    pub fn between(before: &Queue, after: &Queue) -> Result<Option<Self>> {
        let a = &before.entries;
        let b = &after.entries;
        let (prefix, suffix) = if Arc::ptr_eq(a, b) {
            (a.len(), 0)
        } else {
            let prefix = a.iter().zip(b.iter()).take_while(|(a, b)| a == b).count();
            let suffix = a[prefix..]
                .iter()
                .rev()
                .zip(b[prefix..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            (prefix, suffix)
        };
        let old = &a[prefix..a.len() - suffix];
        let new = &b[prefix..b.len() - suffix];
        let shuffle_order = (before.unshuffled != after.unshuffled)
            .then(|| (before.unshuffled.clone(), after.unshuffled.clone()));
        if old.is_empty()
            && new.is_empty()
            && shuffle_order.is_none()
            && before.shuffle == after.shuffle
            && before.repeat == after.repeat
        {
            return Ok(None);
        }
        // The last queue reference may disappear while an entry is in history.
        // Charge its metadata even when several occurrences share a Track.
        let entry_bytes = |entry: &Entry| {
            let t = entry.track.as_ref();
            std::mem::size_of::<Entry>()
                + std::mem::size_of_val(t)
                + t.source.capacity()
                + t.title.capacity()
                + t.album.capacity()
                + t.artist.capacity()
                + t.disc.as_ref().map_or(0, |d| d.sheet.capacity())
                + t.detected_format.as_ref().map_or(0, String::capacity)
                + t.album_artist.as_ref().map_or(0, String::capacity)
        };
        let bytes = old.iter().chain(new).map(entry_bytes).sum::<usize>()
            + shuffle_order
                .as_ref()
                .map_or(0, |(a, b)| (a.len() + b.len()) * 8);
        ensure!(
            bytes <= library_core::store::MAX_EDIT_BYTES,
            "This queue edit is too large to undo. Try a smaller selection."
        );
        Ok(Some(Self {
            left: prefix.checked_sub(1).map(|i| a[i].id),
            right: a.get(a.len() - suffix).map(|e| e.id),
            entries: (old.to_vec(), new.to_vec()),
            shuffle_order,
            repeat: (before.repeat, after.repeat),
            shuffle: (before.shuffle, after.shuffle),
            active: before.current_entry().map(|e| e.id),
            history: (before.history().len(), after.history().len()),
            bytes,
        }))
    }

    pub fn apply(&self, queue: &mut Queue, dir: Direction) -> Result<()> {
        let (expected, target) = dir.values(&self.entries.0, &self.entries.1);
        let (old_shuffle, new_shuffle) = dir.values(&self.shuffle.0, &self.shuffle.1);
        let (old_repeat, new_repeat) = dir.values(&self.repeat.0, &self.repeat.1);
        let active = queue.current_entry().map(|e| e.id);
        let conflict = "The queue has changed since this edit.";
        if old_repeat != new_repeat {
            ensure!(queue.repeat == *old_repeat, conflict);
        }
        if old_shuffle != new_shuffle {
            ensure!(queue.shuffle == *old_shuffle, conflict);
        }
        let order = self.shuffle_order.as_ref().map(|(a, b)| dir.values(a, b));
        if let Some((a, _)) = order {
            ensure!(queue.unshuffled == *a, conflict);
        }
        if !expected.is_empty() || !target.is_empty() {
            let start = match self.left {
                None => 0,
                Some(id) => {
                    queue
                        .index_of(id)
                        .ok_or_else(|| anyhow::anyhow!(conflict))?
                        + 1
                }
            };
            let end = start + expected.len();
            ensure!(
                queue.entries.get(start..end) == Some(expected.as_slice())
                    && queue.entries.get(end).map(|e| e.id) == self.right,
                conflict
            );
            let (old_history, new_history) = dir.values(&self.history.0, &self.history.1);
            // Once playback enters an edited span it owns that occurrence. Never
            // discard it or move a played item back in front of the playhead.
            let same_cursor =
                active == self.active && (active.is_some() || queue.idle_history == *old_history);
            let upcoming = queue
                .current
                .map_or(start >= queue.idle_history, |i| start > i);
            ensure!(
                same_cursor || (upcoming && start >= *old_history),
                "Playback has reached the edited part of the queue."
            );
            Arc::make_mut(&mut queue.entries).splice(start..end, target.iter().cloned());
            if let Some(id) = active {
                queue.current = queue.index_of(id);
            } else if same_cursor {
                queue.idle_history = *new_history;
            }
        }
        if old_repeat != new_repeat {
            queue.repeat = *new_repeat;
        }
        if old_shuffle != new_shuffle {
            queue.shuffle = *new_shuffle;
        }
        if let Some((_, b)) = order {
            queue.unshuffled = b.clone();
        }
        queue.revision += 1;
        Ok(())
    }
}
