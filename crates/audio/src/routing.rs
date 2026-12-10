//! One transport orders policy changes and owns the live renderer. The device
//! worker may only return a survey or a silent candidate; it cannot route sound.
use super::{ActiveOutput, Endpoint, Engine, output};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputPolicy {
    #[default]
    SystemDefault,
    Device {
        id: String,
        name: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputPhase {
    #[default]
    Searching,
    Switching,
    Ready,
    Unavailable,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutputStatus {
    pub policy: OutputPolicy,
    pub available: Vec<Endpoint>,
    pub active: Option<ActiveOutput>,
    pub phase: OutputPhase,
    pub detail: Option<String>,
    pub xruns: u64,
    pub callback_frames: u32,
    pub latency_us: Option<u64>,
    pub switch_gap_us: Option<u64>,
    pub queued_source_frames: Option<usize>,
}

impl OutputPolicy {
    pub(super) fn destination<'a>(&self, inventory: &'a output::Inventory) -> Option<&'a Endpoint> {
        let id = match self {
            Self::SystemDefault => inventory.default_id.as_ref()?,
            Self::Device { id, .. } => id,
        };
        inventory
            .endpoints
            .iter()
            .find(|endpoint| &endpoint.id == id)
    }
}

enum Job {
    Survey(Option<Endpoint>),
    Open {
        endpoint: Endpoint,
        follow_default: bool,
    },
}

enum Reply {
    Survey(Result<(output::Inventory, Option<output::MixConfig>)>),
    Open(Result<Box<output::Candidate>>),
    DefaultChanged,
}

pub(super) struct Routing {
    jobs: Option<mpsc::SyncSender<(u64, Job)>>,
    results: mpsc::Receiver<(u64, Reply)>,
    worker: Option<std::thread::JoinHandle<()>>,
    generation: library_core::store::Ticket,
    busy: bool,
    next_survey: Instant,
    next_attempt: Instant,
    failures: u32,
    last_target: Option<String>,
    last_details: Instant,
}

const SURVEY_INTERVAL: Duration = Duration::from_secs(2);
const PENDING_INTERVAL: Duration = Duration::from_millis(20);

impl Routing {
    pub(super) fn spawn() -> Self {
        let (jobs, work) = mpsc::sync_channel(1);
        let (send, results) = mpsc::sync_channel(1);
        let generation = library_core::store::Ticket::default();
        let latest = generation.clone();
        let worker = std::thread::Builder::new()
            .name("dekzer-output-devices".into())
            .spawn(move || {
                while let Ok((generation, job)) = work.recv() {
                    let result = match job {
                        Job::Survey(active) => Reply::Survey(output::discover().map(|inventory| {
                            let mix = active
                                .as_ref()
                                .and_then(|endpoint| output::probe(endpoint).ok());
                            (inventory, mix)
                        })),
                        Job::Open {
                            endpoint,
                            follow_default,
                        } => {
                            let candidate = output::Candidate::open_while(&endpoint, &|| {
                                latest.is_current(generation)
                            });
                            if follow_default
                                && candidate.is_ok()
                                && output::default_id().as_ref() != Some(&endpoint.id)
                            {
                                Reply::DefaultChanged
                            } else {
                                Reply::Open(candidate.map(Box::new))
                            }
                        }
                    };
                    if send.send((generation, result)).is_err() {
                        break;
                    }
                }
            })
            .expect("output discovery worker");
        Self::new(jobs, results, generation, Some(worker))
    }

    fn new(
        jobs: mpsc::SyncSender<(u64, Job)>,
        results: mpsc::Receiver<(u64, Reply)>,
        generation: library_core::store::Ticket,
        worker: Option<std::thread::JoinHandle<()>>,
    ) -> Self {
        let now = Instant::now();
        Self {
            jobs: Some(jobs),
            results,
            worker,
            generation,
            busy: false,
            next_survey: now,
            next_attempt: now,
            failures: 0,
            last_target: None,
            last_details: now,
        }
    }

    fn send(&mut self, job: Job) {
        // At most one outstanding job, including a result awaiting admission.
        if self
            .jobs
            .as_ref()
            .is_some_and(|jobs| jobs.try_send((self.generation.current(), job)).is_ok())
        {
            self.busy = true;
        }
    }

    fn refresh(&mut self) {
        self.generation.next();
        self.next_survey = Instant::now();
        self.next_attempt = self.next_survey;
        self.failures = 0;
    }

    fn failed(&mut self) {
        self.failures = self.failures.saturating_add(1);
        self.next_attempt = Instant::now() + Duration::from_secs(1 << self.failures.min(5));
    }
}

impl Drop for Routing {
    fn drop(&mut self) {
        self.generation.next();
        self.jobs.take();
        // One result fits even if the transport has already stopped receiving.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Engine {
    pub(super) fn route_wait(&self) -> Duration {
        let Some(routes) = &self.routes else {
            return SURVEY_INTERVAL;
        };
        if routes.busy {
            return PENDING_INTERVAL;
        }
        // Check stream health during pause and wake promptly for owner shutdown.
        routes
            .next_survey
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(200))
    }

    fn phase(&mut self, phase: OutputPhase, detail: Option<String>) {
        if self.status.output.phase != phase || self.status.output.detail != detail {
            let status = Arc::make_mut(&mut self.status.output);
            status.phase = phase;
            status.detail = detail;
        }
    }

    pub(super) fn request_route(&mut self, policy: Option<OutputPolicy>) {
        if let Some(policy) = policy {
            Arc::make_mut(&mut self.status.output).policy = policy;
        }
        let routes = self.routes.get_or_insert_with(Routing::spawn);
        routes.refresh();
        self.phase(OutputPhase::Switching, None);
    }

    /// Retire an unapplied pause ramp while suspended. Reactivation must never
    /// release the old tail on a different physical endpoint.
    pub(super) fn park_paused_voice(&mut self) {
        if self.voice.is_none() || !self.pause_checkpoint {
            return;
        }
        let revision = self.status.source_revision.clone();
        let object = self.status.source_object;
        self.retire_voice(true);
        self.flush_occurrence();
        self.status.source_revision = revision;
        self.status.source_object = object;
    }

    fn set_active(&mut self, active: Option<ActiveOutput>) {
        let status = Arc::make_mut(&mut self.status.output);
        status.active = active;
        status.xruns = 0;
        status.callback_frames = 0;
        status.latency_us = None;
        status.switch_gap_us = None;
        status.queued_source_frames = None;
        self.discarded_errors = 0;
        self.activity = None;
        self.status.output_advancing = false;
    }

    fn disconnect_output(&mut self) {
        if let Some(device) = &mut self.device {
            device.backend_mut().disconnect();
        }
        self.set_active(None);
        if let Some(voice) = &self.voice {
            voice
                .state
                .settle_gain
                .store(true, std::sync::atomic::Ordering::Release);
        }
        if self
            .close_scrub()
            .is_some_and(|gesture| gesture.was_playing)
        {
            // The held ordinary voice resumes at the committed renderer cursor.
            if let Some(voice) = &self.voice {
                voice
                    .state
                    .command
                    .store(super::RESUME, std::sync::atomic::Ordering::Release);
            }
            self.status.playing = true;
        }
        if self.voice.is_some() {
            let position = self.credit_output();
            self.update_position(position.min(self.limit));
        }
        if !self.status.playing {
            self.park_paused_voice();
        }
        self.flush_occurrence();
    }

    pub(super) fn output_error(&mut self, error: kira::backend::cpal::cpal::Error) {
        use kira::backend::cpal::cpal::ErrorKind;
        if let Some(trace) = diagnostics::get() {
            trace
                .device_errors
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if matches!(error.kind(), ErrorKind::Xrun | ErrorKind::RealtimeDenied) {
            return;
        }
        self.disconnect_output();
        if let Some(routes) = &mut self.routes {
            routes.refresh();
        }
        self.phase(OutputPhase::Failed, Some(error.to_string()));
    }

    pub(super) fn poll_routes(&mut self) -> Result<()> {
        while let Some(error) = self
            .device
            .as_mut()
            .and_then(|d| d.backend_mut().pop_error())
        {
            self.output_error(error);
        }
        if !self.preparation.is_current(self.preparation_generation) {
            // An accepted transport action is still ahead of this callback.
            // Admit a candidate only after that action establishes new intent.
            return Ok(());
        }
        let Some(mut routes) = self.routes.take() else {
            return Ok(());
        };
        let mut activated = false;
        if let Ok((generation, reply)) = routes.results.try_recv() {
            routes.busy = false;
            if routes.generation.is_current(generation) {
                activated = self.accept_route(reply, &mut routes);
            }
        }
        if !routes.busy && Instant::now() >= routes.next_survey {
            routes.next_survey = Instant::now() + SURVEY_INTERVAL;
            routes.send(Job::Survey(
                self.status
                    .output
                    .active
                    .as_ref()
                    .map(|a| a.endpoint.clone()),
            ));
        }
        self.output_activity(&mut routes);
        self.routes = Some(routes);
        if activated
            && self.status.playing
            && self.voice.is_none()
            && !self.retry_next
            && self.preparation.is_current(self.preparation_generation)
        {
            self.resume()?;
        }
        Ok(())
    }

    fn accept_route(&mut self, result: Reply, routes: &mut Routing) -> bool {
        match result {
            Reply::Survey(Ok((inventory, mix))) => {
                let target = self.status.output.policy.destination(&inventory).cloned();
                let target_id = target.as_ref().map(|e| e.id.clone());
                if routes.last_target != target_id {
                    routes.last_target = target_id;
                    routes.next_attempt = Instant::now();
                    routes.failures = 0;
                }
                if self.status.output.active.as_ref().is_some_and(|a| {
                    !inventory.endpoints.iter().any(|e| e.id == a.endpoint.id)
                        || (self.status.output.policy == OutputPolicy::SystemDefault
                            && target.is_none())
                }) {
                    self.disconnect_output();
                }
                if self.status.output.available != inventory.endpoints {
                    Arc::make_mut(&mut self.status.output).available = inventory.endpoints;
                }
                let Some(endpoint) = target else {
                    self.phase(OutputPhase::Unavailable, None);
                    return false;
                };
                let same = self
                    .status
                    .output
                    .active
                    .as_ref()
                    .is_some_and(|a| a.endpoint.id == endpoint.id);
                if same
                    && mix.is_some()
                    && self.device.as_mut().and_then(|d| d.backend_mut().mix()) == mix
                {
                    if self
                        .status
                        .output
                        .active
                        .as_ref()
                        .is_some_and(|a| a.endpoint.name != endpoint.name)
                        && let Some(active) = &mut Arc::make_mut(&mut self.status.output).active
                    {
                        active.endpoint.name = endpoint.name;
                    }
                    self.phase(OutputPhase::Ready, None);
                    routes.failures = 0;
                } else if Instant::now() >= routes.next_attempt {
                    self.phase(OutputPhase::Switching, None);
                    routes.send(Job::Open {
                        endpoint,
                        follow_default: self.status.output.policy == OutputPolicy::SystemDefault,
                    });
                }
            }
            Reply::DefaultChanged => {
                routes.refresh();
            }
            Reply::Open(Ok(candidate)) => {
                let active = candidate.active().clone();
                if self.pause_checkpoint && !self.status.playing && self.scrubbing.is_none() {
                    self.park_paused_voice();
                }
                // Only preparations carry a device. They never carry a voice or
                // source cursor that could resurrect an obsolete play/seek.
                let ticket = self.preparation.clone();
                let generation = self.preparation_generation;
                let result = self.ensure_output().and_then(|()| {
                    self.device
                        .as_mut()
                        .unwrap()
                        .backend_mut()
                        .commit_if(*candidate, || ticket.is_current(generation))
                });
                match result {
                    Ok(true) => {}
                    other => {
                        let actual = self
                            .device
                            .as_mut()
                            .and_then(|d| d.backend_mut().active().cloned());
                        if actual.is_none() {
                            self.disconnect_output();
                        }
                        match other {
                            Err(error) => {
                                self.phase(OutputPhase::Failed, Some(format!("{error:#}")));
                                routes.failed();
                            }
                            Ok(_) => {
                                routes.refresh();
                                self.phase(OutputPhase::Switching, None);
                            }
                        }
                        return false;
                    }
                }
                self.set_active(Some(active));
                self.phase(OutputPhase::Ready, None);
                routes.failures = 0;
                return true;
            }
            Reply::Open(Err(error)) | Reply::Survey(Err(error)) => {
                self.phase(OutputPhase::Failed, Some(format!("{error:#}")));
                routes.failed();
            }
        }
        false
    }

    fn output_activity(&mut self, routes: &mut Routing) {
        let Some(device) = &mut self.device else {
            return;
        };
        #[cfg(all(windows, feature = "qualification"))]
        device.backend_mut().report_first_pcm();
        let diagnostics = device.backend_mut().diagnostics();
        let Some(active) = &self.status.output.active else {
            self.status.output_advancing = false;
            return;
        };
        let now = Instant::now();
        let tolerance = Duration::from_secs_f64(
            (2. * f64::from(active.buffer_frames.unwrap_or(diagnostics.callback_frames))
                / f64::from(active.sample_rate))
            .max(0.12),
        );
        let cursor = self
            .voice
            .as_ref()
            .map(|v| v.state.cursor.load(std::sync::atomic::Ordering::Acquire));
        let advancing = match (self.activity, cursor) {
            (Some((id, old, since)), Some(frame)) if self.status.playing && id == self.voice_id => {
                if old != frame {
                    self.activity = Some((id, frame, now));
                    true
                } else {
                    self.status.output_advancing && now.duration_since(since) <= tolerance
                }
            }
            (_, Some(frame)) if self.status.playing => {
                self.activity = Some((self.voice_id, frame, now));
                false
            }
            _ => {
                self.activity = None;
                false
            }
        };
        self.status.output_advancing = advancing
            || (self.scrubbing.as_ref().is_some_and(|s| {
                self.scrub_output
                    .as_ref()
                    .is_some_and(|output| output.rendering(s.gesture.id))
            }));
        if now.duration_since(routes.last_details) >= Duration::from_secs(1) {
            routes.last_details = now;
            let queued = self.voice.as_ref().map(|v| {
                v.state
                    .decoded
                    .load(std::sync::atomic::Ordering::Acquire)
                    .saturating_sub(cursor.unwrap_or(0))
            });
            diagnostics::stage(
                diagnostics::begin_stage(),
                "output_period",
                active.sample_rate as u64,
                diagnostics.callback_frames as u64,
            );
            diagnostics::stage(
                diagnostics::begin_stage(),
                "output_latency",
                diagnostics.latency_us.unwrap_or(u64::MAX),
                diagnostics.xruns,
            );
            let current = &self.status.output;
            if current.xruns != diagnostics.xruns
                || current.latency_us != diagnostics.latency_us
                || current.callback_frames != diagnostics.callback_frames
                || current.switch_gap_us != diagnostics.switch_gap_us
                || current.queued_source_frames != queued
            {
                let status = Arc::make_mut(&mut self.status.output);
                status.xruns = diagnostics.xruns;
                status.latency_us = diagnostics.latency_us;
                status.callback_frames = diagnostics.callback_frames;
                status.switch_gap_us = diagnostics.switch_gap_us;
                status.queued_source_frames = queued;
            }
        }
    }
}

#[cfg(test)]
mod tests;
