//! Dekzer's view of Waveform Native's shared evidence store.
//!
//! Each active program source receives an engine `SourceKey`. Verified audio
//! revisions guard detail across worker bursts. Generation changes retire old
//! evidence and fence in-flight reads.
use audio_core::waveform_source::{self, Evidence as RequestEvidence, Reader};
use library_core::timeline::Source;
#[cfg(test)]
use std::ops::Range;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};
#[cfg(feature = "qualification")]
use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
    sync::OnceLock,
};
use waveform::{
    FrameRange, SampleBlock, SourceKey, planning,
    store::{self, Budget, DecodeLatency, EvidenceStore, Request, Reservation},
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    source: Arc<Source>,
    request: Request,
}

pub struct Work {
    reservation: Reservation,
    key: Key,
    expected: Option<media_core::AudioRevision>,
    observed: Cell<Option<media_core::AudioRevision>>,
    invalidated: Cell<bool>,
}

pub enum Tile {
    Evidence(Arc<waveform::EvidencePage>),
    Samples(Arc<SampleBlock>),
}

impl Key {
    fn new(source: &Arc<Source>, request: Request) -> Self {
        Self {
            source: source.clone(),
            request,
        }
    }

    #[cfg(test)]
    pub fn samples(source: &Arc<Source>, range: Range<usize>) -> Vec<Self> {
        if !source.available {
            return vec![];
        }
        let Ok(range) = FrameRange::new(range.start as u64, range.end.max(range.start) as u64)
        else {
            return vec![];
        };
        planning::sample_blocks(source.frames as u64, range)
            .into_iter()
            .map(|block| Self::new(source, Request::Samples(block)))
            .collect()
    }

    #[cfg(test)]
    pub fn geometry(
        source: &Arc<Source>,
        playable: Range<usize>,
        range: Range<usize>,
        pixels: f64,
        seconds: f64,
    ) -> Vec<Self> {
        let (Ok(rate), Ok(segment)) = (
            waveform::SampleRate::new(source.rate),
            FrameRange::new(playable.start as u64, playable.end as u64),
        ) else {
            return vec![];
        };
        if !source.available || segment.is_empty() {
            return vec![];
        }
        planning::detail_requests(rate, segment, range, pixels, seconds)
            .into_iter()
            .map(|mut request| {
                request.plan = request
                    .plan
                    .with_channel_power(waveform_source::CHANNEL_POWER);
                Self::new(source, Request::Evidence(request))
            })
            .collect()
    }

    pub(crate) fn load(
        &self,
        reader: &mut Option<Reader>,
        current: &impl Fn() -> bool,
    ) -> anyhow::Result<Tile> {
        Ok(match self.request {
            Request::Evidence(request) => {
                let evidence = RequestEvidence {
                    playable: request.segment.start as usize..request.segment.end as usize,
                    plan: request.plan,
                };
                Tile::Evidence(Arc::new(waveform_source::load(
                    &self.source,
                    &evidence,
                    reader,
                    current,
                )?))
            }
            Request::Samples(block) => {
                let range = block.start as usize..block.end as usize;
                let frames = waveform_source::samples(&self.source, range, reader, current)?;
                Tile::Samples(Arc::new(SampleBlock::new(
                    block.start,
                    frames.into_iter().map(|f| [f.left, f.right]).collect(),
                )?))
            }
        })
    }
}

impl Work {
    pub fn reservation(&self) -> Reservation {
        self.reservation
    }

    pub fn load(
        &self,
        reader: &mut Option<Reader>,
        current: &impl Fn() -> bool,
    ) -> anyhow::Result<Tile> {
        let revision =
            Reader::bind_detail(reader, &self.key.source, current).inspect_err(|_| {
                self.invalidated.set(self.expected.is_some() && current());
            })?;
        self.observed.set(Some(revision));
        anyhow::ensure!(!self.source_changed(), "Detail audio revision changed");
        let tile = self.key.load(reader, current);
        reader
            .as_ref()
            .unwrap()
            .validate_detail(current)
            .inspect_err(|_| {
                self.invalidated.set(current());
            })?;
        tile
    }

