//! One admission decision for all engines. The host owns the ceiling, the
//! decoder and the interruption hook. Engines never create another pool.
use crate::{Coordinator, Inner, Limits};
use std::sync::{
    Weak,
    atomic::{AtomicBool, AtomicU8},
};
/// Clear the listener override and let the profile use the machine ceiling.
pub const AUTOMATIC_WORKERS: usize = usize::MAX;
use anyhow::{Result, bail};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

/// Persisted in execution_policy.parallel. Legacy false and true are 0 and 1.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[repr(u8)]
pub enum Performance {
    Quiet = 0,
    Balanced = 1,
    Maximum = 2,
}
impl Performance {
    pub(crate) fn read(value: u8) -> Result<Self> {
        match value {
            0 => Ok(Self::Quiet),
            1 => Ok(Self::Balanced),
            2 => Ok(Self::Maximum),
            _ => bail!("Unknown analysis performance profile"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Conditions {
    available: Option<u64>,
    battery: bool,
    saving: bool,
}

#[derive(Clone, Copy, Debug)]
struct Capacity {
    workers: usize,
    readers: usize,
    ceiling: usize,
    profile: Performance,
}

impl Capacity {
    fn budget(self, c: Conditions) -> usize {
        // Leave capacity for playback and interaction even on AC. Memory
        // is an admission estimate, not an allocator or an RSS guarantee.
        const WORKING_SET: u64 = 256 << 20;
        let cpu = match self.profile {
            Performance::Quiet => 1,
            Performance::Balanced => self.workers.div_ceil(2),
            Performance::Maximum => self.workers,
        };
        let cpu = if c.saving {
            1
        } else if c.battery {
            cpu.div_ceil(2)
        } else {
            cpu
        };
        let memory = c
            .available
            .map_or(1, |b| (b.saturating_sub(1 << 30) / WORKING_SET) as usize);
        cpu.min(self.readers).min(self.ceiling).min(memory)
    }
}

// A burst only reduces capacity. Wake the coordinator on release if
// someone actually yielded, not twice per chunk on an idle catalog.
const FREE: u8 = 0;
const RESERVED: u8 = 1;
const CONTENDED: u8 = 2;

pub(super) struct Resources {
    pub workers: usize,
    pub lanes: AtomicUsize,
    interactive: AtomicU8,
    #[cfg(feature = "test-fixtures")]
    simulated_memory: AtomicUsize,
    state: Mutex<(Capacity, Instant)>,
}
impl Resources {
    pub fn new(limits: Limits, profile: Performance) -> Self {
        let workers = default_workers();
        let cap = Capacity {
            workers,
            readers: limits.io_lanes,
            ceiling: limits.cpu_lanes,
            profile,
        };
        Self {
            workers,
            interactive: FREE.into(),
            #[cfg(feature = "test-fixtures")]
            simulated_memory: usize::MAX.into(),
            lanes: cap.budget(platform::conditions()).into(),
            state: Mutex::new((cap, Instant::now())),
        }
    }

    fn interactive_busy(&self) -> bool {
        // Mark contention before parking. If a simultaneous drop won the
        // race, there is no reservation left to wait for.
        self.interactive
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state == RESERVED).then_some(CONTENDED)
            })
            != Err(FREE)
    }

    fn reserve_interactive(&self) -> bool {
        self.interactive
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                Some(if state == FREE { RESERVED } else { CONTENDED })
            })
            == Ok(FREE)
    }

    fn release_interactive(&self) -> bool {
        self.interactive.swap(FREE, Ordering::AcqRel) == CONTENDED
    }

    fn conditions(&self) -> Conditions {
        #[cfg(feature = "test-fixtures")]
        {
            let bytes = self.simulated_memory.load(Ordering::Acquire);
            if bytes != usize::MAX {
                return Conditions {
                    available: Some(bytes as u64),
                    ..Default::default()
                };
            }
        }
        platform::conditions()
    }
}
impl Inner {
    pub(super) fn refresh_budget(&self, profile: Option<Performance>) {
        let mut state = self.resources.state.lock().unwrap();
        if let Some(p) = profile {
            state.0.profile = p
        } else if state.1.elapsed() < Duration::from_secs(2) {
            return;
        }
        state.1 = Instant::now();
        let limit = state.0.budget(self.resources.conditions());
        self.apply_budget(limit);
    }
    fn apply_budget(&self, limit: usize) {
        let old = self.resources.lanes.swap(limit, Ordering::AcqRel);
        if limit < old {
            self.recordings.lock().unwrap().truncate(limit);
        }
        if old != limit {
            self.notify();
        }
    }
    pub(super) fn waveform_owns_last_lane(&self) -> bool {
        !self.admits_lane(1) && self.resources.interactive.load(Ordering::Acquire) != FREE
    }

