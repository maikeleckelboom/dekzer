//! WorkspaceSnapshot service shared by durable requests, visible track rows and the player.
pub(crate) mod observation;
pub(crate) mod presentation;
pub(crate) mod previews;

use analysis_core::{BoundSource, Coordinator, Limits, Target};
use anyhow::{Context, Result, ensure};
use gpui::{App, Global};
use media_core::VerifiedSource;
use std::{
    fs::File,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    limits: Limits,
}
impl Settings {
    fn read(profile: &Path) -> Result<Self> {
        let path = profile.join("analysis-settings.json");
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error).with_context(|| path.display().to_string()),
        };
        let mut bytes = Vec::new();
        file.take(65537).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 65536, "Analysis settings exceed 64 KiB");
        serde_json::from_slice(&bytes).with_context(|| path.display().to_string())
    }
}

/// Record a new limit in the profile's settings, keeping every other
/// setting as written. The file is replaced atomically.
fn persist_storage_limit(profile: &Path, bytes: u64) -> Result<()> {
    persist_limit(
        profile,
        "storage_bytes",
        (bytes != analysis_core::UNLIMITED_STORAGE).then_some(bytes),
    )
}
fn persist_limit(profile: &Path, name: &str, value_to_save: Option<u64>) -> Result<()> {
    let path = profile.join("analysis-settings.json");
    Settings::read(profile)?;
    let mut value = match std::fs::read(&path) {
        Ok(text) => serde_json::from_slice(&text)?,
        Err(error) if error.kind() == ErrorKind::NotFound => serde_json::json!({}),
        Err(error) => return Err(error).with_context(|| path.display().to_string()),
    };
    let settings = value
        .as_object_mut()
        .context("Analysis settings must be an object")?;
    let limits = settings
        .entry("limits")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .context("Analysis limits must be an object")?;
    if let Some(value) = value_to_save {
        limits.insert(name.into(), value.into());
    } else {
        limits.remove(name);
    }
    let mut staged = tempfile::NamedTempFile::new_in(profile)?;
    serde_json::to_writer_pretty(staged.as_file_mut(), &value)?;
    staged.persist(path)?;
    Ok(())
}

pub(crate) fn limits(profile: &Path) -> Result<Limits> {
    Ok(Settings::read(profile)?.limits)
}

struct State {
    profile: PathBuf,
    runtime: OnceLock<Coordinator>,
    startup_error: OnceLock<String>,
    opening: Mutex<()>,
    pressure: analysis_core::Pressure,
    active: AtomicBool,
    music_generation: std::sync::atomic::AtomicU64,
    observers: Mutex<Vec<async_channel::WeakSender<()>>>,
    resolvers: [(async_channel::Sender<()>, async_channel::Receiver<()>); 2],
    resolver_tasks: Mutex<Vec<gpui::Task<()>>>,
    resolving: Mutex<[Option<analysis_core::RequestId>; 2]>,
    preview_binding: async_lock::Semaphore,
}

#[derive(Clone)]
pub(crate) struct AnalysisHost(Arc<State>);
impl Global for AnalysisHost {}

impl AnalysisHost {
    pub(crate) fn new(profile: PathBuf) -> Self {
        Self(Arc::new(State {
            profile,
            runtime: OnceLock::new(),
            startup_error: OnceLock::new(),
            opening: Mutex::new(()),
            pressure: Default::default(),
            active: AtomicBool::new(true),
            music_generation: Default::default(),
            observers: Mutex::default(),
            resolvers: std::array::from_fn(|_| async_channel::bounded(1)),
            resolver_tasks: Mutex::default(),
            resolving: Mutex::default(),
            preview_binding: async_lock::Semaphore::new(2),
        }))
    }

