//! Free space belongs to the filesystem. Check the analysis database's volume
//! under the same writer lock as publication. Another process can still fill it.
use super::Inner;
use std::{
    io,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Volume {
    held: AtomicBool,
    retry_after: Mutex<Option<Instant>>,
}

impl Volume {
    pub fn held(&self) -> bool {
        self.held.load(Ordering::Acquire)
    }

    fn set(&self, inner: &Inner, held: bool) {
        if self.held.swap(held, Ordering::AcqRel) != held {
            inner.notify();
        }
    }

    /// SQLITE_FULL can race the free-space query or reflect a filesystem quota.
    /// Back off even when the OS still reports enough space.
    pub fn write_failed(&self, inner: &Inner) {
        *self.retry_after.lock().unwrap() = Some(Instant::now() + Duration::from_secs(60));
        self.set(inner, true);
    }

    pub fn cooling(&self) -> bool {
        self.retry_after
            .lock()
            .unwrap()
            .is_some_and(|t| t > Instant::now())
    }

    pub fn wait_after_failure(&self, inner: &Inner) {
        while self.cooling() && !inner.stop.load(Ordering::Acquire) {
            let seq = inner.sequence();
            if !inner.stop.load(Ordering::Acquire) {
                inner.wait(seq, Duration::from_secs(60));
            }
        }
    }

    pub fn headroom(&self, inner: &Inner, required: u64) -> u64 {
        let bytes = if self.cooling() {
            0
        } else {
            // Reserve room for the WAL and its checkpoint plus page overhead.
            free_bytes(&inner.profile)
                .unwrap_or(0)
                .saturating_sub(inner.limits.free_space_reserve_bytes)
                .saturating_sub(1 << 20)
                / 2
        };
        self.set(inner, bytes < required);
        bytes
    }
}

pub(super) fn disk_full(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<rusqlite::Error>()
        .and_then(rusqlite::Error::sqlite_error_code)
        == Some(rusqlite::ErrorCode::DiskFull)
}

#[cfg(windows)]
fn free_bytes(path: &Path) -> io::Result<u64> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0;
    // The UTF-16 directory and output live until the synchronous query returns.
    if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut available, null_mut(), null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(available)
}

#[cfg(unix)]
fn free_bytes(path: &Path) -> io::Result<u64> {
    let v = rustix::fs::statvfs(path)?;
    Ok(v.f_bavail.saturating_mul(v.f_frsize))
}

#[cfg(test)]
mod tests {
    use crate::{Coordinator, CueSpan, Member, Output, Target};
    use anyhow::{Result, ensure};
    use std::{
        fs,
        time::{Duration, Instant},
    };

    #[test]
    fn sqlite_full_requeues_the_attempt_and_preserves_its_owner() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let song = temp.path().join("song.au");
        let frames: u32 = 256_000;
        let mut audio = b".snd".to_vec();
        for field in [24, frames * 2, 3, 32_000, 1] {
            audio.extend(field.to_be_bytes());
        }
        for i in 0..frames {
            audio.extend((i.wrapping_mul(47) as i16).to_be_bytes());
        }
        fs::write(&song, audio)?;
        let c = Coordinator::open_with_pressure(temp.path(), Default::default(), true)?;
        let id = c.submit(
            "owned",
            [7; 16],
            [Member {
                recording: 1,
                target: Target::bind(&song, None, CueSpan::default())?,
            }],
            Output::WaveformOverview,
        )?;
        {
            let db = c.inner().db();
            let pages: i64 = db.pragma_query_value(None, "page_count", |r| r.get(0))?;
            db.pragma_update(None, "max_page_count", pages)?;
        }
        c.set_pressure(false);
        let deadline = Instant::now() + Duration::from_secs(8);
        while !c.observe_workloads()?.data.drive_space_low || c.status(id)?.queued != 1 {
            ensure!(
                Instant::now() < deadline,
                "Expected SQLite to reject the artifact"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(c.activity(id, None, 1)?[0].attempt, 1);
        assert!(c.inner().disk.cooling());
        drop(c);
        let c = Coordinator::open(temp.path(), Default::default())?;
        let deadline = Instant::now() + Duration::from_secs(8);
        while c.status(id)?.fulfilled != 1 {
            ensure!(
                Instant::now() < deadline,
                "The retained owner did not recover"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(c.activity(id, None, 1)?[0].attempt, 2);
        Ok(())
    }
}
