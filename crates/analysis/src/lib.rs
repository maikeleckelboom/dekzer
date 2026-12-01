//! Durable, profile-scoped musical analysis. Catalog IDs belong to request members;
//! computations and artifacts are shared by verified stream interpretation and interval.
mod pcm;
mod requests;
pub use requests::{MEMBER_PAGE, RequestInfo, ResolvedMember, Scope, Submission};
mod spectral;
mod stems;
mod store;
mod target;
mod worker;

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
pub use spectral::PreviewPowers;
use std::{
    fs::{self, File},
    ops::Range,
    path::Path,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};
pub use stems::{MAX_REGIONAL_FRAMES, StemChunk};
pub use target::{BoundSource, CueSpan, Target};
use waveform_core::{EvidencePage, evidence_codec, thumbnail::Thumbnail};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(i64)]
pub enum Output {
    SpectralPreview = 1,
    WaveformOverview = 2,
    RegionalStems = 3,
}

#[derive(Clone, Copy)]
pub struct Engine {
    pub name: &'static str,
    pub outputs: &'static [Output],
    pub progress_unit: &'static str,
    pub interruption: &'static str,
    pub checkpointed: bool,
    pub inputs: &'static str,
    pub dependencies: &'static [Output],
    pub cpu_lanes: usize,
    pub model_bytes: usize,
    pub gpu_bytes: usize,
}
impl Engine {
    pub fn producer(&self) -> String {
        match self.name {
            "spectral" => format!(
                "wf-native-{}-{}-{}-compact1-mix1-timeline2",
                waveform_core::ANALYSIS_REVISION,
                waveform_core::thumbnail::THUMBNAIL_REVISION,
                evidence_codec::FORMAT_VERSION
            ),
            _ => "mid-residual-overlap1-mix1-timeline2".into(),
        }
    }
}
/// Both built-ins consume source-rate stereo PCM, use a single CPU lane and need
/// no model, GPU or artifact dependency. Detail and playback have separate capacity.
pub const ENGINES: &[Engine] = &[
    Engine {
        name: "spectral",
        outputs: &[Output::SpectralPreview, Output::WaveformOverview],
        progress_unit: "source frames",
        interruption: "decoder block",
        checkpointed: false,
        inputs: "selected source-rate stereo stream interval",
        dependencies: &[],
        cpu_lanes: 1,
        model_bytes: 0,
        gpu_bytes: 0,
    },
    Engine {
        name: "regional-stems",
        outputs: &[Output::RegionalStems],
        progress_unit: "model windows",
        interruption: "window or decoder block",
        checkpointed: true,
        inputs: "source-rate stereo windows on the global overlap grid",
        dependencies: &[],
        cpu_lanes: 1,
        model_bytes: 0,
        gpu_bytes: 0,
    },
];
impl Output {
    pub fn engine(self) -> &'static Engine {
        match self {
            Self::RegionalStems => &ENGINES[1],
            _ => &ENGINES[0],
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Logical payload budget. Also enforced for partial role audio.
    pub storage_bytes: u64,
    pub cache_bytes: u64,
    pub max_leases: usize,
    /// Independently measured CUE intervals sharing one physical pass.
    pub chapter_window: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            storage_bytes: 2 * 1024 * 1024 * 1024,
            cache_bytes: 32 * 1024 * 1024,
            max_leases: 512,
            chapter_window: 4,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub struct RequestId(pub i64);
pub struct Member {
    pub recording: i64,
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
#[derive(Debug, serde::Serialize)]
pub struct Activity {
    pub bound: bool,
    pub work_state: Option<String>,
    pub recording: i64,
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
    limits: Limits,
    _profile_lock: File,
    stop: AtomicBool,
    pressure: AtomicBool,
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
    worker: Option<JoinHandle<()>>,
}
impl Drop for Owner {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::Release);
        self.inner.notify();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Clone)]
pub struct Coordinator(Arc<Owner>);
impl Coordinator {
    pub fn open(profile: &Path, limits: Limits) -> Result<Self> {
        ensure!(
            limits.max_leases > 0
                && (1..=16).contains(&limits.chapter_window)
                && limits.cache_bytes <= limits.storage_bytes
                && limits.storage_bytes <= i64::MAX as u64,
            "Invalid analysis limits"
        );
        fs::create_dir_all(profile)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(profile.join("analysis.lock"))?;
        lock.try_lock()
            .context("Another executor owns this analysis profile")?;
        let db = store::open(profile)?;
        store::reclaim(&db, limits.cache_bytes)?;
        let inner = Arc::new(Inner {
            db: Mutex::new(db),
            limits,
            _profile_lock: lock,
            stop: false.into(),
            pressure: false.into(),
            generation: 0.into(),
            event: Mutex::new(0),
            changed: Condvar::new(),
            fatal: Mutex::new(None),
        });
        let worker = std::thread::Builder::new()
            .name("musical-analysis".into())
            .spawn({
                let inner = inner.clone();
                move || {
                    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        worker::run(&inner)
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
        Ok(Self(Arc::new(Owner {
            inner,
            worker: Some(worker),
        })))
    }
    fn inner(&self) -> &Inner {
        &self.0.inner
    }

    /// Supply catalog members from one snapshot. Publication is atomic and duplicate
    /// logical IDs collapse. Relisting or deleting a playlist never changes a sealed request.
    pub fn submit(
        &self,
        token: &str,
        catalog: [u8; 16],
        members: impl IntoIterator<Item = Member>,
        output: Output,
    ) -> Result<RequestId> {
        let id = store::submit(&mut self.inner().db(), token, catalog, members, output)?;
        self.inner().notify();
        Ok(id)
    }
    pub fn status(&self, id: RequestId) -> Result<Status> {
        self.inner().healthy()?;
        store::status(&self.inner().db(), id)
    }
    pub fn activity(
        &self,
        id: RequestId,
        after_recording: Option<i64>,
        limit: usize,
    ) -> Result<Vec<Activity>> {
        ensure!((1..=1024).contains(&limit), "Invalid activity page size");
        let db = self.inner().db();
        let mut stmt = db.prepare("SELECT recording,state,attempt,completed,total,available,detail,bound,work_state
            FROM member_status WHERE request=?1 AND (?2 IS NULL OR recording>?2) ORDER BY recording LIMIT ?3")?;
        Ok(stmt
            .query_map(params![id.0, after_recording, limit as i64], |r| {
                Ok(Activity {
                    bound: r.get(7)?,
                    work_state: r.get(8)?,
                    recording: r.get(0)?,
                    state: r.get(1)?,
                    attempt: r.get::<_, i64>(2)? as u64,
                    completed: r.get::<_, i64>(3)? as u64,
                    total: r.get::<_, Option<i64>>(4)?.map(|v| v as u64),
                    available: r.get(5)?,
                    detail: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn control(&self, id: RequestId, control: Control) -> Result<()> {
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let state = match control {
            Control::Pause => "paused",
            Control::Cancel => "canceled",
            Control::Resume | Control::Retry => "active",
        };
        ensure!(
            tx.execute(
                "UPDATE requests SET control=? WHERE id=?",
                params![state, id.0]
            )? == 1,
            "Unknown request"
        );
        match control {
            Control::Cancel => {
                tx.execute("UPDATE members SET canceled=1 WHERE request=? AND NOT EXISTS (
                    SELECT 1 FROM artifacts a JOIN requests r ON r.id=members.request AND r.product=a.product WHERE a.job=members.job
                )", [id.0])?;
            }
            Control::Retry | Control::Resume => {
                tx.execute("UPDATE members SET canceled=0 WHERE request=?", [id.0])?;
                tx.execute("UPDATE jobs SET state='queued' WHERE state='ready' AND id IN (
                    SELECT m.job FROM members m JOIN requests r ON m.request=r.id LEFT JOIN artifacts a ON a.job=m.job AND a.product=r.product WHERE r.id=? AND a.id IS NULL
                )", [id.0])?;
            }
            Control::Pause => {}
        }
        if matches!(control, Control::Retry) {
            tx.execute("UPDATE jobs SET state='queued',detail=NULL WHERE id IN (SELECT job FROM members WHERE request=?) AND state IN ('failed','unavailable','outdated') AND producer IN (?2,?3)",params![id.0,ENGINES[0].producer(),ENGINES[1].producer()])?;
        }
        tx.commit()?;
        self.inner().update_interest(&db)
    }
    /// Release the request's durable pins. Other owners continue to retain their outputs.
    pub fn release(&self, id: RequestId) -> Result<()> {
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        ensure!(
            tx.execute("DELETE FROM requests WHERE id=?", [id.0])? == 1,
            "Unknown request"
        );
        store::reclaim(&tx, self.inner().limits.cache_bytes)?;
        tx.commit()?;
        self.inner().update_interest(&db)
    }
    /// Call from a control thread when foreground preparation or rendering needs headroom.
    pub fn set_pressure(&self, busy: bool) {
        self.inner().pressure.store(busy, Ordering::Release);
        self.inner().notify();
    }
    pub fn lease(&self, target: &Target, output: Output) -> Result<Lease> {
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let count: i64 = tx.query_row("SELECT count(*) FROM leases", [], |r| r.get(0))?;
        ensure!(
            usize::try_from(count)? < self.inner().limits.max_leases,
            "Presentation demand limit reached"
        );
        let job = store::job(&tx, target, output)?;
        tx.execute(
            "INSERT INTO leases(job,product) VALUES(?,?)",
            params![job, output as i64],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        self.inner().notify();
        Ok(Lease {
            owner: self.clone(),
            target: target.clone(),
            job,
            id,
            output,
        })
    }
    fn read<T>(
        &self,
        target: &Target,
        output: Output,
        decode: impl FnOnce(&[u8]) -> Result<T>,
    ) -> Result<Option<T>> {
        let key = target.spec.job_key(&output.engine().producer())?;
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
    /// A cheap locator hint for choosing the player's warm route. Call overview
    /// with a verified target before presenting any evidence.
    pub fn has_overview_candidate(&self, path: &Path) -> Result<bool> {
        Ok(self.inner().db().query_row(
            "SELECT EXISTS(SELECT 1 FROM locations l
            JOIN jobs j ON j.source=l.source JOIN artifacts a ON a.job=j.id
            WHERE l.path=? AND a.product=? AND j.producer=?)",
            params![
                target::path_bytes(path),
                Output::WaveformOverview as i64,
                Output::WaveformOverview.engine().producer()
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
    pub fn stem_coverage(&self, target: &Target) -> Result<Option<Range<u64>>> {
        let key = target
            .spec
            .job_key(&Output::RegionalStems.engine().producer())?;
        let job: Option<i64> = self
            .inner()
            .db()
            .query_row("SELECT id FROM jobs WHERE key=?", [key], |r| r.get(0))
            .optional()?;
        let Some(job) = job else { return Ok(None) };
        let end = worker::prefix(self.inner(), job, &target.spec)?;
        Ok((end > target.spec.first).then_some(target.spec.first..end))
    }
    pub fn stem_chunk(&self, target: &Target, at: u64) -> Result<Option<StemChunk>> {
        worker::stem_chunk(self.inner(), target, at)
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
    pub fn poll_overview(&self) -> Result<Option<EvidencePage>> {
        ensure!(
            self.output == Output::WaveformOverview,
            "Lease is for a different product"
        );
        self.check()?;
        self.owner.overview(&self.target)
    }

    fn check(&self) -> Result<()> {
        self.owner.inner().healthy()?;
        let reason: Option<String> = self.owner.inner().db().query_row(
            "SELECT detail FROM jobs WHERE id=? AND state IN ('failed','unavailable','outdated')",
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
        let db = inner.db();
        let _ = db.execute("DELETE FROM leases WHERE id=?", [self.id]);
        let _ = store::reclaim(&db, inner.limits.cache_bytes);
        let _ = inner.update_interest(&db);
    }
}
