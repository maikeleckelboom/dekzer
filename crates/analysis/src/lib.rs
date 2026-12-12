//! Durable, profile-scoped musical analysis. Catalog IDs belong to request members;
//! computations and artifacts are shared by verified stream interpretation and interval.
mod admission;
pub use admission::LibraryMembership;
mod dependencies;
mod engine;
mod music;
pub use engine::{ENGINES, Engine, EngineId, Output, PcmAccess, TRACK_PRODUCTS, track_products};
pub use music::{MusicPhase, MusicSummary, MusicWork};
pub use musical_intelligence as musical;
mod observation;
pub use observation::{
    FocusedWorkload, GlobalObservation, MemberCount, MemberObservation, Observation, ProblemTrack,
    ProductProgress, REQUEST_OBSERVATION_PAGE, RUNNING_OBSERVATION_LIMIT, RequestCount,
    RequestObservation, RunningTrack, TRACK_OBSERVATION_PAGE, TRACK_OBSERVATION_WINDOW, TrackKey,
    TrackObservation, TrackRequest, TrackSummary, WORKLOAD_OBSERVATION_LIMIT, WorkCount,
    WorkIdentity, WorkloadObservation, WorkloadPage, WorkloadProgress, WorkloadQuery,
    WorkloadsObservation,
};
mod pcm;
mod pressure;
mod resources;
pub use pressure::{Pressure, PressureHold};
pub use resources::{AUTOMATIC_WORKERS, Performance, WaveformReservation};
mod previews;
pub use previews::{CatalogPreview, PREVIEW_WINDOW, PreviewReads};
mod reader;
mod requests;
pub mod schema;
#[cfg(any(feature = "qualification", feature = "test-fixtures"))]
pub use reader::qualification::ExpectedWorkload;
pub use reader::{AnalysisReader, ArtifactState, Availability};
pub use requests::{MEMBER_PAGE, RequestInfo, ResolvedMember, SELECTION_LIMIT, Scope, Submission};
mod center_residual;
mod spectral;
mod spectral_summary;
mod storage;
mod store;
mod target;
mod timing;
mod worker;
#[cfg(feature = "qualification")]
pub use timing::worker_microseconds;

use anyhow::{Context, Result, ensure};
pub use center_residual::{CenterResidualChunk, MAX_REGION_FRAMES};
use rusqlite::{Connection, OptionalExtension, params};
pub use spectral::PreviewPowers;
pub use spectral_summary::SpectralSummary;
use std::{
    fs::{self, File},
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};
pub use target::{BoundSource, CueSpan, Target};
use waveform_core::{EvidencePage, evidence_codec, thumbnail::Thumbnail};

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Logical payload budget. Also enforced for partial center/residual audio.
    pub storage_bytes: u64,
    /// Headroom left on the volume for SQLite, the OS and other applications.
    pub free_space_reserve_bytes: u64,
    /// Allowance for unowned, disposable products only.
    pub cache_bytes: u64,
    pub max_leases: usize,
    /// Independently measured CUE intervals sharing one physical pass.
    pub chapter_window: usize,
    /// Independent physical sources admitted concurrently during parallel preparation.
    pub cpu_lanes: usize,
    /// Optional ceiling on concurrent physical source readers.
    pub io_lanes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            storage_bytes: UNLIMITED_STORAGE,
            free_space_reserve_bytes: 256 << 20,
            cache_bytes: 32 * 1024 * 1024,
            max_leases: 512,
            chapter_window: 4,
            cpu_lanes: AUTOMATIC_WORKERS,
            io_lanes: resources::default_workers(),
        }
    }
}
/// No user-selected payload limit. SQLite itself represents lengths in signed integers.
pub const UNLIMITED_STORAGE: u64 = i64::MAX as u64;
pub const DRIVE_SPACE_LOW: &str = "Insufficient free space on the analysis drive";
/// The diagnostic of work that could not reserve room within the budget.
pub const STORAGE_EXHAUSTED: &str = "Analysis storage budget exhausted";

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub struct RequestId(pub i64);
pub struct Member {
    pub track: i64,
    pub target: Target,
}
#[derive(Default, Debug, serde::Serialize)]
pub struct Status {
    pub resolving: u64,
    pub sealed: bool,
    pub control: String,
    pub total: u64,
    pub fulfilled: u64,
    pub queued: u64,
    pub running: u64,
    pub paused: u64,
    pub unavailable: u64,
    pub failed: u64,
    pub outdated: u64,
    pub canceled: u64,
}
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct Activity {
    pub needs_reconciliation: bool,
    pub bound: bool,
    pub work_state: Option<String>,
    pub track: i64,
    pub state: String,
    pub attempt: u64,
    pub completed: u64,
    pub total: Option<u64>,
    pub available: bool,
    pub detail: Option<String>,
}
#[derive(Clone, Copy, Debug)]
pub enum Control {
    Pause,
    Resume,
    Cancel,
    Retry,
}

