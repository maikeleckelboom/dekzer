//! One explicit CPAL stream at a time owns Kira's renderer. A prospective
//! stream runs silence until its first callback succeeds and the transport
//! commits the route. Discovery and opens run on the route worker.
use crate::signal::SignalMonitor;
use anyhow::{Context, Result, bail, ensure};
use kira::backend::{
    Backend, Renderer,
    cpal::cpal::{
        self, BufferSize, Device, ErrorKind, SampleFormat,
        traits::{DeviceTrait, HostTrait, StreamTrait},
    },
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

mod callback;
use callback::{Callback, Exchange, Program};

const READY_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Inventory {
    pub endpoints: Vec<Endpoint>,
    pub default_id: Option<String>,
}

// CPAL 0.18.2's WASAPI Device::id copies IMMDevice::GetId's string but
// does not free it. Inventory polling needs to release every COM allocation.
fn stable_id(device: &Device) -> Result<String> {
    #[cfg(windows)]
    match device.as_inner() {
        cpal::platform::DeviceInner::Wasapi(wasapi) => {
            let device = wasapi.immdevice().context("Output device disappeared")?;
            // SAFETY: GetId returns an owned, NUL-terminated UTF-16 string
            // allocated by the COM task allocator. Copy before releasing it.
            unsafe {
                let raw = device.GetId()?;
                let id = raw.to_string();
                windows::Win32::System::Com::CoTaskMemFree(Some(raw.0.cast()));
                Ok(cpal::DeviceId::new(cpal::HostId::Wasapi, id?).to_string())
            }
        }
        #[expect(
            unreachable_patterns,
            reason = "CPAL's Windows build enables only the WASAPI host"
        )]
        _ => Ok(device.id()?.to_string()),
    }
    #[cfg(not(windows))]
    Ok(device.id()?.to_string())
}

// Several locked CPAL WASAPI enumeration/property-access paths unwrap COM
// failures. A disappearing endpoint must leave the polling worker usable.
fn device_query<T>(query: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(query))
        .map_err(|_| anyhow::anyhow!("The audio backend failed while querying an endpoint"))?
}

pub(super) fn default_id() -> Option<String> {
    // WASAPI can return a default proxy even when it currently resolves to
    // nothing. Explicit endpoint enumeration must still succeed in that case.
    device_query(|| {
        cpal::default_host()
            .default_output_device()
            .as_ref()
            .map(stable_id)
            .transpose()
    })
    .ok()
    .flatten()
}

pub(crate) fn discover() -> Result<Inventory> {
    device_query(|| {
        let host = cpal::default_host();
        let default_id = default_id();
        let mut endpoints = Vec::new();
        for device in host.output_devices()? {
            let Ok(id) = stable_id(&device) else { continue };
            let name = device_query(|| Ok(device.description()?.name().to_owned()))
                .unwrap_or_else(|_| id.clone());
            endpoints.push(Endpoint { id, name });
        }
        endpoints.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        Ok(Inventory {
            endpoints,
            default_id,
        })
    })
}

