//! Profile service shared by durable requests, visible track rows and the player.
pub mod observation;
pub(crate) mod previews;

use analysis_core::{BoundSource, Coordinator, Limits, Target};
use anyhow::{Context, Result, anyhow, ensure};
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

#[derive(Clone, Copy, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PreviewPolicy {
    #[default]
    OnDemand,
    AnalyzedOnly,
}

#[derive(Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    limits: Limits,
    visible_previews: PreviewPolicy,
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

pub(crate) fn limits(profile: &Path) -> Result<Limits> {
    Ok(Settings::read(profile)?.limits)
}

struct State {
    profile: PathBuf,
    runtime: OnceLock<(Coordinator, PreviewPolicy)>,
    startup_error: OnceLock<String>,
    opening: Mutex<()>,
    foreground: Mutex<usize>,
    active: AtomicBool,
    command: Mutex<()>,
    preview_binding: async_lock::Semaphore,
}

#[derive(Clone)]
pub(crate) struct AnalysisHost(Arc<State>);
impl Global for AnalysisHost {}

impl AnalysisHost {
    fn new(profile: PathBuf) -> Self {
        Self(Arc::new(State {
            profile,
            runtime: OnceLock::new(),
            startup_error: OnceLock::new(),
            opening: Mutex::new(()),
            foreground: Mutex::new(0),
            active: AtomicBool::new(true),
            command: Mutex::new(()),
            preview_binding: async_lock::Semaphore::new(2),
        }))
    }

    pub fn install(cx: &mut App) {
        let Some(profile) = crate::profile::location().and_then(|p| p.parent().map(Path::to_owned))
        else {
            return;
        };
        let host = Self::new(profile);
        cx.set_global(host.clone());
        let quitting = host.clone();
        cx.on_app_quit(move |_| {
            quitting.0.active.store(false, Ordering::Release);
            async {}
        })
        .detach();
        // Recover explicit work even when no waveform column or player is open.
        cx.background_executor()
            .spawn(async move {
                let alive = || host.0.active.load(Ordering::Acquire);
                let _command = host.0.command.lock().unwrap();
                let startup = host.coordinator();
                if let Err(error) = &startup {
                    let _ = host.0.startup_error.set(format!("{error:#}"));
                }
                let recovery = startup.and_then(|coordinator| {
                    crate::store::analysis_requests::recover_pending(
                        &host.0.profile,
                        coordinator,
                        &alive,
                    )
                });
                if let Err(error) = recovery
                    && alive()
                {
                    eprintln!("Recover musical analysis: {error:#}");
                }
            })
            .detach();
    }

    /// Opening a profile and recovering its journal require a worker.
    pub fn coordinator(&self) -> Result<&Coordinator> {
        Ok(&self.runtime()?.0)
    }

    pub(crate) fn observed_coordinator(&self) -> Result<Option<&Coordinator>> {
        if let Some((coordinator, _)) = self.0.runtime.get() {
            return Ok(Some(coordinator));
        }
        if let Some(error) = self.0.startup_error.get() {
            anyhow::bail!("{error}");
        }
        Ok(None)
    }

    pub(crate) fn preview_binding(&self) -> &async_lock::Semaphore {
        &self.0.preview_binding
    }

    pub fn runtime(&self) -> Result<&(Coordinator, PreviewPolicy)> {
        if let Some(runtime) = self.0.runtime.get() {
            return Ok(runtime);
        }
        let _opening = self.0.opening.lock().unwrap();
        if let Some(runtime) = self.0.runtime.get() {
            return Ok(runtime);
        }
        let settings = Settings::read(&self.0.profile)?;
        let coordinator = Coordinator::open(&self.0.profile, settings.limits)?;
        let foreground = self.0.foreground.lock().unwrap();
        coordinator.set_pressure(*foreground != 0);
        Ok(self
            .0
            .runtime
            .get_or_init(|| (coordinator, settings.visible_previews)))
    }

    /// Called only on control workers, outside the audio render callback.
    pub fn foreground(&self) -> Foreground {
        let mut count = self.0.foreground.lock().unwrap();
        *count += 1;
        if *count == 1
            && let Some((coordinator, _)) = self.0.runtime.get()
        {
            coordinator.set_pressure(true);
        }
        Foreground(self.clone())
    }
}
pub(crate) struct Foreground(AnalysisHost);
impl Drop for Foreground {
    fn drop(&mut self) {
        let host = &self.0;
        let mut count = host.0.foreground.lock().unwrap();
        *count -= 1;
        if *count == 0
            && let Some((coordinator, _)) = host.0.runtime.get()
        {
            coordinator.set_pressure(false);
        }
    }
}

/// One verified physical input can supply all contiguous CUE rows. A new
/// window generation drops the pin. No timestamp-only warm hit is published.
pub(crate) struct PinnedStream {
    pub source: VerifiedSource,
    pub stream: BoundSource,
}
impl PinnedStream {
    pub fn open(path: &Path, alive: &dyn Fn() -> bool) -> Result<Self> {
        let source = VerifiedSource::open_while(path, alive)?;
        let stream = BoundSource::from_verified(&source, None, alive)?;
        Ok(Self { source, stream })
    }
    pub fn for_path<'a>(
        slot: &'a mut Option<Self>,
        path: &Path,
        alive: &dyn Fn() -> bool,
    ) -> Result<&'a Self> {
        if slot.as_ref().is_none_or(|pin| pin.source.path() != path) {
            // Release the previous pin before blocking on the next source.
            slot.take();
            *slot = Some(Self::open(path, alive)?);
        }
        slot.as_ref()
            .ok_or_else(|| anyhow!("Source binding is unavailable"))
    }
    pub fn track(&self, track: &crate::library::Track) -> Result<Target> {
        ensure!(
            self.source.path() == track.source,
            "Audio source location changed"
        );
        self.stream.target(track.analysis_span())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_controls_apply_partial_overrides_and_reject_unknown_settings() {
        let profile = tempfile::tempdir().unwrap();
        assert!(
            Settings::read(profile.path()).unwrap().visible_previews == PreviewPolicy::OnDemand
        );
        let file = profile.path().join("analysis-settings.json");
        std::fs::write(
            &file,
            r#"{"visible_previews":"analyzed_only","limits":{"chapter_window":1}}"#,
        )
        .unwrap();
        let settings = Settings::read(profile.path()).unwrap();
        assert!(settings.visible_previews == PreviewPolicy::AnalyzedOnly);
        assert_eq!(settings.limits.chapter_window, 1);
        assert_eq!(settings.limits.cache_bytes, Limits::default().cache_bytes);
        std::fs::write(&file, b"{\"unknown\":true}").unwrap();
        assert!(Settings::read(profile.path()).is_err());
    }
}