struct Inner {
    db: Mutex<Connection>,
    previews: Mutex<previews::ResidentPreviews>,
    music_summaries: Mutex<music::Summaries>,
    recordings: Mutex<std::collections::VecDeque<music::Resident>>,
    #[cfg(feature = "qualification")]
    music_passes: AtomicU64,
    observation_db: Mutex<Option<Connection>>,
    profile: PathBuf,
    limits: Limits,
    membership: Arc<dyn LibraryMembership>,
    /// The listener can raise or lower the payload budget while work runs.
    storage_bytes: AtomicU64,
    disk: storage::Volume,
    /// Catalog snapshot sizes reported by scope resolvers, keyed by the
    /// workload's first request and fenced by its resolution generation.
    discovered: Mutex<std::collections::HashMap<i64, (i64, u64)>>,
    _profile_lock: File,
    stop: AtomicBool,
    pressure: AtomicBool,
    paused: AtomicU8,
    resources: resources::Resources,
    priority_turns: AtomicU64,
    generation: AtomicU64,
    event: Mutex<u64>,
    changed: Condvar,
    fatal: Mutex<Option<String>>,
}
impl Inner {
    fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap()
    }
    fn notify(&self) {
        let mut event = self.event.lock().unwrap();
        *event = event.wrapping_add(1);
        self.changed.notify_all();
    }
    fn sequence(&self) -> u64 {
        *self.event.lock().unwrap()
    }
    fn wait(&self, sequence: u64, time: Duration) {
        drop(
            self.changed
                .wait_timeout_while(self.event.lock().unwrap(), time, |n| *n == sequence)
                .unwrap(),
        );
    }
    fn healthy(&self) -> Result<()> {
        if let Some(message) = &*self.fatal.lock().unwrap() {
            anyhow::bail!("Analysis worker stopped: {message}");
        }
        Ok(())
    }
    fn update_interest(&self, _db: &Connection) -> Result<()> {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.notify();
        Ok(())
    }
}
struct Owner {
    inner: Arc<Inner>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}
impl Owner {
    fn shutdown(&self) {
        self.inner.stop.store(true, Ordering::Release);
        self.inner.notify();
        for worker in self.workers.lock().unwrap().drain(..) {
            let _ = worker.join();
        }
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Clone)]
pub struct Coordinator(Arc<Owner>);
impl Coordinator {
    /// Stop this executor and join its workers off the UI thread. The durable
    /// request and execution policy remain available to the next session.
    pub fn shutdown(&self) {
        self.0.shutdown();
    }
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn open(profile: &Path, limits: Limits) -> Result<Self> {
        Self::open_with_pressure(profile, limits, false)
    }

