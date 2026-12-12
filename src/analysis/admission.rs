//! One interactive reader shares the durable coordinator's CPU and I/O
//! budget. The worker parks at decoder checkpoints without unwinding the
//! partly measured analyzer. No token spans a publication or lease wait.
use analysis_core::{Coordinator, WaveformReservation};
use anyhow::{Result, ensure};
use std::{cell::RefCell, time::Duration};

// Incremental working set for one read. The decoder, PCM feed, FFT scratch
// and snapshots are short-lived. The detail store charges its own tiles.
pub(super) const WORKING_BYTES: u64 = 32 << 20;

pub(super) fn run<T>(
    coordinator: Option<&Coordinator>,
    current: &dyn Fn() -> bool,
    operation: impl FnOnce(&dyn Fn() -> bool) -> Result<T>,
) -> Result<T> {
    let Some(coordinator) = coordinator else {
        // Standalone hosts without durable analysis keep one serial reader.
        return operation(current);
    };
    let token = RefCell::new(None::<WaveformReservation>);
    let failure = RefCell::new(None);
    let retry = std::cell::Cell::new(1);
    let ready = || {
        while current() && failure.borrow().is_none() {
            if token
                .borrow()
                .as_ref()
                .is_some_and(WaveformReservation::permitted)
            {
                return true;
            }
            token.take();
            match coordinator.try_reserve_waveform(WORKING_BYTES) {
                Ok(Some(grant)) => {
                    retry.set(1);
                    *token.borrow_mut() = Some(grant);
                }
                Ok(None) => {
                    // Short startup holds often clear before a full backoff.
                    std::thread::sleep(Duration::from_millis(retry.get()));
                    retry.set((retry.get() * 2).min(8));
                }
                Err(error) => *failure.borrow_mut() = Some(error),
            }
        }
        false
    };
    let result = if ready() {
        Some(operation(&ready))
    } else {
        None
    };
    if let Some(error) = failure.into_inner() {
        return Err(error);
    }
    ensure!(current(), "Waveform superseded");
    result.ok_or_else(|| anyhow::anyhow!("Waveform superseded"))?
}
