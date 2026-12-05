//! One cancellable worker retains at most one open analysis decoder. The UI
//! receives immutable, resolution-limited projections, never full PCM pages.
//! It resolves the playing program for every request, and measures overview
//! evidence only once something that draws a waveform asks for it.
use crate::{
    cache::Cache,
    library::{DiscContext, Track},
    musical_analysis::{AnalysisHost, PinnedStream},
    timeline::Program,
    waveform_detail::{Store, View},
    waveform_source::{self, Evidence, Reader},
};
use std::{
    cell::Cell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
};
use waveform::EvidencePage as Page;
use waveform::analysis::{EVIDENCE_FRAMES, OVERVIEW_COLUMNS, Plan};
#[derive(Clone, Default)]
pub struct Shape {
    pub track: Arc<Page>,
}
pub enum Update {
    Program(Arc<Program>),
    Wave(usize, Shape),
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
pub struct Analysis {
    next: Arc<Mutex<Option<Request>>>,
    wake: mpsc::SyncSender<()>,
    revision: Arc<AtomicU64>,
    /// The latest request whose overview evidence is wanted.
    evidence: Arc<AtomicU64>,
    focus: Arc<AtomicUsize>,
    detail: Arc<Mutex<Store>>,
    next_view: AtomicU64,
}
impl Analysis {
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
        std::thread::Builder::new()
            .name("dekzer-waveform".into())
            .spawn(move || {
                let mut cache = None;
                let mut detail_reader = None;
                let mut overview_reader = None;
                let mut watching: Option<Watch> = None;
                loop {
                    match rx.recv_timeout(Duration::from_secs(2)) {
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            detail_reader = None;
                            overview_reader = None;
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
                    let job = pending.lock().unwrap().take();
                    if let Some(job) = job {
                        watching = None;
                        overview_reader = None;
                        detail_reader = None;
                        let current = || version.load(Relaxed) == job.id;
                        if cache.is_none() {
                            cache = crate::profile::location()
                                .and_then(|p| Cache::open(&p.with_file_name("Cache")).ok());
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
                                active.store(p.index(&job.track).unwrap_or(0), Relaxed);
                                tiles
                                    .lock()
                                    .unwrap()
                                    .set_sources(job.id, p.segments.iter().map(|s| &s.source));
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
                    let current = || version.load(Relaxed) == id;
                    // The overview is measured once a waveform is drawn for
                    // this program, starting at the chapter in focus.
                    if !watch.measured && wanted.load(Relaxed) == id && current() {
                        let canceled = Cell::new(false);
                        let drawing = || {
                            canceled
                                .set(canceled.get() || !current() || wanted.load(Relaxed) != id);
                            !canceled.get()
                        };
                        let send = |u| drawing() && tx.send_blocking((id, u)).is_ok();
                        analyze(
                            &watch.program,
                            active.load(Relaxed),
                            &active,
                            DecoderSession {
                                reader: &mut overview_reader,
                                coordinator: host.as_ref().and_then(|host| host.coordinator().ok()),
                            },
                            drawing,
                            &send,
                            |_| {
                                load_detail(id, &tiles, &mut detail_reader, &current, &tx);
                            },
                        );
                        watch.measured = !canceled.get();
                    }
                    while load_detail(id, &tiles, &mut detail_reader, &current, &tx) {}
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

    pub fn view(&self) -> View {
        View::new(
            self.next_view.fetch_add(1, Relaxed),
            self.detail.clone(),
            self.wake.clone(),
        )
    }
}

struct DecoderSession<'a> {
    reader: &'a mut Option<Reader>,
    coordinator: Option<&'a analysis_core::Coordinator>,
}

fn load_detail(
    revision: u64,
    detail: &Mutex<Store>,
    reader: &mut Option<Reader>,
    current: &impl Fn() -> bool,
    updates: &async_channel::Sender<(u64, Update)>,
) -> bool {
    if !current() {
        return false;
    }
    let Some(key) = detail.lock().unwrap().next(revision) else {
        return false;
    };
    let work = key.reservation();
    let start = crate::diagnostics::begin_stage();
    let deadline = work.deadline();
    #[cfg(feature = "qualification")]
    if start.is_some() {
        crate::diagnostics::stage(
            start,
            "wave_evidence_started",
            work.serial(),
            crate::waveform_detail::trace_key(&work.key()),
        );
    }
    let canceled = Cell::new(false);
    let still_wanted = || {
        if !canceled.get() && (!current() || !detail.lock().unwrap().is_current(revision, &key)) {
            canceled.set(true);
        }
        !canceled.get()
    };
    let tile = key.load(reader, &still_wanted).ok();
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
        crate::diagnostics::stage(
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
impl Drop for Analysis {
    fn drop(&mut self) {
        self.cancel();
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
    for preview in [true, false] {
        let mut done = vec![false; held.len()];
        let mut active = if preview {
            start
        } else {
            focus.load(Relaxed).min(held.len().saturating_sub(1))
        };
        while current() {
            let Some(i) = (active..done.len()).chain(0..active).find(|&i| !done[i]) else {
                break;
            };
            active = focus.load(Relaxed).min(done.len() - 1);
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
            let publish = |page| send(Update::Wave(i, Shape { track: page }));
            before_chunk(&mut session);
            if let Some(coordinator) = session.coordinator
                && (!preview
                    || coordinator
                        .has_candidate(
                            &segment.source.path,
                            analysis_core::Output::WaveformOverview,
                        )
                        .unwrap_or(false))
            {
                let result =
                    shared_overview(coordinator, &mut pinned, segment, preview, &current, || {
                        before_chunk(&mut session)
                    });
                match result {
                    Ok(Some(page)) => {
                        let page = Arc::new(page);
                        held[i] = Some(page.clone());
                        if !publish(page) {
                            return;
                        }
                        continue;
                    }
                    Ok(None) => {}
                    Err(_) if !current() => return,
                    // A read-only/full analysis store must still allow listening
                    // and an in-memory waveform. Never publish that fallback as
                    // a durable artifact.
                    Err(_) => {
                        pinned = None;
                    }
                }
            }
            let request = if preview {
                Evidence {
                    plan: plan.preview(),
                    ..exact
                }
            } else {
                exact
            };
            let result = measure_overview(
                &segment.source,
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
                    if !current() {
                        return;
                    }
                    if !program.unchanged() {
                        send(Update::Changed);
                        return;
                    }
                    send(Update::Failed(format!("Waveform unavailable · {error}")));
                }
            }
        }
    }
}

fn shared_overview(
    coordinator: &analysis_core::Coordinator,
    pinned: &mut Option<PinnedStream>,
    segment: &crate::timeline::Segment,
    cached_only: bool,
    current: &dyn Fn() -> bool,
    mut service_detail: impl FnMut(),
) -> anyhow::Result<Option<Page>> {
    let input = PinnedStream::for_path(pinned, &segment.source.path, current)?;
    let target = input.track(&segment.track)?;
    anyhow::ensure!(
        segment
            .source
            .object
            .is_none_or(|id| Some(id) == input.source.object())
            && input.stream.sample_rate() == segment.source.rate
            && input.stream.frame_count() == segment.source.frames as u64
            && target.interval() == (segment.frames.start as u64..segment.frames.end as u64),
        "Playback timeline changed"
    );
    let mut page = coordinator.overview(&target)?;
    if page.is_some()
        && let Some(trace) = crate::diagnostics::get()
    {
        trace.page_hits.fetch_add(1, Relaxed);
    }
    if page.is_none() && !cached_only {
        let lease = coordinator.interactive_overview(&target)?;
        loop {
            anyhow::ensure!(current(), "Waveform superseded");
            service_detail();
            page = lease.poll_overview()?;
            if page.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }
    input.source.revalidate_while(current)?;
    Ok(page)
}

fn measure_overview(
    source: &crate::timeline::Source,
    request: &Evidence,
    geometry: Option<Arc<Page>>,
    session: &mut DecoderSession<'_>,
    current: &impl Fn() -> bool,
    before_chunk: &mut impl FnMut(&mut DecoderSession<'_>),
    publish: &impl Fn(Arc<Page>) -> bool,
) -> anyhow::Result<Option<Arc<Page>>> {
    let mut analyzer = request.begin(source.rate)?;
    if let Some(geometry) = geometry {
        analyzer.reuse_geometry(geometry)?;
    }
    let range = analyzer.decode_range();
    let origin = request.playable.start;
    let mut published = None;
    let mut first = range.start;
    while first < range.end {
        if !current() {
            return Ok(None);
        }
        before_chunk(session);
        let count = if request.plan.preview && published.is_none() {
            (request.plan.frames_per_column * 4).clamp(4096, EVIDENCE_FRAMES)
        } else {
            EVIDENCE_FRAMES
        };
        let end = (first + count).min(range.end);
        waveform_source::feed(
            source,
            origin + first..origin + end,
            &mut analyzer,
            session.reader,
            current,
        )?;
        first = end;
        if request.plan.preview
            && end < range.end
            && published.is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(70))
            && let Some(page) = analyzer.overview_prefix()
        {
            if !publish(Arc::new(page)) {
                return Ok(None);
            }
            published = Some(Instant::now());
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
        let samples = seconds * 8000 * 2;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(samples + 36).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        wav.extend_from_slice(&8000_u32.to_le_bytes());
        wav.extend_from_slice(&16000_u32.to_le_bytes());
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

    #[test]
    fn overview_evidence_waits_until_a_waveform_wants_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        write_wav(&path, 2);
        let (analysis, updates) = Analysis::new(None);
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