    pub fn source_changed(&self) -> bool {
        self.invalidated.get()
            || self
                .expected
                .zip(self.observed.get())
                .is_some_and(|(a, b)| a != b)
    }
}

/// Evidence for one view, in the engine's representation.
pub type Evidence = store::Evidence;

struct Registered {
    key: SourceKey,
    source: Arc<Source>,
}

// Keep the binding for the program lifetime, including after eviction,
// and share it with overview reads of every chapter on this source.
struct Validated {
    source: Arc<Source>,
    audio: Option<media_core::AudioRevision>,
}

/// The engine store plus Dekzer's playback generation fence.
pub struct Store {
    revision: u64,
    evidence: EvidenceStore,
    sources: HashMap<PathBuf, Registered>,
    next_source: u64,
    validated: HashMap<PathBuf, Validated>,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            revision: 0,
            evidence: EvidenceStore::new(Budget::default()),
            sources: HashMap::new(),
            next_source: 0,
            validated: HashMap::new(),
        }
    }
}

impl Store {
    /// A newly resolved program has no verified audio binding yet, even if its
    /// locator, object, stamp and timeline look identical. Retain the same budget.
    pub fn reset(&mut self, revision: u64) {
        self.revision = revision;
        self.validated.clear();
        self.evidence = EvidenceStore::new(self.evidence.budget());
        self.sources.clear();
    }