    pub(super) fn yields_lane(&self, lane: usize) -> bool {
        self.pressure.load(Ordering::Acquire)
            || (!self.admits_lane(lane + 1) && self.resources.interactive_busy())
    }
    pub(super) fn admits_lane(&self, lane: usize) -> bool {
        lane < self.resources.lanes.load(Ordering::Acquire)
    }
}

/// Honor process restrictions and avoid counting SMT siblings as independent cores.
pub(super) fn default_workers() -> usize {
    let logical = std::thread::available_parallelism().map_or(1, usize::from);
    platform::cores()
        .unwrap_or(logical)
        .min(logical)
        .saturating_sub(1)
        .max(1)
}

#[cfg(windows)]
pub(super) mod platform {
    use windows_sys::Win32::System::{Power::*, SystemInformation::*, Threading::*};
    pub(super) fn cores() -> Option<usize> {
        let mut bytes = 0;
        // SAFETY: size query, then a writable, aligned buffer of at least
        // that many bytes. Read only the two DWORD header fields per record.
        unsafe {
            GetLogicalProcessorInformationEx(
                RelationProcessorCore,
                std::ptr::null_mut(),
                &mut bytes,
            )
        };
        if bytes == 0 {
            return None;
        }
        let mut data = vec![0u64; (bytes as usize).div_ceil(8)];
        if unsafe {
            GetLogicalProcessorInformationEx(
                RelationProcessorCore,
                data.as_mut_ptr().cast(),
                &mut bytes,
            )
        } == 0
        {
            return None;
        }
        let mut count = 0;
        let mut pos = 0;
        while pos < bytes as usize {
            let size = (*data.get(pos / 8)? >> 32) as usize;
            if size < 8 || !size.is_multiple_of(8) {
                return None;
            }
            count += 1;
            pos += size;
        }
        (count > 0 && pos == bytes as usize).then_some(count)
    }
    pub(super) fn conditions() -> super::Conditions {
        let mut power = SYSTEM_POWER_STATUS::default();
        let mut memory = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: native structures are initialized for each output call.
        let power_ok = unsafe { GetSystemPowerStatus(&mut power) } != 0;
        let available =
            (unsafe { GlobalMemoryStatusEx(&mut memory) } != 0).then_some(memory.ullAvailPhys);
        super::Conditions {
            available,
            battery: power_ok && power.ACLineStatus == 0,
            saving: power_ok && power.SystemStatusFlag == 1,
        }
    }
    pub(crate) fn background() {
        // SAFETY: the pseudo handle refers only to the current analysis worker.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    }
}
#[cfg(not(windows))]
pub(super) mod platform {
    pub(super) fn cores() -> Option<usize> {
        None
    }
    pub(super) fn conditions() -> super::Conditions {
        super::Conditions::default()
    }
    pub(crate) fn background() {}
}

impl Coordinator {
    #[cfg(feature = "test-fixtures")]
    pub fn simulate_available_memory(&self, bytes: Option<usize>) {
        let inner = self.inner();
        inner
            .resources
            .simulated_memory
            .store(bytes.unwrap_or(usize::MAX), Ordering::Release);
        let mut state = inner.resources.state.lock().unwrap();
        state.1 = Instant::now();
        inner.apply_budget(state.0.budget(inner.resources.conditions()));
    }

