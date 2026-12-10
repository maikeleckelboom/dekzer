//! A peer workspace can still undo a deletion or restore an imported image.
//! Coordinate reclamation across processes without persistent undo records.
use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};

pub struct Session {
    gate: File,
    live: File,
}

/// The library's workspace sessions.
pub const CATALOG: &str = "sessions";
/// The sessions holding authored identities, which reclaim images apart
/// from the catalog. File locks belong to handles, so a process holding
/// both leases on one name could never be alone.
pub const IDENTITIES: &str = "identity-sessions";

impl Session {
    /// Joins the sessions named `lease` of `database`.
    pub fn open(database: &Path, lease: &str) -> io::Result<Self> {
        let open = |extension: String| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(database.with_extension(extension))
        };
        let gate = open(format!("{lease}-gate.lock"))?;
        let live = open(format!("{lease}.lock"))?;
        gate.lock()?;
        live.lock_shared()?;
        gate.unlock()?;
        Ok(Self { gate, live })
    }

    /// The gate serializes lock upgrades. A competing collector continues to
    /// hold its shared lock while waiting. A crash releases both OS locks.
    pub fn when_alone<T>(
        &self,
        job: impl FnOnce() -> anyhow::Result<T>,
    ) -> anyhow::Result<Option<T>> {
        self.gate.lock()?;
        struct Gate<'a>(&'a File);
        impl Drop for Gate<'_> {
            fn drop(&mut self) {
                let _ = self.0.unlock();
            }
        }
        let _gate = Gate(&self.gate);
        self.live.unlock()?;
        let exclusive = self.live.try_lock();
        let result = match exclusive {
            Ok(()) => {
                let result = job();
                self.live.unlock()?;
                result.map(Some)
            }
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
        };
        self.live.lock_shared()?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maintenance_waits_until_no_peer_can_replay() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join(crate::schema::FILE_NAME);
        let first = Session::open(&db, CATALOG)?;
        let other = Session::open(&db, CATALOG)?;
        let identities = Session::open(&db, IDENTITIES)?;
        assert_eq!(identities.when_alone(|| Ok(0))?, Some(0));
        assert!(first.when_alone(|| Ok(1))?.is_none());
        assert!(other.when_alone(|| Ok(2))?.is_none());
        drop(first);
        assert_eq!(other.when_alone(|| Ok(3))?, Some(3));
        Ok(())
    }
}