    /// Publish identities resolved by the background program reader. View
    /// submissions only compare in-memory identities, including after eviction.
    pub fn set_sources<'a>(
        &mut self,
        revision: u64,
        sources: impl IntoIterator<Item = &'a Arc<Source>>,
    ) {
        if self.revision == revision {
            self.validated = sources
                .into_iter()
                .map(|s| {
                    let audio = self
                        .validated
                        .get(&s.path)
                        .filter(|known| Arc::ptr_eq(&known.source, s))
                        .and_then(|known| known.audio);
                    (
                        s.path.clone(),
                        Validated {
                            source: s.clone(),
                            audio,
                        },
                    )
                })
                .collect();
        }
    }

    pub(crate) fn needs_binding(&self, revision: u64, source: &Arc<Source>) -> bool {
        self.revision == revision
            && self
                .validated
                .get(&source.path)
                .is_some_and(|known| Arc::ptr_eq(&known.source, source) && known.audio.is_none())
    }

    pub(crate) fn bind_audio(
        &mut self,
        revision: u64,
        source: &Arc<Source>,
        audio: media_core::AudioRevision,
    ) -> bool {
        self.revision == revision
            && self.validated.get_mut(&source.path).is_some_and(|known| {
                Arc::ptr_eq(&known.source, source) && *known.audio.get_or_insert(audio) == audio
            })
    }

    pub fn next(&mut self, revision: u64) -> Option<Work> {
        if self.revision != revision {
            return None;
        }
        let reservation = self.evidence.schedule()?;
        let key = reservation.key();
        let source = self
            .sources
            .values()
            .find(|registered| registered.key == key.source)
            .expect("demand retains its source registration");
        Some(Work {
            reservation,
            key: Key::new(&source.source, key.request),
            expected: self
                .validated
                .get(&source.source.path)
                .and_then(|known| known.audio),
            observed: Cell::new(None),
            invalidated: Cell::new(false),
        })
    }

    pub fn is_current(&self, revision: u64, work: &Work) -> bool {
        self.revision == revision && self.evidence.is_current(work.reservation)
    }

    pub fn abandon(&mut self, work: Work) {
        self.evidence.abandon(work.reservation);
        self.collect_sources();
    }

    pub fn publish(&mut self, revision: u64, work: Work, value: Option<Tile>) -> bool {
        if !self.is_current(revision, &work) {
            self.abandon(work);
            return false;
        }
        if work.source_changed()
            || (value.is_some()
                && work
                    .observed
                    .get()
                    .is_some_and(|audio| !self.bind_audio(revision, &work.key.source, audio)))
        {
            self.evidence.retire(work.reservation.key().source);
            self.validated.remove(&work.key.source.path);
            self.collect_sources();
            return false;
        }
        let tile = value.map(|tile| match tile {
            Tile::Evidence(page) => store::Tile::Evidence(page),
            Tile::Samples(block) => store::Tile::Samples(block),
        });
        let published = self.evidence.publish(work.reservation, tile);
        self.collect_sources();
        published
    }

    fn register(&mut self, source: &Arc<Source>) -> Option<SourceKey> {
        let current = self.validated.get(&source.path)?;
        if !Arc::ptr_eq(&current.source, source) {
            return None;
        }
        let previous = self.sources.get(&source.path);
        if let Some(registered) = previous
            && Arc::ptr_eq(&registered.source, source)
        {
            return Some(registered.key);
        }
        let key = if let Some(entry) = previous {
            let previous = entry.key;
            let next = previous
                .revision
                .0
                .checked_add(1)
                .expect("source revision exhausted");
            let key = SourceKey::new(previous.id.0, next);
            self.evidence.retire(previous);
            key
        } else {
            self.next_source = self
                .next_source
                .checked_add(1)
                .expect("source identity exhausted");
            SourceKey::new(self.next_source, 1)
        };
        self.sources.insert(
            source.path.clone(),
            Registered {
                key,
                source: source.clone(),
            },
        );
        Some(key)
    }

    #[cfg(test)]
    fn engine_key(&mut self, key: &Key) -> Option<store::Key> {
        Some(store::Key {
            source: self.register(&key.source)?,
            request: key.request,
        })
    }

    #[cfg(test)]
    fn set_view(
        &mut self,
        id: u64,
        keys: &[Key],
        prefetch: &[Key],
        preview: Option<FrameRange>,
    ) -> (Evidence, bool) {
        let mut unavailable_samples = 0;
        let engine: Vec<_> = keys
            .iter()
            .filter_map(|key| {
                let registered = self.engine_key(key);
                if registered.is_none() && matches!(key.request, Request::Samples(_)) {
                    unavailable_samples += 1;
                }
                registered
            })
            .collect();
        let ahead: Vec<_> = prefetch
            .iter()
            .filter_map(|key| self.engine_key(key))
            .collect();
        let (mut evidence, changed) =
            self.evidence
                .request(store::ViewId(id), &engine, &ahead, preview);
        evidence.coverage.unavailable += keys.len() - engine.len();
        evidence.coverage.missing_samples += unavailable_samples;
        self.collect_sources();
        (evidence, changed)
    }

    fn collect_sources(&mut self) {
        self.sources
            .retain(|_, entry| self.evidence.retains_source(entry.key));
    }
}

pub struct View {
    id: u64,
    shared: Arc<Mutex<Store>>,
    wake: mpsc::SyncSender<()>,
    workspace: RefCell<store::ResidencyWorkspace>,
    spare: RefCell<Evidence>,
    #[cfg(feature = "qualification")]
    trace: RefCell<ResidencyTrace>,
}

#[cfg(feature = "qualification")]
#[derive(Default)]
struct ResidencyTrace {
    requested: HashSet<store::Key>,
    consumed: HashSet<store::Key>,
}

#[cfg(feature = "qualification")]
pub fn trace_key(key: &store::Key) -> u64 {
    let mut hash = DefaultHasher::new();
    key.hash(&mut hash);
    hash.finish()
}

impl View {
    pub fn new(id: u64, shared: Arc<Mutex<Store>>, wake: mpsc::SyncSender<()>) -> Self {
        Self {
            id,
            shared,
            wake,
            workspace: Default::default(),
            spare: Default::default(),
            #[cfg(feature = "qualification")]
            trace: RefCell::default(),
        }
    }