fn resolve(endpoint: &Endpoint) -> Result<Device> {
    // Always use an enumerated, specific device, including for default-follow.
    // The Windows default-device proxy has different stream routing semantics.
    cpal::default_host()
        .output_devices()?
        .find(|device| stable_id(device).is_ok_and(|id| id == endpoint.id))
        .with_context(|| format!("Output device '{}' is unavailable", endpoint.name))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MixConfig {
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: SampleFormat,
}

impl From<&cpal::SupportedStreamConfig> for MixConfig {
    fn from(config: &cpal::SupportedStreamConfig) -> Self {
        Self {
            sample_rate: config.sample_rate(),
            channels: config.channels(),
            sample_format: config.sample_format(),
        }
    }
}

pub(crate) fn probe(endpoint: &Endpoint) -> Result<MixConfig> {
    device_query(|| {
        Ok(MixConfig::from(
            &resolve(endpoint)?.default_output_config()?,
        ))
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveOutput {
    pub endpoint: Endpoint,
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: String,
    /// CPAL's reported callback period, not the driver's entire queue.
    pub buffer_frames: Option<u32>,
    pub requested_buffer_frames: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OutputDiagnostics {
    pub callbacks: u64,
    pub rendered_frames: u64,
    pub callback_frames: u32,
    pub xruns: u64,
    /// CPAL prediction from callback entry to presentation of its first frame.
    pub latency_us: Option<u64>,
    /// Wall time from the old renderer's last completion to its next callback.
    pub switch_gap_us: Option<u64>,
}

struct Counters {
    #[cfg(all(windows, feature = "qualification"))]
    first_pcm: std::sync::atomic::AtomicI64,
    epoch: Instant,
    invalidated: AtomicBool,
    last_callback_us: AtomicU64,
    callbacks: AtomicU64,
    rendered_frames: AtomicU64,
    callback_frames: AtomicU32,
    latency_us: AtomicU64,
    switch_gap_us: AtomicU64,
    xruns: AtomicU64,
    discarded: AtomicU64,
}

impl Counters {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            #[cfg(all(windows, feature = "qualification"))]
            first_pcm: Default::default(),
            epoch: Instant::now(),
            invalidated: AtomicBool::default(),
            last_callback_us: AtomicU64::default(),
            callbacks: AtomicU64::default(),
            rendered_frames: AtomicU64::default(),
            callback_frames: AtomicU32::default(),
            latency_us: AtomicU64::new(u64::MAX),
            switch_gap_us: AtomicU64::new(u64::MAX),
            xruns: AtomicU64::default(),
            discarded: AtomicU64::default(),
        })
    }

    fn snapshot(&self) -> OutputDiagnostics {
        fn observation(value: &AtomicU64) -> Option<u64> {
            let value = value.load(Ordering::Relaxed);
            (value != u64::MAX).then_some(value)
        }
        OutputDiagnostics {
            callbacks: self.callbacks.load(Ordering::Relaxed),
            rendered_frames: self.rendered_frames.load(Ordering::Relaxed),
            callback_frames: self.callback_frames.load(Ordering::Relaxed),
            xruns: self.xruns.load(Ordering::Relaxed),
            latency_us: observation(&self.latency_us),
            switch_gap_us: observation(&self.switch_gap_us),
        }
    }
}

struct ErrorSink {
    counters: Arc<Counters>,
    fatal: Producer<cpal::Error>,
    advisory: Producer<cpal::Error>,
}

impl ErrorSink {
    fn report(&mut self, error: cpal::Error) {
        let queue = match error.kind() {
            ErrorKind::Xrun => {
                self.counters.xruns.fetch_add(1, Ordering::Relaxed);
                &mut self.advisory
            }
            ErrorKind::RealtimeDenied => &mut self.advisory,
            _ => {
                self.counters.invalidated.store(true, Ordering::Release);
                &mut self.fatal
            }
        };
        // A flood of advisory errors cannot discard the first stream failure.
        if queue.push(error).is_err() {
            self.counters.discarded.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub(crate) struct Candidate {
    config: ActiveOutput,
    mix: MixConfig,
    exchange: Exchange,
    stream: Option<cpal::Stream>,
    counters: Arc<Counters>,
    fatal: Consumer<cpal::Error>,
    advisory: Consumer<cpal::Error>,
    cpu: Consumer<f32>,
    #[cfg(test)]
    simulated: Option<Callback>,
}

impl Candidate {
    #[cfg(test)]
    pub fn open(endpoint: &Endpoint) -> Result<Self> {
        Self::open_while(endpoint, &|| true)
    }

    pub fn open_while(endpoint: &Endpoint, current: &dyn Fn() -> bool) -> Result<Self> {
        device_query(|| Self::open_device(endpoint, current))
    }

    fn open_device(endpoint: &Endpoint, current: &dyn Fn() -> bool) -> Result<Self> {
        ensure!(current(), "Output selection changed");
        let device = resolve(endpoint)?;
        let default = device.default_output_config()?;
        let mix = MixConfig::from(&default);
        let mut config = default.config();
        ensure!(
            mix.sample_rate > 0 && mix.channels > 0,
            "Invalid endpoint mix format"
        );
        if mix.sample_format != SampleFormat::F32 {
            ensure!(
                device
                    .supported_output_configs()?
                    .any(|range| range.sample_format() == SampleFormat::F32
                        && range.channels() == mix.channels
                        && (range.min_sample_rate()..=range.max_sample_rate())
                            .contains(&mix.sample_rate)),
                "Endpoint does not support f32 at {} Hz, {} channels",
                mix.sample_rate,
                mix.channels
            );
        }
        let requested_buffer_frames = requested_buffer_frames()?;
        if let Some(frames) = requested_buffer_frames {
            config.buffer_size = BufferSize::Fixed(frames);
        }
        let (mut candidate, mut callback, mut errors) =
            Self::new(endpoint.clone(), mix, requested_buffer_frames);
        let stream = device
            .build_output_stream(
                config,
                move |samples: &mut [f32], info| {
                    let time = info.timestamp();
                    callback.render(samples, time.playback.checked_duration_since(time.callback));
                },
                move |error| errors.report(error),
                Some(READY_TIMEOUT),
            )
            .with_context(|| {
                format!(
                    "Could not open '{}' at {} Hz, {} channels, f32",
                    endpoint.name, mix.sample_rate, mix.channels
                )
            })?;
        candidate.config.buffer_frames = stream.buffer_size().ok();
        stream.play()?;
        candidate.stream = Some(stream);
        // WASAPI play() enqueues a command. Its success alone does not mean
        // the stream actually started. A viable candidate has produced silence.
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            ensure!(current(), "Output selection changed");
            candidate.check_health()?;
            if candidate.counters.callbacks.load(Ordering::Acquire) > 0 {
                return Ok(candidate);
            }
            ensure!(
                Instant::now() < deadline,
                "Output device '{}' did not start rendering",
                endpoint.name
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn new(
        endpoint: Endpoint,
        mix: MixConfig,
        requested_buffer_frames: Option<u32>,
    ) -> (Self, Callback, ErrorSink) {
        let counters = Counters::new();
        let (callback, exchange, cpu) = Callback::new(mix, counters.clone());
        let (fatal_tx, fatal) = RingBuffer::new(1);
        let (advisory_tx, advisory) = RingBuffer::new(16);
        let errors = ErrorSink {
            counters: counters.clone(),
            fatal: fatal_tx,
            advisory: advisory_tx,
        };
        let config = ActiveOutput {
            endpoint,
            sample_rate: mix.sample_rate,
            channels: mix.channels,
            sample_format: "f32".into(),
            buffer_frames: None,
            requested_buffer_frames,
        };
        let candidate = Self {
            config,
            mix,
            exchange,
            counters,
            fatal,
            advisory,
            cpu,
            stream: None,
            #[cfg(test)]
            simulated: None,
        };
        (candidate, callback, errors)
    }

    pub fn active(&self) -> &ActiveOutput {
        &self.config
    }

    pub fn mix(&self) -> MixConfig {
        self.mix
    }

    fn check_health(&mut self) -> Result<(), cpal::Error> {
        if let Ok(error) = self.fatal.pop() {
            return Err(error);
        }
        // A terminal WASAPI error may exit its thread with no more callbacks.
        // Also detect a live but wedged driver after consecutive missed periods.
        let period =
            f64::from(self.config.buffer_frames.unwrap_or(0)) / f64::from(self.mix.sample_rate);
        let stall = Duration::from_secs_f64(period * 8.).max(READY_TIMEOUT);
        let last = self.counters.last_callback_us.load(Ordering::Relaxed);
        if self
            .counters
            .epoch
            .elapsed()
            .saturating_sub(Duration::from_micros(last))
            > stall
        {
            return Err(cpal::Error::with_message(
                ErrorKind::StreamInvalidated,
                "Output callbacks stalled",
            ));
        }
        Ok(())
    }

    fn retire(mut self) -> Option<Box<Program>> {
        // CPAL joins its WASAPI worker on drop. No application lock is held.
        // The returned inbox also recovers a delivery that raced thread exit.
        drop(self.stream.take());
        #[cfg(test)]
        drop(self.simulated.take());
        self.exchange.recover()
    }

    #[cfg(test)]
    pub(crate) fn simulated(endpoint: Endpoint, sample_rate: u32, channels: u16) -> Self {
        let (mut candidate, callback, _) = Self::new(
            endpoint,
            MixConfig {
                sample_rate,
                channels,
                sample_format: SampleFormat::F32,
            },
            None,
        );
        candidate.simulated = Some(callback);
        candidate
    }
}

fn requested_buffer_frames() -> Result<Option<u32>> {
    #[cfg(all(windows, feature = "qualification"))]
    if super::silent_qualification()
        && let Ok(value) = std::env::var("DEKZER_QUALIFY_BUFFER_FRAMES")
    {
        return Ok(Some(
            value
                .parse::<std::num::NonZeroU32>()
                .context("Invalid qualification buffer size")?
                .get(),
        ));
    }
    Ok(None)
}

#[derive(Default)]
pub(crate) struct OutputSettings {
    pub signal: SignalMonitor,
    pub silent: bool,
}

pub(crate) struct OutputBackend {
    settings: OutputSettings,
    idle: Option<Box<Program>>,
    active: Option<Candidate>,
}

impl Backend for OutputBackend {
    type Settings = OutputSettings;
    type Error = anyhow::Error;

    fn setup(settings: Self::Settings, _: usize) -> Result<(Self, u32)> {
        // This rate initializes Kira's dormant graph. The real endpoint rate
        // is installed before that renderer processes its first source frame.
        Ok((
            Self {
                settings,
                idle: None,
                active: None,
            },
            48_000,
        ))
    }

    fn start(&mut self, renderer: Renderer) -> Result<()> {
        self.idle = Some(Box::new(Program::new(renderer)));
        Ok(())
    }
}

impl OutputBackend {
    pub fn commit_if(
        &mut self,
        mut candidate: Candidate,
        current: impl Fn() -> bool,
    ) -> Result<bool> {
        if !current() {
            return Ok(false);
        }
        candidate.check_health()?;
        self.disconnect();
        let program = self
            .idle
            .as_mut()
            .context("Audio renderer is unavailable")?;
        program.attach(&self.settings, candidate.mix.sample_rate);
        // A request can be superseded while a WASAPI join or observer
        // installation is in flight. A discarded candidate only emitted zeros.
        if !current() {
            return Ok(false);
        }
        candidate.check_health()?;
        let program = self.idle.take().expect("renderer prepared above");
        if let Err(rtrb::PushError::Full(program)) = candidate.exchange.send.push(program) {
            self.idle = Some(program);
            bail!("Replacement stream already has a renderer");
        }
        self.active = Some(candidate);
        Ok(true)
    }

    #[cfg(test)]
    pub fn commit(&mut self, candidate: Candidate) -> Result<()> {
        self.commit_if(candidate, || true).map(|_| ())
    }

    pub fn disconnect(&mut self) {
        if let Some(active) = self.active.take() {
            self.idle = active.retire();
            self.settings.signal.reset();
        }
    }

    pub fn active(&self) -> Option<&ActiveOutput> {
        self.active.as_ref().map(Candidate::active)
    }

    pub fn mix(&self) -> Option<MixConfig> {
        self.active.as_ref().map(Candidate::mix)
    }

    #[cfg(all(windows, feature = "qualification"))]
    pub fn report_first_pcm(&self) {
        if let Some(active) = &self.active {
            let at = active.counters.first_pcm.swap(0, Ordering::Relaxed);
            if at != 0 {
                diagnostics::first_output_sample(at);
            }
        }
    }

    pub fn diagnostics(&self) -> OutputDiagnostics {
        self.active
            .as_ref()
            .map(|active| active.counters.snapshot())
            .unwrap_or_default()
    }

    pub fn pop_error(&mut self) -> Option<cpal::Error> {
        let active = self.active.as_mut()?;
        active
            .check_health()
            .err()
            .or_else(|| active.advisory.pop().ok())
    }

    pub fn pop_cpu_usage(&mut self) -> Option<f32> {
        self.active.as_mut()?.cpu.pop().ok()
    }

    pub fn num_stream_errors_discarded(&self) -> Option<u64> {
        Some(
            self.active
                .as_ref()?
                .counters
                .discarded
                .load(Ordering::Relaxed),
        )
    }

    #[cfg(test)]
    pub fn render_test_buffer(&mut self, data: &mut [f32]) {
        self.active
            .as_mut()
            .unwrap()
            .simulated
            .as_mut()
            .unwrap()
            .render(data, None);
    }
}

impl Drop for OutputBackend {
    fn drop(&mut self) {
        self.disconnect();
    }
}

#[cfg(test)]
mod tests;
