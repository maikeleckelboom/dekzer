//! Dekzer's audio engine, without an interface: the transport engine and the
//! queue it plays, the output backend and its callback, routing, the shared
//! clock, scrubbing, the captured output signal and its levels, and the
//! verified source readers that waveform evidence and cue audio decode from.
//! Kira and CPAL are private to this crate.
pub mod capture;
pub mod levels;
pub mod queue;
pub mod queue_edits;
pub mod signal;
pub mod waveform_source;

use crate::queue::{OccurrenceId, Queue, Repeat, Selection};
use anyhow::{Context, Result};
use kira::{
    AudioManager, AudioManagerSettings, Decibels, Tween,
    sound::{
        PlaybackState,
        streaming::{Decoder as StreamDecoder, StreamingSoundData, StreamingSoundHandle},
    },
};
use library_core::library::{DiscContext, Track};
use library_core::listening::{self, End};

use std::{
    io,
    ops::Range,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

mod clock;
mod output;
pub mod prepared;
mod routing;

pub use output::{ActiveOutput, Endpoint};
pub use routing::{OutputPhase, OutputPolicy, OutputStatus};

pub use clock::Position as RendererPosition;
use library_core::playback_reader::PlaybackReader;

pub mod scrub;
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub track: Option<Arc<Track>>,
    /// The queue entry that is playing, which tells two copies of a track apart.
    pub entry: Option<OccurrenceId>,
    pub source_revision: Option<library_core::cache::Stamp>,
    pub source_object: Option<library_core::store::NativeFile>,
    pub position: f64,
    pub duration: f64,
    /// Catalog time is suitable for display before the reader resolves the selected interval.
    duration_advisory: bool,
    /// Transport intent. A disconnected endpoint can leave this set.
    pub playing: bool,
    pub output_advancing: bool,
    pub output: Arc<OutputStatus>,
    pub previous: bool,
    pub next: bool,
    pub error: Option<String>,
    pub skipped: Option<(OccurrenceId, String)>,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub queue_revision: u64,
    /// Preparation ticket processed by the transport, including rejected seeks.
    pub settled_preparation: u64,
    occurrence_revision: u64,
    seek_revision: u64,
    pub presentation: Option<Presentation>,
    pub scrub: Option<ScrubPosition>,
    pub scrub_error: Option<(u64, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrubPosition {
    pub id: u64,
    pub frame: f64,
    pub was_playing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaybackIdentity {
    entry: OccurrenceId,
    occurrence: u64,
    seek: u64,
    voice: Option<u64>,
    queue: u64,
}

impl PlaybackIdentity {
    pub fn entry_id(self) -> OccurrenceId {
        self.entry
    }

    pub fn same_occurrence(self, other: Self) -> bool {
        self.entry == other.entry && self.occurrence == other.occurrence
    }

    pub fn same_queue_occurrence(self, other: Self) -> bool {
        self.same_occurrence(other) && self.queue == other.queue
    }

    /// A queue occurrence preserves position across pause or output recovery.
    /// Adjacent CUE occurrences can also continue on the same physical voice.
    pub fn continues(self, previous: Self) -> bool {
        self.seek == previous.seek
            && (self.occurrence == previous.occurrence
                || (self.voice.is_some() && self.voice == previous.voice))
    }
}

#[derive(Clone, Debug)]
pub struct Presentation {
    id: u64,
    origin: usize,
    limit: usize,
    clock: Arc<clock::Clock>,
}

impl PartialEq for Presentation {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.limit == other.limit
    }
}

impl Presentation {
    pub fn position(&self, at: Instant) -> Option<RendererPosition> {
        let mut position = self.clock.position(at)?;
        position.frame = (position.frame + self.origin as f64).min(self.limit as f64);
        position.advancing &= position.frame < self.limit as f64;
        Some(position)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaveSeekAnchor {
    pub identity: PlaybackIdentity,
    pub source: Arc<library_core::timeline::Source>,
    pub playable: Range<usize>,
    pub sheet: Option<(std::path::PathBuf, library_core::cache::Revision)>,
}

/// An explicit seek within the active Track's authored program. The
/// program, not the queue, defines where a listener may go; the transport
/// reconciles the queue only when the destination is committed.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgramSeek {
    /// Consecutive overview releases awaiting the same UI reconciliation.
    pub overview_series: Option<u64>,
    pub marker: Option<MarkerSeek>,
    /// The queue entry that was active when the seek was requested.
    pub origin: OccurrenceId,
    /// Every chapter of the program in authored order.
    pub program: library_core::library::TrackList,
    /// The destination's index in `program`.
    pub chapter: usize,
    pub source_revision: library_core::cache::Stamp,
    pub sheet_revision: Option<library_core::cache::Stamp>,
    /// Destination position from the chapter's start, and its length.
    pub seconds: f64,
    pub duration: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MarkerSeek {
    pub identity: PlaybackIdentity,
    /// Captured before asynchronous media verification.
    pub preparation: u64,
    /// Keep verified media open through queue reconciliation and voice creation.
    pub audio: CueAudio,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CueAudio {
    Verified(library_core::store::markers::MarkerLease),
    Prepared(Arc<prepared::Region>),
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum TransportState {
    Playing,
    Waiting,
    Paused,
    Scrubbing,
    Finished,
    Stopped,
}
impl Status {
    pub fn playback_identity(&self) -> Option<PlaybackIdentity> {
        Some(PlaybackIdentity {
            entry: self.entry?,
            occurrence: self.occurrence_revision,
            seek: self.seek_revision,
            voice: self.presentation.as_ref().map(|clock| clock.id),
            queue: self.queue_revision,
        })
    }

    fn at_end(&self) -> bool {
        !self.duration_advisory && self.duration > 0. && self.position >= self.duration
    }

    pub fn playback_state(&self) -> TransportState {
        if self.scrub.is_some() {
            TransportState::Scrubbing
        } else if self.playing && self.output.active.is_none() {
            TransportState::Waiting
        } else if self.playing {
            TransportState::Playing
        } else if self.error.is_some() {
            TransportState::Stopped
        } else if self.at_end() {
            TransportState::Finished
        } else if self.source_revision.is_some() || self.position > 0. {
            TransportState::Paused
        } else {
            TransportState::Stopped
        }
    }
}

/// A position in the current track as a fraction of its duration. Seeking
/// clamps it to the track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fraction(pub f64);

/// A position in the current track, in seconds from its start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seconds(pub f64);

/// Every control path — the window, the tray, media keys — sends these to
/// the one transport, so they can never disagree about what is playing.
pub enum Command {
    /// Replace the queue with these tracks and play from the index.
    Play(Selection, usize),
    PlayDisc {
        tracks: library_core::library::TrackList,
        from_chapter: Option<usize>,
    },
    PlayList(Selection, bool),
    Toggle,
    SetPlaying(bool),
    Stop,
    /// Seek to a fraction of the current track.
    Seek(Fraction),
    /// Seek to a time within the current track.
    SeekTo(Seconds),
    BeginWaveScrub(Arc<scrub::Gesture>),
    SeekProgram(Box<ProgramSeek>),
    Step(i8),
    Volume(f32),
    SelectOutput(OutputPolicy),
    RetryOutput,
    Jump(OccurrenceId),
    PlayNext(Selection),
    Enqueue(Selection),
    Remove(Vec<OccurrenceId>),
    MoveUpcoming(OccurrenceId, Option<OccurrenceId>),
    ScheduleNext(OccurrenceId),
    ContinueDisc(OccurrenceId, library_core::library::TrackList, DiscContext),
    ClearUpcoming,
    ClearHistory,
    Shuffle(bool),
    Repeat(Repeat),
    EditQueue(
        Box<Command>,
        async_channel::Sender<Result<Option<crate::queue_edits::QueueChange>>>,
    ),
    ReplayQueue(
        Arc<crate::queue_edits::QueueChange>,
        library_core::store::Direction,
        async_channel::Sender<Result<()>>,
    ),
    /// Bring back a saved queue, paused at the saved position.
    Restore(Box<Queue>, f64),
    Snapshot(mpsc::SyncSender<Option<crate::queue::SavedQueue>>),
    FinishListening(mpsc::SyncSender<()>),
    EraseListening(Option<i64>, async_channel::Sender<Result<()>>),
}

impl Command {
    pub fn queue_edit_label(&self) -> Option<&'static str> {
        Some(match self {
            Self::PlayNext(_) => "Queue Next",
            Self::Enqueue(_) => "Add to Queue",
            Self::MoveUpcoming(..) | Self::ScheduleNext(_) => "Move Queue Entry",
            Self::Remove(_) => "Remove from Queue",
            Self::ClearUpcoming => "Clear Up Next",
            Self::ClearHistory => "Clear Queue History",
            Self::Repeat(_) => "Change Repeat",
            Self::Shuffle(_) => "Change Shuffle",
            Self::ContinueDisc(..) => "Continue Disc",
            _ => return None,
        })
    }

    fn interrupts_preparation(&self) -> bool {
        self.supersedes_play()
            || matches!(
                self,
                Self::Seek(_)
                    | Self::SeekTo(_)
                    | Self::SeekProgram(_)
                    | Self::SelectOutput(_)
                    | Self::RetryOutput
            )
    }

    fn supersedes_play(&self) -> bool {
        matches!(
            self,
            Self::Play(..)
                | Self::PlayDisc { .. }
                | Self::PlayList(..)
                | Self::Toggle
                | Self::SetPlaying(_)
                | Self::Jump(_)
                | Self::Stop
                | Self::FinishListening(_)
                | Self::Step(_)
                | Self::Restore(..)
        )
    }
}

struct Shared {
    status: Status,
    queue: Arc<Queue>,
}

/// Only adjacent seeks (or adjacent volume changes) may replace each other.
/// A transport or queue action seals the preceding slot, preserving FIFO order.
type Slot = Arc<CommandSlot>;

#[derive(PartialEq)]
enum Coalescing {
    Output,
    Volume(Option<OccurrenceId>),
    Seek(Option<OccurrenceId>),
    Program(
        Option<OccurrenceId>,
        OccurrenceId,
        library_core::library::TrackList,
    ),
}

struct CommandSlot {
    pending: Mutex<Option<Pending>>,
    coalescing: Option<Coalescing>,
    superseded: AtomicBool,
}
impl CommandSlot {
    fn new(pending: Pending, coalescing: Option<Coalescing>) -> Slot {
        Arc::new(Self {
            pending: Mutex::new(Some(pending)),
            coalescing,
            superseded: AtomicBool::new(false),
        })
    }

    fn is_seek(&self) -> bool {
        matches!(
            self.coalescing,
            Some(Coalescing::Seek(_) | Coalescing::Program(..))
        )
    }
}

struct Pending {
    preparation: u64,
    command: Command,
    entry: Option<OccurrenceId>,
}
impl Pending {
    fn coalescing(&self) -> Option<Coalescing> {
        Some(match &self.command {
            Command::SelectOutput(_) => Coalescing::Output,
            Command::Volume(_) => Coalescing::Volume(self.entry),
            Command::Seek(_) | Command::SeekTo(_) => Coalescing::Seek(self.entry),
            Command::SeekProgram(seek) => {
                Coalescing::Program(self.entry, seek.origin, seek.program.clone())
            }
            _ => return None,
        })
    }
    fn applies_to(&self, entry: Option<OccurrenceId>) -> bool {
        !matches!(
            self.command,
            Command::Seek(_) | Command::SeekTo(_) | Command::SeekProgram(_)
        ) || self.entry == entry
    }
}

#[derive(Clone)]
pub struct Commands {
    preparation: library_core::store::Ticket,
    pub play_request: library_core::store::Ticket,
    shutdown: Arc<Shutdown>,
    pub scrub_control: Arc<scrub::Control>,
    // None wakes the receiver for shutdown, including while idle.
    tx: mpsc::SyncSender<Option<Slot>>,
    tail: Arc<Mutex<std::sync::Weak<CommandSlot>>>,
    shared: Arc<Mutex<Shared>>,
}
#[derive(Default)]
struct Shutdown {
    saving: AtomicBool,
    requested: AtomicBool,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Commands {
    pub fn preparation_revision(&self) -> u64 {
        self.preparation.current()
    }

    pub fn position_is_current(&self, identity: PlaybackIdentity, revision: u64) -> bool {
        self.preparation.is_current(revision)
            && self.shared.lock().unwrap().status.playback_identity() == Some(identity)
    }

    /// Called off the UI thread after the workspace save has succeeded.
    pub fn shutdown(&self) {
        self.request_shutdown();
        let thread = self.shutdown.thread.lock().unwrap().take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }

    fn request_shutdown(&self) {
        self.shutdown.requested.store(true, Ordering::Release);
        self.preparation.next();
        // A full channel already wakes the consumer. Never block Drop behind it.
        let _ = self.tx.try_send(None);
    }

    pub fn finish_listening(&self) -> Result<()> {
        let (send, receive) = mpsc::sync_channel(1);
        self.send(Command::FinishListening(send))?;
        receive
            .recv_timeout(Duration::from_secs(5))
            .context("Playback did not finish saving")?;
        Ok(())
    }

    fn channel(
        shared: Arc<Mutex<Shared>>,
        capacity: usize,
    ) -> (Self, mpsc::Receiver<Option<Slot>>) {
        let (tx, rx) = mpsc::sync_channel(capacity);
        (
            Self {
                tx,
                shared,
                preparation: Default::default(),
                play_request: Default::default(),
                shutdown: Default::default(),
                scrub_control: Arc::default(),
                tail: Default::default(),
            },
            rx,
        )
    }
    // Called on the shutdown worker. FIFO puts the receipt after all commands
    // accepted before Quit, even if the UI has not received their notifications.
    pub fn snapshot(&self) -> Result<Option<crate::queue::SavedQueue>> {
        self.capture_queue(false)
    }

    pub fn snapshot_for_exit(&self) -> Result<Option<crate::queue::SavedQueue>> {
        self.capture_queue(true)
    }

    pub fn resume_after_save_failure(&self) {
        self.shutdown.saving.store(false, Ordering::Release);
    }

    fn capture_queue(&self, closing: bool) -> Result<Option<crate::queue::SavedQueue>> {
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let mut tail = self.tail.lock().unwrap();
            if closing {
                self.shutdown.saving.store(true, Ordering::Release);
            }
            let slot = CommandSlot::new(
                Pending {
                    preparation: self.preparation.next(),
                    command: Command::Snapshot(tx),
                    entry: None,
                },
                None,
            );
            self.tx
                .send(Some(slot))
                .map_err(|_| anyhow::anyhow!("The playback queue could not be saved."))?;
            *tail = Default::default();
        }
        Ok(rx.recv()?)
    }
    pub fn send(&self, command: Command) -> Result<()> {
        let entry = self.shared.lock().unwrap().status.entry;
        self.send_for(command, entry)
    }
    fn send_for(&self, command: Command, entry: Option<OccurrenceId>) -> Result<()> {
        self.enqueue(command, entry, None).map(|_| ())
    }
    pub fn play_if_current(&self, command: Command, generation: u64) -> Result<bool> {
        self.enqueue(command, None, Some(generation))
            .map(|accepted| accepted.is_some())
    }
    fn enqueue(
        &self,
        command: Command,
        entry: Option<OccurrenceId>,
        generation: Option<u64>,
    ) -> Result<Option<u64>> {
        let marker = match &command {
            Command::SeekProgram(seek) => seek.marker.as_ref(),
            _ => None,
        };
        let prepared = marker.is_some_and(|m| matches!(m.audio, CueAudio::Prepared(_)));
        let busy = || anyhow::anyhow!("Playback controls are busy. Try the action again.");
        let mut tail = if prepared {
            self.tail.try_lock().map_err(|_| busy())?
        } else {
            self.tail.lock().unwrap()
        };
        if generation.is_some_and(|g| !self.play_request.is_current(g)) {
            return Ok(None);
        }
        anyhow::ensure!(
            !self.shutdown.requested.load(Ordering::Acquire)
                && (!self.shutdown.saving.load(Ordering::Acquire)
                    || matches!(command, Command::FinishListening(_))),
            "Playback is closing"
        );
        if let Some(marker) = marker {
            let shared = if prepared {
                self.shared.try_lock().map_err(|_| busy())?
            } else {
                self.shared.lock().unwrap()
            };
            if !self.preparation.is_current(marker.preparation)
                || shared.status.playback_identity() != Some(marker.identity)
            {
                return Ok(None);
            }
        }
        let supersedes = command.supersedes_play();
        let interrupts = command.interrupts_preparation();
        let mut pending = Pending {
            preparation: self.preparation.current(),
            command,
            entry,
        };
        let coalescing = pending.coalescing();
        let previous = tail
            .upgrade()
            .filter(|s| coalescing.is_some() && s.coalescing == coalescing);
        if let Some(slot) = &previous
            && let Some(mut last) = if prepared {
                slot.pending.try_lock().ok()
            } else {
                Some(slot.pending.lock().unwrap())
            }
            && last.is_some()
        {
            if interrupts {
                pending.preparation = self.preparation.next();
            }
            let ticket = pending.preparation;
            *last = Some(pending);
            return Ok(Some(ticket));
        }
        let slot = CommandSlot::new(pending, coalescing);
        let mut accepted = slot.pending.lock().unwrap();
        self.tx.try_send(Some(slot.clone())).map_err(|e| match e {
            mpsc::TrySendError::Full(_) => {
                anyhow::anyhow!("Playback controls are busy. Try the action again.")
            }
            mpsc::TrySendError::Disconnected(_) => {
                anyhow::anyhow!("Playback controls are unavailable.")
            }
        })?;
        if interrupts {
            accepted.as_mut().unwrap().preparation = self.preparation.next();
        }
        if let Some(previous) = previous.filter(|s| s.is_seek()) {
            // The consumer already took this adjacent seek. Interrupt its
            // worker preparation only after the replacement has a FIFO slot.
            previous.superseded.store(true, Ordering::Release);
        }
        *tail = Arc::downgrade(&slot);
        if supersedes {
            self.play_request.next();
        }
        Ok(Some(accepted.as_ref().unwrap().preparation))
    }
}
pub struct Transport {
    pub signal: crate::signal::SignalMonitor,
    tx: Commands,
    latest: Arc<Mutex<Shared>>,
    quiet: Arc<AtomicBool>,
    pub changed: async_channel::Receiver<()>,
}
impl Drop for Transport {
    fn drop(&mut self) {
        self.tx.request_shutdown();
    }
}

impl Transport {
    #[cfg(any(test, feature = "test-support"))]
    pub fn new(
        volume: f32,
        listening: Option<listening::Writer>,
        analysis_pressure: Option<analysis_core::Pressure>,
    ) -> Self {
        Self::with_output(
            volume,
            listening,
            analysis_pressure,
            OutputPolicy::SystemDefault,
        )
    }

    pub fn with_output(
        volume: f32,
        listening: Option<listening::Writer>,
        analysis_pressure: Option<analysis_core::Pressure>,
        policy: OutputPolicy,
    ) -> Self {
        let initial = Status {
            output: Arc::new(OutputStatus {
                policy,
                ..Default::default()
            }),
            ..Default::default()
        };
        let latest = Arc::new(Mutex::new(Shared {
            status: initial.clone(),
            queue: Arc::default(),
        }));
        let (tx, rx) = Commands::channel(latest.clone(), 64);
        let preparation = tx.preparation.clone();
        let scrub_control = tx.scrub_control.clone();
        let shared = latest.clone();
        let signal = crate::signal::SignalMonitor::default();
        let monitor = signal.clone();
        let quiet = Arc::new(AtomicBool::new(false));
        let is_quiet = quiet.clone();
        let (wake, changed) = async_channel::bounded(1);
        let shutdown = tx.shutdown.clone();
        let thread = std::thread::Builder::new()
            .name("dekzer-transport".into())
            .spawn(move || {
                let mut engine = Engine {
                    analysis_pressure,
                    status: initial,
                    routes: Some(routing::Routing::spawn()),
                    volume,
                    preparation,
                    signal: monitor,
                    listening,
                    scrub_control,
                    ..Default::default()
                };
                let mut published = 0;
                let interval = Duration::from_millis(40);
                let mut next_tick = std::time::Instant::now() + interval;
                while !shutdown.requested.load(Ordering::Acquire) {
                    let scrubbing = engine.scrubbing.is_some();
                    let interval = if scrubbing {
                        Duration::from_millis(8)
                    } else {
                        interval
                    };
                    next_tick = next_tick.min(Instant::now() + interval);
                    let ticking = engine.status.playing || engine.pause_checkpoint || scrubbing;
                    let wait = if ticking {
                        next_tick.saturating_duration_since(Instant::now())
                    } else {
                        engine.route_wait()
                    };
                    let command = if ticking && !engine.retry_next && wait.is_zero() {
                        None
                    } else {
                        let sample = engine.pressure_interval(wait);
                        match rx.recv_timeout(sample) {
                            Ok(None) => break,
                            Ok(Some(_)) if shutdown.requested.load(Ordering::Acquire) => break,
                            Ok(Some(slot)) => Some(slot),
                            Err(mpsc::RecvTimeoutError::Timeout) if sample < wait => {
                                engine.update_decode_pressure();
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => None,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    };
                    let mut scrub_admission = false;
                    let result = match command {
                        Some(slot) => {
                            let pending = slot
                                .pending
                                .lock()
                                .unwrap()
                                .take()
                                .expect("one transport consumer");
                            scrub_admission =
                                matches!(&pending.command, Command::BeginWaveScrub(_));
                            engine.preparation_generation = pending.preparation;
                            engine.seeking = slot.is_seek().then_some(slot);
                            let result = engine.apply_pending(pending);
                            engine.status.settled_preparation = engine.preparation_generation;
                            engine.seeking = None;
                            result
                        }
                        None => {
                            next_tick = std::time::Instant::now() + interval;
                            engine.tick()
                        }
                    };
                    if let Err(error) = result {
                        engine.retry_next = false;
                        engine.end_voice(End::SourceFailed);
                        engine.status.error = Some(format!("{error:#}"));
                    }
                    engine.update_decode_pressure();
                    engine.refresh_flags();
                    let mut s = shared.lock().unwrap();
                    if s.status != engine.status {
                        // While the window is hidden, only changes other than
                        // the advancing position wake the interface.
                        let significant = {
                            let mut a = s.status.clone();
                            a.position = engine.status.position;
                            a != engine.status
                        };
                        s.status.clone_from(&engine.status);
                        if published != engine.queue.revision {
                            published = engine.queue.revision;
                            s.queue = Arc::new(engine.queue.clone());
                        }
                        if significant || !is_quiet.load(Ordering::Relaxed) {
                            let _ = wake.try_send(());
                        }
                    } else if scrub_admission {
                        let _ = wake.try_send(());
                    }
                }
                engine.end_voice(End::Shutdown);
            })
            .expect("transport thread");
        *tx.shutdown.thread.lock().unwrap() = Some(thread);
        Self {
            tx,
            signal,
            latest,
            quiet,
            changed,
        }
    }
    pub fn send(&self, command: Command, entry: Option<OccurrenceId>) -> Result<()> {
        self.tx.send_for(command, entry)
    }
    pub fn send_marker(&self, seek: Box<ProgramSeek>) -> Result<bool> {
        let origin = seek.origin;
        Ok(self
            .tx
            .enqueue(Command::SeekProgram(seek), Some(origin), None)?
            .is_some())
    }
    pub fn send_overview_seek(&self, command: Command, entry: Option<OccurrenceId>) -> Result<u64> {
        self.tx
            .enqueue(command, entry, None)?
            .context("Overview seek was superseded")
    }

    pub fn preparation_revision(&self) -> u64 {
        self.tx.preparation_revision()
    }
    pub fn sender(&self) -> Commands {
        self.tx.clone()
    }
    pub fn state(&self) -> (Status, Arc<Queue>) {
        let shared = self.latest.lock().unwrap();
        (shared.status.clone(), shared.queue.clone())
    }
    /// Stops position-only updates from waking the interface.
    pub fn set_quiet(&self, quiet: bool) {
        self.quiet.store(quiet, Ordering::Relaxed);
    }
}

/// A CUE chapter decoded by the running voice, and where it starts in it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Chapter {
    id: OccurrenceId,
    offset: f64,
}

/// Only errors carrying this context are eligible for automatic skipping.
#[derive(Debug)]
struct SourceFailure(String);

impl std::fmt::Display for SourceFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cannot play {}", self.0)
    }
}

struct OverviewCommit {
    series: u64,
    identity: PlaybackIdentity,
    program: library_core::library::TrackList,
}

#[derive(Default)]
struct Engine {
    last_overview: Option<OverviewCommit>,
    analysis_pressure: Option<analysis_core::Pressure>,
    decode_pressure: Option<analysis_core::PressureHold>,
    preparation: library_core::store::Ticket,
    preparation_generation: u64,
    seeking: Option<Slot>,
    signal: crate::signal::SignalMonitor,
    device: Option<AudioManager<output::OutputBackend>>,
    routes: Option<routing::Routing>,
    activity: Option<(u64, usize, Instant)>,
    voice: Option<OutputVoice>,
    scrub_control: Arc<scrub::Control>,
    scrub_output: Option<scrub::Output>,
    prepared_output: Option<prepared::Output>,
    scrubbing: Option<ActiveScrub>,
    listening: Option<listening::Writer>,
    credit: Option<VoiceCredit>,
    occurrence: Option<(OccurrenceId, listening::Occurrence)>,
    suppressed_entry: Option<OccurrenceId>,
    pause_checkpoint: bool,
    queue: Queue,
    /// Consecutive chapters of one disc image share a decoder.
    group: Vec<Chapter>,
    chapter: usize,
    rate: u32,
    /// Where the group ends in the decoder, earlier than `length` when the
    /// queue changed after the group was opened.
    limit: f64,
    length: f64,
    /// Last authored tick opened by this decoder, or EOF.
    decoder_end: Option<u64>,
    // Only populated while tracing. Compare consecutive ticks on the same
    // advancing voice, including contiguous CUE chapter boundaries.
    position_probe: Option<(std::time::Instant, f64)>,
    discarded_errors: u64,
    consecutive_failures: usize,
    retry_next: bool,
    deferred_voice: Option<(OccurrenceId, f64, Option<Tween>)>,
    volume: f32,
    status: Status,
    voice_id: u64,
}

struct ActiveScrub {
    gesture: Arc<scrub::Gesture>,
    updated: Instant,
}

const RENDERING: u8 = 1;
const CLOSED: u8 = 2;

const PAUSE: u8 = 1;
const RESUME: u8 = 2;
const PROGRESS_BLOCKS: usize = 8192;

#[derive(Default)]
struct OutputState {
    gate: AtomicU8,
    command: AtomicU8,
    volume: AtomicU32,
    settle_gain: AtomicBool,
    state: AtomicU8,
    cursor: AtomicUsize,
    // The actual contiguous decoded extent, including the voice's seek origin.
    decoded: AtomicUsize,
    decode_failed: AtomicBool,
    #[cfg(test)]
    decoder_finished: (Mutex<bool>, std::sync::Condvar),
    error: Mutex<Option<io::Error>>,
}

impl OutputState {
    fn publish_cursor(
        &self,
        frame: usize,
        progress: Option<(&mut rtrb::Producer<RenderProgress>, RenderProgress)>,
        #[cfg(test)] before_cursor: impl FnOnce(),
    ) {
        if let Some((queue, block)) = progress {
            let _ = queue.push(block);
        }
        // A reader may see the ring entry early. The cursor commits the
        // boundary for both the playhead and listening accounting.
        #[cfg(test)]
        before_cursor();
        self.cursor.store(frame, Ordering::Release);
    }
}

struct OutputVoice {
    state: Arc<OutputState>,
    rate: f64,
    clock: Arc<clock::Clock>,
    #[cfg(all(windows, feature = "qualification"))]
    trace: Option<rtrb::Consumer<diagnostics::AudioStage>>,
}

impl OutputVoice {
    fn position(&self) -> f64 {
        self.state.cursor.load(Ordering::Acquire) as f64 / self.rate
    }
    fn state(&self) -> PlaybackState {
        match self.state.state.load(Ordering::Acquire) {
            n if n == PlaybackState::Stopped as u8 => PlaybackState::Stopped,
            n if n == PlaybackState::Paused as u8 => PlaybackState::Paused,
            n if n == PlaybackState::Pausing as u8 => PlaybackState::Pausing,
            n if n == PlaybackState::Resuming as u8 => PlaybackState::Resuming,
            n if n == PlaybackState::WaitingToResume as u8 => PlaybackState::WaitingToResume,
            _ => PlaybackState::Playing,
        }
    }
    fn pop_error(&self) -> Option<io::Error> {
        self.state.error.lock().unwrap().take()
    }
}

impl Drop for OutputVoice {
    fn drop(&mut self) {
        self.state.gate.fetch_or(CLOSED, Ordering::AcqRel);
    }
}

/// Kira's frame for a decoded stereo frame. Conversion happens once, where
/// decoded audio enters the renderer's buffers.
fn kira_frame(frame: media_core::StereoFrame) -> kira::Frame {
    kira::Frame::new(frame.left, frame.right)
}

struct ObservedDecoder {
    reader: PlaybackReader,
    state: Arc<OutputState>,
    cursor: usize,
    priming: Option<(usize, mpsc::SyncSender<()>)>,
    failed: bool,
}

impl StreamDecoder for ObservedDecoder {
    type Error = io::Error;

    fn sample_rate(&self) -> u32 {
        self.reader.sample_rate()
    }
    fn num_frames(&self) -> usize {
        self.reader.frames()
    }
    fn seek(&mut self, start: usize) -> io::Result<usize> {
        self.cursor = self.reader.seek_while(start, &|| {
            self.state.gate.load(Ordering::Acquire) & CLOSED == 0
        })?;
        self.state.decoded.store(self.cursor, Ordering::Release);
        Ok(self.cursor)
    }
    fn decode(&mut self) -> io::Result<Vec<kira::Frame>> {
        if self.failed {
            // Kira's scheduler can retry until its renderer observes the
            // failure. The failed voice cannot recover or busy-loop on I/O.
            std::thread::sleep(Duration::from_millis(1));
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        // A subsequent request means the scheduler already transferred
        // the earlier block into its render ring. No renderer-side wait.
        if self
            .priming
            .as_ref()
            .is_some_and(|(target, _)| self.cursor >= *target)
            && let Some((_, ready)) = self.priming.take()
        {
            let _ = ready.try_send(());
        }
        match self.reader.decode_while(
            &|| self.state.gate.load(Ordering::Acquire) & CLOSED == 0,
            kira_frame,
        ) {
            Ok(frames) => {
                self.cursor += frames.len();
                self.state.decoded.store(self.cursor, Ordering::Release);
                Ok(frames)
            }
            Err(error) => {
                self.priming = None;
                self.failed = true;
                self.state.decode_failed.store(true, Ordering::Release);
                *self.state.error.lock().unwrap() =
                    Some(io::Error::new(error.kind(), error.to_string()));
                Err(error)
            }
        }
    }
}

#[derive(Clone, Copy)]
struct RenderProgress {
    from: i64,
    to: i64,
    at: i64,
}

/// A voice has one immutable source timeline. Only this sound reads the
/// Kira handle on the renderer thread. The transport uses atomics in both
/// directions and a preallocated SPSC queue for timestamped progress.
struct ObservedSound {
    inner: Box<dyn kira::sound::Sound>,
    handle: StreamingSoundHandle<io::Error>,
    state: Arc<OutputState>,
    rate: f64,
    frames: usize,
    volume: u32,
    settle_gain: bool,
    cursor: i64,
    clock: Arc<clock::Clock>,
    timing: clock::Writer,
    rendered: f64,
    progress: Option<rtrb::Producer<RenderProgress>>,
    #[cfg(all(windows, feature = "qualification"))]
    trace: Option<diagnostics::AudioTrace>,
}

impl kira::sound::Sound for ObservedSound {
    fn on_start_processing(&mut self) {
        self.timing.begin(&self.clock, Instant::now());
        #[cfg(all(windows, feature = "qualification"))]
        if let Some(trace) = &mut self.trace {
            trace.callback(self.rendered);
        }
        match self.state.command.swap(0, Ordering::AcqRel) {
            PAUSE => self.handle.pause(Tween::default()),
            RESUME => self.handle.resume(Tween::default()),
            _ => {}
        }
        let settle = self.state.settle_gain.swap(false, Ordering::AcqRel);
        let volume = self.state.volume.load(Ordering::Acquire);
        if settle || volume != self.volume {
            self.volume = volume;
            let mut tween = Tween::default();
            if settle {
                self.settle_gain = true;
                // A fader ramp parked on an offline endpoint may be minutes
                // old. Start the new endpoint at the session's current level.
                tween.duration = Duration::ZERO;
            }
            self.handle.set_volume(db(f32::from_bits(volume)), tween);
        }
        self.inner.on_start_processing();
    }

    fn process(&mut self, out: &mut [kira::Frame], dt: f64, info: &kira::info::Info) {
        if self
            .state
            .gate
            .compare_exchange(0, RENDERING, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            out.fill(kira::Frame::ZERO);
            return;
        }
        let at = self.progress.as_ref().map(|_| listening::timestamp());
        let was_finished = self.inner.finished();
        if std::mem::take(&mut self.settle_gain) {
            // Kira interpolates from the previous gain over the first chunk
            // even for a zero-duration command. Advance only its parameter
            // boundary before rendering any source frames on the new route.
            self.inner.process(&mut [], dt, info);
        }
        self.inner.process(out, dt, info);
        self.inner.on_start_processing();
        let frames = self.state.decoded.load(Ordering::Acquire);
        let state = self.handle.state();
        let rendered = (self.handle.position() * self.rate).min(frames as f64);
        // Kira's position can stay at the previous ring cursor after it drains
        // the last block. The immutable voice has no Kira stop or seek command.
        // Only a renderer transition to Stopped with every frame decoded
        // proves that the ring drained naturally.
        let frame = if !was_finished
            && state == PlaybackState::Stopped
            && frames == self.frames
            && !self.state.decode_failed.load(Ordering::Acquire)
        {
            frames
        } else {
            ((rendered + 1e-6).floor() as usize).min(frames)
        };
        let position = position_us(frame as f64 / self.rate);
        if position > self.cursor {
            self.state.publish_cursor(
                frame,
                self.progress.as_mut().zip(at).map(|(queue, at)| {
                    (
                        queue,
                        RenderProgress {
                            from: self.cursor,
                            to: position,
                            at,
                        },
                    )
                }),
                #[cfg(test)]
                || {},
            );
            self.cursor = position;
        }
        let to = rendered.max(frame as f64).max(self.rendered);
        self.timing.rendered(
            &self.clock,
            self.rendered,
            to,
            out.len() as f64 * dt,
            self.rate,
            if state == PlaybackState::Playing {
                // Leave interpolation lookahead to Kira. The presentation
                // cannot predict into output for which the PCM is unavailable.
                frames.saturating_sub(4) as f64
            } else {
                to
            },
        );
        self.rendered = to;
        #[cfg(all(windows, feature = "qualification"))]
        if let Some(trace) = &mut self.trace {
            trace.commit(
                frame,
                frames,
                (state == PlaybackState::Playing).then_some(out.len() as f64 * dt * self.rate),
            );
        }
        self.state.state.store(state as u8, Ordering::Release);
        self.state.gate.fetch_and(!RENDERING, Ordering::Release);
    }

    fn finished(&self) -> bool {
        self.state.gate.load(Ordering::Relaxed) & CLOSED != 0 || self.inner.finished()
    }
}

struct ObservedData {
    reader: PlaybackReader,
    start: usize,
    volume: f32,
    fade_in: Option<Tween>,
    progress: Option<rtrb::Producer<RenderProgress>>,
}

impl kira::sound::SoundData for ObservedData {
    type Error = io::Error;
    type Handle = OutputVoice;

    fn into_sound(self) -> io::Result<(Box<dyn kira::sound::Sound>, Self::Handle)> {
        let rate = f64::from(self.reader.sample_rate());
        let frames = self.reader.frames();
        let cursor = position_us(self.start as f64 / rate);
        let clock = Arc::new(clock::Clock::new(self.start));
        let state = Arc::new(OutputState {
            cursor: AtomicUsize::new(self.start),
            volume: AtomicU32::new(self.volume.to_bits()),
            ..Default::default()
        });
        // A streaming sound becomes eligible for rendering immediately
        // after into_sound returns. Give its scheduler a bounded head start
        // on this transport worker. Prepared cues use their own attack PCM.
        let (primed, ready) = mpsc::sync_channel(1);
        let target = self
            .start
            .saturating_add(((rate / 80.).ceil() as usize).min(8192));
        let data = StreamingSoundData::from_decoder(ObservedDecoder {
            reader: self.reader,
            state: state.clone(),
            cursor: self.start,
            priming: Some((target, primed)),
            failed: false,
        })
        .volume(db(self.volume))
        .fade_in_tween(self.fade_in)
        .start_position(kira::sound::PlaybackPosition::Samples(self.start));
        let (inner, handle) = data.into_sound()?;
        let start = diagnostics::begin_stage();
        let buffered = ready.recv_timeout(Duration::from_millis(5)).is_ok();
        diagnostics::stage(start, "audio_prime", u64::from(buffered), self.start as u64);
        #[cfg(all(windows, feature = "qualification"))]
        let (trace, trace_rx) = diagnostics::AudioTrace::channel().unzip();
        Ok((
            Box::new(ObservedSound {
                inner,
                handle,
                state: state.clone(),
                rate,
                frames,
                volume: self.volume.to_bits(),
                settle_gain: false,
                cursor,
                clock: clock.clone(),
                timing: clock::Writer::default(),
                rendered: self.start as f64,
                progress: self.progress,
                #[cfg(all(windows, feature = "qualification"))]
                trace,
            }),
            OutputVoice {
                state,
                rate,
                clock,
                #[cfg(all(windows, feature = "qualification"))]
                trace: trace_rx,
            },
        ))
    }
}

struct CreditSegment {
    id: OccurrenceId,
    start: i64,
    evidence: listening::Evidence,
}

struct VoiceCredit {
    progress: rtrb::Consumer<RenderProgress>,
    cursor: i64,
    activity_at: i64,
    segments: Vec<CreditSegment>,
}

fn position_us(seconds: f64) -> i64 {
    (seconds * 1_000_000.).round() as i64
}
static SILENT_QUALIFICATION: std::sync::OnceLock<()> = std::sync::OnceLock::new();

pub fn silent_qualification() -> bool {
    SILENT_QUALIFICATION.get().is_some()
}

#[cfg(any(test, feature = "test-support", feature = "qualification"))]
pub fn qualify_silently() {
    SILENT_QUALIFICATION.get_or_init(|| ());
}

fn db(volume: f32) -> Decibels {
    if volume <= 0. {
        Decibels::SILENCE
    } else {
        Decibels(20. * volume.log10())
    }
}
/// Whether `b` continues `a` in the same source file without a gap.
fn contiguous(a: &Track, b: &Track) -> bool {
    a.source == b.source
        && a.cue
            .as_ref()
            .zip(b.cue.as_ref())
            .is_some_and(|(a, b)| a.sheet == b.sheet && a.end_tick == Some(b.start_tick))
}

pub fn scrub_run(
    queue: &Queue,
    source: &library_core::timeline::Source,
) -> Option<(Range<usize>, Range<usize>)> {
    let current = queue.current?;
    let entries = &queue.entries;
    let mut allowed = source.playable(&entries.get(current)?.track)?;
    let mut first = current;
    let mut last = current;
    if queue.repeat != Repeat::One {
        while let Some(previous) = first.checked_sub(1)
            && contiguous(&entries[previous].track, &entries[first].track)
            && let Some(range) = source.playable(&entries[previous].track)
        {
            first = previous;
            allowed.start = range.start;
        }
        while let Some(next) = entries.get(last + 1)
            && contiguous(&entries[last].track, &next.track)
            && let Some(range) = source.playable(&next.track)
        {
            last += 1;
            allowed.end = range.end;
        }
    }
    Some((first..last + 1, allowed))
}

/// The authored chapters around the one spanning `playable` that continue
/// each other in `source`, independent of the queue: their indices in
/// `program` and the source frames they cover.
pub fn program_run(
    program: &[Arc<Track>],
    source: &library_core::timeline::Source,
    playable: &Range<usize>,
) -> Option<(Range<usize>, Range<usize>)> {
    let ranges: Vec<_> = program.iter().map(|track| source.playable(track)).collect();
    let at = ranges
        .iter()
        .position(|range| range.as_ref() == Some(playable))?;
    let joined = |a: usize, b: usize| {
        ranges[a]
            .as_ref()
            .zip(ranges[b].as_ref())
            .is_some_and(|(a, b)| a.end == b.start)
    };
    let mut first = at;
    while first > 0 && joined(first - 1, first) {
        first -= 1;
    }
    let mut last = at;
    while last + 1 < ranges.len() && joined(last, last + 1) {
        last += 1;
    }
    let start = ranges[first].as_ref()?.start;
    let end = ranges[last].as_ref()?.end;
    Some((first..last + 1, start..end))
}

fn cue_start_tick(t: &Track) -> u64 {
    t.cue.as_ref().map_or(0, |d| d.start_tick)
}
impl Engine {
    fn stop_voice(&mut self) {
        self.end_voice(End::Stopped);
    }
    fn end_voice(&mut self, reason: End) {
        self.last_overview = None;
        self.deferred_voice = None;
        self.close_scrub();
        self.detach_voice();
        self.finish_occurrence(reason, listening::timestamp());
        self.suppressed_entry = None;
    }
    fn detach_voice(&mut self) {
        self.retire_voice(false);
    }
    fn retire_voice(&mut self, hold_position: bool) {
        if let Some(voice) = &self.voice {
            let state = &voice.state;
            state.gate.fetch_or(CLOSED, Ordering::AcqRel);
            let deadline = std::time::Instant::now() + Duration::from_millis(40);
            while state.gate.load(Ordering::Acquire) & RENDERING != 0 {
                if std::time::Instant::now() >= deadline {
                    if let Some(writer) = &self.listening {
                        writer.notice(
                            "A stalled audio callback could not finish reporting its final block.",
                        );
                    }
                    break;
                }
                std::thread::yield_now();
            }
            let position = self.credit_output();
            if hold_position {
                self.update_position(position.min(self.limit));
            }
        }
        self.credit = None;
        self.pause_checkpoint = false;
        self.position_probe = None;
        #[cfg(all(windows, feature = "qualification"))]
        self.trace_audio();
        self.voice = None;
        self.decode_pressure = None;
        self.status.presentation = None;
        self.status.output_advancing = false;
        self.activity = None;
        self.status.source_revision = None;
        self.status.source_object = None;
        self.group.clear();
        self.status.playing = false;
    }
    fn finish_occurrence(&mut self, reason: End, at: i64) {
        if let Some((_, occurrence)) = self.occurrence.take()
            && let Some(writer) = &self.listening
        {
            let _ = writer.save(occurrence.finish(at, reason));
        }
    }
    fn flush_occurrence(&mut self) {
        if let Some((id, occurrence)) = &mut self.occurrence
            && let Some(snapshot) = occurrence.checkpoint()
            && let Some(writer) = &self.listening
            && !writer.save(snapshot)
        {
            self.suppressed_entry = Some(*id);
            self.occurrence = None;
        }
    }
    fn credit_output(&mut self) -> f64 {
        let Some(voice) = &self.voice else { return 0. };
        // Use the same completed-block boundary for both the credit and the
        // queue playhead. A block published during a queue edit follows the
        // program effective after that boundary.
        let position = voice.position();
        let cursor = position_us(position);
        let target = cursor.min(position_us(self.limit));
        while let Some(block) = self.credit.as_mut().and_then(|c| {
            let block = *c.progress.peek().ok()?;
            if c.cursor >= target || block.to > cursor {
                return None;
            }
            // A queue edit can restore a previously shortened CUE program.
            // Keep the timestamp until the entire block is eligible.
            if block.to <= target {
                c.progress.pop().unwrap();
            }
            Some(block)
        }) {
            // Overflow can leave a gap before the next recorded block. Place
            // only the missing duration against the nearest available edge.
            let before = block.from.min(target);
            if self.credit.as_ref().is_some_and(|c| c.cursor < before) {
                self.credit_progress(before, block.at - (block.from - before));
            }
            let position = block.to.min(target);
            self.credit_progress(position, block.at + position - block.from);
        }
        // A trailing overflow has no later timing evidence. Extend the last
        // accounted edge by at most the uncredited, committed source advance.
        if let Some(credit) = &self.credit
            && target > credit.cursor
        {
            self.credit_progress(target, credit.activity_at + (target - credit.cursor));
        }
        position
    }
    fn credit_progress(&mut self, position: i64, observed_at: i64) {
        let Some(mut credit) = self.credit.take_if(|credit| position > credit.cursor) else {
            return;
        };
        let end = position_us(self.limit);
        let mut from = (observed_at - (position - credit.cursor)).max(credit.activity_at);
        while credit.cursor < position {
            let ix = credit
                .segments
                .partition_point(|s| s.start <= credit.cursor)
                - 1;
            let segment = &credit.segments[ix];
            let boundary = credit.segments.get(ix + 1).map_or(end, |s| s.start);
            let amount = position.min(boundary) - credit.cursor;
            if self
                .occurrence
                .as_ref()
                .is_some_and(|(id, _)| *id != segment.id)
            {
                self.finish_occurrence(End::Completed, from);
            }
            if self.suppressed_entry != Some(segment.id)
                && let Some(writer) = &self.listening
            {
                if writer.suspended() {
                    self.suppressed_entry = Some(segment.id);
                } else {
                    self.suppressed_entry = None;
                    let (_, occurrence) = self.occurrence.get_or_insert_with(|| {
                        (
                            segment.id,
                            listening::Occurrence::new(segment.evidence.clone(), from),
                        )
                    });
                    let duration = (boundary - segment.start) as f64 / 1_000_000.;
                    if let Some(checkpoint) = occurrence.credit(Some(duration), from, amount)
                        && !writer.save(checkpoint)
                    {
                        self.suppressed_entry = Some(segment.id);
                        self.occurrence = None;
                    }
                }
            }
            credit.cursor += amount;
            from += amount;
        }
        credit.activity_at = from;
        self.credit = Some(credit);
    }
    /// Shows an entry as current without opening the output.
    fn select(&mut self, index: Option<usize>, position: f64) {
        self.queue.set_current(index);
        let entry = self.queue.current_entry();
        self.status.track = entry.map(|e| e.track.clone());
        if self.status.entry != entry.map(|e| e.id) {
            self.status.occurrence_revision += 1;
        }
        self.status.entry = entry.map(|e| e.id);
        let duration = entry.and_then(|e| e.track.duration);
        self.status.duration = duration.unwrap_or(0.);
        self.status.duration_advisory = duration.is_some();
        self.status.position = position.max(0.);
        if entry.is_none() {
            self.status.position = 0.;
        }
        self.status.error = None;
    }
    fn play(&mut self, index: usize, position: f64) -> Result<()> {
        self.end_voice(End::Replaced);
        if self
            .queue
            .entries
            .get(index)
            .is_some_and(|entry| Some(entry.id) == self.status.entry)
        {
            self.status.occurrence_revision += 1;
        }
        self.start_voice(index, position, None)
    }
    fn start_voice(&mut self, index: usize, position: f64, fade_in: Option<Tween>) -> Result<()> {
        self.start_at(index, position, fade_in, None)
    }

    fn start_at(
        &mut self,
        index: usize,
        position: f64,
        fade_in: Option<Tween>,
        ready: Option<(&Arc<prepared::Region>, bool)>,
    ) -> Result<()> {
        let _priority = self
            .analysis_pressure
            .as_ref()
            .filter(|_| ready.is_none())
            .map(analysis_core::Pressure::hold);
        self.deferred_voice = None;
        let entry = self
            .queue
            .entries
            .get(index)
            .context("Track is unavailable")?
            .clone();
        if ready.is_none() {
            if self.seeking.is_some() && self.status.entry == Some(entry.id) {
                self.status.position = position;
            } else {
                self.select(Some(index), position);
            }
        }
        if self.routes.is_some() && self.status.output.active.is_none() {
            self.status.playing = true;
            return Ok(());
        }
        let mut last = index;
        let mut group = vec![Chapter {
            id: entry.id,
            offset: 0.,
        }];
        if self.queue.repeat != Repeat::One {
            while let Some(next) = self.queue.entries.get(last + 1) {
                if !contiguous(&self.queue.entries[last].track, &next.track)
                    || ready.is_some_and(|(r, _)| {
                        library_core::playback_reader::cue_tick_frame(
                            cue_start_tick(&next.track),
                            r.source.rate,
                        ) >= r.source.frames
                    })
                {
                    break;
                }
                group.push(Chapter {
                    id: next.id,
                    offset: 0.,
                });
                last += 1;
            }
        }
        let mut end = self.queue.entries[last]
            .track
            .cue
            .as_ref()
            .and_then(|d| d.end_tick);
        let ticket = self.preparation.clone();
        let generation = self.preparation_generation;
        let seeking = self.seeking.clone();
        let current = || {
            ticket.is_current(generation)
                && seeking
                    .as_ref()
                    .is_none_or(|s| !s.superseded.load(Ordering::Acquire))
        };
        let cold = if ready.is_none() {
            let open = |end| PlaybackReader::open_while(&entry.track, end, &current);
            let decoder_at = diagnostics::begin_stage();
            let grouped = open(end).and_then(|reader| {
                let rate = reader.sample_rate();
                let offset = library_core::playback_reader::cue_tick_frame(
                    cue_start_tick(&self.queue.entries[last].track),
                    rate,
                )
                .saturating_sub(library_core::playback_reader::cue_tick_frame(
                    cue_start_tick(&entry.track),
                    rate,
                ));
                anyhow::ensure!(
                    offset < reader.frames(),
                    "A CUE track begins beyond the source"
                );
                Ok(reader)
            });
            // A malformed later chapter must not make an earlier playable one fail.
            let reader = match grouped {
                Err(_) if last != index && current() => {
                    group.truncate(1);
                    end = entry.track.cue.as_ref().and_then(|d| d.end_tick);
                    open(end)
                }
                result => result,
            };
            let prepared = reader
                .and_then(|mut reader| {
                    let rate = reader.sample_rate();
                    let chapter_frames = entry
                        .track
                        .cue
                        .as_ref()
                        .and_then(|d| {
                            d.end_tick.map(|end| {
                                library_core::playback_reader::cue_tick_frame(end, rate)
                                    .saturating_sub(library_core::playback_reader::cue_tick_frame(
                                        d.start_tick,
                                        rate,
                                    ))
                            })
                        })
                        .unwrap_or(reader.frames())
                        .min(reader.frames());
                    // A saved endpoint replays this occurrence. An underestimated catalog
                    // duration must preserve a saved position within the measured interval.
                    let start = if position >= chapter_frames as f64 / f64::from(rate) {
                        0
                    } else {
                        ((position * f64::from(rate)).round() as usize)
                            .min(chapter_frames.saturating_sub(1))
                    };
                    reader.seek_while(start, &current)?;
                    Ok((reader, start))
                })
                .with_context(|| SourceFailure(entry.track.title.clone()));
            diagnostics::stage(decoder_at, "voice_open_position", entry.id.get(), 0);
            Some(prepared)
        } else {
            None
        };
        if current() {
            self.ensure_output()?;
        }
        // FIFO selection and queue edits above still take effect. A superseded
        // preparation never creates a voice or enters damaged-source recovery.
        if !current() {
            if ready.is_some() {
                return Ok(());
            }
            self.status.playing = true;
            self.deferred_voice = self.status.playing.then_some((entry.id, position, fade_in));
            return Ok(());
        }
        let reader = cold.transpose()?;
        let (stamp, object, rate, frame_count, start) = if let Some((region, _)) = ready {
            let source = &region.source;
            let first = library_core::playback_reader::cue_tick_frame(
                cue_start_tick(&entry.track),
                source.rate,
            );
            let stop = end.map_or(source.frames, |tick| {
                library_core::playback_reader::cue_tick_frame(tick, source.rate).min(source.frames)
            });
            anyhow::ensure!(
                first <= region.frame && region.frame < stop && stop <= source.frames,
                "Prepared cue outside playback run"
            );
            (
                Some(source.stamp.clone()),
                source.object,
                source.rate,
                stop - first,
                region.frame - first,
            )
        } else {
            let (reader, start) = reader.as_ref().expect("conventional reader");
            (
                reader.stamp.clone(),
                reader.object,
                reader.sample_rate(),
                reader.frames(),
                *start,
            )
        };
        let mut reader = reader.map(|(reader, _)| reader);
        if let Some(reader) = &mut reader
            && let Some(d) = diagnostics::get()
        {
            d.opens.fetch_add(1, Ordering::Relaxed);
            reader.playback_probe = Some(std::time::Instant::now());
        }
        let first =
            library_core::playback_reader::cue_tick_frame(cue_start_tick(&entry.track), rate);
        for (chapter, queued) in group.iter_mut().zip(&self.queue.entries[index..]) {
            let frame =
                library_core::playback_reader::cue_tick_frame(cue_start_tick(&queued.track), rate);
            chapter.offset = (frame - first) as f64 / f64::from(rate);
        }
        let (credit, progress) = if self.listening.is_some() {
            let activity_at = listening::timestamp();
            let (publish, progress) = rtrb::RingBuffer::new(PROGRESS_BLOCKS);
            let source_object = object;
            let (sheet, sheet_object) = if let Some((region, _)) = ready {
                region.lease.sheet_identity()
            } else {
                let sheet_file = entry
                    .track
                    .cue
                    .as_ref()
                    .and_then(|disc| std::fs::File::open(&disc.sheet).ok());
                let sheet = sheet_file
                    .as_ref()
                    .and_then(|f| f.metadata().ok())
                    .and_then(|m| library_core::cache::Stamp::from_metadata(&m));
                let sheet_object = sheet_file
                    .as_ref()
                    .and_then(library_core::store::NativeFile::of);
                (sheet, sheet_object)
            };
            let credit = VoiceCredit {
                progress,
                cursor: position_us(start as f64 / f64::from(rate)),
                activity_at,
                segments: group
                    .iter()
                    .zip(&self.queue.entries[index..])
                    .map(|(chapter, entry)| CreditSegment {
                        id: chapter.id,
                        start: position_us(chapter.offset),
                        evidence: listening::Evidence {
                            track: entry.track.clone(),
                            source: stamp.clone(),
                            sheet: sheet.clone(),
                            source_object,
                            sheet_object,
                        },
                    })
                    .collect(),
            };
            (Some(credit), Some(publish))
        } else {
            (None, None)
        };
        self.signal.reset();
        let voice = if let Some((region, paused)) = ready {
            let Some(voice) = self
                .prepared_output
                .as_mut()
                .expect("installed with output")
                .start(
                    region.clone(),
                    first..first + frame_count,
                    self.volume,
                    paused,
                    progress,
                    self.voice.as_ref(),
                )?
            else {
                return Ok(());
            };
            diagnostics::stage(
                diagnostics::begin_stage(),
                "cue_switch",
                region.frame as u64,
                0,
            );
            if self.queue.current == Some(index) {
                self.detach_voice();
                self.flush_occurrence();
            } else {
                self.end_voice(End::Replaced);
            }
            self.select(Some(index), position);
            self.status.seek_revision += 1;
            voice
        } else {
            let played = self.device.as_mut().unwrap().play(ObservedData {
                reader: reader.expect("conventional reader"),
                start,
                volume: self.volume,
                fade_in,
                progress,
            });
            played.map_err(|e| match e {
                kira::PlaySoundError::IntoSoundError(e) => {
                    anyhow::Error::new(e).context(SourceFailure(entry.track.title.clone()))
                }
                other => anyhow::Error::new(other).context("Cannot start the output voice"),
            })?
        };
        self.credit = credit;
        self.status.source_revision = stamp;
        self.status.source_object = object;
        self.rate = rate;
        self.decoder_end = end;
        self.length = frame_count as f64 / f64::from(rate);
        self.voice_id += 1;
        self.status.presentation = Some(Presentation {
            id: self.voice_id,
            origin: first,
            limit: first + frame_count,
            clock: voice.clock.clone(),
        });
        self.voice = Some(voice);
        if let Some(d) = diagnostics::get() {
            d.voices.fetch_add(1, Ordering::Relaxed);
        }
        self.group = group;
        self.chapter = 0;
        self.limit = self.length;
        self.status.playing = !ready.is_some_and(|(_, paused)| paused);
        self.update_position(start as f64 / f64::from(self.rate));
        Ok(())
    }
    fn update_position(&mut self, p: f64) {
        if self.group.is_empty() {
            return;
        }
        let k = self.group.iter().rposition(|c| c.offset <= p).unwrap_or(0);
        if k != self.chapter || self.status.entry != Some(self.group[k].id) {
            self.chapter = k;
            let index = self.queue.index_of(self.group[k].id);
            self.queue.set_current(index);
            let entry = self.queue.current_entry();
            self.status.track = entry.map(|e| e.track.clone());
            self.status.occurrence_revision += 1;
            self.status.entry = entry.map(|e| e.id);
        }
        let start = self.group[k].offset;
        let end = self.group.get(k + 1).map_or(self.limit, |c| c.offset);
        self.status.duration = end - start;
        self.status.duration_advisory = false;
        self.status.position = (p - start).clamp(0., self.status.duration);
    }
    /// Remap the queued chapters inside the already open decoder range. An edit
    /// can shorten its run or restore a previously removed continuation.
    fn revalidate(&mut self) {
        let Some(current) = self.group.get(self.chapter).copied() else {
            return;
        };
        let Some(ix) = self
            .queue
            .current
            .filter(|&i| self.queue.entries[i].id == current.id)
        else {
            return;
        };
        let active = &self.queue.entries[ix].track;
        let Some(segment) = &active.cue else { return };
        let offset = |tick: u64| {
            let frame = |tick| library_core::playback_reader::cue_tick_frame(tick, self.rate);
            current.offset
                + frame(tick).saturating_sub(frame(segment.start_tick)) as f64
                    / f64::from(self.rate)
        };
        self.group.truncate(self.chapter + 1);
        let mut last = active;
        if self.queue.repeat != Repeat::One {
            for next in &self.queue.entries[ix + 1..] {
                if !contiguous(last, &next.track) {
                    break;
                }
                let next_end = next.track.cue.as_ref().and_then(|d| d.end_tick);
                if self
                    .decoder_end
                    .is_some_and(|end| next_end.is_none_or(|next| next > end))
                {
                    break;
                }
                let start = offset(cue_start_tick(&next.track));
                self.group.push(Chapter {
                    id: next.id,
                    offset: start,
                });
                last = &next.track;
            }
        }
        self.limit = last
            .cue
            .as_ref()
            .and_then(|d| d.end_tick)
            .map_or(self.length, |end| offset(end).min(self.length));
        if let Some(clock) = &mut self.status.presentation {
            clock.limit = clock.origin + (self.limit * f64::from(self.rate)).round() as usize;
        }
        if let Some(credit) = &mut self.credit {
            // The queued prefix has already been attributed. A queue edit
            // can change the identity of a later entry at the same offset.
            credit.segments.truncate(self.chapter + 1);
            let evidence = &credit.segments[self.chapter].evidence;
            let source = evidence.source.clone();
            let sheet = evidence.sheet.clone();
            let source_object = evidence.source_object;
            let sheet_object = evidence.sheet_object;
            credit.segments.extend(
                self.group
                    .iter()
                    .skip(self.chapter + 1)
                    .zip(&self.queue.entries[ix + 1..])
                    .map(|(chapter, entry)| CreditSegment {
                        id: chapter.id,
                        start: position_us(chapter.offset),
                        evidence: listening::Evidence {
                            track: entry.track.clone(),
                            source: source.clone(),
                            sheet: sheet.clone(),
                            source_object,
                            sheet_object,
                        },
                    }),
            );
        }
    }
    fn refresh_flags(&mut self) {
        let s = &mut self.status;
        s.shuffle = self.queue.shuffle;
        s.repeat = self.queue.repeat;
        s.queue_revision = self.queue.revision;
        s.next = self.queue.current.is_some() && self.queue.next_index(false).is_some();
        s.previous = self.queue.current.is_some()
            && (self.queue.previous_index().is_some() || s.position > 0.);
    }
    /// Try at most one occurrence per tick so controls can interrupt recovery.
    /// Preserve the count across voices that open but fail during decoding.
    fn source_failed(&mut self, error: anyhow::Error) -> Result<()> {
        self.end_voice(End::SourceFailed);
        self.consecutive_failures += 1;
        if self.consecutive_failures >= self.queue.entries.len().min(32)
            || self.queue.next_index(false).is_none()
        {
            return Err(error);
        }
        self.status.skipped = self
            .status
            .entry
            .map(|id| (id, format!("Skipped track · {error:#}")));
        self.retry_next = true;
        self.status.playing = true;
        Ok(())
    }

    fn play_eligible(&mut self, index: usize) -> Result<()> {
        match self.play(index, 0.) {
            Err(e) if e.is::<SourceFailure>() => self.source_failed(e),
            result => result,
        }
    }
    fn advance(&mut self, ended: bool) -> Result<()> {
        match self.queue.next_index(ended) {
            Some(i) => self.play_eligible(i),
            None => {
                self.stop_voice();
                self.status.position = self.status.duration;
                Ok(())
            }
        }
    }
    fn resume(&mut self) -> Result<()> {
        if self.voice.is_some() {
            if let Some(v) = &mut self.voice
                && !self.status.playing
            {
                v.state.command.store(RESUME, Ordering::Release);
                self.status.playing = true;
            }
            return Ok(());
        }
        let Some(index) = self.queue.current.or_else(|| self.queue.next_index(false)) else {
            return Ok(());
        };
        let position = if self.queue.current == Some(index) {
            if self.status.at_end() {
                // Replaying the selected entry from its start is a new
                // occurrence, even though the queue entry itself is stable.
                return self.play(index, 0.);
            }
            self.status.position
        } else {
            0.
        };
        self.start_voice(index, position, None)
    }
    fn pause(&mut self) {
        self.deferred_voice = None;
        if let Some(v) = &mut self.voice
            && self.status.playing
        {
            v.state.command.store(PAUSE, Ordering::Release);
            self.position_probe = None;
            self.pause_checkpoint = true;
        }
        self.status.playing = false;
        if self.routes.is_some() && self.status.output.active.is_none() {
            self.park_paused_voice();
        }
        self.credit_output();
        self.flush_occurrence();
    }
    fn apply_pending(&mut self, mut pending: Pending) -> Result<()> {
        // A second release can enter the FIFO before the UI observes that
        // the first selected a different chapter. Only successive overview
        // seeks in that series may continue from its exact committed owner.
        if let Some(previous) = self.last_overview.take()
            && let Command::SeekProgram(seek) = &mut pending.command
            && seek.marker.is_none()
            && seek.overview_series == Some(previous.series)
            && self.status.playback_identity() == Some(previous.identity)
            && self.queue.revision == previous.identity.queue
            && seek.program == previous.program
        {
            seek.origin = previous.identity.entry;
            pending.entry = Some(seek.origin);
        }
        if pending.applies_to(self.status.entry) {
            if matches!(pending.command, Command::Snapshot(_))
                && self.deferred_voice.take().is_some()
            {
                self.status.playing = false;
            }
            self.command(pending.command)?;
        }
        // A conditional Next or Jump may have no destination. Resume the
        // selected occurrence if the superseding command kept its play intent.
        if self.preparation.is_current(self.preparation_generation)
            && self
                .seeking
                .as_ref()
                .is_none_or(|s| !s.superseded.load(Ordering::Acquire))
            && let Some((id, position, fade)) = self.deferred_voice.take()
            && self.status.entry == Some(id)
            && self.status.playing
            && let Some(index) = self.queue.index_of(id)
        {
            self.start_voice(index, position, fade)?;
        }
        Ok(())
    }

    fn command(&mut self, c: Command) -> Result<()> {
        if let Some(d) = diagnostics::get() {
            d.commands.fetch_add(1, Ordering::Relaxed);
        }
        let c = match c {
            Command::SelectOutput(policy) => {
                self.request_route(Some(policy));
                return Ok(());
            }
            Command::RetryOutput => {
                self.request_route(None);
                return Ok(());
            }
            Command::BeginWaveScrub(gesture) => return self.begin_wave_scrub(gesture),
            other => other,
        };
        if !matches!(
            &c,
            Command::Volume(_) | Command::Snapshot(_) | Command::EraseListening(..)
        ) && self
            .close_scrub()
            .is_some_and(|gesture| gesture.was_playing)
            && self.voice.is_some()
        {
            self.resume()?;
        }
        if self.retry_next {
            match c {
                Command::Toggle => {
                    self.status.playing = !self.status.playing;
                    return Ok(());
                }
                Command::SetPlaying(on) => {
                    self.status.playing = on;
                    return Ok(());
                }
                Command::Seek(_) | Command::SeekTo(_) | Command::SeekProgram(_) => return Ok(()),
                _ => {}
            }
        }
        // Account for the old CUE program before changing the queue.
        if self.scrubbing.is_none()
            && self.voice.is_some()
            && !matches!(
                &c,
                Command::Seek(_) | Command::SeekTo(_) | Command::SeekProgram(_)
            )
        {
            let position = self.credit_output();
            self.update_position(position.min(self.limit));
        }
        if c.supersedes_play() {
            if self.retry_next {
                self.status.playing = false;
            }
            self.retry_next = false;
            self.consecutive_failures = 0;
        }
        match c {
            Command::FinishListening(reply) => {
                self.end_voice(End::Shutdown);
                let _ = reply.send(());
            }
            Command::EraseListening(id, reply) => {
                self.credit_output();
                self.flush_occurrence();
                if let Some(writer) = &self.listening {
                    writer.erase(id, reply);
                } else {
                    let _ =
                        reply.try_send(Err(anyhow::anyhow!("Listening history is unavailable.")));
                }
            }
            Command::PlayDisc {
                tracks,
                from_chapter,
            } => {
                if from_chapter.is_none() {
                    self.queue.shuffle = false;
                    if self.queue.repeat == Repeat::One {
                        self.queue.set_repeat(Repeat::Off);
                    }
                }
                let i = from_chapter.unwrap_or(0);
                self.queue.replace(tracks.into(), i);
                for entry in Arc::make_mut(&mut self.queue.entries) {
                    entry.disc_context = DiscContext::Selected;
                }
                self.play(i, 0.)?;
            }
            Command::PlayList(selection, shuffle) => {
                self.queue.shuffle = shuffle;
                // Shuffle the entire list before selecting the first occurrence.
                let start = if shuffle { selection.tracks.len() } else { 0 };
                self.queue.replace(selection, start);
                self.play(0, 0.)?;
            }
            Command::Play(selection, i) => {
                self.queue.replace(selection, i);
                self.play(i, 0.)?;
            }
            Command::Volume(v) => {
                self.volume = v.clamp(0., 1.);
                if let Some(output) = &self.scrub_output {
                    output.set_volume(self.volume);
                }
                if let Some(h) = &mut self.voice {
                    h.state
                        .volume
                        .store(self.volume.to_bits(), Ordering::Release);
                }
            }
            Command::Toggle if self.status.playing => self.pause(),
            Command::Toggle | Command::SetPlaying(true) => self.resume()?,
            Command::SetPlaying(false) => self.pause(),
            Command::Stop => {
                self.stop_voice();
                self.status.occurrence_revision += 1;
                self.status.position = 0.;
            }
            Command::Step(delta) => {
                let Some(current) = self.queue.current else {
                    return Ok(());
                };
                let target = if delta < 0 {
                    if self.status.position > 3. {
                        Some(current)
                    } else {
                        self.queue.previous_index().or(Some(current))
                    }
                } else {
                    self.queue.next_index(false)
                };
                if let Some(i) = target {
                    if delta > 0 {
                        self.play_eligible(i)?;
                    } else {
                        self.play(i, 0.)?;
                    }
                }
            }
            Command::Jump(id) => {
                if let Some(i) = self.queue.index_of(id) {
                    self.play(i, 0.)?;
                }
            }
            Command::Seek(Fraction(fraction)) => {
                let position = fraction.clamp(0., 1.) * self.status.duration;
                self.seek_to(position)?;
            }
            Command::SeekTo(Seconds(position)) => self.seek_to(position)?,
            Command::SeekProgram(seek) => self.seek_program(&seek)?,
            Command::EditQueue(edit, reply) => {
                let result = self.apply_queue_command(*edit, true);
                let _ = reply.try_send(result);
            }
            Command::ReplayQueue(edit, dir, reply) => {
                let result = edit.apply(&mut self.queue, dir);
                if result.is_ok() {
                    self.revalidate();
                }
                let _ = reply.try_send(result);
            }
            edit @ (Command::PlayNext(_)
            | Command::Enqueue(_)
            | Command::MoveUpcoming(..)
            | Command::ScheduleNext(_)
            | Command::Remove(_)
            | Command::ContinueDisc(..)
            | Command::ClearUpcoming
            | Command::ClearHistory
            | Command::Shuffle(_)
            | Command::Repeat(_)) => {
                self.apply_queue_command(edit, false)?;
            }
            Command::Snapshot(reply) => {
                let snapshot = (!self.queue.entries.is_empty()).then(|| crate::queue::SavedQueue {
                    queue: self.queue.clone(),
                    position: self.status.position,
                });
                let _ = reply.send(snapshot);
            }
            Command::Restore(queue, position) => {
                self.stop_voice();
                let revision = self.queue.revision + 1;
                self.queue = *queue;
                self.queue.revision = revision;
                self.select(self.queue.current, position);
            }
            Command::BeginWaveScrub(_) | Command::SelectOutput(_) | Command::RetryOutput => {
                unreachable!("handled before transport edits")
            }
        }
        Ok(())
    }
    fn apply_queue_command(
        &mut self,
        command: Command,
        capture: bool,
    ) -> Result<Option<crate::queue_edits::QueueChange>> {
        let before = capture.then(|| self.queue.clone());
        let clear_retry = self.retry_next && matches!(command, Command::ClearUpcoming);
        match command {
            Command::PlayNext(tracks) => {
                self.queue.play_next(&tracks);
            }
            Command::Enqueue(tracks) => {
                self.queue.add(&tracks);
            }
            Command::MoveUpcoming(id, before) => self.queue.move_upcoming(id, before),
            Command::ScheduleNext(id) => self.queue.schedule_next(id),
            Command::Remove(ids) => {
                if !self.queue.remove(&ids) {
                    return Ok(None);
                }
            }
            Command::ContinueDisc(entry, program, context) => {
                if !self.queue.continue_disc(entry, &program, context) {
                    return Ok(None);
                }
            }
            Command::ClearUpcoming => self.queue.clear_upcoming(),
            Command::ClearHistory => self.queue.clear_history(),
            Command::Shuffle(on) => self.queue.set_shuffle(on),
            Command::Repeat(mode) => self.queue.set_repeat(mode),
            _ => anyhow::bail!("Expected a queue edit"),
        }
        let mut delta = None;
        if let Some(before) = before {
            match crate::queue_edits::QueueChange::between(&before, &self.queue) {
                Ok(change) => delta = change,
                Err(e) => {
                    self.queue = before;
                    return Err(e);
                }
            }
        }
        if clear_retry {
            self.retry_next = false;
            self.stop_voice();
        }
        self.revalidate();
        Ok(delta)
    }

    /// Validates the destination, then reconciles the queue and commits the
    /// seek as one transport operation. A stale or changed destination is
    /// rejected before the queue changes.
    fn seek_program(&mut self, seek: &ProgramSeek) -> Result<()> {
        let started = diagnostics::begin_stage();
        if let Some(marker) = &seek.marker
            && (self.status.playback_identity() != Some(marker.identity)
                || self.queue.revision != marker.identity.queue)
        {
            return Ok(());
        }
        let Some(target) = seek.program.get(seek.chapter) else {
            return Ok(());
        };
        let ready = match seek.marker.as_ref().map(|m| &m.audio) {
            Some(CueAudio::Prepared(region)) => Some(region),
            _ => None,
        };
        if ready.is_some_and(|r| {
            !r.current()
                || r.source.path != target.source
                || r.source.stamp != seek.source_revision
                || r.lease.sheet_identity().0 != seek.sheet_revision
        }) {
            return Ok(());
        }
        let pinned = cfg!(windows) && ready.is_some();
        let sheet_unchanged = pinned
            || match (&target.cue, &seek.sheet_revision) {
                (Some(disc), Some(stamp)) => {
                    library_core::cache::Stamp::read(&disc.sheet).as_ref() == Some(stamp)
                }
                (None, None) => true,
                _ => false,
            };
        if self.queue.current_entry().map(|e| e.id) != Some(seek.origin)
            || (!pinned
                && library_core::cache::Stamp::read(&target.source).as_ref()
                    != Some(&seek.source_revision))
            || !sheet_unchanged
            || !(0. ..seek.duration).contains(&seek.seconds)
        {
            return Ok(());
        }
        let reconcile = diagnostics::begin_stage();
        let Some(i) = self.queue.program_destination(&seek.program, seek.chapter) else {
            return Ok(());
        };
        diagnostics::stage(reconcile, "seek_reconcile", i as u64, 0);
        if let Some(region) = ready
            && self.device.is_some()
            && self.status.output.active.is_some()
        {
            self.start_at(i, seek.seconds, None, Some((region, !self.status.playing)))?;
        } else if self.status.playing {
            if self.queue.current == Some(i) {
                self.seek_to(seek.seconds)?;
            } else {
                self.play(i, seek.seconds)?;
            }
        } else {
            if self.queue.current == Some(i) {
                self.detach_voice();
                self.flush_occurrence();
            } else {
                self.end_voice(End::Replaced);
            }
            self.select(Some(i), 0.);
            self.status.seek_revision += 1;
            self.status.duration = seek.duration;
            self.status.duration_advisory = false;
            self.status.position = seek.seconds;
        }
        if let Some(series) = seek.overview_series
            && seek.marker.is_none()
            && let Some(mut identity) = self.status.playback_identity()
        {
            // refresh_flags publishes the new queue revision after this command.
            identity.queue = self.queue.revision;
            self.last_overview = Some(OverviewCommit {
                series,
                identity,
                program: seek.program.clone(),
            });
        }
        diagnostics::stage(
            started,
            "wave_program_commit",
            seek.seconds.to_bits(),
            self.status.entry.map_or(0, OccurrenceId::get),
        );
        Ok(())
    }

    fn accepts_wave_seek(&self, anchor: &WaveSeekAnchor, frame: usize) -> bool {
        let Some(entry) = self.queue.current_entry() else {
            return false;
        };
        self.status.playback_identity() == Some(anchor.identity)
            && self.queue.revision == anchor.identity.queue
            && anchor.playable.contains(&frame)
            && anchor.source.playable(&entry.track).as_ref() == Some(&anchor.playable)
            && self
                .status
                .source_revision
                .as_ref()
                .is_none_or(|stamp| stamp == &anchor.source.stamp)
            && self
                .status
                .source_object
                .is_none_or(|object| Some(object) == anchor.source.object)
            && match (&entry.track.cue, &anchor.sheet) {
                (None, None) => true,
                (Some(disc), Some((path, revision))) => {
                    disc.sheet == *path
                        && library_core::cache::Revision::read(path).as_ref() == Some(revision)
                }
                _ => false,
            }
            && anchor.source.available
            && anchor.source.unchanged()
    }

    fn ensure_output(&mut self) -> Result<()> {
        if self.device.is_none() {
            let mut device = AudioManager::new(AudioManagerSettings {
                backend_settings: output::OutputSettings {
                    signal: self.signal.clone(),
                    silent: cfg!(any(test, feature = "test-support")) || silent_qualification(),
                },
                ..Default::default()
            })
            .context("Windows audio output is unavailable")?;
            self.prepared_output = Some(prepared::Output::install(&mut device)?);
            self.device = Some(device);
        }
        Ok(())
    }

    fn begin_wave_scrub(&mut self, gesture: Arc<scrub::Gesture>) -> Result<()> {
        if self.retry_next
            || self.scrubbing.is_some()
            || self.status.error.is_some()
            || self.status.playing != gesture.was_playing
            || gesture.ending() == Some(scrub::End::Cancel)
            || !self.accepts_wave_seek(&gesture.anchor, gesture.origin.floor() as usize)
            || self.scrub_bounds(&gesture).as_ref() != Some(&gesture.bounds)
        {
            gesture.close();
            return Ok(());
        }
        if self.voice.is_some() {
            let position = self.credit_output();
            self.update_position(position.min(self.limit));
            if self.status.playback_identity() != Some(gesture.anchor.identity)
                || (self.status.playing && position >= self.limit)
            {
                gesture.close();
                return Ok(());
            }
        }
        if gesture.ending().is_none()
            && self.routes.is_some()
            && self.status.output.active.is_none()
        {
            self.status.scrub_error = Some((gesture.id, "No audio output is active.".into()));
            gesture.close();
            return Ok(());
        }
        if gesture.ending().is_none() && self.scrub_output.is_none() {
            let ready = self.ensure_output().and_then(|()| {
                self.scrub_output = Some(scrub::Output::install(
                    self.device.as_mut().unwrap(),
                    self.scrub_control.clone(),
                )?);
                Ok(())
            });
            if let Err(error) = ready {
                self.status.scrub_error = Some((
                    gesture.id,
                    format!("Could not start waveform scrubbing ({error:#})."),
                ));
                gesture.close();
                return Ok(());
            }
        }
        if gesture.ending() == Some(scrub::End::Cancel) {
            gesture.close();
            return Ok(());
        }
        self.pause();
        let held = (gesture.anchor.playable.start as f64
            + (self.status.position * f64::from(gesture.anchor.source.rate)).round())
        .clamp(gesture.bounds.start as f64, (gesture.bounds.end - 1) as f64);
        gesture.hold_at(if self.voice.is_some() {
            held
        } else {
            gesture.origin
        });
        if let Some(output) = &mut self.scrub_output {
            output.start(&gesture, self.volume);
        }
        self.status.scrub = Some(ScrubPosition {
            id: gesture.id,
            frame: gesture.frame().unwrap_or(gesture.origin),
            was_playing: gesture.was_playing,
        });
        diagnostics::stage(
            diagnostics::begin_stage(),
            "wave_scrub_begin",
            gesture.held().unwrap_or(gesture.origin).to_bits(),
            gesture.id,
        );
        self.scrubbing = Some(ActiveScrub {
            gesture,
            updated: Instant::now(),
        });
        self.update_scrub()
    }

    /// The frames a gesture may reach: the program's chapters in its source
    /// for full-program scope, the contiguous queue sequence for Track.
    fn scrub_bounds(&self, gesture: &scrub::Gesture) -> Option<Range<usize>> {
        let source = &gesture.anchor.source;
        match &gesture.program {
            Some(program) => program_run(program, source, &gesture.anchor.playable),
            None => scrub_run(&self.queue, source),
        }
        .map(|(_, bounds)| bounds)
    }

    fn close_scrub(&mut self) -> Option<Arc<scrub::Gesture>> {
        let active = self.scrubbing.take()?;
        if let Some(output) = &self.scrub_output {
            output.stop();
        }
        self.status.scrub = None;
        active.gesture.close();
        Some(active.gesture)
    }

    fn update_scrub(&mut self) -> Result<()> {
        let Some(active) = &mut self.scrubbing else {
            return Ok(());
        };
        let gesture = &active.gesture;
        let ending = gesture.ending();
        let invalid = self.status.playback_identity() != Some(gesture.anchor.identity)
            || self.queue.revision != gesture.anchor.identity.queue;
        let failed = self
            .scrub_output
            .as_ref()
            .is_some_and(|output| output.failed(gesture.id));
        if invalid || failed || ending.is_some() {
            let frame = gesture.frame().unwrap_or(gesture.origin);
            let gesture = self.close_scrub().unwrap();
            if failed {
                self.status.scrub_error = Some((
                    gesture.id,
                    "Could not read audio for waveform scrubbing.".into(),
                ));
            }
            if invalid {
                if gesture.was_playing && self.voice.is_some() {
                    self.resume()?;
                }
                return Ok(());
            }
            // A hold the pointer never moved, or one that was canceled,
            // continues the voice it paused: no seek and no new voice.
            let moved = gesture.moved() && ending == Some(scrub::End::Release) && !failed;
            if !moved && gesture.was_playing && self.voice.is_some() {
                self.resume()?;
                let held = gesture.held().unwrap_or(gesture.origin);
                diagnostics::stage(
                    diagnostics::begin_stage(),
                    "wave_scrub_resume",
                    held.to_bits(),
                    gesture.id,
                );
                Self::trace_scrub_end(&gesture, held.round() as usize);
                return Ok(());
            }
            if moved {
                return self.finish_wave_scrub(&gesture, frame);
            }
            if gesture.was_playing {
                return self.finish_wave_scrub(&gesture, gesture.origin);
            }
            // A paused transport never moved. In particular, a naturally
            // finished entry must stay at EOF rather than its last sample.
            Self::trace_scrub_end(&gesture, gesture.origin.round() as usize);
            return Ok(());
        }
        // The detail decks sample pointer motion without polling. The compact
        // strip consumes a coalesced transport snapshot.
        if active.updated.elapsed() >= Duration::from_millis(32)
            && let Some(frame) = gesture.frame()
        {
            active.updated = Instant::now();
            self.status.scrub = Some(ScrubPosition {
                id: gesture.id,
                frame,
                was_playing: gesture.was_playing,
            });
        }
        Ok(())
    }

    fn finish_wave_scrub(&mut self, gesture: &scrub::Gesture, frame: f64) -> Result<()> {
        let source = &gesture.anchor.source;
        if !self.accepts_wave_seek(&gesture.anchor, gesture.origin.floor() as usize) {
            self.end_voice(End::SourceFailed);
            return Ok(());
        }
        if self.scrub_bounds(gesture).as_ref() != Some(&gesture.bounds) {
            return Ok(());
        }
        let frame = frame.round() as usize;
        let destination = if let Some(program) = &gesture.program {
            // Full program: the authored chapter, reconciled into the queue now.
            let (mut chapters, _) =
                program_run(program, source, &gesture.anchor.playable).unwrap_or((0..0, 0..0));
            chapters
                .find_map(|chapter| {
                    let segment = source.playable(&program[chapter])?;
                    segment.contains(&frame).then_some((chapter, segment))
                })
                .and_then(|(chapter, segment)| {
                    Some((self.queue.program_destination(program, chapter)?, segment))
                })
        } else {
            scrub_run(&self.queue, source).and_then(|(mut indices, _)| {
                indices.find_map(|index| {
                    let segment = source.playable(&self.queue.entries[index].track)?;
                    segment.contains(&frame).then_some((index, segment))
                })
            })
        };
        let Some((index, segment)) = destination else {
            return Ok(());
        };
        self.detach_voice();
        self.flush_occurrence();
        let destination = self.queue.entries[index].id;
        if self.queue.current != Some(index)
            || self
                .occurrence
                .as_ref()
                .is_some_and(|(id, _)| *id != destination)
        {
            self.finish_occurrence(End::Replaced, listening::timestamp());
            self.suppressed_entry = None;
        }
        self.status.seek_revision += 1;
        let rate = f64::from(source.rate);
        let position = (frame - segment.start) as f64 / rate;
        if gesture.was_playing {
            self.start_voice(
                index,
                position,
                Some(Tween {
                    duration: Duration::from_millis(3),
                    ..Default::default()
                }),
            )?;
        } else {
            self.select(Some(index), 0.);
            self.status.duration = segment.len() as f64 / rate;
            self.status.duration_advisory = false;
            self.status.position = position;
            self.status.source_revision = Some(source.stamp.clone());
            self.status.source_object = source.object;
        }
        Self::trace_scrub_end(gesture, frame);
        Ok(())
    }

    fn trace_scrub_end(gesture: &scrub::Gesture, frame: usize) {
        diagnostics::stage(
            diagnostics::begin_stage(),
            "wave_scrub_end",
            frame as u64,
            gesture.id,
        );
    }

    fn seek_to(&mut self, position: f64) -> Result<()> {
        if self.status.duration_advisory {
            return self.seek_position(position.max(0.));
        }
        if self.status.duration <= 0. {
            return Ok(());
        }
        let position = position.clamp(0., self.status.duration);
        let position = if self.rate > 0 {
            position.min((self.status.duration - 1. / f64::from(self.rate)).max(0.))
        } else {
            position
        };
        self.seek_position(position)
    }

    fn seek_position(&mut self, position: f64) -> Result<()> {
        self.status.seek_revision += 1;
        if self.status.playing {
            if let Some(i) = self.queue.current {
                self.detach_voice();
                self.flush_occurrence();
                if self
                    .occurrence
                    .as_ref()
                    .is_some_and(|(id, _)| Some(*id) != self.queue.current_entry().map(|e| e.id))
                {
                    self.finish_occurrence(End::Replaced, listening::timestamp());
                }
                self.start_voice(i, position, None)?;
            }
        } else {
            let selected = self.queue.current;
            self.detach_voice();
            self.flush_occurrence();
            self.queue.set_current(selected);
            self.status.position = position;
        }
        Ok(())
    }
    #[cfg(all(windows, feature = "qualification"))]
    fn trace_audio(&mut self) {
        if let Some(trace) = self.voice.as_mut().and_then(|voice| voice.trace.as_mut()) {
            diagnostics::AudioTrace::drain(trace);
        }
    }

    // At high source rates a normal 40 ms tick can outlast the low
    // watermark. Sample halfway through that margin without publishing
    // extra transport updates or waking an idle player.
    fn pressure_interval(&self, wait: Duration) -> Duration {
        if self.analysis_pressure.is_some()
            && self.status.playing
            && let Some(voice) = &self.voice
        {
            // The ring often fills within a few milliseconds of a new voice.
            // Recheck the release watermark promptly while pressure is held.
            if self.decode_pressure.is_some() {
                return wait.min(Duration::from_millis(2));
            }
            return wait
                .min(Duration::from_secs_f64(2048. / voice.rate).max(Duration::from_millis(1)));
        }
        wait
    }

    // Sample existing source counters on the transport worker.
    // Never acquire a pressure hold on the audio thread.
    fn update_decode_pressure(&mut self) {
        let Some(pressure) = &self.analysis_pressure else {
            return;
        };
        let low = self.status.playing
            && self.scrubbing.is_none()
            && (self.routes.is_none() || self.status.output.active.is_some())
            && self.voice.as_ref().is_some_and(|voice| {
                if voice.state() != PlaybackState::Playing {
                    return false;
                }
                let cursor = voice.state.cursor.load(Ordering::Acquire);
                let decoded = voice.state.decoded.load(Ordering::Acquire);
                // No refill is necessary once the rest of the run is decoded.
                // Aim for 80 ms to engage and 160 ms to resume.
                // Keep both thresholds inside the 16,384-frame read-ahead
                // windows used by Kira and prepared navigation at high rates.
                let floor = ((voice.rate * 0.080).ceil() as usize).min(4096);
                let threshold = if self.decode_pressure.is_some() {
                    floor * 2
                } else {
                    floor
                };
                decoded < (self.limit * voice.rate).round() as usize
                    && decoded.saturating_sub(cursor) < threshold
            });
        if low {
            self.decode_pressure.get_or_insert_with(|| pressure.hold());
        } else {
            self.decode_pressure = None;
        }
    }

    fn tick(&mut self) -> Result<()> {
        if let Some(output) = &mut self.prepared_output {
            output.collect();
        }
        #[cfg(all(windows, feature = "qualification"))]
        self.trace_audio();
        self.poll_routes()?;
        self.update_scrub()?;
        if self.scrubbing.is_some() {
            // The normal voice can still commit the tail of its pause ramp,
            // even across a CUE boundary. Credit those blocks without moving
            // the selected occurrence before the scrub is committed.
            if self.pause_checkpoint {
                self.credit_output();
                if let Some(voice) = &self.voice
                    && !voice.state().is_advancing()
                {
                    self.pause_checkpoint = false;
                    if let Some(error) = voice.pop_error() {
                        self.end_voice(End::SourceFailed);
                        self.status.error = Some(format!("Audio decoding failed · {error}"));
                    } else {
                        self.flush_occurrence();
                    }
                }
            }
            return Ok(());
        }
        if !self.status.playing {
            if self.pause_checkpoint {
                if let Some(voice) = &mut self.voice
                    && voice.state() == PlaybackState::Stopped
                {
                    if let Some(error) = voice.pop_error() {
                        self.end_voice(End::SourceFailed);
                        self.status.error = Some(format!("Audio decoding failed · {error}"));
                    } else {
                        let position = self.credit_output();
                        self.update_position(position.min(self.limit));
                        self.end_voice(End::Completed);
                    }
                    return Ok(());
                }
                let position = self.credit_output();
                self.update_position(position.min(self.limit));
                if self
                    .voice
                    .as_ref()
                    .is_none_or(|v| !v.state().is_advancing())
                {
                    self.pause_checkpoint = false;
                    self.credit_output();
                    self.flush_occurrence();
                }
            }
            return Ok(());
        }
        if self.routes.is_some() && self.status.output.active.is_none() {
            return Ok(());
        }
        if std::mem::take(&mut self.retry_next) {
            return self.advance(false);
        }
        let Some(v) = &mut self.voice else {
            return Ok(());
        };
        if let Some(d) = diagnostics::get() {
            if let Some(device) = &mut self.device {
                let backend = device.backend_mut();
                while let Some(ratio) = backend.pop_cpu_usage() {
                    d.callbacks.fetch_add(1, Ordering::Relaxed);
                    d.cpu_permille
                        .fetch_max((ratio * 1000.) as u64, Ordering::Relaxed);
                }
                if let Some(total) = backend.num_stream_errors_discarded() {
                    d.discarded_errors.fetch_add(
                        total.saturating_sub(self.discarded_errors),
                        Ordering::Relaxed,
                    );
                    self.discarded_errors = total;
                }
            }
            if self.status.playing && v.state() == PlaybackState::Playing {
                let now = std::time::Instant::now();
                let pos = v.position();
                if let Some((last, prev)) = self.position_probe.replace((now, pos)) {
                    let error = ((pos - prev) - (now - last).as_secs_f64()).abs();
                    d.position_error_us
                        .fetch_max((error * 1e6) as u64, Ordering::Relaxed);
                }
            }
            if self.status.playing
                && self
                    .group
                    .get(self.chapter)
                    .is_some_and(|c| (v.position() - c.offset - self.status.position).abs() < 1e-9)
            {
                d.stalls.fetch_add(1, Ordering::Relaxed);
            }
        }
        let stopped = v.state() == PlaybackState::Stopped;
        if let Some(error) = v.pop_error() {
            if let Some(d) = diagnostics::get() {
                d.decode_errors.fetch_add(1, Ordering::Relaxed);
            }
            let position = v.position();
            self.update_position(position.min(self.limit));
            let title = self
                .status
                .track
                .as_ref()
                .map(|t| t.title.clone())
                .unwrap_or_default();
            return self.source_failed(anyhow::Error::new(error).context(SourceFailure(title)));
        }
        let position = self.credit_output();
        let ended = stopped || position >= self.limit;
        self.update_position(position.min(self.limit));
        if ended {
            self.consecutive_failures = 0;
            self.end_voice(End::Completed);
            self.advance(true)?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests;