    #[cfg(test)]
    pub fn tiles(&self, revision: u64, keys: Vec<Key>, preview: Option<Range<usize>>) -> Evidence {
        self.tiles_ahead(revision, keys, vec![], preview)
    }

    #[cfg(test)]
    pub fn tiles_ahead(
        &self,
        revision: u64,
        keys: Vec<Key>,
        prefetch: Vec<Key>,
        preview: Option<Range<usize>>,
    ) -> Evidence {
        let mut store = self.shared.lock().unwrap();
        if store.revision != revision {
            return Evidence::default();
        }
        let preview =
            preview.and_then(|range| FrameRange::new(range.start as u64, range.end as u64).ok());
        let (evidence, changed) = store.set_view(self.id, &keys, &prefetch, preview);
        if changed {
            let _ = self.wake.try_send(());
        }
        evidence
    }

    pub fn residency(
        &self,
        revision: u64,
        source: &Arc<Source>,
        preview: Option<FrameRange>,
        update: impl FnOnce(&mut planning::ResidencyPlan, DecodeLatency),
    ) -> Evidence {
        let latency = {
            let store = self.shared.lock().unwrap();
            if store.revision != revision {
                return Evidence::default();
            }
            store.evidence.decode_latency()
        };
        let mut workspace = self.workspace.borrow_mut();
        let plan = workspace.plan_mut();
        update(plan, latency);
        plan.set_channel_power(waveform_source::CHANNEL_POWER);
        #[cfg(feature = "qualification")]
        {
            static REACTIVE: OnceLock<bool> = OnceLock::new();
            if *REACTIVE.get_or_init(|| std::env::var_os("DEKZER_RESIDENCY_REACTIVE").is_some()) {
                plan.ahead.clear();
            }
        }
        let mut store = self.shared.lock().unwrap();
        if store.revision != revision {
            return Evidence::default();
        }
        let id = store::ViewId(self.id);
        let Some(source) = store.register(source) else {
            store.evidence.clear_view(id);
            store.collect_sources();
            let mut evidence = Evidence::default();
            evidence.coverage.unavailable = plan.required.len();
            evidence.coverage.missing_samples = plan
                .required
                .iter()
                .filter(|request| matches!(request, Request::Samples(_)))
                .count();
            return evidence;
        };
        let (required, ahead) = workspace.bind(source);
        let mut evidence = self.spare.take();
        let changed =
            store
                .evidence
                .request_timed_into(id, required, ahead, preview, &mut evidence);
        if let Some(timestamp) = diagnostics::begin_stage() {
            let at = Some(timestamp);
            #[cfg(feature = "qualification")]
            {
                let mut trace = self.trace.borrow_mut();
                trace.requested.retain(|key| {
                    required.contains(key) || ahead.iter().any(|item| item.key == *key)
                });
                trace
                    .consumed
                    .retain(|key| required.contains(key) && store.evidence.is_exact(key));
                for (key, speculative) in required
                    .iter()
                    .map(|key| (key, false))
                    .chain(ahead.iter().map(|item| (&item.key, true)))
                {
                    if trace.requested.insert(*key) {
                        diagnostics::stage(
                            at,
                            "wave_evidence_requested",
                            trace_key(key),
                            (self.id << 1) | u64::from(speculative),
                        );
                    }
                    if !speculative && store.evidence.is_exact(key) && trace.consumed.insert(*key) {
                        diagnostics::stage(at, "wave_evidence_consumed", trace_key(key), self.id);
                    }
                }
            }
            let visible = store.evidence.visible_residency(required);
            for (stage, count) in [
                ("wave_residency_geometry", visible.geometry),
                ("wave_residency_spectral", visible.spectral),
                ("wave_residency_pcm", visible.pcm),
            ] {
                diagnostics::stage(
                    at,
                    stage,
                    count.exact as u64,
                    (self.id << 32) | count.missing as u64,
                );
            }
            if changed {
                diagnostics::stage(at, "wave_evidence_demand", self.id, ahead.len() as u64);
                diagnostics::stage(
                    at,
                    "wave_evidence_bytes",
                    store.evidence.resident_bytes() as u64,
                    store.evidence.reserved_bytes() as u64,
                );
            }
        }
        if changed {
            store.collect_sources();
        }
        drop(store);
        if changed {
            let _ = self.wake.try_send(());
        }
        evidence
    }

