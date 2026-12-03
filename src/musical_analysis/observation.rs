//! GPUI observation and explicit request commands for the analysis surfaces.
#[cfg(test)]
mod tests;

use super::AnalysisHost;
use crate::store::{Ticket, TrackId, analysis_requests};
use analysis_core::{
    Control, Coordinator, GlobalObservation, Observation, Output, RequestId, RequestInfo,
    RequestObservation, Scope, TrackKey, TrackObservation,
};
use anyhow::{Context as _, Result, ensure};
use gpui::{App, AppContext, Context, Entity, Task};
use std::{sync::Arc, sync::atomic::Ordering, time::Duration};

#[derive(Clone, PartialEq, Eq)]
pub enum Query {
    Summary {
        catalog: [u8; 16],
        tracks: Vec<(TrackId, Option<analysis_core::CatalogPreview>)>,
    },
    Tracks {
        catalog: [u8; 16],
        tracks: Vec<TrackId>,
        before: Option<RequestId>,
        page_size: usize,
    },
    Recent {
        before: Option<RequestId>,
    },
    Global {
        after: Option<RequestId>,
    },
    Request {
        catalog: [u8; 16],
        id: RequestId,
        after: Option<TrackId>,
    },
}

pub enum Snapshot {
    Summary(Vec<analysis_core::TrackSummary>),
    Tracks(Vec<TrackObservation>),
    Global(GlobalObservation),
    Request(RequestObservation),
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

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.ticket.next();
        self.task.take();
        self.query = None;
        self.state = State::Idle;
        cx.notify();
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
                if failed {
                    if changes.recv().await.is_err() { break; }
                    continue;
                }
                let host = host.clone();
                let worker_ticket = ticket.clone();
                let result: Result<Option<Observation<Snapshot>>> = cx
                    .background_spawn(async move {
                        if !worker_ticket.is_current(generation) {
                            return Ok(None);
                        }
                        let Some(coordinator) = host
                            .as_ref()
                            .context("Analysis storage is unavailable")?
                            .observed_coordinator()?
                        else {
                            return Ok(None);
                        };
                        if seen == Some(coordinator.sequence()) {
                            return Ok(None);
                        }
                        Ok(Some(query.read(coordinator)?))
                    })
                    .await;
                if !ticket.is_current(generation) {
                    continue;
                }
                let state = match result {
                    Ok(Some(snapshot)) => {
                        seen = Some(snapshot.sequence);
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
            Self::Request { .. } => Duration::from_secs(1),
            Self::Global { .. } | Self::Recent { .. } => Duration::from_secs(3),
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
            Self::Recent { before } => {
                project(coordinator.observe_recent(*before)?, Snapshot::Global)
            }
            Self::Global { after } => {
                project(coordinator.observe_global(*after)?, Snapshot::Global)
            }
            Self::Request { catalog, id, after } => project(
                coordinator.observe_request(*catalog, *id, *after)?,
                Snapshot::Request,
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
    Release,
    Prioritize,
}

/// An explicit submission from a track surface has exactly one track owner.
/// The caller supplies its operation token for idempotent retry.
pub fn submit_track(
    key: TrackKey,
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
    output: Output,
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
        let s = c.begin_scope(&token, catalog, scope, output)?;
        c.label_request(s.id, &target.name)?;
        if next {
            c.prioritize(s.id)?;
        }
        host.wake_resolver();
        Ok(s.id)
    })
}

pub enum WorkloadAction {
    Pause(bool),
    Parallel(bool),
}

pub fn workload(action: WorkloadAction, cx: &App) -> Task<Result<()>> {
    command(cx, move |host, c, _| {
        match action {
            WorkloadAction::Pause(value) => c.set_paused(value)?,
            WorkloadAction::Parallel(value) => c.set_parallel(value)?,
        }
        host.wake_resolver();
        Ok(())
    })
}

/// Call from a request surface after showing the scope of the whole request.
pub fn control_request(request: &RequestInfo, action: RequestAction, cx: &App) -> Task<Result<()>> {
    let (catalog, id, token) = (request.catalog, request.id, request.token.clone());
    command(cx, move |host, coordinator, alive| {
        let profile = &host.0.profile;
        let info = coordinator.request(id)?;
        ensure!(
            info.catalog == catalog && info.token == token,
            "The analysis request changed"
        );
        ensure!(
            analysis_requests::catalog_instance(profile)? == catalog,
            "The request belongs to a different Library"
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
            RequestAction::Retry if !info.sealed => {
                coordinator.control(id, Control::Resume)?;
                coordinator.begin_scope(&token, catalog, info.scope, info.output)?;
                host.wake_resolver();
                Ok(())
            }
            RequestAction::Retry => {
                let _slot = host
                    .0
                    .command
                    .try_lock()
                    .map_err(|_| anyhow::anyhow!("Another request is being retried"))?;
                analysis_requests::retry(profile, coordinator, id, alive)
            }
            RequestAction::Release => coordinator.release(id),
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
