//! Work the application does on its own, summarized for the window's
//! corner while the Activity panel is out of view: collections being
//! scanned and analysis under way, held or blocked. One ring stands for all
//! of it; its tooltip names each kind of work with its numbers and, once
//! the pace is credible, the time left. Finished work and work that only
//! needs the listener leave the corner to the Activity panel.
use crate::{
    analysis::{
        host::observation::{Observer, Query, Snapshot, State},
        pace::{Pace, remaining},
    },
    catalog::{Catalog, CatalogEvent},
    ui::{activity::Phase, facts::count},
};
use analysis_core::{WorkloadQuery, WorkloadsObservation};
use gpui_kit::{prelude::*, *};
use std::time::Instant;

pub(super) struct Background {
    catalog: Entity<Catalog>,
    observer: Entity<Observer>,
    pace: Pace,
    expiry: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

/// What the corner shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Summary {
    pub phase: Phase,
    pub label: String,
    /// Analysis cannot continue until the listener acts.
    pub blocked: bool,
    /// One line per kind of work.
    pub lines: Vec<String>,
}

impl Background {
    pub(super) fn new(catalog: Entity<Catalog>, cx: &mut Context<Self>) -> Self {
        let observer = Observer::open(Query::Workloads(WorkloadQuery::default()), cx);
        let observed = cx.observe(&observer, |this, observer, cx| {
            if let State::Ready(ready) = observer.read(cx).state()
                && let Snapshot::Workloads(s) = &ready.data
            {
                this.pace.observe(s);
            }
            this.expire(cx);
            cx.notify();
        });
        let scans = cx.subscribe(&catalog, |_, _, event: &CatalogEvent, cx| {
            if matches!(event, CatalogEvent::ScanActivity) {
                cx.notify();
            }
        });
        Self {
            catalog,
            observer,
            pace: Pace::default(),
            expiry: None,
            _subscriptions: [observed, scans],
        }
    }

    fn snapshot<'a>(&'a self, cx: &'a App) -> Option<&'a WorkloadsObservation> {
        match self.observer.read(cx).state() {
            State::Ready(ready) => match &ready.data {
                Snapshot::Workloads(w) => Some(w),
                _ => None,
            },
            _ => None,
        }
    }

    /// Withdraws the time left once results stop arriving.
    fn expire(&mut self, cx: &mut Context<Self>) {
        self.expiry = self.pace.next_expiry().map(|deadline| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now()))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.expire(cx);
                    cx.notify();
                });
            })
        });
    }

    pub(super) fn summary(&self, cx: &App) -> Option<Summary> {
        let mut lines = Vec::new();
        let mut label = "Indexing".to_owned();
        let mut phase = None;
        for collection in &self.catalog.read(cx).collections {
            let Some(status) = collection.status else {
                continue;
            };
            let Some(scan) = status.phase() else {
                continue;
            };
            let name = &collection.root.name;
            lines.push(match status.count() {
                Some(n) => format!("Scanning {name} · {n}"),
                None => format!("Scanning {name}"),
            });
            phase = Some(if lines.len() == 1 {
                scan
            } else {
                Phase::Running
            });
        }
        let mut tasks = lines.len();
        let mut blocked = false;
        if let Some(s) = self.snapshot(cx)
            && let Some(analysis) = analysis(s, &self.pace)
        {
            tasks += s.open_page.total;
            label = analysis.label;
            lines.push(analysis.line);
            blocked = analysis.blocked;
            // Two kinds of work at once have no single extent.
            phase = Some(match phase {
                Some(_) => Phase::Running,
                None => analysis.phase,
            });
        }
        if lines.len() > 1 {
            label = format!("{tasks} tasks");
        }
        Some(Summary {
            label,
            phase: phase?,
            blocked,
            lines,
        })
    }
}

#[derive(Debug, PartialEq)]
struct Analysis {
    label: String,
    phase: Phase,
    blocked: bool,
    line: String,
}

/// Unfinished analysis, reduced to what the corner says about it.
#[derive(Clone, Copy, Default)]
struct Totals {
    /// Every workload has bound its tracks, so the total is known.
    sealed: bool,
    done: u64,
    total: u64,
    found: u64,
    held: bool,
    storage_full: bool,
    drive_full: bool,
    waiting_for_playback: bool,
    seconds_left: Option<f64>,
}

