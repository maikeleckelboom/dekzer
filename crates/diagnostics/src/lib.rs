//! Optional one-second observations from non-realtime threads. The transport polls
//! bounded render-time and stream-error queues from its active output.
//!
//! Stage timings go to a `StageRecorder`. Only the qualification player
//! installs one, which places them on the renderer's frame statistics
//! timeline; without it, nothing is recorded.
use std::{
    fs::OpenOptions,
    io::Write,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Counters {
    pub scrub_rendered: AtomicU64,
    pub scrub_render_us: AtomicU64,
    pub scrub_decoder_opens: AtomicU64,
    pub commands: AtomicU64,
    pub opens: AtomicU64,
    pub voices: AtomicU64,
    pub packets: AtomicU64,
    pub decode_us: AtomicU64,
    pub packet_gap_us: AtomicU64,
    pub callbacks: AtomicU64,
    pub cpu_permille: AtomicU64,
    pub device_errors: AtomicU64,
    pub decode_errors: AtomicU64,
    pub stalls: AtomicU64,
    pub position_error_us: AtomicU64,
    pub discarded_errors: AtomicU64,
    pub frames: AtomicU64,
    pub paint_us: AtomicU64,
    pub wave_upload_bytes: AtomicU64,
    pub wave_total_upload_bytes: AtomicU64,
    pub wave_gpu_draws: AtomicU64,
    pub wave_gpu_errors: AtomicU64,
    pub wave_input_us: AtomicU64,
    pub wave_clock_age_us: AtomicU64,
    pub wave_invalidations: AtomicU64,
    pub ui_us: AtomicU64,
    pub changes: AtomicU64,
    pub switch_us: AtomicU64,
    pub transition_us: AtomicU64,
    pub disc_paint: AtomicU64,
    pub track_paint: AtomicU64,
    pub first_data: AtomicU64,
    pub first_paint: AtomicU64,
    pub geometry_bytes: AtomicU64,
    pub entry: AtomicU64,
    pub chapter_ms: AtomicU64,
    pub disc_ms: AtomicU64,
    pub cover_requests: AtomicU64,
    pub cover_loads: AtomicU64,
    pub artwork_inventories: AtomicU64,
    pub cover_reactivations: AtomicU64,
    pub cover_atlas_releases: AtomicU64,
    pub cover_evictions: AtomicU64,
    pub cover_rehydrated: AtomicU64,
    pub cover_canceled: AtomicU64,
    pub cover_original_decodes: AtomicU64,
    pub cover_load_us: AtomicU64,
    pub page_hits: AtomicU64,
    pub page_misses: AtomicU64,
    pub capture_frames: AtomicU64,
    pub capture_drops: AtomicU64,
    pub fft_pairs: AtomicU64,
    pub columns: AtomicU64,
    pub history_us: AtomicU64,
    pub field_us: AtomicU64,
    pub worker_tick_us: AtomicU64,
    pub visual_latency_us: AtomicU64,
    /// Stereo Field frames drawn on the GPU at the display refresh.
    pub field_frames: AtomicU64,
    /// Longest UI-thread time to collect, upload and encode one field frame.
    pub field_frame_us: AtomicU64,
    /// Points deposited into Stereo Field accumulations.
    pub field_points: AtomicU64,
    /// Oldest point at its deposit: frame time minus the time it is heard.
    pub field_lag_us: AtomicU64,
    /// Feed chunks overwritten before a panel consumed them.
    pub field_dropped: AtomicU64,
    pub browser_prepaints: AtomicU64,
    pub full_mark_reads: AtomicU64,
    /// Copies of the playback indicator painted by a view draw.
    pub indicator_paints: AtomicU64,
    /// Poses selected on the retained indicator sprite between view draws.
    pub indicator_frames: AtomicU64,
    /// Presentations requested by the indicator without an already pending frame.
    pub indicator_requests: AtomicU64,
    pub indicator_atlases: AtomicU64,
    pub indicator_uploads: AtomicU64,
    pub indicator_copies: AtomicU64,
    pub track_listings: AtomicU64,
    pub track_pages: AtomicU64,
    pub track_page_rows: AtomicU64,
    pub missing_title_cells: AtomicU64,
    pub visual_updates: AtomicU64,
    pub visual_paints: AtomicU64,
    pub visual_paint_us: AtomicU64,
    pub texture_bytes: AtomicU64,
    pub fft_us: AtomicU64,
    pub spectrum_updates: AtomicU64,
    pub spectrum_paints: AtomicU64,
    pub spectrum_paint_us: AtomicU64,
    pub publish_to_paint_us: AtomicU64,
    pub navigations: AtomicU64,
    pub navigation_to_rows_us: AtomicU64,
    pub search_first_us: AtomicU64,
    pub search_complete_us: AtomicU64,
    pub search_selection_us: AtomicU64,
    pub browser_render_us: AtomicU64,
    pub foreground_lag_us: AtomicU64,
}
static COUNTERS: OnceLock<Counters> = OnceLock::new();
pub fn get() -> Option<&'static Counters> {
    COUNTERS.get()
}

