//! How fast analysis work advances and how long it has left: one estimate
//! for the Activity panel and the window's background indicator. An
//! estimate appears only once results have arrived steadily for a while
//! and is withdrawn as soon as they stop, so a stalled or held workload
//! never shows a time.
use analysis_core::{FocusedWorkload, WorkloadObservation, WorkloadsObservation};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

/// Rates average over this window so bursts of reuse or short files do not
/// swing the estimate.
const RATE_WINDOW: Duration = Duration::from_secs(120);
const RATE_SETTLE: Duration = Duration::from_secs(20);

/// Completed results of one running workload over time.
#[derive(Default)]
struct Rate {
    samples: VecDeque<(Instant, u64)>,
    /// When the result count last grew.
    advanced: Option<Instant>,
}

impl Rate {
    fn sample(&mut self, results: u64, now: Instant) {
        if self.samples.back().is_some_and(|(_, r)| results < *r) {
            self.samples.clear();
            self.advanced = None;
        }
        if self.samples.back().is_none_or(|(_, r)| results > *r) {
            self.advanced = Some(now);
        }
        self.samples.push_back((now, results));
        while self
            .samples
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t) > RATE_WINDOW)
            && self.samples.len() > 2
        {
            self.samples.pop_front();
        }
    }

    /// Results per second, once enough time has passed to be credible and
    /// only while results keep arriving.
    fn per_second(&self, now: Instant) -> Option<f64> {
        let ((t0, r0), (t1, r1)) = (self.samples.front()?, self.samples.back()?);
        let elapsed = t1.duration_since(*t0);
        let stalled = now.saturating_duration_since(self.advanced?) >= RATE_SETTLE;
        (elapsed >= RATE_SETTLE && r1 > r0 && !stalled)
            .then(|| (r1 - r0) as f64 / elapsed.as_secs_f64())
    }
}

/// The pace of every workload that is free to run.
#[derive(Default)]
pub(crate) struct Pace {
    rates: HashMap<i64, Rate>,
}

impl Pace {
    /// Samples the workloads in an observation. Held, blocked and still
    /// unbound workloads drop their estimate.
    pub(crate) fn observe(&mut self, s: &WorkloadsObservation) {
        let now = Instant::now();
        let focused = match &s.focused {
            Some(FocusedWorkload::Open(w)) => Some(w),
            _ => None,
        };
        let mut live: Vec<(i64, u64)> = s
            .open
            .iter()
            .chain(s.library.as_ref())
            .chain(focused)
            .filter(|w| free(w, s))
            .map(|w| (w.request.id.0, w.progress.results))
            .collect();
        live.sort_unstable();
        live.dedup();
        self.rates.retain(|id, _| live.iter().any(|(l, _)| l == id));
        for (id, results) in live {
            self.rates.entry(id).or_default().sample(results, now);
        }
    }

    /// Seconds the workload has left, if its pace is known.
    pub(crate) fn seconds_left(
        &self,
        w: &WorkloadObservation,
        s: &WorkloadsObservation,
    ) -> Option<f64> {
        let p = &w.progress;
        if !free(w, s) || p.results_pending == 0 || p.waiting + p.running == 0 {
            return None;
        }
        let rate = self
            .rates
            .get(&w.request.id.0)?
            .per_second(Instant::now())?;
        Some(p.results_pending as f64 / rate)
    }

    /// Seconds until all running work is done, at the workloads' combined
    /// pace, since they share the workers. `None` unless every running
    /// workload has a known pace.
    pub(crate) fn seconds_left_overall(&self, s: &WorkloadsObservation) -> Option<f64> {
        let mut running = s
            .open
            .iter()
            .chain(s.library.as_ref())
            .filter(|w| free(w, s) && w.progress.results_pending > 0)
            .peekable();
        running.peek()?;
        let mut pending = 0u64;
        let mut rate = 0f64;
        let now = Instant::now();
        for w in running {
            pending += w.progress.results_pending;
            rate += self.rates.get(&w.request.id.0)?.per_second(now)?;
        }
        Some(pending as f64 / rate)
    }

    /// When an estimate next lapses if no new results arrive.
    pub(crate) fn next_expiry(&self) -> Option<Instant> {
        let now = Instant::now();
        self.rates
            .values()
            .filter_map(|rate| {
                (rate.per_second(now).is_some()).then_some(rate.advanced? + RATE_SETTLE)
            })
            .min()
    }
}

/// Whether a workload is free to advance.
fn free(w: &WorkloadObservation, s: &WorkloadsObservation) -> bool {
    let r = &w.request;
    r.sealed
        && r.control == "active"
        && !s.paused
        && !s.foreground_busy
        && !s.storage_blocked
        && !r.retry_pending
}

/// A time left, as the listener reads it.
pub(crate) fn remaining(seconds: f64) -> String {
    let minutes = (seconds / 60.).round() as u64;
    if seconds < 60. {
        "< 1 min left".into()
    } else if minutes < 60 {
        format!("{minutes} min left")
    } else {
        let hours = seconds / 3600.;
        if hours < 10. {
            format!("{hours:.1} h left")
        } else {
            format!("{hours:.0} h left")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, Rate, remaining};

    #[test]
    fn estimates_read_plainly_and_only_while_results_arrive() {
        assert_eq!(remaining(30.), "< 1 min left");
        assert_eq!(remaining(185.), "3 min left");
        assert_eq!(remaining(5400.), "1.5 h left");
        let mut rate = Rate::default();
        let start = Instant::now();
        rate.sample(0, start);
        assert_eq!(rate.per_second(start + Duration::from_secs(0)), None);
        rate.sample(60, start + Duration::from_secs(30));
        assert_eq!(rate.per_second(start + Duration::from_secs(30)), Some(2.));
        // Results that stop arriving withdraw the estimate.
        rate.sample(60, start + Duration::from_secs(55));
        assert_eq!(rate.per_second(start + Duration::from_secs(55)), None);
        // A restarted workload starts a new estimate.
        rate.sample(10, start + Duration::from_secs(56));
        assert_eq!(rate.per_second(start + Duration::from_secs(56)), None);
    }
}
