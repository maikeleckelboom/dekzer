//! GPUI observation and explicit request commands for the analysis surfaces.
#[cfg(test)]
mod tests;

use super::AnalysisHost;
use analysis_core::{
    Control, Coordinator, Observation, Output, ProblemTrack, RequestId, Scope, TrackObservation,
    WorkloadsObservation,
};
use anyhow::{Context as _, Result, ensure};
use gpui::{App, AppContext, Context, Entity, Task};
use library_core::store::{Ticket, analysis_requests};
use std::{sync::Arc, sync::atomic::Ordering, time::Duration};

/// A passive waveform grid read can verify an entire recording.
/// Latch an interruption even if playback finishes before the read unwinds.
/// A deferred read keeps the last snapshot and retries on the observer timer.
pub(crate) fn passive_music_read<T>(
    coordinator: &Coordinator,
    ticket: &Ticket,
    generation: u64,
    read: impl FnOnce(&dyn Fn() -> bool) -> Result<T>,
) -> Result<Option<T>> {
    let interrupted = std::cell::Cell::new(false);
    let valid = || {
        if coordinator.foreground_busy() || !ticket.is_current(generation) {
            interrupted.set(true);
        }
        !interrupted.get()
    };
    if !valid() {
        return Ok(None);
    }
    let result = read(&valid);
    if valid() { result.map(Some) } else { Ok(None) }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Query {
    Summary {
        catalog: [u8; 16],
        tracks: Vec<(i64, Option<analysis_core::CatalogPreview>)>,
    },
    Tracks {
        catalog: [u8; 16],
        tracks: Vec<i64>,
        before: Option<RequestId>,
        page_size: usize,
    },
    /// Unfinished work, settled problems and the tracks computing now.
    Workloads(analysis_core::WorkloadQuery),
    /// One page of tracks in a workload that need attention.
    Problems {
        workload: RequestId,
        after: Option<i64>,
    },
}

pub enum Snapshot {
    Summary(Vec<analysis_core::TrackSummary>),
    Tracks(Vec<TrackObservation>),
    Workloads(Box<WorkloadsObservation>),
    Problems(Vec<ProblemTrack>, Option<i64>),
}

pub enum State {
    Idle,
    Loading,
    Ready(Box<Observation<Snapshot>>),
    Unavailable(String),
}

/// Keep one entity per presented viewport, popover or global surface.
/// Observation is independent of request and presentation-lease ownership.
pub struct Observer {
    state: State,
    query: Option<Arc<Query>>,
    ticket: Ticket,
    task: Option<Task<()>>,
    wake: async_channel::Sender<()>,
    changes: async_channel::Receiver<()>,
}

impl Observer {
    pub fn open(query: Query, app: &mut App) -> Entity<Self> {
        app.new(|cx| {
            let (wake, changes) = async_channel::bounded(1);
            if let Some(host) = cx.try_global::<AnalysisHost>() {
                host.observe_commands(&wake);
            }
            let mut observer = Self {
                state: State::Idle,
                query: None,
                ticket: Ticket::default(),
                task: None,
                wake,
                changes,
            };
            observer.replace(query, cx);
            observer
        })
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    #[cfg(test)]
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.ticket.next();
        self.task.take();
        self.query = None;
        self.state = State::Idle;
        cx.notify();
    }

    pub fn query(&self) -> Option<&Query> {
        self.query.as_deref()
    }

    pub fn replace(&mut self, query: Query, cx: &mut Context<Self>) {
        self.ticket.next();
        self.query = Some(Arc::new(query));
        self.state = State::Loading;
        cx.notify();
        if self.task.is_some() {
            let _ = self.wake.try_send(());
            return;
        }
        let changes = self.changes.clone();
        let wake = self.wake.clone();

        let host = cx.try_global::<AnalysisHost>().cloned();
        let ticket = self.ticket.clone();
        self.task = Some(cx.spawn(async move |observer, cx| {
            let mut last_generation = None;
            let mut seen = None;
            let mut failed = false;
            while let Ok(Some(query)) = observer.update(cx, |this, _| this.query.clone()) {
                let generation = ticket.current();
                if last_generation != Some(generation) {
                    last_generation = Some(generation);
                    seen = None;
                    failed = false;
                }
                let interval = query.interval();
                let interval = if failed { Duration::from_secs(2) } else { interval };
                let host = host.clone();
                let edits = host.as_ref().map(AnalysisHost::music_generation);
                let worker_ticket = ticket.clone();
                let result: Result<Option<Observation<Snapshot>>> = cx
                    .background_spawn(async move {
                        if !worker_ticket.is_current(generation) {
                            return Ok(None);
                        }
                        let host = host
                            .as_ref()
                            .context("Analysis storage is unavailable")?;
                        let Some(coordinator) = host.observed_coordinator()?
                        else {
                            return Ok(None);
                        };
                        if seen == Some((coordinator.sequence(), edits)) {
                            return Ok(None);
                        }
                        let mut result = query.read(coordinator)?;
                        if let Query::Summary { catalog, tracks } = &*query
                            && let Snapshot::Summary(rows) = &mut result.data
                        {
                            // Table corrections use the verified catalog observation
                            // and stored dimensions. They never reopen recordings.
                            library_core::store::markers::music::apply_corrections(
                                &host.0.profile, *catalog, tracks, rows,
                                &|| worker_ticket.is_current(generation),
                            )?;
                        }
                        Ok(Some(result))
                    })
                    .await;
                if !ticket.is_current(generation) {
                    continue;
                }
                let state = match result {
                    Ok(Some(snapshot)) => {
                        failed = false;
                        seen = Some((snapshot.sequence, edits));
                        Some(State::Ready(Box::new(snapshot)))
                    }
                    Ok(None) => None,
                    Err(error) => {
                        failed = true;
                        Some(State::Unavailable(format!("{error:#}")))
                    }
                };
                if let Some(state) = state
                    && observer
                        .update(cx, |this, cx| {
                            if let (State::Ready(old), State::Ready(new)) = (&this.state, &state)
                                && matches!((&old.data,&new.data),(Snapshot::Summary(a),Snapshot::Summary(b)) if a==b) {
                                return;
                            }
                            this.state = state;
                            cx.notify();
                        })
                        .is_err()
                {
                    break;
                }
                let timer = cx.background_executor().timer(interval);
                let signal = wake.clone();
                let _timer = cx.background_spawn(async move { timer.await; let _ = signal.try_send(()); });
                if changes.recv().await.is_err() { break; }
            }
        }));
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        self.ticket.next();
    }
}

impl Query {
    fn interval(&self) -> Duration {
        match self {
            Self::Tracks { .. } | Self::Summary { .. } => Duration::from_millis(200),
            // Event-maintained counters keep a library-wide workload cheap.
            Self::Workloads(_) => Duration::from_secs(1),
            Self::Problems { .. } => Duration::from_secs(2),
        }
    }

    fn read(&self, coordinator: &Coordinator) -> Result<Observation<Snapshot>> {
        fn project<T>(
            o: Observation<T>,
            wrap: impl FnOnce(T) -> Snapshot,
        ) -> Observation<Snapshot> {
            Observation {
                sequence: o.sequence,
                data: wrap(o.data),
            }
        }
        Ok(match self {
            Self::Summary { catalog, tracks } => project(
                coordinator.observe_summary(*catalog, tracks)?,
                Snapshot::Summary,
            ),
            Self::Tracks {
                catalog,
                tracks,
                before,
                page_size,
            } => project(
                coordinator.observe_tracks(*catalog, tracks, *before, *page_size)?,
                Snapshot::Tracks,
            ),
            Self::Workloads(query) => project(coordinator.observe_workload_page(*query)?, |page| {
                Snapshot::Workloads(Box::new(page))
            }),
            Self::Problems { workload, after } => project(
                coordinator.observe_problems(*workload, *after)?,
                |(rows, next)| Snapshot::Problems(rows, next),
            ),
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub enum RequestAction {
    Pause,
    Resume,
    Cancel,
    Retry,
    Prioritize,
}

/// An explicit submission for one track owner. The caller supplies its
/// operation token for idempotent retry.
#[cfg(test)]
pub fn submit_track(
    key: analysis_core::TrackKey,
    token: String,
    output: Output,
    cx: &App,
) -> Task<Result<RequestId>> {
    command(cx, move |host, coordinator, alive| {
        analysis_requests::submit_in_catalog(
            &host.0.profile,
            coordinator,
            (key.catalog, &token),
            Scope::Track(key.track),
            output,
            alive,
        )
    })
}

pub(crate) fn admit(
    target: super::presentation::Preparation,
    output: Option<Output>,
    next: bool,
    cx: &App,
) -> Task<Result<RequestId>> {
    let catalog = target.catalog;
    let token = format!("desktop-{:032x}", fastrand::u128(..));
    command(cx, move |host, c, _| {
        ensure!(
            analysis_requests::catalog_instance(&host.0.profile)? == catalog,
            "The Library changed"
        );
        let scope = match target.target {
            super::presentation::TargetScope::Catalog(scope) => scope,
            super::presentation::TargetScope::Album { album, release } => {
                let owner =
                    analysis_requests::owner_in_catalog(&host.0.profile, catalog, album, release)?;
                if release {
                    Scope::Release(owner)
                } else {
                    Scope::Disc(owner)
                }
            }
        };
        let s = c.admit_preparation(&token, catalog, scope, output)?;
        c.label_request(s.id, &target.name)?;
        // Asking again for paused work continues it rather than starting over.
        if c.request(s.id)?.control == "paused" {
            c.control(s.id, Control::Resume)?;
        }
        if next {
            c.prioritize(s.id)?;
        }
        host.wake_resolver();
        Ok(s.id)
    })
}

pub enum WorkloadAction {
    Pause(bool),
    PauseBackground,
    CancelGrid(analysis_core::MusicWork),
    Performance(analysis_core::Performance),
    WorkerLimit(usize),
    /// Persist and apply the payload budget for analysis results.
    StorageLimit(u64),
}

pub fn workload(action: WorkloadAction, cx: &mut App) -> Task<Result<()>> {
    match action {
        WorkloadAction::CancelGrid(work) => command(cx, move |_, c, _| c.cancel_music(&work)),
        WorkloadAction::PauseBackground => command(cx, |host, c, _| {
            c.pause_background()?;
            host.wake_resolver();
            Ok(())
        }),
        WorkloadAction::Pause(value) => command(cx, move |host, coordinator, _| {
            coordinator.set_paused(value)?;
            host.wake_resolver();
            Ok(())
        }),
        WorkloadAction::Performance(value) => edit_policy(
            value,
            "Change Analysis Execution Mode",
            cx,
            |_, coordinator, expected, target| coordinator.change_performance(expected, target),
        ),
        WorkloadAction::WorkerLimit(value) => edit_policy(
            value,
            "Change Analysis Worker Limit",
            cx,
            |host, c, expected, target| {
                c.change_worker_ceiling(expected, target, |before| {
                    ensure!(
                        super::limits(&host.0.profile)?.cpu_lanes == before,
                        "The saved analysis worker limit changed."
                    );
                    super::persist_limit(
                        &host.0.profile,
                        "cpu_lanes",
                        (target != analysis_core::AUTOMATIC_WORKERS).then_some(target as u64),
                    )
                })
            },
        ),
        WorkloadAction::StorageLimit(value) => edit_policy(
            value,
            "Change Analysis Storage Limit",
            cx,
            |host, coordinator, expected, target| {
                coordinator.change_storage_budget(expected, target, |before| {
                    ensure!(
                        super::limits(&host.0.profile)?.storage_bytes == before,
                        "The saved analysis storage limit changed."
                    );
                    super::persist_storage_limit(&host.0.profile, target)
                })
            },
        ),
    }
}

#[derive(Default)]
struct PolicyWrites(crate::editing::WriteOrder);
impl gpui::Global for PolicyWrites {}

fn edit_policy<T: Copy + PartialEq + Send + 'static>(
    value: T,
    label: &'static str,
    cx: &mut App,
    apply: fn(&AnalysisHost, &Coordinator, Option<T>, T) -> Result<T>,
) -> Task<Result<()>> {
    let submit = move |expected, target, cx: &mut App| {
        let host = cx.try_global::<AnalysisHost>().cloned();
        let executor = cx.background_executor().clone();
        cx.default_global::<PolicyWrites>()
            .0
            .submit(&executor, move || {
                let host = host.context("Analysis storage is unavailable")?;
                ensure!(
                    host.0.active.load(Ordering::Acquire),
                    "Analysis is shutting down"
                );
                let result = apply(&host, host.coordinator()?, expected, target);
                if result.is_ok() {
                    host.wake_resolver();
                }
                host.command_finished();
                result
            })
    };
    let intent = crate::editing::begin(cx);
    let work = submit(None, value, cx);
    cx.spawn(async move |_| {
        let result = work.await;
        intent.observe(&result);
        let before = result?;
        if before != value {
            intent.commit(label, 0, move |dir, window, cx, replay| {
                let (expected, target) = dir.values(&before, &value);
                let work = submit(Some(*expected), *target, cx);
                window
                    .spawn(cx, async move |cx| {
                        let result = work.await;
                        let _ = cx.update(|window, cx| match result {
                            Ok(_) => replay.complete(),
                            Err(error) => crate::editing::notify(window, format!("{error:#}"), cx),
                        });
                    })
                    .detach();
            });
        }
        Ok(())
    })
}

/// Control a whole workload by its first request, from a surface that
/// showed its scope.
pub fn control_request(
    catalog: [u8; 16],
    id: RequestId,
    action: RequestAction,
    cx: &App,
) -> Task<Result<()>> {
    command(cx, move |host, coordinator, _| {
        let profile = &host.0.profile;
        let info = coordinator.request(id)?;
        ensure!(info.catalog == catalog, "The analysis work changed");
        ensure!(
            analysis_requests::catalog_instance(profile)? == catalog,
            "This work belongs to a different Library"
        );
        match action {
            RequestAction::Pause => coordinator.control(id, Control::Pause),
            RequestAction::Resume => {
                coordinator.control(id, Control::Resume)?;
                host.wake_resolver();
                Ok(())
            }
            RequestAction::Prioritize => {
                coordinator.prioritize(id)?;
                host.wake_resolver();
                Ok(())
            }
            RequestAction::Cancel => coordinator.control(id, Control::Cancel),
            RequestAction::Retry => {
                coordinator.queue_retry(id)?;
                host.wake_resolver();
                Ok(())
            }
        }
    })
}

fn command<T: Send + 'static>(
    cx: &App,
    work: impl FnOnce(&AnalysisHost, &Coordinator, &dyn Fn() -> bool) -> Result<T> + Send + 'static,
) -> Task<Result<T>> {
    let host = cx.try_global::<AnalysisHost>().cloned();
    let executor = cx.background_executor();
    let (send, receive) = async_channel::bounded(1);
    executor
        .spawn(async move {
            let result = (|| {
                let host = host.context("Analysis storage is unavailable")?;
                let alive = || host.0.active.load(Ordering::Acquire);
                ensure!(alive(), "Analysis is shutting down");
                let result = work(&host, host.coordinator()?, &alive);
                host.command_finished();
                result
            })();
            let _ = send.try_send(result);
        })
        .detach();
    executor.spawn(async move {
        receive
            .recv()
            .await
            .context("The analysis command stopped")?
    })
}

/// The receiver is a panel's ownership token. Keep the prior token through
/// admission so consecutive CUE chapters can hand off a running source pass.
/// Both acquisition and final release touch SQLite and stay off the UI thread.
pub(crate) fn inspect_music(
    host: AnalysisHost,
    track: analysis_core::TrackKey,
    target: analysis_core::Target,
    retry: bool,
    previous: Option<async_channel::Receiver<analysis_core::MusicPhase>>,
    cx: &App,
) -> async_channel::Receiver<analysis_core::MusicPhase> {
    use analysis_core::MusicPhase;
    let (publish, phases) = async_channel::bounded(1);
    let executor = cx.background_executor().clone();
    cx.background_spawn(async move {
        if publish.is_closed() {
            return;
        }
        let admitted = (|| {
            let lease = host.coordinator()?.playback_music(track, &target)?;
            if retry {
                lease.retry_music()?;
            }
            anyhow::Ok(lease)
        })();
        drop(previous);
        let lease = match admitted {
            Ok(lease) => lease,
            Err(error) => {
                let _ = publish.try_send(MusicPhase::Failed(error.to_string()));
                return;
            }
        };
        let mut last = None;
        while !publish.is_closed() && host.0.active.load(Ordering::Acquire) {
            let phase = lease
                .music_phase()
                .unwrap_or_else(|e| MusicPhase::Failed(e.to_string()));
            if last.as_ref() != Some(&phase) && publish.send(phase.clone()).await.is_err() {
                break;
            }
            if phase == MusicPhase::Canceled {
                break;
            }
            if phase == MusicPhase::Ready {
                // Keep completed evidence pinned for the visible chapter.
                publish.closed().await;
                break;
            }
            last = Some(phase);
            executor.timer(Duration::from_millis(180)).await;
        }
    })
    .detach();
    phases
}