/// Where stage timings are recorded, on one tick timeline.
#[cfg(feature = "qualification")]
#[derive(Clone, Copy)]
pub struct StageRecorder {
    /// The current tick, or `None` while nothing listens for stages.
    pub start: fn() -> Option<i64>,
    /// The current tick.
    pub now: fn() -> i64,
    /// Records a stage that began at `start`, in the calling thread's frame.
    pub stage: fn(Option<i64>, &'static str, u64, u64),
    /// Records a sample measured on another thread, outside any frame.
    pub sample: fn(i64, i64, &'static str, u64, u64),
}
#[cfg(feature = "qualification")]
static RECORDER: OnceLock<StageRecorder> = OnceLock::new();

/// Installs the process's stage recorder. Later installations are ignored.
#[cfg(feature = "qualification")]
pub fn record_stages(recorder: StageRecorder) {
    let _ = RECORDER.set(recorder);
}

/// Capture the clock outside the endpoint callback. Only the private silent
/// player uses it to time the first nonzero buffer before silencing output.
#[cfg(all(windows, feature = "qualification"))]
pub fn sample_clock() -> Option<fn() -> i64> {
    let recorder = RECORDER.get()?;
    (recorder.start)()?;
    Some(recorder.now)
}

#[cfg(all(windows, feature = "qualification"))]
pub fn first_output_sample(qpc: i64) {
    if let Some(recorder) = RECORDER.get() {
        (recorder.sample)(qpc, 0, "first_output_pcm", 0, 0);
    }
}

pub fn begin_stage() -> Option<i64> {
    #[cfg(feature = "qualification")]
    return (RECORDER.get()?.start)();
    #[cfg(not(feature = "qualification"))]
    None
}

pub fn stage(start: Option<i64>, label: &'static str, value: u64, detail: u64) {
    #[cfg(feature = "qualification")]
    if let (Some(recorder), Some(_)) = (RECORDER.get(), start) {
        (recorder.stage)(start, label, value, detail);
    }
    #[cfg(not(feature = "qualification"))]
    let _ = (start, label, value, detail);
}

#[cfg(all(windows, feature = "qualification"))]
pub struct AudioStage {
    qpc: i64,
    ticks: i64,
    label: &'static str,
    voice: u64,
    cursor: u64,
}

#[cfg(all(windows, feature = "qualification"))]
pub struct AudioTrace {
    voice: u64,
    started: i64,
    now: fn() -> i64,
    producer: rtrb::Producer<AudioStage>,
}

#[cfg(all(windows, feature = "qualification"))]
static AUDIO_TRACE_DROPS: AtomicU64 = AtomicU64::new(0);

#[cfg(all(windows, feature = "qualification"))]
impl AudioTrace {
    pub fn channel() -> Option<(Self, rtrb::Consumer<AudioStage>)> {
        static NEXT_VOICE: AtomicU64 = AtomicU64::new(1);
        let recorder = RECORDER.get()?;
        (recorder.start)()?;
        let (producer, consumer) = rtrb::RingBuffer::new(2_048);
        let voice = NEXT_VOICE.fetch_add(1, Relaxed);
        Some((
            Self {
                voice,
                started: 0,
                now: recorder.now,
                producer,
            },
            consumer,
        ))
    }

    fn push(&mut self, qpc: i64, ticks: i64, label: &'static str, cursor: u64) {
        if self
            .producer
            .push(AudioStage {
                qpc,
                ticks,
                label,
                voice: self.voice,
                cursor,
            })
            .is_err()
        {
            AUDIO_TRACE_DROPS.fetch_add(1, Relaxed);
        }
    }

    pub fn callback(&mut self, frame: f64) {
        let now = (self.now)();
        self.started = now;
        self.push(now, 0, "audio_callback", frame.to_bits());
    }

    pub fn underrun(&mut self, frame: usize) {
        self.push((self.now)(), 0, "cue_underrun", frame as u64);
    }

    pub fn cue_execute(&mut self, frame: usize) {
        self.push((self.now)(), 0, "cue_execute", frame as u64);
    }

    pub fn cue_pcm(&mut self, frame: usize, sample: media_core::StereoFrame) {
        let qpc = (self.now)();
        self.push(qpc, 0, "cue_pcm", frame as u64);
        self.push(
            qpc,
            0,
            "cue_sample",
            (u64::from(sample.left.to_bits()) << 32) | u64::from(sample.right.to_bits()),
        );
    }

    pub fn commit(&mut self, frame: usize) {
        let now = (self.now)();
        self.push(
            now,
            now.saturating_sub(self.started),
            "audio_commit",
            frame as u64,
        );
    }

    pub fn drain(consumer: &mut rtrb::Consumer<AudioStage>) {
        let Some(recorder) = RECORDER.get() else {
            return;
        };
        while let Ok(sample) = consumer.pop() {
            (recorder.sample)(
                sample.qpc,
                sample.ticks,
                sample.label,
                sample.voice,
                sample.cursor,
            );
        }
        let dropped = AUDIO_TRACE_DROPS.swap(0, Relaxed);
        if dropped > 0 {
            (recorder.sample)((recorder.now)(), 0, "audio_trace_dropped", dropped, 0);
        }
    }
}

pub fn start() {
    let Some(path) = std::env::var_os("DEKZER_PLAYBACK_TRACE") else {
        return;
    };
    let Ok(mut out) = OpenOptions::new().write(true).create_new(true).open(path) else {
        return;
    };
    let d = COUNTERS.get_or_init(Default::default);
    let _ = std::thread::Builder::new()
        .name("dekzer-trace".into())
        .spawn(move || {
            let start = Instant::now();
            let columns = [
                ("commands", &d.commands),
                ("opens", &d.opens),
                ("voices", &d.voices),
                ("packets", &d.packets),
                ("decode_max_us", &d.decode_us),
                ("packet_gap_max_us", &d.packet_gap_us),
                ("callbacks", &d.callbacks),
                ("callback_max_permille", &d.cpu_permille),
                ("device_errors", &d.device_errors),
                ("decode_errors", &d.decode_errors),
                ("unchanged_ticks", &d.stalls),
                ("wave_paints", &d.frames),
                ("wave_paint_max_us", &d.paint_us),
                ("wave_source_upload_bytes", &d.wave_upload_bytes),
                ("wave_total_upload_bytes", &d.wave_total_upload_bytes),
                ("wave_gpu_draws", &d.wave_gpu_draws),
                ("wave_gpu_errors", &d.wave_gpu_errors),
                ("wave_input_to_draw_max_us", &d.wave_input_us),
                ("scrub_rendered_movements", &d.scrub_rendered),
                ("scrub_pointer_to_audio_max_us", &d.scrub_render_us),
                ("scrub_decoder_opens", &d.scrub_decoder_opens),
                ("wave_clock_observation_age_max_us", &d.wave_clock_age_us),
                ("wave_entity_invalidations", &d.wave_invalidations),
                ("player_render_max_us", &d.ui_us),
                ("switches", &d.changes),
                ("switch_max_us", &d.switch_us),
                ("chapter_sync_max_us", &d.transition_us),
                ("cover_requests", &d.cover_requests),
                ("artwork_inventories", &d.artwork_inventories),
                ("cover_reactivations", &d.cover_reactivations),
                ("cover_atlas_releases", &d.cover_atlas_releases),
                ("cover_evictions", &d.cover_evictions),
                ("cover_rehydrated", &d.cover_rehydrated),
                ("cover_canceled", &d.cover_canceled),
                ("cover_original_decodes", &d.cover_original_decodes),
                ("cover_loads", &d.cover_loads),
                ("cover_load_max_us", &d.cover_load_us),
                ("page_hits", &d.page_hits),
                ("page_misses", &d.page_misses),
                ("disc_switch_to_paint_us", &d.disc_paint),
                ("track_switch_to_paint_us", &d.track_paint),
                ("first_data_us", &d.first_data),
                ("first_wave_to_paint_us", &d.first_paint),
                ("retained_geometry_bytes", &d.geometry_bytes),
                ("last_entry", &d.entry),
                ("last_chapter_ms", &d.chapter_ms),
                ("last_disc_ms", &d.disc_ms),
                ("position_delta_error_max_us", &d.position_error_us),
                ("discarded_device_errors", &d.discarded_errors),
                ("capture_frames", &d.capture_frames),
                ("capture_drops", &d.capture_drops),
                ("fft_pairs", &d.fft_pairs),
                ("stft_columns", &d.columns),
                ("history_max_us", &d.history_us),
                ("field_block_max_us", &d.field_us),
                ("worker_tick_max_us", &d.worker_tick_us),
                ("visual_to_paint_max_us", &d.visual_latency_us),
                ("field_frames", &d.field_frames),
                ("field_frame_max_us", &d.field_frame_us),
                ("field_points", &d.field_points),
                ("field_lag_max_us", &d.field_lag_us),
                ("field_dropped", &d.field_dropped),
                ("browser_prepaints", &d.browser_prepaints),
                ("full_mark_reads", &d.full_mark_reads),
                ("indicator_paints", &d.indicator_paints),
                ("indicator_frames", &d.indicator_frames),
                ("indicator_requests", &d.indicator_requests),
                ("indicator_atlases", &d.indicator_atlases),
                ("indicator_uploads", &d.indicator_uploads),
                ("indicator_copies", &d.indicator_copies),
                ("track_listings", &d.track_listings),
                ("track_pages", &d.track_pages),
                ("track_page_rows", &d.track_page_rows),
                ("missing_title_cells", &d.missing_title_cells),
                ("visual_updates", &d.visual_updates),
                ("visual_paints", &d.visual_paints),
                ("visual_paint_max_us", &d.visual_paint_us),
                ("texture_bytes", &d.texture_bytes),
                ("fft_max_us", &d.fft_us),
                ("spectrum_updates", &d.spectrum_updates),
                ("spectrum_paints", &d.spectrum_paints),
                ("spectrum_paint_max_us", &d.spectrum_paint_us),
                ("publish_to_paint_max_us", &d.publish_to_paint_us),
                ("navigations", &d.navigations),
                ("navigation_to_rows_max_us", &d.navigation_to_rows_us),
                ("search_first_max_us", &d.search_first_us),
                ("search_complete_max_us", &d.search_complete_us),
                ("search_selection_max_us", &d.search_selection_us),
                ("browser_render_max_us", &d.browser_render_us),
                ("foreground_lag_max_us", &d.foreground_lag_us),
            ];
            let mut out = std::io::BufWriter::new(&mut out);
            write!(out, "ms")?;
            for (name, _) in columns {
                write!(out, ",{name}")?;
            }
            writeln!(out)?;
            for _ in 0..1800 {
                std::thread::sleep(Duration::from_secs(1));
                write!(out, "{}", start.elapsed().as_millis())?;
                for (_, value) in columns {
                    write!(out, ",{}", value.swap(0, Relaxed))?;
                }
                writeln!(out)?;
                out.flush()?;
            }
            std::io::Result::Ok(())
        });
}
pub struct Timer(Instant, &'static AtomicU64);
impl Timer {
    pub fn measure(counter: impl FnOnce(&'static Counters) -> &'static AtomicU64) -> Option<Self> {
        get().map(|d| Self(Instant::now(), counter(d)))
    }
}
impl Drop for Timer {
    fn drop(&mut self) {
        self.1
            .fetch_max(self.0.elapsed().as_micros() as u64, Relaxed);
    }
}

/// Times one Music Browser from the start of a navigation or view change
/// to the first render that lists rows for it.
#[derive(Default)]
pub struct NavigationTrace(std::cell::Cell<Option<Instant>>);
impl NavigationTrace {
    pub fn begin(&self) {
        if get().is_some() {
            self.0.set(Some(Instant::now()));
        }
    }
    pub fn rows(&self, rows: usize) {
        if rows == 0 {
            return;
        }
        if let (Some(d), Some(at)) = (get(), self.0.take()) {
            d.navigations.fetch_add(1, Relaxed);
            d.navigation_to_rows_us
                .fetch_max(at.elapsed().as_micros() as u64, Relaxed);
        }
    }
}

#[derive(Default)]
pub struct ViewTrace {
    pub request: std::cell::Cell<Option<Instant>>,
    pub first_paint: std::cell::Cell<Option<Instant>>,
    pub switch: std::cell::Cell<Option<(Instant, bool)>>,
}
impl ViewTrace {
    pub fn painted(&self) {
        if let Some(d) = get() {
            if let Some((at, disc)) = self.switch.take() {
                let counter = if disc { &d.disc_paint } else { &d.track_paint };
                counter.fetch_max(at.elapsed().as_micros() as u64, Relaxed);
            }
            if let Some(at) = self.first_paint.take() {
                d.first_paint
                    .fetch_max(at.elapsed().as_micros() as u64, Relaxed);
            }
        }
    }
}

/// Input to native prepaint, sampled only when a trace is active.
#[derive(Default)]
pub struct SearchTrace {
    first: std::cell::Cell<Option<Instant>>,
    complete: std::cell::Cell<Option<Instant>>,
    selection: std::cell::Cell<Option<Instant>>,
}
impl SearchTrace {
    pub fn query(&self) {
        let start = get().map(|_| Instant::now());
        self.first.set(start);
        self.complete.set(start);
        self.selection.set(None);
    }
    pub fn key(&self) {
        self.selection.set(get().map(|_| Instant::now()));
    }
    pub fn painted(&self, has_rows: bool, complete: bool) {
        if let Some(d) = get() {
            for (ready, clock, counter) in [
                (has_rows, &self.first, &d.search_first_us),
                (complete, &self.complete, &d.search_complete_us),
                (has_rows, &self.selection, &d.search_selection_us),
            ] {
                if ready && let Some(start) = clock.take() {
                    counter.fetch_max(start.elapsed().as_micros() as u64, Relaxed);
                }
            }
        }
    }
}
