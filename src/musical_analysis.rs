//! Profile service shared by durable requests, visible track rows and the player.
use analysis_core::{BoundSource, Coordinator, CueSpan, Limits, Target};
use anyhow::{Result, anyhow, ensure};
use gpui::{App, Global};
use media_core::VerifiedSource;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

struct State {
    profile: PathBuf,
    coordinator: OnceLock<Coordinator>,
    opening: Mutex<()>,
    foreground: Mutex<usize>,
}

#[derive(Clone)]
pub(crate) struct AnalysisHost(Arc<State>);
impl Global for AnalysisHost {}

impl AnalysisHost {
    pub fn install(cx: &mut App) {
        let Some(profile) = crate::profile::location().and_then(|p| p.parent().map(Path::to_owned))
        else {
            return;
        };
        let host = Self(Arc::new(State {
            profile,
            coordinator: OnceLock::new(),
            opening: Mutex::new(()),
            foreground: Mutex::new(0),
        }));
        cx.set_global(host.clone());
        // Recover explicit work even when no waveform column or player is open.
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = host.coordinator() {
                    eprintln!("Open musical analysis: {error:#}");
                }
            })
            .detach();
    }

    /// Opening a profile and recovering its journal require a worker.
    pub fn coordinator(&self) -> Result<&Coordinator> {
        if let Some(coordinator) = self.0.coordinator.get() {
            return Ok(coordinator);
        }
        let _opening = self.0.opening.lock().unwrap();
        if let Some(coordinator) = self.0.coordinator.get() {
            return Ok(coordinator);
        }
        let coordinator = Coordinator::open(&self.0.profile, Limits::default())?;
        let foreground = self.0.foreground.lock().unwrap();
        coordinator.set_pressure(*foreground != 0);
        Ok(self.0.coordinator.get_or_init(|| coordinator))
    }

    /// Called only on control workers, outside the audio render callback.
    pub fn foreground(&self) -> Foreground {
        let mut count = self.0.foreground.lock().unwrap();
        *count += 1;
        if *count == 1
            && let Some(coordinator) = self.0.coordinator.get()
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
            && let Some(coordinator) = host.0.coordinator.get()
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
            "Recording location changed"
        );
        self.stream.target(
            track
                .disc
                .as_ref()
                .map_or_else(CueSpan::default, |d| CueSpan {
                    start: d.start,
                    end: d.end,
                }),
        )
    }
}
