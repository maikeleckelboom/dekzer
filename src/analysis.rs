//! One cancellable worker owns at most one overview and one detail reader. The UI
//! receives immutable, resolution-limited projections, never full PCM pages.
//! It resolves the playing program for every request, and measures overview
//! evidence only once something that draws a waveform asks for it.

mod admission;
pub(crate) mod cli;
pub(crate) mod controls;
pub(crate) mod host;
pub(crate) mod pace;

use crate::{
    analysis::host::{AnalysisHost, PinnedStream},
    waveform::detail::{Store, View},
};
use audio_core::waveform_source::{self, Evidence, Reader};
use library_core::cache::Cache;
use library_core::library::{DiscContext, Track};
use library_core::timeline::{Program, RevisionChanged};
use std::time::Instant;
use std::{
    cell::Cell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
        mpsc,
    },
    time::Duration,
};
use waveform::EvidencePage as Page;
use waveform::analysis::{OVERVIEW_COLUMNS, Plan, overview::Progress};
#[derive(Clone, Default)]
pub struct Shape {
    pub track: Arc<Page>,
    pub unprepared: bool,
}
impl Shape {
    /// A resumed pass may replay a shorter prefix for the same program.
    /// Keep the best measured coverage until the next real refinement.
    pub(crate) fn advance(&mut self, next: Self) -> bool {
        let rank = |page: &Page| {
            (
                page.frame_count(),
                !page.is_preview(),
                page.display_spectrum().map_or(0, <[f64]>::len),
            )
        };
        if rank(&next.track) <= rank(&self.track) {
            return false;
        }
        *self = next;
        true
    }
}

pub enum Update {
    Program(Arc<Program>),
    Wave(usize, Shape),
    NoOverview(usize),
    Failed(String),
    Changed,
    Detail,
}
struct Request {
    id: u64,
    track: Arc<Track>,
    context: DiscContext,
}
/// The program the worker last resolved, and whether its overview evidence
/// has been measured.
struct Watch {
    id: u64,
    program: Arc<Program>,
    measured: bool,
}

#[derive(Default)]
pub(crate) struct PlaybackCatalog {
    instance: [u8; 16],
    rows: Vec<Option<library_core::store::Row>>,
}

impl PlaybackCatalog {
    fn lookup(host: Option<&AnalysisHost>, program: &Program) -> Self {
        host.and_then(|h| {
            h.playback_rows(program)
                .inspect_err(|error| eprintln!("Read playback catalog: {error:#}"))
                .ok()
        })
        .map(|(instance, rows)| Self { instance, rows })
        .unwrap_or_default()
    }