    /// Also used while waiting without a reservation. Unlike temporary
    /// playback contention, a memory shortage requires releasing readers.
    pub fn waveform_memory_available(&self, working_bytes: u64) -> bool {
        waveform_fits(self.inner().resources.conditions(), working_bytes)
    }

    pub fn worker_ceiling(&self) -> usize {
        self.inner().resources.state.lock().unwrap().0.ceiling
    }
    /// Compare, persist and apply a cap. Clearing it restores the hardware
    /// limit without recreating workers. Existing attempts yield cooperatively.
    pub fn change_worker_ceiling(
        &self,
        expected: Option<usize>,
        limit: usize,
        persist: impl FnOnce(usize) -> Result<()>,
    ) -> Result<usize> {
        anyhow::ensure!(limit > 0, "Invalid worker limit");
        let inner = self.inner();
        let _serialized = inner.db();
        let before = self.worker_ceiling();
        anyhow::ensure!(
            expected.is_none_or(|v| v == before),
            "The analysis worker limit changed."
        );
        persist(before)?;
        let profile = {
            let mut state = inner.resources.state.lock().unwrap();
            state.0.ceiling = limit;
            state.0.profile
        };
        inner.refresh_budget(Some(profile));
        inner.notify();
        Ok(before)
    }
    /// Reserve one CPU and reader for interactive preparation, whether or
    /// not durable analysis is paused. Call on the preparation worker only.
    /// No waiting. Retry Ok(None) after a change or bounded backoff.
    /// Shutdown and invalid requests are terminal errors.
    pub fn try_reserve_waveform(&self, working_bytes: u64) -> Result<Option<WaveformReservation>> {
        anyhow::ensure!(
            (1..=256 << 20).contains(&working_bytes),
            "Unsupported waveform working set"
        );
        let inner = self.inner();
        inner.healthy()?;
        anyhow::ensure!(!inner.stop.load(Ordering::Acquire), "Analysis has stopped");
        if self.foreground_busy()
            || !self.waveform_memory_available(working_bytes)
            || !inner.resources.reserve_interactive()
        {
            return Ok(None);
        }
        let guard = WaveformReservation {
            owner: Arc::downgrade(&self.0.inner),
            working_bytes,
            since: Instant::now(),
            checked: AtomicUsize::new(0),
            revoked: AtomicBool::new(false),
        };
        anyhow::ensure!(!inner.stop.load(Ordering::Acquire), "Analysis has stopped");
        Ok(guard.permitted().then_some(guard))
    }
}
use std::sync::Arc;
/// A single active waveform preparation. Do not retain across a wait for
/// durable results. Poll permission at the same boundaries as cancellation.
#[must_use]
pub struct WaveformReservation {
    owner: Weak<Inner>,
    working_bytes: u64,
    since: Instant,
    checked: AtomicUsize,
    revoked: AtomicBool,
}

fn waveform_fits(c: Conditions, working_bytes: u64) -> bool {
    c.available
        .is_none_or(|b| b.saturating_sub(256 << 20) >= working_bytes)
}
impl WaveformReservation {
    pub fn permitted(&self) -> bool {
        let Some(inner) = self.owner.upgrade() else {
            return false;
        };
        if inner.stop.load(Ordering::Acquire) || inner.pressure.load(Ordering::Acquire) {
            return false;
        }
        // This path is polled inside decoder loops, including when durable
        // lanes are paused. Sample without waiting on the coordinator locks.
        let tick = (self.since.elapsed().as_millis() / 250) as usize;
        if self.checked.load(Ordering::Relaxed) != tick
            && self.checked.swap(tick, Ordering::Relaxed) != tick
            && !waveform_fits(inner.resources.conditions(), self.working_bytes)
        {
            self.revoked.store(true, Ordering::Release);
        }
        !self.revoked.load(Ordering::Acquire)
    }
}
impl Drop for WaveformReservation {
    fn drop(&mut self) {
        if let Some(inner) = self.owner.upgrade()
            && inner.resources.release_interactive()
        {
            inner.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn intersect_budgets_and_keep_playback_headroom() {
        let mut cap = Capacity {
            workers: 11,
            readers: 8,
            ceiling: AUTOMATIC_WORKERS,
            profile: Performance::Balanced,
        };
        let mut c = Conditions {
            available: Some(8 << 30),
            ..Default::default()
        };
        assert_eq!(cap.budget(c), 6);
        cap.profile = Performance::Maximum;
        assert_eq!(cap.budget(c), 8);
        c.battery = true;
        assert_eq!(cap.budget(c), 6);
        c.available = Some(1536 << 20);
        assert_eq!(cap.budget(c), 2);
        c.saving = true;
        assert_eq!(cap.budget(c), 1);
        assert_eq!(cap.budget(Conditions::default()), 1);
        c.available = Some((1280 << 20) - 1);
        assert_eq!(cap.budget(c), 0);
        assert!(waveform_fits(c, 32 << 20));
        c.available = Some((288 << 20) - 1);
        assert!(!waveform_fits(c, 32 << 20));
        c.available = Some(1280 << 20);
        assert_eq!(cap.budget(c), 1);
    }
    #[test]
    fn idle_workers_resume_after_memory_returns_without_a_new_request() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let c = Coordinator::open(dir.path(), Limits::default())?;
        let inner = c.inner();
        for _ in 0..2 {
            {
                let mut state = inner.resources.state.lock().unwrap();
                state.1 = Instant::now();
                inner.apply_budget(state.0.budget(Conditions {
                    available: Some(128 << 20),
                    ..Default::default()
                }));
            }
            assert_eq!(c.worker_budget(), 0);
            let deadline = Instant::now() + Duration::from_secs(8);
            while c.worker_budget() == 0 {
                let seq = inner.sequence();
                if c.worker_budget() != 0 {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "no worker rechecked available memory"
                );
                inner.wait(seq, Duration::from_millis(100));
            }
        }
        Ok(())
    }

    #[test]
    fn waveform_bursts_only_wake_waiters_after_contention() {
        let r = Resources::new(Limits::default(), Performance::Quiet);
        assert!(r.reserve_interactive());
        assert!(!r.release_interactive());
        assert!(!r.interactive_busy());
        assert!(r.reserve_interactive());
        assert!(r.interactive_busy());
        assert!(r.release_interactive());
        assert!(r.reserve_interactive());
        assert!(!r.reserve_interactive());
        assert!(r.release_interactive());
        assert!(!r.interactive_busy());
    }

    #[test]
    fn interactive_work_shares_a_lane_and_always_yields_to_playback() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let c = Coordinator::open(dir.path(), Limits::default())?;
        c.set_paused(true)?;
        let pressure = crate::Pressure::default();
        pressure.attach(&c);
        assert!(c.try_reserve_waveform(257 << 20).is_err());
        let token = c.try_reserve_waveform(4 << 20)?.unwrap();
        assert!(token.permitted());
        assert!(c.inner().yields_lane(0));
        assert!(c.try_reserve_waveform(4 << 20)?.is_none());
        let hold = pressure.hold();
        assert!(!token.permitted());
        drop(token);
        assert!(c.try_reserve_waveform(4 << 20)?.is_none());
        drop(hold);
        assert!(!c.inner().yields_lane(0));
        assert_eq!(
            c.change_worker_ceiling(None, 1, |_| Ok(()))?,
            AUTOMATIC_WORKERS
        );
        assert!(
            c.change_worker_ceiling(Some(2), AUTOMATIC_WORKERS, |_| Ok(()))
                .is_err()
        );
        assert_eq!(
            c.change_worker_ceiling(Some(1), AUTOMATIC_WORKERS, |_| Ok(()))?,
            1
        );
        let live = c.try_reserve_waveform(1 << 20)?.unwrap();
        c.shutdown();
        assert!(!live.permitted());
        assert!(c.try_reserve_waveform(1 << 20).is_err());
        Ok(())
    }
}