    /// Install foreground admission pressure before a recovered job can start.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn open_with_pressure(profile: &Path, limits: Limits, busy: bool) -> Result<Self> {
        Self::open_with_membership(
            profile,
            || Ok(limits),
            busy,
            Arc::new(admission::FixtureCatalog),
        )
    }

    pub fn open_with_membership(
        profile: &Path,
        load_limits: impl FnOnce() -> Result<Limits>,
        busy: bool,
        membership: Arc<dyn LibraryMembership>,
    ) -> Result<Self> {
        fs::create_dir_all(profile)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(profile.join("analysis.lock"))?;
        lock.try_lock()
            .context("Another executor owns this analysis profile")?;
        let limits = load_limits()?;
        ensure!(
            limits.max_leases > 0
                && (1..=16).contains(&limits.chapter_window)
                && limits.cpu_lanes > 0
                && limits.io_lanes > 0
                && limits.cache_bytes <= limits.storage_bytes
                && limits.storage_bytes <= i64::MAX as u64,
            "Invalid analysis limits"
        );
        let mut db = store::open(profile)?;
        admission::install(&mut db, membership.clone())?;
        store::trim_cache(&mut db, limits.cache_bytes)?;
        let (paused, parallel): (u8, u8) =
            db.query_row("SELECT paused,parallel FROM execution_policy", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let inner = Arc::new(Inner {
            db: Mutex::new(db),
            previews: Mutex::default(),
            music_summaries: Mutex::default(),
            recordings: Mutex::default(),
            #[cfg(feature = "qualification")]
            music_passes: 0.into(),
            observation_db: Mutex::new(None),
            profile: profile.to_owned(),
            limits,
            membership,
            storage_bytes: limits.storage_bytes.into(),
            disk: storage::Volume::default(),
            discovered: Mutex::default(),
            _profile_lock: lock,
            stop: false.into(),
            pressure: busy.into(),
            paused: paused.into(),
            resources: resources::Resources::new(limits, Performance::read(parallel)?),
            priority_turns: 0.into(),
            generation: 0.into(),
            event: Mutex::new(0),
            changed: Condvar::new(),
            fatal: Mutex::new(None),
        });
        let mut owner = Owner {
            inner: inner.clone(),
            workers: Mutex::default(),
        };
        for lane in 0..inner.resources.workers {
            let worker = std::thread::Builder::new()
                .name(format!("musical-analysis-{lane}"))
                .spawn({
                    let inner = inner.clone();
                    move || {
                        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            worker::run(&inner, lane)
                        }));
                        let reason = match ended {
                            Ok(Ok(())) => return,
                            Ok(Err(e)) => format!("{e:#}"),
                            Err(_) => "Worker panicked".into(),
                        };
                        *inner.fatal.lock().unwrap() = Some(reason);
                        inner.notify();
                    }
                })?;
            owner.workers.get_mut().unwrap().push(worker);
        }
        Ok(Self(Arc::new(owner)))
    }
    fn inner(&self) -> &Inner {
        &self.0.inner
    }

    /// Capture before querying a snapshot, then wait for a newer sequence on a
    /// worker. Slow subscribers can always recover using paged status queries.
    pub fn sequence(&self) -> u64 {
        self.inner().sequence()
    }
    pub fn wait_for_change(&self, after: u64, timeout: Duration) -> Result<u64> {
        self.inner().healthy()?;
        self.inner().wait(after, timeout);
        self.inner().healthy()?;
        Ok(self.sequence())
    }

    /// Supply catalog members from one snapshot. Publication is atomic and duplicate
    /// logical IDs collapse. Relisting or deleting a playlist never changes a sealed request.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn submit(
        &self,
        token: &str,
        catalog: [u8; 16],
        members: impl IntoIterator<Item = Member>,
        output: Output,
    ) -> Result<RequestId> {
        let id = store::submit(
            &mut self.inner().db(),
            token,
            catalog,
            members,
            output,
            self.inner().membership.as_ref(),
        )?;
        self.inner().notify();
        Ok(id)
    }
    /// Look up the exact engine and output without loading a payload or reopening media.
    pub fn availability(&self, target: &Target, output: Output) -> Result<Availability> {
        reader::availability(&self.inner().db(), target, output)
    }
    pub fn status(&self, id: RequestId) -> Result<Status> {
        self.inner().healthy()?;
        store::status(&self.inner().db(), id)
    }
    pub fn activity(
        &self,
        id: RequestId,
        after_track: Option<i64>,
        limit: usize,
    ) -> Result<Vec<Activity>> {
        reader::activity(&self.inner().db(), id, after_track, limit)
    }
    pub fn control(&self, id: RequestId, control: Control) -> Result<()> {
        self.change_control(id, control, None)
    }

    /// Record the retry intent before returning the control surface to the listener.
    pub fn queue_retry(&self, id: RequestId) -> Result<()> {
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        for request in requests::group(&tx, id)? {
            tx.execute(
                "INSERT OR IGNORE INTO request_retries SELECT id FROM requests WHERE id=? AND sealed",
                [request.0],
            )?;
            let changed = tx.execute(
                "UPDATE requests SET control='active',generation=generation+1,resolution_error=NULL WHERE id=?",
                [request.0],
            )?;
            ensure!(changed == 1, "Unknown request");
        }
        tx.commit()?;
        self.inner().notify();
        Ok(())
    }

    /// Finish source reconciliation only while the initiating control is current.
    pub fn finish_retry(&self, id: RequestId, generation: i64) -> Result<()> {
        self.change_control(id, Control::Retry, Some(generation))
    }

    fn change_control(
        &self,
        id: RequestId,
        control: Control,
        generation: Option<i64>,
    ) -> Result<()> {
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let state = match control {
            Control::Pause => "paused",
            Control::Cancel => "canceled",
            Control::Resume | Control::Retry => "active",
        };
        for id in requests::group(&tx, id)? {
            if matches!(control, Control::Cancel | Control::Retry) {
                tx.execute("DELETE FROM request_retries WHERE request=?", [id.0])?;
            }
            let changed = tx.execute(
                "UPDATE requests SET control=?1,generation=generation+1 WHERE id=?2 AND (?3 IS NULL OR generation=?3)",
                params![state, id.0, generation],
            )?;
            ensure!(changed == 1, "Request was released or superseded");
            match control {
                Control::Cancel => {
                    tx.execute("UPDATE members SET canceled=1 WHERE request=? AND NOT EXISTS (
                    SELECT 1 FROM artifacts a JOIN requests r ON r.id=members.request AND r.product=a.product WHERE a.job=members.job
                )", [id.0])?;
                }
                Control::Retry | Control::Resume => {
                    tx.execute("UPDATE members SET canceled=0 WHERE request=?", [id.0])?;
                }
                Control::Pause => {}
            }
            if matches!(control, Control::Retry) {
                ensure!(
                    !tx.prepare(
                        "SELECT 1 FROM members m JOIN jobs j ON m.job=j.id
                WHERE m.request=? AND j.obsolete=1"
                    )?
                    .exists([id.0])?,
                    "Reconcile obsolete members with current verified targets before retry"
                );
                tx.execute(
                    "WITH RECURSIVE targets(id) AS (
                SELECT job FROM members WHERE request=?1
                UNION SELECT d.prerequisite FROM job_dependencies d JOIN targets t ON t.id=d.job
            ) UPDATE jobs SET state='queued',detail=NULL WHERE id IN targets AND obsolete=0
            AND state IN ('failed','unavailable','outdated')",
                    [id.0],
                )?;
            }
        }
        if matches!(control, Control::Cancel) {
            self.inner()
                .discovered
                .lock()
                .unwrap()
                .remove(&requests::group(&tx, id)?[0].0);
            store::reclaim(&tx, self.inner().limits.cache_bytes)?;
        }
        requests::retire_priority(&tx)?;
        tx.commit()?;
        self.inner().update_interest(&db)
    }
    /// Release the request's durable pins. Other owners continue to retain their outputs.
    pub fn release(&self, id: RequestId) -> Result<()> {
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let group = requests::group(&tx, id)?;
        self.inner().discovered.lock().unwrap().remove(&group[0].0);
        for id in group {
            ensure!(
                tx.execute("DELETE FROM requests WHERE id=?", [id.0])? == 1,
                "Unknown request"
            );
        }
        store::reclaim(&tx, self.inner().limits.cache_bytes)?;
        tx.commit()?;
        self.inner().update_interest(&db)
    }
    /// Call from a control thread when foreground preparation or rendering needs headroom.
    pub fn set_pressure(&self, busy: bool) {
        self.inner().pressure.store(busy, Ordering::Release);
        self.inner().notify();
    }
    pub fn foreground_busy(&self) -> bool {
        self.inner().pressure.load(Ordering::Acquire)
    }

    pub fn paused(&self) -> bool {
        self.inner().paused.load(Ordering::Acquire) != 0
    }

    pub fn all_paused(&self) -> bool {
        self.inner().paused.load(Ordering::Acquire) == 1
    }

    /// Keep the original stored 1 as a complete stop. Mode 2 is an
    /// explicit background hold, including after a restart.
    pub fn set_paused(&self, paused: bool) -> Result<()> {
        self.set_pause_mode(u8::from(paused))
    }

    pub fn pause_background(&self) -> Result<()> {
        self.set_pause_mode(2)
    }

    fn set_pause_mode(&self, mode: u8) -> Result<()> {
        let inner = self.inner();
        let db = inner.db();
        db.execute("UPDATE execution_policy SET paused=?", [mode])?;
        inner.paused.store(mode, Ordering::Release);
        if mode == 1 {
            inner.recordings.lock().unwrap().clear();
        }
        inner.update_interest(&db)
    }

    /// Current logical payload budget. Retained output beyond a lowered budget
    /// stays until eviction can reclaim it; new work then fails to reserve.
    pub fn storage_budget(&self) -> u64 {
        self.inner().storage_bytes.load(Ordering::Acquire)
    }

    /// Apply a new payload budget to subsequent reservations. The caller
    /// persists the profile setting; the cache allowance must still fit.
    pub fn set_storage_budget(&self, bytes: u64) -> Result<()> {
        self.set_storage_budget_with(bytes, || Ok(()))
    }

    pub fn set_storage_budget_with(
        &self,
        bytes: u64,
        persist: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.change_storage_budget(None, bytes, |_| persist())
            .map(|_| ())
    }

    /// Compare and publish one storage preference under the coordinator writer lock.
    pub fn change_storage_budget(
        &self,
        expected: Option<u64>,
        bytes: u64,
        persist: impl FnOnce(u64) -> Result<()>,
    ) -> Result<u64> {
        let inner = self.inner();
        ensure!(
            bytes >= inner.limits.cache_bytes && bytes <= i64::MAX as u64,
            "Invalid analysis storage budget"
        );
        // The store lock orders concurrent compare-and-set changes.
        let _serialized = inner.db();
        let before = self.storage_budget();
        ensure!(
            expected.is_none_or(|value| before == value),
            "The analysis storage limit changed."
        );
        persist(before)?;
        inner.storage_bytes.store(bytes, Ordering::Release);
        inner.notify();
        Ok(before)
    }

    pub fn set_parallel(&self, parallel: bool) -> Result<()> {
        self.change_parallel(None, parallel).map(|_| ())
    }

    pub fn change_parallel(&self, expected: Option<bool>, parallel: bool) -> Result<bool> {
        self.update_performance(
            |p| expected.is_none_or(|v| v == (p != Performance::Quiet)),
            if parallel {
                Performance::Balanced
            } else {
                Performance::Quiet
            },
        )
        .map(|p| p != Performance::Quiet)
    }
    pub fn change_performance(
        &self,
        expected: Option<Performance>,
        profile: Performance,
    ) -> Result<Performance> {
        self.update_performance(|p| expected.is_none_or(|v| v == p), profile)
    }
    #[cfg(feature = "qualification")]
    pub fn music_passes(&self) -> u64 {
        self.inner().music_passes.load(Ordering::Acquire)
    }
    pub fn worker_budget(&self) -> usize {
        self.inner().resources.lanes.load(Ordering::Acquire)
    }
    fn update_performance(
        &self,
        accept: impl FnOnce(Performance) -> bool,
        profile: Performance,
    ) -> Result<Performance> {
        let inner = self.inner();
        let mut db = inner.db();
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let before = Performance::read(tx.query_row(
            "SELECT parallel FROM execution_policy WHERE singleton=1",
            [],
            |r| r.get(0),
        )?)?;
        ensure!(accept(before), "The analysis execution mode changed.");
        tx.execute(
            "UPDATE execution_policy SET parallel=? WHERE singleton=1",
            [profile as u8],
        )?;
        tx.commit()?;
        inner.refresh_budget(Some(profile));
        inner.notify();
        Ok(before)
    }

    pub fn prioritize(&self, id: RequestId) -> Result<()> {
        let inner = self.inner();
        let db = inner.db();
        ensure!(db.execute("UPDATE execution_policy SET next_request=coalesce((SELECT batch FROM request_batches WHERE request=?1),?1) WHERE EXISTS(SELECT 1 FROM requests WHERE id=?1 AND control='active')", [id.0])? == 1, "Only active requests can be prioritized");
        requests::retire_priority(&db)?;
        inner.priority_turns.store(0, Ordering::Release);
        inner.notify();
        Ok(())
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn lease(&self, target: &Target, output: Output) -> Result<Lease> {
        self.lease_group(std::slice::from_ref(target), output)?
            .pop()
            .context("Empty presentation lease")
    }

    /// Demand for the waveform a listener opened on the playing timeline.
    pub fn playback_overview(&self, track: TrackKey, target: &Target) -> Result<Lease> {
        self.acquire(
            std::slice::from_ref(target),
            Output::WaveformOverview,
            true,
            track,
        )?
        .pop()
        .context("Empty overview demand")
    }

    /// One revocable claim on the current verified interval. The job
    /// and retained product are shared with other views and requests.
    pub fn playback_music(&self, track: TrackKey, target: &Target) -> Result<Lease> {
        self.acquire(std::slice::from_ref(target), Output::Music, true, track)?
            .pop()
            .context("Empty music demand")
    }

    pub fn chapter_window(&self) -> usize {
        self.inner().limits.chapter_window
    }

    /// Admit a prefix atomically so a physical decoder can see neighboring
    /// chapter demands before choosing its pass. Each lease withdraws independently.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn lease_group(&self, targets: &[Target], output: Output) -> Result<Vec<Lease>> {
        self.acquire(
            targets,
            output,
            false,
            TrackKey {
                catalog: [0; 16],
                track: 0,
            },
        )
    }

    fn acquire(
        &self,
        targets: &[Target],
        output: Output,
        interactive: bool,
        track: TrackKey,
    ) -> Result<Vec<Lease>> {
        ensure!(!targets.is_empty(), "Empty presentation demand");
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let count: i64 = tx.query_row("SELECT count(*) FROM leases", [], |r| r.get(0))?;
        let free = self
            .inner()
            .limits
            .max_leases
            .saturating_sub(usize::try_from(count)?);
        ensure!(free != 0, "Presentation demand limit reached");
        let mut inserted = Vec::new();
        for target in targets.iter().take(free.min(self.chapter_window())) {
            ensure!(
                self.inner().membership.admits(track, target, None)?,
                "The track is outside the registered Library"
            );
            let job = store::job(&tx, target, output)?;
            tx.execute(
                "INSERT INTO leases(job,product,interactive,catalog,track) VALUES(?,?,?,?,?)",
                params![job, output as i64, interactive, track.catalog, track.track],
            )?;
            inserted.push((job, tx.last_insert_rowid(), target.clone()));
        }
        tx.commit()?;
        self.inner().notify();
        Ok(inserted
            .into_iter()
            .map(|(job, id, target)| Lease {
                owner: self.clone(),
                target,
                job,
                id,
                output,
            })
            .collect())
    }
    fn read<T>(
        &self,
        target: &Target,
        output: Output,
        decode: impl FnOnce(&[u8]) -> Result<T>,
    ) -> Result<Option<T>> {
        let key = store::recipe_key(&target.spec, output)?;
        let db = self.inner().db();
        let id = db
            .query_row("SELECT id FROM jobs WHERE key=?", [key], |r| r.get(0))
            .optional()?;
        let Some(id) = id else { return Ok(None) };
        let bytes = store::payload(&db, id, output);
        if bytes.is_err() {
            self.inner().notify();
        }
        bytes?.map(|data| decode(&data)).transpose()
    }
    pub fn preview(&self, target: &Target) -> Result<Option<Thumbnail>> {
        self.read(target, Output::SpectralPreview, |data| {
            spectral::preview(&target.spec, data)
        })
    }
    pub fn preview_powers(&self, target: &Target) -> Result<Option<PreviewPowers>> {
        self.read(target, Output::SpectralPreview, |data| {
            spectral::powers(&target.spec, data)
        })
    }
    /// Duration-weighted mean powers derived from this Track interval's compact preview.
    pub fn spectral_summary(&self, target: &Target) -> Result<Option<SpectralSummary>> {
        self.read(target, Output::SpectralSummary, spectral_summary::decode)
    }
    /// Reads only the exact, already verified interval and current producer.
    pub fn music(&self, target: &Target) -> Result<Option<musical::Analysis>> {
        self.read(target, Output::Music, |bytes| {
            music::decode(&target.spec, bytes)
        })
    }
    /// A cheap location hint. Read the product with a verified target before presentation.
    pub fn has_candidate(&self, path: &Path, product: Output) -> Result<bool> {
        Ok(self.inner().db().query_row(
            "SELECT EXISTS(SELECT 1 FROM locations l
            JOIN jobs j ON j.source=l.source JOIN artifacts a ON a.job=j.id
            WHERE l.path=? AND a.product=? AND j.producer=? AND j.obsolete=0)",
            params![
                target::path_bytes(path),
                product as i64,
                product.engine().producer()
            ],
            |r| r.get(0),
        )?)
    }
    pub fn overview(&self, target: &Target) -> Result<Option<EvidencePage>> {
        self.read(target, Output::WaveformOverview, |data| {
            Ok(evidence_codec::decode(
                data,
                &target.spec.thumbnail_key()?.measurement(),
            )?)
        })
    }
    /// This source-rate adapter publishes a contiguous prefix of the requested region.
    pub fn center_residual_coverage(&self, target: &Target) -> Result<Option<Range<u64>>> {
        let key = store::recipe_key(&target.spec, Output::CenterResidual)?;
        let job: Option<i64> = self
            .inner()
            .db()
            .query_row("SELECT id FROM jobs WHERE key=?", [key], |r| r.get(0))
            .optional()?;
        let Some(job) = job else { return Ok(None) };
        let end = center_residual::prefix(self.inner(), job, &target.spec)?;
        Ok((end > target.spec.first).then_some(target.spec.first..end))
    }
    pub fn center_residual_chunk(
        &self,
        target: &Target,
        at: u64,
    ) -> Result<Option<CenterResidualChunk>> {
        center_residual::center_residual_chunk(self.inner(), target, at)
    }
}

