//! Shared preparation only for streams that need a packet walk. Each reader
//! owns its demuxer, decoder and cursor. No PCM or failed result is retained.
use crate::{SourceRevision, check_active, webm::PacketIndex};
use same_file::Handle;
use std::{
    collections::VecDeque,
    fs::File,
    io,
    sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError},
    time::Duration,
};

#[derive(Default)]
pub(super) struct Prepared {
    pub packets: OnceLock<PacketIndex>,
    pub length: OnceLock<u64>,
    building: Mutex<()>,
}
impl Prepared {
    pub fn lock(&self, alive: &dyn Fn() -> bool) -> io::Result<MutexGuard<'_, ()>> {
        loop {
            check_active(alive)?;
            match self.building.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }
}

struct Entry {
    object: Handle,
    revision: SourceRevision,
    stream: u32,
    prepared: Arc<Prepared>,
}
/// Most recently used two source streams. Dropping the cache releases its file
/// handles and indexes. Active cursors keep independent ownership.
#[derive(Default)]
pub struct PreparationCache(Mutex<VecDeque<Entry>>);
impl PreparationCache {
    pub(super) fn get(
        &self,
        file: &File,
        revision: SourceRevision,
        stream: u32,
    ) -> Option<Arc<Prepared>> {
        revision.modified?;
        let object = Handle::from_file(file.try_clone().ok()?).ok()?;
        let mut entries = self.0.lock().unwrap();
        let entry = entries
            .iter()
            .position(|e| e.object == object && e.stream == stream)
            .and_then(|index| entries.remove(index))
            .filter(|e| e.revision == revision)
            .unwrap_or_else(|| Entry {
                object,
                revision,
                stream,
                prepared: Arc::default(),
            });
        let prepared = entry.prepared.clone();
        entries.push_front(entry);
        entries.truncate(2);
        Some(prepared)
    }
}