    fn registered(
        &self,
        index: usize,
    ) -> Option<(analysis_core::TrackKey, &library_core::store::Row)> {
        let row = self.rows.get(index)?.as_ref()?;
        Some((
            analysis_core::TrackKey {
                catalog: self.instance,
                track: row.registered_id()?.get(),
            },
            row,
        ))
    }
}
/// Resolves the playing program and prepares its waveform evidence on one
/// cancellable worker for a player.
pub struct ProgramPreparer {
    next: Arc<Mutex<Option<Request>>>,
    wake: mpsc::SyncSender<()>,
    revision: Arc<AtomicU64>,
    /// The latest request whose overview evidence is wanted.
    evidence: Arc<AtomicU64>,
    focus: Arc<AtomicUsize>,
    detail: Arc<Mutex<Store>>,
    next_view: AtomicU64,
    updates: async_channel::Sender<(u64, Update)>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl ProgramPreparer {
    pub fn new(host: Option<AnalysisHost>) -> (Self, async_channel::Receiver<(u64, Update)>) {
        let (wake, rx) = mpsc::sync_channel(1);
        let (tx, updates) = async_channel::bounded(4);
        let next = Arc::new(Mutex::new(None::<Request>));
        let revision = Arc::new(AtomicU64::new(0));
        let evidence = Arc::new(AtomicU64::new(0));
        let focus = Arc::new(AtomicUsize::new(0));
        let detail = Arc::new(Mutex::new(Store::default()));
        let (pending, version, active) = (next.clone(), revision.clone(), focus.clone());
        let wanted = evidence.clone();
        let tiles = detail.clone();
        let close = tx.clone();
        let worker = std::thread::Builder::new()
            .name("dekzer-waveform".into())
            .spawn(move || {
                let mut cache = None;
                let mut detail_reader = None;
                let mut watching: Option<Watch> = None;
                let suspended = Cell::new(false);
                while !tx.is_closed() {
                    let retry = suspended.replace(false);
                    let timeout = if retry {
                        Duration::from_millis(250)
                    } else {
                        Duration::from_secs(2)
                    };
                    match rx.recv_timeout(timeout) {
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) if retry => {}
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            detail_reader = None;
                            if let Some(watch) = &watching
                                && !watch.program.unchanged()
                            {
                                let _ = tx.send_blocking((watch.id, Update::Changed));
                                watching = None;
                            }
                            continue;
                        }
                        Ok(()) => {}
                    }
                    if tx.is_closed() {
                        break;
                    }
                    let job = pending.lock().unwrap().take();
                    if let Some(job) = job {
                        watching = None;
                        detail_reader = None;
                        let current = || version.load(Relaxed) == job.id;
                        if cache.is_none() {
                            cache = crate::platform::profile::directory()
                                .and_then(|p| Cache::open(&p.join("Cache")).ok());
                        }
                        let send = |u| current() && tx.send_blocking((job.id, u)).is_ok();
                        match Program::resolve_while(
                            &job.track,
                            job.context,
                            cache.as_ref(),
                            &current,
                        ) {
                            Ok(_) if !current() => continue,
                            Ok(program) => {
                                let p = Arc::new(program);
                                let index = p.index(&job.track).unwrap_or(0);
                                active.store(index, Relaxed);
                                if send(Update::Program(p.clone())) {
                                    watching = Some(Watch {
                                        id: job.id,
                                        program: p,
                                        measured: false,
                                    });
                                }
                            }
                            Err(e) => {
                                send(Update::Failed(e.to_string()));
                            }
                        }
                    } else if watching
                        .as_ref()
                        .is_some_and(|watch| version.load(Relaxed) != watch.id)
                    {
                        watching = None;
                        detail_reader = None;
                    }
                    let Some(watch) = watching.as_mut() else {
                        continue;
                    };
                    let id = watch.id;
                    let withdrawn = Cell::new(false);
                    let wanted_now = || {
                        if version.load(Relaxed) != id || wanted.load(Relaxed) != id {
                            withdrawn.set(true);
                        }
                        !withdrawn.get()
                    };
                    if !wanted_now() {
                        detail_reader = None;
                        continue;
                    }
                    let coordinator = match host.as_ref().map(AnalysisHost::coordinator).transpose()
                    {
                        Ok(coordinator) => coordinator,
                        Err(error) => {
                            let _ = tx.send_blocking((
                                id,
                                Update::Failed(format!("Waveform unavailable · {error}")),
                            ));
                            continue;
                        }
                    };
                    // Latch cancellation through the entire burst, including
                    // waits for a playback hold or a durable lease. Unwind
                    // before retrying so no decoder or source stays pinned.
                    let checked = Cell::new(None::<Instant>);
                    let current = || {
                        if !wanted_now() || suspended.get() {
                            return false;
                        }
                        if let Some(c) = coordinator
                            && checked
                                .get()
                                .is_none_or(|t| t.elapsed() >= Duration::from_millis(250))
                        {
                            checked.set(Some(Instant::now()));
                            suspended.set(!c.waveform_memory_available(admission::WORKING_BYTES));
                        }
                        !suspended.get()
                    };
                    // The overview is measured once a waveform is drawn for
                    // this program, starting at the chapter in focus.
                    if !watch.measured && current() {
                        let invalid = Cell::new(false);
                        let drawing = || !invalid.get() && current();
                        let send = |u| {
                            let changed = matches!(u, Update::Changed);
                            let sent = drawing() && tx.send_blocking((id, u)).is_ok();
                            if changed && sent {
                                invalid.set(true);
                            }
                            sent
                        };
                        let catalog = PlaybackCatalog::lookup(host.as_ref(), &watch.program);
                        // Detail reads verified audio of every segment in
                        // the playing program, registered or not, through
                        // its own bounded, revision-checked reader.
                        tiles.lock().unwrap().set_sources(
                            id,
                            watch
                                .program
                                .segments
                                .iter()
                                .filter(|segment| segment.source.available)
                                .map(|segment| &segment.source),
                        );
                        diagnostics::stage(
                            diagnostics::begin_stage(),
                            "wave_catalog_members",
                            catalog
                                .rows
                                .iter()
                                .flatten()
                                .filter(|row| row.registered_id().is_some())
                                .count() as u64,
                            watch.program.segments.len() as u64,
                        );
                        analyze(
                            &watch.program,
                            active.load(Relaxed),
                            &active,
                            DecoderSession {
                                reader: &mut None,
                                registry: Some((id, &tiles)),
                                catalog: &catalog,
                                coordinator,
                            },
                            drawing,
                            &send,
                            |_| {
                                if !load_detail(
                                    id,
                                    &tiles,
                                    &mut detail_reader,
                                    &drawing,
                                    &tx,
                                    coordinator,
                                ) && coordinator.is_some_and(|c| c.worker_budget() == 0)
                                {
                                    detail_reader = None;
                                }
                            },
                        );
                        if invalid.get() {
                            watching = None;
                            detail_reader = None;
                            continue;
                        }
                        watch.measured = current();
                    }
                    while load_detail(id, &tiles, &mut detail_reader, &current, &tx, coordinator) {}
                    if !current() {
                        detail_reader = None;
                    }
                }
            })
            .expect("waveform worker");
        (
            Self {
                next,
                wake,
                revision,
                evidence,
                focus,
                detail,
                next_view: AtomicU64::new(0),
                updates: close,
                worker: Some(worker),
            },
            updates,
        )
    }
    /// Resolves the program of `track`, and measures its overview evidence
    /// when `evidence` is wanted now.
    pub fn request(&self, track: Arc<Track>, context: DiscContext, evidence: bool) -> u64 {
        let id = self.revision.fetch_add(1, Relaxed) + 1;
        self.detail.lock().unwrap().reset(id);
        self.evidence.store(if evidence { id } else { 0 }, Relaxed);
        *self.next.lock().unwrap() = Some(Request { id, track, context });
        let _ = self.wake.try_send(());
        id
    }
    /// Withdraw or resume overview work without canceling program resolution.
    pub fn set_evidence_wanted(&self, wanted: bool) {
        let id = if wanted {
            self.revision.load(Relaxed)
        } else {
            0
        };
        if self.evidence.swap(id, Relaxed) != id {
            let _ = self.wake.try_send(());
        }
    }
    pub fn focus(&self, index: usize) {
        self.focus.store(index, Relaxed);
    }
    pub fn cancel(&self) {
        let id = self.revision.fetch_add(1, Relaxed) + 1;
        self.detail.lock().unwrap().reset(id);
        *self.next.lock().unwrap() = None;
        let _ = self.wake.try_send(());
    }

    /// Called only when exit is final. Closing the bounded result queue
    /// releases a producer even if the UI has stopped consuming snapshots.
    pub(crate) fn stop(&mut self) -> Option<std::thread::JoinHandle<()>> {
        let worker = self.worker.take()?;
        self.updates.close();
        self.cancel();
        let _ = self.wake.try_send(());
        Some(worker)
    }

    pub fn view(&self) -> View {
        View::new(
            self.next_view.fetch_add(1, Relaxed),
            self.detail.clone(),
            self.wake.clone(),
        )
    }
}