    /// Only after synchronous submission. Deferred canvas draws keep their
    /// own snapshot. No page or sample pins survive in the spare vectors.
    pub fn recycle(&self, mut frame: waveform::gpui::SurfaceEvidence) {
        frame.pages.clear();
        frame.samples.clear();
        let mut spare = self.spare.borrow_mut();
        spare.pages = frame.pages;
        spare.samples = frame.samples;
    }

    pub fn clear(&self) {
        #[cfg(feature = "qualification")]
        {
            let mut trace = self.trace.borrow_mut();
            trace.requested.clear();
            trace.consumed.clear();
        }
        let mut store = self.shared.lock().unwrap();
        if store.evidence.clear_view(store::ViewId(self.id)) {
            store.collect_sources();
            drop(store);
            let _ = self.wake.try_send(());
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use library_core::cache::Revision;

    fn source(path: PathBuf, contents: &[u8]) -> Arc<Source> {
        std::fs::write(&path, contents).unwrap();
        let revision = Revision::read(&path).unwrap();
        Arc::new(Source {
            path,
            stamp: revision.stamp,
            object: revision.object,
            stream_key: None,
            rate: 48_000,
            frames: 16_384,
            available: true,
        })
    }

    fn measured(first: u64) -> Option<Tile> {
        Some(Tile::Samples(Arc::new(
            SampleBlock::new(first, vec![[0.0; 2]; 8192]).unwrap(),
        )))
    }

    #[test]
    fn residency_rechecks_generation_and_reuses_only_empty_vectors() {
        let dir = tempfile::tempdir().unwrap();
        let source = source(dir.path().join("changing.au"), b"one");
        let shared = Arc::new(Mutex::new(Store::default()));
        let (wake, _) = mpsc::sync_channel(1);
        let view = View::new(4, shared.clone(), wake);
        shared.lock().unwrap().set_sources(0, [&source]);
        let request = Request::Samples(FrameRange::new(0, 8192).unwrap());
        let plan = |p: &mut planning::ResidencyPlan, _: DecodeLatency| {
            p.required.clear();
            p.required.push(request);
        };
        assert_eq!(view.residency(0, &source, None, plan).coverage.pending, 1);
        let work = shared.lock().unwrap().next(0).unwrap();
        assert!(shared.lock().unwrap().publish(0, work, measured(0)));
        let ready = view.residency(0, &source, None, plan);
        let storage = ready.samples.as_ptr();
        let weak = Arc::downgrade(&ready.samples[0]);
        view.recycle(waveform::gpui::SurfaceEvidence {
            samples: ready.samples,
            ..Default::default()
        });
        let again = view.residency(0, &source, None, plan);
        assert_eq!(again.samples.as_ptr(), storage);
        view.recycle(waveform::gpui::SurfaceEvidence {
            samples: again.samples,
            ..Default::default()
        });
        let stale = view.residency(0, &source, None, |p, latency| {
            plan(p, latency);
            shared
                .try_lock()
                .expect("planning must not hold the store lock")
                .reset(1);
        });
        assert!(stale.samples.is_empty());
        assert!(weak.upgrade().is_none());
        assert!(shared.lock().unwrap().next(1).is_none());
    }

    #[test]
    fn equal_stamp_rewrites_never_mix_detail_or_reuse_idle_tiles_in_a_new_program() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("disc.au");
        let write = |sample: i16| {
            let mut data = b".snd".to_vec();
            for value in [24u32, 32768, 3, 48000, 1] {
                data.extend(value.to_be_bytes());
            }
            for _ in 0..16384 {
                data.extend(sample.to_be_bytes());
            }
            std::fs::write(&path, data).unwrap();
        };
        write(100);
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        let rewrite = |sample| {
            write(sample);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(modified)
                .unwrap();
        };
        let describe =
            || Arc::new(library_core::timeline::describe(&path, None, None, &|| true).unwrap());
        let original = describe();
        let shared = Arc::new(Mutex::new(Store::default()));
        let (wake, _) = mpsc::sync_channel(1);
        let view = View::new(1, shared.clone(), wake);
        let mut reader = None;
        let load = |revision, source: &Arc<Source>, first, sample, reader: &mut Option<Reader>| {
            let keys = Key::samples(source, first..first + 8192);
            assert_eq!(view.tiles(revision, keys, None).coverage.pending, 1);
            let work = shared.lock().unwrap().next(revision).unwrap();
            let tile = work.load(reader, &|| true).unwrap();
            let Tile::Samples(block) = &tile else {
                panic!("Expected a PCM tile")
            };
            assert_eq!(
                block.sample(first as u64).unwrap(),
                [f32::from(sample) / 32768.; 2]
            );
            assert!(shared.lock().unwrap().publish(revision, work, Some(tile)));
        };
        shared.lock().unwrap().set_sources(0, [&original]);
        load(0, &original, 0, 100i16, &mut reader);
        #[cfg(windows)]
        assert!(std::fs::File::options().write(true).open(&path).is_err());
        drop(reader.take());
        rewrite(200);
        assert_eq!(original, describe());
        view.tiles(0, Key::samples(&original, 8192..16384), None);
        let work = shared.lock().unwrap().next(0).unwrap();
        assert!(work.load(&mut reader, &|| true).is_err());
        assert!(work.source_changed());
        assert!(!shared.lock().unwrap().publish(0, work, None));
        drop(reader.take());
        let current = describe();
        shared.lock().unwrap().reset(1);
        shared.lock().unwrap().set_sources(1, [&current]);
        load(1, &current, 0, 200, &mut reader);
        drop(reader.take());
        view.clear();
        rewrite(300);
        let fresh = describe();
        assert_eq!(current, fresh);
        shared.lock().unwrap().reset(2);
        shared.lock().unwrap().set_sources(2, [&fresh]);
        assert_eq!(
            view.tiles(2, Key::samples(&current, 0..8192), None)
                .coverage
                .unavailable,
            1
        );
        load(2, &fresh, 0, 300, &mut reader);
        drop(reader.take());

        // Only the overview has been measured. Resume the same program
        // after a hidden interval, then request its very first detail.
        let audio = Reader::bind_detail(&mut reader, &fresh, &|| true).unwrap();
        drop(reader.take());
        {
            let mut store = shared.lock().unwrap();
            store.reset(3);
            store.set_sources(3, [&fresh]);
            assert!(store.bind_audio(3, &fresh, audio));
            store.set_sources(3, [&fresh]);
        }
        rewrite(400);
        assert_eq!(fresh, describe());
        view.tiles(3, Key::samples(&fresh, 0..8192), None);
        let work = shared.lock().unwrap().next(3).unwrap();
        assert!(work.load(&mut reader, &|| true).is_err());
        assert!(work.source_changed());
        assert!(!shared.lock().unwrap().publish(3, work, None));
    }

    #[test]
    fn normal_replacement_retires_residency_and_rejects_late_work_without_disturbing_another_source()
     {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("replace.wav");
        let original = source(path.clone(), b"old");
        let other = source(dir.path().join("other.wav"), b"another source");
        let store = Arc::new(Mutex::new(Store::default()));
        let (wake, _) = mpsc::sync_channel(1);
        let left = View::new(0, store.clone(), wake.clone());
        let right = View::new(1, store.clone(), wake);
        store.lock().unwrap().set_sources(0, [&original, &other]);
        let first = Key::samples(&original, 0..8192);
        let second = Key::samples(&other, 0..8192);
        left.tiles(0, first.clone(), None);
        right.tiles(0, second.clone(), None);
        let retired = {
            let mut store = store.lock().unwrap();
            let old = store.next(0).unwrap();
            let key = old.reservation.key().source;
            assert!(store.publish(0, old, measured(0)));
            let unrelated = store.next(0).unwrap();
            assert!(store.publish(0, unrelated, measured(0)));
            key
        };
        let ahead = Key::samples(&original, 8192..16_384);
        let coverage = left.tiles_ahead(0, first.clone(), ahead, None).coverage;
        assert!(coverage.complete());
        assert_eq!(coverage.exact, 1);
        assert_eq!(coverage.missing_samples, 0);
        let late = store.lock().unwrap().next(0).unwrap();
        assert_eq!(late.reservation.key().source, retired);
        assert_eq!(store.lock().unwrap().evidence.reserved_bytes(), 65_536);
        let weak = Arc::downgrade(&original);
        std::fs::remove_file(&path).unwrap();
        let replacement = source(path.clone(), b"replacement stamp and native object");
        store.lock().unwrap().set_sources(0, [&replacement, &other]);
        let wanted = Key::samples(&replacement, 0..8192);
        assert_eq!(left.tiles(0, wanted.clone(), None).coverage.pending, 1);
        {
            let mut store = store.lock().unwrap();
            assert!(!store.evidence.is_source_current(retired));
            assert!(!store.evidence.retains_source(retired));
            assert_eq!(store.evidence.reserved_bytes(), 0);
            assert_eq!(store.evidence.resident_bytes(), 65_536);
            assert!(!store.publish(0, late, measured(8192)));
            let fresh = store.next(0).unwrap();
            assert_ne!(fresh.reservation.key().source, retired);
            assert!(store.publish(0, fresh, measured(0)));
        }
        assert_eq!(right.tiles(0, second, None).coverage.exact, 1);
        let rejected_ahead = Key::samples(&original, 8192..16_384);
        let coverage = left.tiles_ahead(0, first, rejected_ahead, None).coverage;
        assert_eq!(coverage.unavailable, 1);
        assert_eq!(coverage.missing_samples, 1);
        assert_eq!(left.tiles(0, wanted, None).coverage.exact, 1);
        drop(original);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn identities_follow_active_and_idle_evidence_and_are_never_reused() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(Store {
            evidence: EvidenceStore::new(Budget {
                idle_entries: 2,
                ..Budget::default()
            }),
            ..Store::default()
        }));
        let (wake, _) = mpsc::sync_channel(1);
        let view = View::new(0, store.clone(), wake);
        let mut weak_sources = Vec::new();
        let mut previous = None;
        for index in 0..24 {
            let source = source(dir.path().join(format!("{index}.wav")), b"sample");
            store.lock().unwrap().set_sources(0, [&source]);
            weak_sources.push(Arc::downgrade(&source));
            view.tiles(0, Key::samples(&source, 0..8192), None);
            {
                let mut store = store.lock().unwrap();
                let work = store.next(0).unwrap();
                let id = work.reservation.key().source.id;
                assert!(previous.is_none_or(|previous| previous < id));
                previous = Some(id);
                assert!(store.publish(0, work, measured(0)));
            }
            view.clear();
        }
        assert_eq!(store.lock().unwrap().sources.len(), 2);
        assert_eq!(
            weak_sources
                .iter()
                .filter(|source| source.upgrade().is_some())
                .count(),
            2
        );
        let replacement = source(dir.path().join("0.wav"), b"rebuilt source");
        store.lock().unwrap().set_sources(0, [&replacement]);
        view.tiles(0, Key::samples(&replacement, 0..8192), None);
        let mut store = store.lock().unwrap();
        let old_generation = store.next(0).unwrap();
        assert!(old_generation.reservation.key().source.id > previous.unwrap());
        store.reset(1);
        assert!(!store.publish(0, old_generation, measured(0)));
        assert_eq!(store.evidence.reserved_bytes(), 0);
    }
}
