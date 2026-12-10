//! Foreground work that background analysis yields to. Playback holds
//! pressure while it prepares a voice, before or after the coordinator opens.
use super::{Coordinator, Inner};
use std::sync::{Arc, Mutex, Weak, atomic::Ordering};

/// A shared count of foreground holds. Clones share one count; an attached
/// coordinator follows it.
#[derive(Clone, Default)]
pub struct Pressure(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    holds: usize,
    coordinator: Weak<Inner>,
}

impl State {
    fn apply(&self) {
        if let Some(inner) = self.coordinator.upgrade() {
            inner.pressure.store(self.holds != 0, Ordering::Release);
            inner.notify();
        }
    }
}

impl Pressure {
    /// Hold pressure until the returned guard drops.
    pub fn hold(&self) -> PressureHold {
        let mut state = self.0.lock().unwrap();
        state.holds += 1;
        if state.holds == 1 {
            state.apply();
        }
        PressureHold(self.clone())
    }

    /// Make an opened coordinator follow this count, starting now.
    pub fn attach(&self, coordinator: &Coordinator) {
        let mut state = self.0.lock().unwrap();
        state.coordinator = Arc::downgrade(&coordinator.0.inner);
        state.apply();
    }
}

/// Pressure held until dropped.
#[must_use = "pressure is released when the hold drops"]
pub struct PressureHold(Pressure);

impl Drop for PressureHold {
    fn drop(&mut self) {
        let mut state = self.0.0.lock().unwrap();
        state.holds -= 1;
        if state.holds == 0 {
            state.apply();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attached_coordinator_follows_holds_taken_before_and_after_it_opened() -> anyhow::Result<()>
    {
        let temp = tempfile::tempdir()?;
        let pressure = Pressure::default();
        let early = pressure.hold();
        let coordinator = Coordinator::open(temp.path(), Default::default())?;
        assert!(!coordinator.foreground_busy());
        pressure.attach(&coordinator);
        assert!(coordinator.foreground_busy());
        let late = pressure.hold();
        drop(early);
        assert!(coordinator.foreground_busy());
        drop(late);
        assert!(!coordinator.foreground_busy());
        Ok(())
    }
}