struct DecoderSession<'a> {
    registry: Option<(u64, &'a Mutex<Store>)>,
    reader: &'a mut Option<Reader>,
    catalog: &'a PlaybackCatalog,
    coordinator: Option<&'a analysis_core::Coordinator>,
}

fn load_detail(
    revision: u64,
    detail: &Mutex<Store>,
    reader: &mut Option<Reader>,
    current: &impl Fn() -> bool,
    updates: &async_channel::Sender<(u64, Update)>,
    coordinator: Option<&analysis_core::Coordinator>,
) -> bool {
    if !current() {
        return false;
    }
    let Some(key) = detail.lock().unwrap().next(revision) else {
        return false;
    };
    let work = key.reservation();
    let start = diagnostics::begin_stage();
    let deadline = work.deadline();
    #[cfg(feature = "qualification")]
    if start.is_some() {
        diagnostics::stage(
            start,
            "wave_evidence_started",
            work.serial(),
            crate::waveform::detail::trace_key(&work.key()),
        );
    }
    let canceled = Cell::new(false);
    let still_wanted = || {
        if !canceled.get() && (!current() || !detail.lock().unwrap().is_current(revision, &key)) {
            canceled.set(true);
        }
        !canceled.get()
    };
    let tile = admission::run(coordinator, &still_wanted, |ready| key.load(reader, &ready)).ok();
    let changed = key.source_changed();
    if tile.is_none() {
        *reader = None;
    }
    let ready = tile.is_some();
    let mut store = detail.lock().unwrap();
    let published = if canceled.get() {
        store.abandon(key);
        false
    } else {
        store.publish(revision, key, tile)
    };
    drop(store);
    if start.is_some() {
        diagnostics::stage(
            start,
            "wave_evidence_completed",
            work.serial(),
            u64::from(ready)
                | (u64::from(deadline.is_some_and(|due| Instant::now() > due)) << 1)
                | (u64::from(published) << 2)
                | (u64::from(canceled.get()) << 3),
        );
    }
    if changed && current() {
        let _ = updates.send_blocking((revision, Update::Changed));
        return false;
    }
    if published {
        let _ = updates.try_send((revision, Update::Detail));
    }
    true
}
impl Drop for ProgramPreparer {
    fn drop(&mut self) {
        drop(self.stop());
    }
}
fn analyze(
    program: &Program,
    start: usize,
    focus: &AtomicUsize,
    mut session: DecoderSession<'_>,
    current: impl Fn() -> bool,
    send: &impl Fn(Update) -> bool,
    mut before_chunk: impl FnMut(&mut DecoderSession<'_>),
) {
    let mut held = vec![None::<Arc<Page>>; program.segments.len()];
    let mut pinned = None;
    let mut bindings = library_core::store::AnalysisBindings::default();
    // Give the shared executor a bounded head start on verified chapters.
    // These are normal playback leases, never detached work. The foreground
    // loop still rebinds the source and exact interval before publication.
    let mut preparing = std::collections::BTreeMap::<
        usize,
        (analysis_core::Lease, media_core::AudioRevision),
    >::new();
    let registry = session.registry;
    let bind = |source, audio| {
        registry.is_none_or(|(id, store)| store.lock().unwrap().bind_audio(id, source, audio))
    };
    for geometry_pass in [true, false] {
        let mut done = vec![false; held.len()];
        let mut active = if geometry_pass {
            start
        } else {
            focus.load(Relaxed).min(held.len().saturating_sub(1))
        };
        while current() {
            let Some(next) = (active..done.len()).chain(0..active).find(|&i| !done[i]) else {
                break;
            };
            active = focus.load(Relaxed).min(done.len() - 1);
            // Never wait on color while the rest of the timeline still
            // needs geometry. A ready active chapter can advance immediately.
            let ready = geometry_pass
                .then(|| preparing.get(&active))
                .flatten()
                .and_then(|(lease, _)| lease.poll_overview().ok().flatten());
            let i = if ready.is_some() { active } else { next };
            let preview = geometry_pass && ready.is_none();
            // The chosen lease must remain live through consumption. Release
            // speculative demand if the new focus needs a scarce lease slot.
            let warm = preparing.remove(&i);
            if !preview && warm.is_none() && held[i].as_ref().is_none_or(|p| p.is_preview()) {
                preparing.clear();
            }
            done[i] = true;
            let segment = &program.segments[i];
            if !segment.source.available || held[i].as_ref().is_some_and(|page| !page.is_preview())
            {
                continue;
            }
            let plan = Plan::overview(segment.source.rate, segment.frames.len(), OVERVIEW_COLUMNS)
                .with_channel_power(waveform_source::CHANNEL_POWER);
            let exact = Evidence {
                playable: segment.frames.clone(),
                plan,
            };
            let publish = |page| {
                send(Update::Wave(
                    i,
                    Shape {
                        track: page,
                        unprepared: false,
                    },
                ))
            };
            let registered = session.catalog.registered(i);
            if !preview || registered.is_some() {
                before_chunk(&mut session);
            }
            let durable = registered.is_some() && session.coordinator.is_some();
            let result = (|| -> anyhow::Result<Option<Page>> {
                let Some(coordinator) = session.coordinator else {
                    return Ok(None);
                };
                let (target, source, stream) = if let Some((_, row)) = registered {
                    admission::run(Some(coordinator), &current, |ready| {
                        bindings.playback_target(row, ready)
                    })?
                } else {
                    // A location hit can belong to a different revision or
                    // chapter. Only an exact retained overview replaces the
                    // in-memory preview and color passes.
                    if !preview
                        || !coordinator.has_candidate(
                            &segment.source.path,
                            analysis_core::Output::WaveformOverview,
                        )?
                    {
                        return Ok(None);
                    }
                    let Some(pin) = admission::run(Some(coordinator), &current, |ready| {
                        PinnedStream::retained(
                            &mut pinned,
                            coordinator,
                            &segment.source.path,
                            ready,
                        )
                    })?
                    else {
                        return Ok(None);
                    };
                    (pin.track(&segment.track)?, &pin.source, &pin.stream)
                };
                anyhow::ensure!(
                    segment
                        .source
                        .object
                        .is_none_or(|id| Some(id) == source.object())
                        && stream.sample_rate() == segment.source.rate
                        && stream.frame_count() == segment.source.frames as u64
                        && target.interval()
                            == (segment.frames.start as u64..segment.frames.end as u64),
                    "Playback timeline changed"
                );
                if !bind(&segment.source, source.audio_revision()) {
                    return Err(RevisionChanged.into());
                }
                let owner = registered.map(|(key, _)| key).filter(|_| !preview);
                // Each warm lease belongs to this immutable catalog row and
                // exact program interval. Recheck the opened audio revision.
                anyhow::ensure!(
                    warm.as_ref()
                        .is_none_or(|(_, revision)| *revision == source.audio_revision()),
                    "Playback audio changed during preparation"
                );
                let page = if ready.is_some() {
                    ready
                } else {
                    shared_overview(
                        coordinator,
                        &target,
                        owner,
                        warm.as_ref().map(|(lease, _)| lease),
                        &current,
                        || before_chunk(&mut session),
                    )?
                };
                if owner.is_some() && page.is_none() {
                    // A suspended executor cannot finish this request yet.
                    return Ok(None);
                }
                admission::run(Some(coordinator), &current, |ready| {
                    Ok(source.revalidate_while(ready)?)
                })?;
                if preview
                    && page.is_none()
                    && !coordinator.all_paused()
                    && held.len() > 1
                    && preparing.len()
                        < coordinator
                            .chapter_window()
                            .min(coordinator.worker_budget())
                    && let Some((track, _)) = registered
                    && let Ok(lease) = coordinator.playback_overview(track, &target)
                {
                    preparing.insert(i, (lease, source.audio_revision()));
                }
                Ok(page)
            })();
            match result {
                Ok(Some(page)) => {
                    let page = Arc::new(page);
                    held[i] = Some(page.clone());
                    if !publish(page) {
                        return;
                    }
                    continue;
                }
                Ok(None)
                    if preview
                        || !durable
                        || session
                            .coordinator
                            .is_some_and(analysis_core::Coordinator::all_paused) => {}
                Ok(None) => {
                    // A registered spectral pass returned without a page.
                    // Release both verified sources and speculative demand.
                    // Keep the accepted geometry, then rebind before retry.
                    drop(warm);
                    preparing.clear();
                    bindings = library_core::store::AnalysisBindings::default();
                    pinned = None;
                    session.reader.take();
                    done[i] = false;
                    let coordinator = session.coordinator.expect("registered playback");
                    while current() && coordinator.worker_budget() == 0 {
                        before_chunk(&mut session);
                        let seq = coordinator.sequence();
                        if coordinator.worker_budget() == 0
                            && let Err(error) =
                                coordinator.wait_for_change(seq, Duration::from_millis(32))
                        {
                            send(Update::Failed(format!("Waveform unavailable · {error}")));
                            return;
                        }
                    }
                    active = focus.load(Relaxed).min(done.len() - 1);
                    continue;
                }
                Err(_) if !current() => return,
                Err(error) if error.is::<RevisionChanged>() => {
                    send(Update::Changed);
                    return;
                }
                Err(error) if !durable && program.unchanged() => {
                    eprintln!("Read retained waveform: {error:#}");
                }
                Err(error) => {
                    preparing.remove(&i);
                    eprintln!("Read playback waveform: {error:#}");
                    send(Update::NoOverview(i));
                    send(Update::Failed(format!("Waveform unavailable · {error}")));
                    continue;
                }
            }
            let request = Evidence {
                plan: if preview { plan.preview() } else { plan },
                ..exact
            };
            let result = measure_overview(
                segment,
                &request,
                held[i].clone(),
                &mut session,
                &current,
                &mut before_chunk,
                &publish,
            );
            match result {
                Ok(Some(page)) => held[i] = Some(page),
                Ok(None) => return,
                Err(error) => {
                    preparing.remove(&i);
                    if !current() {
                        return;
                    }
                    if error.is::<RevisionChanged>() || !program.unchanged() {
                        send(Update::Changed);
                        return;
                    }
                    send(Update::NoOverview(i));
                    send(Update::Failed(format!("Waveform unavailable · {error}")));
                }
            }
        }
    }
}

fn shared_overview(
    coordinator: &analysis_core::Coordinator,
    target: &analysis_core::Target,
    owner: Option<analysis_core::TrackKey>,
    warm: Option<&analysis_core::Lease>,
    current: &dyn Fn() -> bool,
    service_detail: impl FnMut(),
) -> anyhow::Result<Option<Page>> {
    let page = coordinator.overview(target)?;
    if page.is_some()
        && let Some(trace) = diagnostics::get()
    {
        trace.page_hits.fetch_add(1, Relaxed);
    }
    if page.is_none()
        && let Some(key) = owner
    {
        if coordinator.all_paused() || coordinator.worker_budget() == 0 {
            return Ok(None);
        }
        let acquired;
        let lease = if let Some(lease) = warm {
            lease
        } else {
            acquired = coordinator.playback_overview(key, target)?;
            &acquired
        };
        return await_overview(coordinator, current, service_detail, || {
            lease.poll_overview()
        });
    }
    Ok(page)
}

// Keep checking for detail and cancellation even if durable state is quiet.
// Capture the sequence before reading to avoid missing a publication.
fn await_overview(
    coordinator: &analysis_core::Coordinator,
    current: &dyn Fn() -> bool,
    mut service_detail: impl FnMut(),
    mut poll: impl FnMut() -> anyhow::Result<Option<Page>>,
) -> anyhow::Result<Option<Page>> {
    let mut observed = None;
    loop {
        anyhow::ensure!(current(), "Waveform superseded");
        if coordinator.all_paused() || coordinator.worker_budget() == 0 {
            return Ok(None);
        }
        service_detail();
        let seq = coordinator.sequence();
        if observed != Some(seq) {
            if let Some(page) = poll()? {
                return Ok(Some(page));
            }
            observed = Some(seq);
        }
        coordinator.wait_for_change(seq, Duration::from_millis(8))?;
    }
}

fn measure_overview(
    segment: &library_core::timeline::Segment,
    request: &Evidence,
    geometry: Option<Arc<Page>>,
    session: &mut DecoderSession<'_>,
    current: &impl Fn() -> bool,
    before_chunk: &mut impl FnMut(&mut DecoderSession<'_>),
    publish: &impl Fn(Arc<Page>) -> bool,
) -> anyhow::Result<Option<Arc<Page>>> {
    let source = &segment.source;
    let registry = session.registry;
    let verify = |session: &mut DecoderSession<'_>| -> anyhow::Result<()> {
        let start = diagnostics::begin_stage();
        let audio = admission::run(session.coordinator, current, |ready| {
            Reader::bind_detail(session.reader, source, ready)
        })?;
        diagnostics::stage(start, "wave_verify", source.frames as u64, 0);
        if let Some((id, store)) = registry
            && !store.lock().unwrap().bind_audio(id, source, audio)
        {
            return Err(RevisionChanged.into());
        }
        Ok(())
    };
    // A cold external source can show a prefix before a full digest. The
    // read-only guard overlaps the verified lease. No detail or subsequent
    // pass can consume this geometry until the exact binding is installed.
    let mut guard = if request.plan.preview
        && registry.is_some_and(|(id, store)| store.lock().unwrap().needs_binding(id, source))
    {
        admission::run(session.coordinator, current, |_| segment.preview_guard())?
    } else {
        None
    };
    if guard.is_some() {
        session.reader.take();
    } else {
        verify(session)?;
    }
    let mut analyzer = request.begin(source.rate)?;
    if let Some(geometry) = geometry {
        analyzer.reuse_geometry(geometry)?;
    }
    let range = analyzer.decode_range();
    let origin = request.playable.start;
    let mut progress = Progress::default();
    let preview_start = Instant::now();
    let mut first = range.start;
    while first < range.end {
        if !current() {
            return Ok(None);
        }
        if guard.is_none() {
            before_chunk(session);
        }
        let count = progress.chunk(&analyzer);
        let end = (first + count).min(range.end);
        let snapshot = admission::run(session.coordinator, current, |ready| {
            waveform_source::feed(
                source,
                origin + first..origin + end,
                &mut analyzer,
                session.reader,
                &ready,
            )?;
            let page = progress.snapshot(&analyzer);
            if guard.is_none() && (page.is_some() || end == range.end) {
                session
                    .reader
                    .as_ref()
                    .expect("feed opened the reader")
                    .validate_detail(ready)?;
            }
            Ok(page)
        })?;
        first = end;
        if !current() || snapshot.is_some_and(|page| !publish(Arc::new(page))) {
            return Ok(None);
        }
        // Yield to detail after useful coverage or a short decode burst.
        if guard.is_some()
            && (first >= range.end.div_ceil(8)
                || preview_start.elapsed() >= Duration::from_millis(32))
        {
            verify(session)?;
            guard.take();
        }
    }
    let page = Arc::new(analyzer.finish()?);
    if !current() {
        return Ok(None);
    }
    Ok(publish(page.clone()).then_some(page))
}

#[cfg(test)]
mod baseline_tests;

#[cfg(test)]
mod evidence_tests {
    use super::*;

    fn write_wav(path: &std::path::Path, seconds: u32) {
        write_at_rate(path, seconds, 8000);
    }

    fn write_at_rate(path: &std::path::Path, seconds: u32, rate: u32) {
        let samples = seconds * rate * 2;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(samples + 36).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * 2).to_le_bytes());
        wav.extend_from_slice(b"\x02\0\x10\0data");
        wav.extend_from_slice(&samples.to_le_bytes());
        wav.extend((0..samples / 2).flat_map(|i| (((i % 40) as i16 - 20) * 600).to_le_bytes()));
        std::fs::write(path, wav).unwrap();
    }

    fn next(updates: &async_channel::Receiver<(u64, Update)>, wait: Duration) -> Option<Update> {
        let deadline = Instant::now() + wait;
        while Instant::now() < deadline {
            if let Ok((_, update)) = updates.try_recv() {
                return Some(update);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    /// The overview pages published for the playing recording, until its
    /// colored overview arrives.
    fn prepared(updates: &async_channel::Receiver<(u64, Update)>) -> Vec<Arc<Page>> {
        let mut pages = Vec::new();
        while let Some(update) = next(updates, Duration::from_secs(10)) {
            match update {
                Update::Wave(0, shape) => {
                    assert!(!shape.unprepared);
                    let done = !shape.track.is_preview();
                    pages.push(shape.track);
                    if done {
                        break;
                    }
                }
                Update::NoOverview(_) | Update::Failed(_) => panic!("waveform was refused"),
                _ => {}
            }
        }
        pages
    }

    #[test]
    fn resumed_pass_keeps_color_and_releases_the_completed_overview_reader() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resume.wav");
        write_at_rate(&path, 12, 48_000);
        let (mut worker, updates) = ProgramPreparer::new(None);
        worker.request(
            Arc::new(Track::file(path.clone())),
            DiscContext::Inferred,
            true,
        );
        assert!(matches!(
            next(&updates, Duration::from_secs(5)),
            Some(Update::Program(_))
        ));
        let pages = prepared(&updates);
        let shape = |page: &Arc<Page>| Shape {
            track: page.clone(),
            unprepared: false,
        };
        let colored = pages
            .iter()
            .find(|p| p.is_preview() && p.display_spectrum().is_some())
            .unwrap();
        let mut displayed = shape(colored);
        for page in &pages {
            if Arc::ptr_eq(page, colored) {
                break;
            }
            assert!(!displayed.advance(shape(page)));
            assert!(Arc::ptr_eq(&displayed.track, colored));
        }
        assert!(displayed.advance(shape(pages.last().unwrap())));
        assert!(!displayed.advance(shape(colored)));
        #[cfg(windows)]
        {
            // The worker is still alive. No two-second idle timeout should
            // be needed for the file to become writable.
            let deadline = Instant::now() + Duration::from_secs(1);
            while std::fs::File::options().write(true).open(&path).is_err() {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        worker.stop().unwrap().join().unwrap();
    }

    #[test]
    fn severe_pressure_unpins_detail_and_retries_only_missing_evidence() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pressure-detail.wav");
        write_at_rate(&path, 12, 48000);
        let host = AnalysisHost::new(dir.path().join("profile"));
        let coordinator = host.coordinator()?;
        let (mut worker, updates) = ProgramPreparer::new(Some(host.clone()));
        let view = worker.view();
        let revision = worker.request(
            Arc::new(Track::file(path.clone())),
            DiscContext::Inferred,
            true,
        );
        let Some(Update::Program(program)) = next(&updates, Duration::from_secs(5)) else {
            panic!("program required")
        };
        assert!(!prepared(&updates).last().unwrap().is_preview());
        let keys = |end| crate::waveform::detail::Key::samples(&program.segments[0].source, 0..end);
        let wait = || next(&updates, Duration::from_secs(5));
        assert_eq!(view.tiles(revision, keys(8192), None).coverage.pending, 1);
        assert!(matches!(wait(), Some(Update::Detail)));
        let pressure = host.pressure().hold();
        let coverage = view.tiles(revision, keys(16384), None).coverage;
        assert_eq!((coverage.exact, coverage.pending), (1, 1));
        coordinator.simulate_available_memory(Some(128 << 20));
        assert_eq!(coordinator.worker_budget(), 0);
        #[cfg(windows)]
        {
            let deadline = Instant::now() + Duration::from_secs(1);
            while std::fs::File::options().write(true).open(&path).is_err() {
                assert!(
                    Instant::now() < deadline,
                    "parked waveform reader still pinned"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        drop(pressure);
        assert!(next(&updates, Duration::from_millis(350)).is_none());
        let coverage = view.tiles(revision, keys(16384), None).coverage;
        assert_eq!((coverage.exact, coverage.pending), (1, 1));
        coordinator.simulate_available_memory(None);
        assert!(matches!(wait(), Some(Update::Detail)));
        assert_eq!(view.tiles(revision, keys(16384), None).coverage.exact, 2);
        coordinator.simulate_available_memory(Some(128 << 20));
        view.tiles(revision, keys(24576), None);
        worker.stop().unwrap().join().unwrap();
        Ok(())
    }

    #[test]
    fn hidden_prepared_program_defers_pending_detail_until_visible_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hidden.wav");
        write_wav(&path, 3);
        let host = AnalysisHost::new(dir.path().join("profile"));
        let (mut worker, updates) = ProgramPreparer::new(Some(host.clone()));
        let view = worker.view();
        let revision = worker.request(Arc::new(Track::file(path)), DiscContext::Inferred, true);
        let Some(Update::Program(program)) = next(&updates, Duration::from_secs(5)) else {
            panic!("program required")
        };
        assert!(!prepared(&updates).last().unwrap().is_preview());
        let keys = || crate::waveform::detail::Key::samples(&program.segments[0].source, 0..8192);
        let pressure = host.pressure().hold();
        assert_eq!(view.tiles(revision, keys(), None).coverage.pending, 1);
        worker.set_evidence_wanted(false);
        drop(pressure);
        assert!(next(&updates, Duration::from_millis(150)).is_none());
        assert_eq!(view.tiles(revision, keys(), None).coverage.pending, 1);
        worker.set_evidence_wanted(true);
        assert!(matches!(
            next(&updates, Duration::from_secs(5)),
            Some(Update::Detail)
        ));
        assert_eq!(view.tiles(revision, keys(), None).coverage.exact, 1);
        worker.stop().unwrap().join().unwrap();
    }

    #[test]
    fn a_quiet_lease_services_detail_without_repeated_database_reads() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let host = AnalysisHost::new(dir.path().join("profile"));
        let coordinator = host.coordinator()?;
        let passes = Cell::new(0);
        let mut reads = Vec::new();
        let mut hold = Some(host.pressure().hold());
        let result = await_overview(
            coordinator,
            &|| passes.get() < 5,
            || {
                passes.set(passes.get() + 1);
                if passes.get() == 3 {
                    hold.take();
                }
            },
            || {
                reads.push((coordinator.sequence(), coordinator.foreground_busy()));
                Ok(None)
            },
        );
        assert!(matches!(result, Err(error) if error.to_string().contains("superseded")));
        assert_eq!(reads.first().map(|r| r.1), Some(true));
        assert_eq!(reads.last().map(|r| r.1), Some(false));
        // A coordinator can notify for unrelated work in either phase.
        assert!(reads.windows(2).all(|pair| pair[0].0 != pair[1].0));
        assert_eq!(passes.get(), 5);
        Ok(())
    }

    #[test]
    fn pressure_defers_evidence_but_not_program_resolution_or_shutdown() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pressure.wav");
        write_wav(&path, 3);
        let host = AnalysisHost::new(dir.path().join("profile"));
        let coordinator = host.coordinator()?;
        coordinator.set_paused(true)?;
        let pressure = host.pressure().hold();
        let (mut worker, updates) = ProgramPreparer::new(Some(host.clone()));
        let _still_open_view = worker.view();
        let request = || {
            worker.request(
                Arc::new(Track::file(path.clone())),
                DiscContext::Inferred,
                true,
            )
        };
        request();
        assert!(matches!(
            next(&updates, Duration::from_secs(5)),
            Some(Update::Program(_))
        ));
        assert!(next(&updates, Duration::from_millis(100)).is_none());
        drop(pressure);
        assert!(prepared(&updates).last().is_some_and(|p| !p.is_preview()));
        // A transient waveform remains available. A second pressure episode must
        // still allow shutdown even while a view owns a wake sender.
        let _pressure = host.pressure().hold();
        request();
        assert!(matches!(
            next(&updates, Duration::from_secs(5)),
            Some(Update::Program(_))
        ));
        let worker = worker.stop().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !worker.is_finished() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        worker.join().unwrap();
        assert!(updates.is_closed());
        Ok(())
    }

    #[test]
    fn an_unregistered_recording_is_prepared_in_memory_for_the_waveform_showing_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.wav");
        write_wav(&path, 2);
        let profile = dir.path().join("profile");
        for host in [Some(AnalysisHost::new(profile.clone())), None] {
            let (analysis, updates) = ProgramPreparer::new(host);
            analysis.request(
                Arc::new(Track::file(path.clone())),
                DiscContext::Inferred,
                true,
            );
            assert!(matches!(
                next(&updates, Duration::from_secs(10)),
                Some(Update::Program(_))
            ));
            let pages = prepared(&updates);
            // Geometry first, then its colors over the same columns.
            let (last, first) = (pages.last().unwrap(), pages.first().unwrap());
            assert!(first.is_preview());
            assert!(!last.is_preview());
            assert_eq!(first.frames_per_column(), last.frames_per_column());
        }
        // Preparation is interactive: it admits nothing durable.
        let analysis = profile.join("dekzer-analysis.sqlite3");
        if analysis.exists() {
            let db = library_core::testing::rusqlite::Connection::open(&analysis).unwrap();
            let durable: i64 = db
                .query_row(
                    "SELECT (SELECT count(*) FROM requests) + (SELECT count(*) FROM jobs)
                        + (SELECT count(*) FROM artifacts)",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(durable, 0);
        }
    }

    #[test]
    fn retained_evidence_for_a_different_interval_does_not_suppress_external_preview()
    -> anyhow::Result<()> {
        use analysis_core::{BoundSource, Coordinator, Member, Output};
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample.wav");
        write_wav(&path, 2);
        let profile = dir.path().join("profile");
        let coordinator = Coordinator::open(&profile, Default::default())?;
        let target = BoundSource::open(&path, None)?.frames(0, 8000)?;
        let id = coordinator.submit(
            "partial",
            [1; 16],
            [Member { track: 1, target }],
            Output::WaveformOverview,
        )?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while !coordinator.has_candidate(&path, Output::WaveformOverview)? {
            assert!(Instant::now() < deadline, "{:?}", coordinator.status(id)?);
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(coordinator);
        let host = AnalysisHost::new(profile);
        assert!(
            host.coordinator()?
                .has_candidate(&path, Output::WaveformOverview)?
        );
        let (analysis, updates) = ProgramPreparer::new(Some(host));
        analysis.request(Arc::new(Track::file(path)), DiscContext::Inferred, true);
        let pages = prepared(&updates);
        assert!(pages.first().unwrap().is_preview());
        assert!(!pages.last().unwrap().is_preview());
        Ok(())
    }

    #[test]
    fn overview_evidence_waits_until_a_waveform_wants_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        write_wav(&path, 2);
        let host = AnalysisHost::new(dir.path().join("profile"));
        let mut store = library_core::store::Store::open(
            &dir.path()
                .join("profile")
                .join(library_core::schema::FILE_NAME),
        )
        .unwrap();
        let root = store.add_root(dir.path()).unwrap();
        library_core::store::index_root(&mut store, root, None, &|| true, &mut |_| {}).unwrap();
        let (analysis, updates) = ProgramPreparer::new(Some(host));
        analysis.request(Arc::new(Track::file(path)), DiscContext::Inferred, false);
        // The program resolves for scope, cues and seeking; nothing measures
        // the overview while only a slider shows the timeline.
        let program = next(&updates, Duration::from_secs(10));
        assert!(matches!(program, Some(Update::Program(_))));
        assert!(next(&updates, Duration::from_millis(400)).is_none());
        // A waveform coming on screen asks for the same program's evidence.
        analysis.set_evidence_wanted(true);
        let wave = next(&updates, Duration::from_secs(10));
        assert!(matches!(wave, Some(Update::Wave(0, _))));
    }
}