    pub fn install(cx: &mut App) {
        let Some(profile) = crate::platform::profile::directory() else {
            return;
        };
        let host = Self::new(profile);
        cx.set_global(host.clone());
        let quitting = host.clone();
        cx.on_app_quit(move |_| {
            quitting.stop_resolvers();
            async {}
        })
        .detach();
        // Recover explicit work even when no waveform column or player is open.
        for lane in 0..2 {
            let resolver = host.clone();
            let (wake, pending) = host.0.resolvers[lane].clone();
            let task = cx.background_executor().spawn(async move {
                if let Err(error) = resolver.coordinator() {
                    let _ = resolver.0.startup_error.set(format!("{error:#}"));
                    return;
                }
                let _ = wake.try_send(());
                while pending.recv().await.is_ok() && resolver.0.active.load(Ordering::Acquire) {
                    if let Err(error) = resolver.resolve_pending(lane) {
                        eprintln!("Resolve musical analysis: {error:#}");
                    }
                }
            });
            host.0.resolver_tasks.lock().unwrap().push(task);
        }
    }

    fn stop_resolvers(&self) {
        self.0.active.store(false, Ordering::Release);
        for (sender, _) in &self.0.resolvers {
            sender.close();
        }
    }

    pub(crate) fn shutdown(cx: &App) -> impl Future<Output = ()> + use<> {
        let host = cx.try_global::<Self>().cloned();
        if let Some(host) = &host {
            host.stop_resolvers();
        }
        async move {
            if let Some(host) = host {
                let tasks = std::mem::take(&mut *host.0.resolver_tasks.lock().unwrap());
                for task in tasks {
                    task.await;
                }
                let _opening = host.0.opening.lock().unwrap();
                if let Some(runtime) = host.0.runtime.get() {
                    runtime.shutdown();
                }
            }
        }
    }

    fn observe_commands(&self, wake: &async_channel::Sender<()>) {
        let mut observers = self.0.observers.lock().unwrap();
        observers.retain(|channel| channel.upgrade().is_some());
        observers.push(wake.downgrade());
    }

    fn command_finished(&self) {
        self.0.observers.lock().unwrap().retain(|weak| {
            let Some(wake) = weak.upgrade() else {
                return false;
            };
            let _ = wake.try_send(());
            true
        });
    }

    pub(crate) fn music_changed(&self) {
        self.0.music_generation.fetch_add(1, Ordering::Release);
        self.command_finished();
    }

    pub(crate) fn music_generation(&self) -> u64 {
        self.0.music_generation.load(Ordering::Acquire)
    }

    fn wake_resolver(&self) {
        for (sender, _) in &self.0.resolvers {
            let _ = sender.try_send(());
        }
    }

    fn resolve_pending(&self, lane: usize) -> Result<()> {
        use library_core::store::analysis_requests;
        let c = self.coordinator()?;
        // A newly created profile need not have opened its library yet.
        if !library_core::schema::database(&self.0.profile).is_file() {
            return Ok(());
        }
        let catalog = analysis_requests::catalog_instance(&self.0.profile)?;
        while self.0.active.load(Ordering::Acquire) && !c.paused() {
            let info = {
                let mut claimed = self.0.resolving.lock().unwrap();
                let Some(info) = c.pending_scope(catalog, lane == 1, claimed[1 - lane])? else {
                    break;
                };
                claimed[lane] = Some(info.id);
                info
            };
            let result = self.resolve_one(c, info);
            self.0.resolving.lock().unwrap()[lane] = None;
            result?;
        }
        Ok(())
    }

