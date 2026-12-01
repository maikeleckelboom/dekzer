//! Keep hashes across Windows verification leases only while the filesystem
//! grants read caching on the exact stream. One worker releases cached handles
//! on breaks, including breaks that require acknowledgment before a rename.
mod oplock;
use super::{AudioRevision, ContainerRevision, digest, object::windows_file_id};
use oplock::Watch;
use std::{
    collections::VecDeque,
    fs::File,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HANDLE, WAIT_FAILED},
    Storage::FileSystem::{GetFinalPathNameByHandleW, VOLUME_NAME_GUID},
    System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects},
};

type Revisions = (ContainerRevision, AudioRevision);
pub(super) const CAPACITY: usize = 16;
const MAX_AGE: Duration = Duration::from_secs(30);

fn handle(owner: &impl AsRawHandle) -> HANDLE {
    HANDLE(owner.as_raw_handle())
}

fn event(manual: bool) -> Option<OwnedHandle> {
    // SAFETY: CreateEventW returns an owned, unnamed event on success.
    unsafe {
        Some(OwnedHandle::from_raw_handle(
            CreateEventW(None, manual, false, None).ok()?.0,
        ))
    }
}

#[derive(PartialEq)]
struct Key {
    path: Vec<u16>,
    volume: u64,
    id: [u8; 16],
}

impl Key {
    fn of(file: &File) -> Option<Self> {
        let (volume, id) = windows_file_id(file)?;
        if id == [0; 16] {
            return None;
        }
        let mut path = vec![0; 512];
        // SAFETY: the live file handle and sized output buffer outlive each call.
        let name = |path: &mut [u16]| unsafe {
            GetFinalPathNameByHandleW(handle(file), path, VOLUME_NAME_GUID) as usize
        };
        let mut len = name(&mut path);
        if len >= path.len() && len <= 32_768 {
            path.resize(len, 0);
            len = name(&mut path);
        }
        if len == 0 || len >= path.len() {
            return None;
        }
        path.truncate(len);
        // All streams of a file share its file ID. Admit only unnamed streams
        // with normalized volume-GUID paths on local volumes.
        (!path.contains(&u16::from(b':'))).then_some(Self { path, volume, id })
    }
}

struct Entry {
    key: Key,
    value: Revisions,
    watch: Watch,
    expires: Instant,
}
struct Cache {
    changed: OwnedHandle,
    entries: Mutex<Option<VecDeque<Entry>>>,
}

impl Cache {
    fn shared() -> Option<&'static Self> {
        static CACHE: OnceLock<Option<Arc<Cache>>> = OnceLock::new();
        CACHE
            .get_or_init(|| {
                let cache = Arc::new(Cache {
                    changed: event(false)?,
                    entries: Mutex::new(Some(VecDeque::new())),
                });
                let watcher = cache.clone();
                thread::Builder::new()
                    .name("source-verification".into())
                    .spawn(move || watcher.release_breaks())
                    .ok()?;
                Some(cache)
            })
            .as_deref()
    }

    fn release_breaks(&self) {
        loop {
            let (events, timeout) = {
                let mut guard = self.entries.lock().unwrap();
                let Some(entries) = guard.as_mut() else {
                    return;
                };
                let now = Instant::now();
                entries.retain(|entry| entry.expires > now && entry.watch.intact());
                let timeout = entries.front().map_or(INFINITE, |first| {
                    (first.expires - now).as_millis() as u32 + 1
                });
                let events: Vec<_> = entries
                    .iter()
                    .map(|entry| entry.watch.done.clone())
                    .collect();
                (events, timeout)
            };
            let handles: Vec<_> = std::iter::once(handle(&self.changed))
                .chain(events.iter().map(|e| handle(&**e)))
                .collect();
            // SAFETY: Arc owns each event until the wait returns, even if a
            // verifier evicts its entry. The count is bounded by CAPACITY + 1.
            if unsafe { WaitForMultipleObjects(&handles, false, timeout) } == WAIT_FAILED {
                self.entries.lock().unwrap().take();
                return;
            }
        }
    }

    fn get(&self, key: &Key) -> Option<Revisions> {
        let guard = self.entries.lock().unwrap();
        let now = Instant::now();
        guard
            .as_ref()?
            .iter()
            .find(|e| &e.key == key && e.expires > now && e.watch.intact())
            .map(|e| e.value)
    }

    fn insert(&self, key: Key, value: Revisions, watch: Watch) {
        let mut guard = self.entries.lock().unwrap();
        if let Some(entries) = guard.as_mut() {
            entries.retain(|e| e.key != key && e.watch.intact());
            if entries.len() == CAPACITY {
                entries.pop_front();
            }
            entries.push_back(Entry {
                key,
                value,
                watch,
                expires: Instant::now() + MAX_AGE,
            });
            // SAFETY: the reaper's update event is alive for the process.
            if unsafe { SetEvent(handle(&self.changed)) }.is_err() {
                guard.take();
            }
        }
    }
}

pub(super) fn revisions(file: &File, alive: &dyn Fn() -> bool) -> io::Result<Revisions> {
    let candidate = Key::of(file).and_then(|key| Some((key, Cache::shared()?)));
    if let Some((key, cache)) = &candidate
        && let Some(value) = cache.get(key)
    {
        #[cfg(test)]
        super::reuse_tests::hit();
        return Ok(value);
    }
    let value = digest::revisions(file, alive)?;
    if let Some((key, cache)) = candidate
        && let Some(watch) = Watch::request(file)
    {
        cache.insert(key, value, watch);
    }
    Ok(value)
}