pub struct Lease {
    owner: Coordinator,
    target: Target,
    job: i64,
    id: i64,
    output: Output,
}
impl Lease {
    pub fn withdrawn(&self) -> Result<bool> {
        Ok(!self
            .owner
            .inner()
            .db()
            .prepare_cached("SELECT 1 FROM leases WHERE id=?")?
            .exists([self.id])?)
    }
    pub fn poll_overview(&self) -> Result<Option<EvidencePage>> {
        ensure!(
            self.output == Output::WaveformOverview,
            "Lease is for a different product"
        );
        ensure!(!self.withdrawn()?, "Playback waveform demand withdrawn");
        self.check()?;
        self.owner.overview(&self.target)
    }

    fn check(&self) -> Result<()> {
        self.owner.inner().healthy()?;
        let reason: Option<String> = self.owner.inner().db().query_row(
            "SELECT coalesce(j.detail,'Prerequisite ' || c.engine || ': ' || coalesce(c.detail,c.state))
            FROM jobs j LEFT JOIN dependency_blocks b ON b.job=j.id LEFT JOIN jobs c ON c.id=b.cause
            WHERE j.id=? AND (j.state IN ('failed','unavailable','outdated') OR c.id IS NOT NULL)",
            [self.job], |r|r.get(0)
        ).optional()?.flatten();
        if let Some(reason) = reason {
            anyhow::bail!("{reason}");
        }
        Ok(())
    }
    /// Wait on a background consumer. A superseded viewport can cancel its wait.
    pub fn wait_preview(&self, current: &dyn Fn() -> bool) -> Result<Thumbnail> {
        ensure!(
            self.output == Output::SpectralPreview,
            "Lease is for a different product"
        );
        let inner = self.owner.inner();
        loop {
            let seq = inner.sequence();
            ensure!(current(), "Presentation demand withdrawn");
            inner.healthy()?;
            if let Some(result) = self.owner.preview(&self.target)? {
                return Ok(result);
            }
            self.check()?;
            inner.wait(seq, Duration::from_millis(100));
        }
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let inner = self.owner.inner();
        let mut db = inner.db();
        let _ = db.execute("DELETE FROM leases WHERE id=?", [self.id]);
        let _ = store::trim_cache(&mut db, inner.limits.cache_bytes);
        let _ = inner.update_interest(&db);
        if self.output == Output::Music
            && let Ok(key) = self.target.spec.source_key()
        {
            inner.retire_music(&db, key).ok();
        }
    }
}