    fn resolve_one(&self, c: &Coordinator, info: analysis_core::RequestInfo) -> Result<()> {
        use library_core::store::analysis_requests;
        let submission = match c.restart_resolution(&info) {
            Ok(submission) => submission,
            Err(_)
                if !c
                    .request(info.id)
                    .is_ok_and(|r| r.generation == info.generation) =>
            {
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let checked = std::cell::Cell::new(std::time::Instant::now());
        let stopped = std::cell::Cell::new(false);
        let alive = || {
            loop {
                if stopped.get() || !self.0.active.load(Ordering::Acquire) || c.paused() {
                    stopped.set(true);
                    return false;
                }
                if checked.get().elapsed() >= std::time::Duration::from_millis(50) {
                    checked.set(std::time::Instant::now());
                    if !c.request(info.id).is_ok_and(|r| {
                        r.control == "active" && r.generation == submission.generation
                    }) {
                        stopped.set(true);
                        return false;
                    }
                }
                let seq = c.sequence();
                if !c.foreground_busy() {
                    break;
                }
                let _ = c.wait_for_change(seq, std::time::Duration::from_millis(50));
            }
            !stopped.get()
        };
        // A real error is recorded against this generation. An interruption
        // leaves the durable scope eligible to take a fresh snapshot.
        let result = if info.retry_pending {
            analysis_requests::reconcile_pending(&self.0.profile, c, &info, &alive)
        } else {
            analysis_requests::complete(&self.0.profile, c, submission, &alive)
        };
        if let Err(error) = result
            && alive()
            && c.request(info.id).is_ok_and(|r| {
                r.resolution_error.is_none()
                    && r.control == "active"
                    && r.generation == submission.generation
            })
        {
            let detail = error.to_string();
            c.resolution_error(
                submission,
                &detail[..detail.floor_char_boundary(detail.len().min(4096))],
            )?;
        }
        Ok(())
    }

    /// Opening a profile and recovering its journal require a worker.
    pub(crate) fn observed_coordinator(&self) -> Result<Option<&Coordinator>> {
        if let Some(coordinator) = self.0.runtime.get() {
            return Ok(Some(coordinator));
        }
        if let Some(error) = self.0.startup_error.get() {
            anyhow::bail!("{error}");
        }
        Ok(None)
    }

    pub fn playback_rows(
        &self,
        program: &library_core::timeline::Program,
    ) -> anyhow::Result<([u8; 16], Vec<Option<library_core::store::Row>>)> {
        library_core::store::analysis_requests::playback_rows(&self.0.profile, program)
    }

    pub(crate) fn preview_binding(&self) -> &async_lock::Semaphore {
        &self.0.preview_binding
    }

    pub fn coordinator(&self) -> Result<&Coordinator> {
        if let Some(runtime) = self.0.runtime.get() {
            return Ok(runtime);
        }
        let _opening = self.0.opening.lock().unwrap();
        ensure!(self.0.active.load(Ordering::Acquire), "Analysis is closing");
        if let Some(runtime) = self.0.runtime.get() {
            return Ok(runtime);
        }
        let profile = &self.0.profile;
        let coordinator =
            library_core::store::analysis_requests::executor(profile, || limits(profile), true)?;
        self.0.pressure.attach(&coordinator);
        Ok(self.0.runtime.get_or_init(|| coordinator))
    }

    /// The foreground pressure playback holds while it prepares a voice.
    /// Hold it only on control workers, outside the audio render callback.
    pub fn pressure(&self) -> analysis_core::Pressure {
        self.0.pressure.clone()
    }
}

/// One verified physical input can supply all contiguous CUE rows. A new
/// window generation drops the pin. No timestamp-only warm hit is published.
pub(crate) struct PinnedStream {
    pub source: VerifiedSource,
    pub stream: BoundSource,
}
impl PinnedStream {
    pub fn retained<'a>(
        slot: &'a mut Option<Self>,
        coordinator: &Coordinator,
        path: &Path,
        alive: &dyn Fn() -> bool,
    ) -> Result<Option<&'a Self>> {
        if slot.as_ref().is_none_or(|pin| pin.source.path() != path) {
            slot.take();
            let source = VerifiedSource::open_while(path, alive)?;
            if let Some(stream) = coordinator.retained_stream(&source)? {
                *slot = Some(Self { source, stream });
            }
        }
        Ok(slot.as_ref())
    }
    pub fn track(&self, track: &library_core::library::Track) -> Result<Target> {
        ensure!(
            self.source.path() == track.source,
            "Audio source location changed"
        );
        self.stream.target(track.analysis_span())
    }
}