/// Unfinished analysis as one line: how many tracks are done of how many,
/// and either the time left or why it is held.
fn analysis(s: &WorkloadsObservation, pace: &Pace) -> Option<Analysis> {
    if s.open_page.total > 1 {
        let n = s.open_page.total;
        let held = s.paused || s.paused_total == n;
        let state = if s.storage_blocked {
            "Storage full"
        } else if held {
            "Paused"
        } else {
            "Analysis"
        };
        return Some(Analysis {
            label: format!("{state} · {n}"),
            phase: if held || s.storage_blocked {
                Phase::Queued
            } else {
                Phase::Running
            },
            blocked: s.storage_blocked,
            line: format!("{state} · {n} requests"),
        });
    }
    let w = s.open.first().or(s.library.as_ref())?;
    let p = &w.progress;
    if crate::analysis::host::presentation::individual(&w.request.scope).is_some()
        && !w.request.sealed
    {
        let held = s.paused || w.request.control == "paused";
        let label = if held { "Paused" } else { "Checking file" };
        return Some(Analysis {
            label: label.to_owned(),
            line: format!("{} · {label}", w.label.as_deref().unwrap_or("Track")),
            phase: if held { Phase::Queued } else { Phase::Running },
            blocked: false,
        });
    }
    Some(describe(Totals {
        sealed: w.request.sealed,
        done: p.complete,
        total: p.tracks,
        found: p.bound,
        held: s.paused || w.request.control == "paused",
        storage_full: s.storage_blocked,
        drive_full: s.drive_space_low,
        waiting_for_playback: s.foreground_busy && p.running == 0,
        seconds_left: pace.seconds_left(w, s),
    }))
}

fn describe(t: Totals) -> Analysis {
    let known = t.sealed && t.total > 0;
    let numbers = if known {
        format!("{} of {} tracks ready", count(t.done), count(t.total))
    } else {
        format!("{} found", count(t.found))
    };
    let state = if t.storage_full {
        Some(
            if t.drive_full {
                "Drive full"
            } else {
                "Storage full"
            }
            .to_owned(),
        )
    } else if t.held {
        Some("Paused".to_owned())
    } else if t.waiting_for_playback {
        Some("Waiting for playback".to_owned())
    } else {
        t.seconds_left.map(remaining)
    };
    let label = if t.storage_full {
        "Storage full".to_owned()
    } else if t.held {
        "Paused".to_owned()
    } else if let Some(time) = &state {
        time.clone()
    } else if known {
        format!("Analysis {}%", 100 * t.done / t.total)
    } else {
        "Analyzing".to_owned()
    };
    let line = match state {
        Some(state) => format!("Analyzing · {numbers} · {state}"),
        None => format!("Analyzing · {numbers}"),
    };
    let phase = if known {
        Phase::Progress(t.done as f32 / t.total as f32)
    } else if t.held || t.storage_full {
        Phase::Queued
    } else {
        Phase::Running
    };
    Analysis {
        label,
        phase,
        blocked: t.storage_full,
        line,
    }
}

#[cfg(test)]
mod tests {
    use super::{Phase, Totals, describe};

    #[test]
    fn the_corner_says_how_far_analysis_is_and_why_it_waits() {
        let binding = describe(Totals {
            found: 2176,
            ..Totals::default()
        });
        assert_eq!(binding.line, "Analyzing · 2,176 found");
        assert_eq!(binding.phase, Phase::Running);

        let running = Totals {
            sealed: true,
            done: 412,
            total: 2517,
            seconds_left: Some(370.),
            ..Totals::default()
        };
        let analysis = describe(running);
        assert_eq!(
            analysis.line,
            "Analyzing · 412 of 2,517 tracks ready · 6 min left"
        );
        assert_eq!(analysis.phase, Phase::Progress(412. / 2517.));
        // Without a credible pace there is no time, never a guess.
        let unknown = describe(Totals {
            seconds_left: None,
            ..running
        });
        assert_eq!(unknown.line, "Analyzing · 412 of 2,517 tracks ready");

        let paused = describe(Totals {
            held: true,
            ..running
        });
        assert_eq!(
            paused.line,
            "Analyzing · 412 of 2,517 tracks ready · Paused"
        );
        assert_eq!(paused.phase, analysis.phase);

        let full = describe(Totals {
            storage_full: true,
            ..running
        });
        assert!(full.blocked);
        assert_eq!(
            full.line,
            "Analyzing · 412 of 2,517 tracks ready · Storage full"
        );
    }
}