#[cfg(test)]
mod library_tests;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_retry_yields_to_playback_and_newer_controls() -> Result<()> {
        use analysis_core::{Control, ResolvedMember, Scope};
        use std::{sync::mpsc, time::Duration};
        let profile = tempfile::tempdir()?;
        let store = library_core::store::Store::open(
            &profile.path().join(library_core::schema::FILE_NAME),
        )?;
        let catalog = store.catalog_instance()?;
        let host = AnalysisHost::new(profile.path().to_owned());
        let c = host.coordinator()?;
        let held = host.pressure().hold();
        let s = c.begin_all("batch", catalog, Scope::Track(17))?;
        c.append_page(
            s,
            &[ResolvedMember::Unavailable {
                track: 17,
                detail: "offline".into(),
            }],
        )?;
        c.seal(s)?;
        let independent = c.begin_scope(
            "other",
            catalog,
            Scope::Track(17),
            analysis_core::Output::SpectralPreview,
        )?;
        let siblings = c.workload_requests(s.id)?;
        c.queue_retry(siblings[1])?;
        for global in [true, false] {
            let info = c.pending_scope(catalog, false, None)?.unwrap();
            assert!(info.retry_pending);
            let worker = host.clone();
            let (done, completed) = mpsc::channel();
            let join = std::thread::spawn(move || {
                let result = worker.resolve_one(worker.coordinator().unwrap(), info);
                done.send(result).unwrap();
            });
            assert!(matches!(
                completed.recv_timeout(Duration::from_millis(120)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            if global {
                c.set_paused(true)?;
            } else {
                c.control(siblings[2], Control::Cancel)?;
            }
            completed.recv_timeout(Duration::from_secs(2))??;
            join.join().unwrap();
            for id in &siblings {
                let r = c.request(*id)?;
                assert_eq!(r.retry_pending, global);
                assert!(r.resolution_error.is_none());
            }
            c.set_paused(false)?;
        }
        assert_eq!(c.request(independent.id)?.control, "active");
        drop(held);
        Ok(())
    }

    #[test]
    fn profile_controls_apply_partial_overrides_and_reject_unknown_settings() {
        let profile = tempfile::tempdir().unwrap();
        Settings::read(profile.path()).unwrap();
        let file = profile.path().join("analysis-settings.json");
        std::fs::write(&file, r#"{"limits":{"chapter_window":1}}"#).unwrap();
        let settings = Settings::read(profile.path()).unwrap();
        assert_eq!(settings.limits.chapter_window, 1);
        assert_eq!(settings.limits.cache_bytes, Limits::default().cache_bytes);
        std::fs::write(&file, b"{\"unknown\":true}").unwrap();
        assert!(Settings::read(profile.path()).is_err());
        std::fs::write(&file, r#"{"limits":{"chapter_window":1}}"#).unwrap();
        persist_limit(profile.path(), "cpu_lanes", Some(3)).unwrap();
        persist_storage_limit(profile.path(), 5 << 30).unwrap();
        assert_eq!(Settings::read(profile.path()).unwrap().limits.cpu_lanes, 3);
        persist_limit(profile.path(), "cpu_lanes", None).unwrap();
        assert_eq!(
            Settings::read(profile.path()).unwrap().limits.cpu_lanes,
            analysis_core::AUTOMATIC_WORKERS
        );
        let settings = Settings::read(profile.path()).unwrap();
        assert_eq!(settings.limits.storage_bytes, 5 << 30);
        persist_storage_limit(profile.path(), analysis_core::UNLIMITED_STORAGE).unwrap();
        let settings = Settings::read(profile.path()).unwrap();
        assert_eq!(
            settings.limits.storage_bytes,
            analysis_core::UNLIMITED_STORAGE
        );
        assert_eq!(settings.limits.chapter_window, 1);
    }
}
