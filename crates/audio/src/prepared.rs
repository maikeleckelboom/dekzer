//! Immutable attack PCM and one replaceable read-ahead job for prepared navigation.
//! A single Kira sound owns the output slot across cue retriggers. Its return
//! queue moves retired clocks, readers and PCM storage back to the transport.
use super::{
    CLOSED, OutputState, OutputVoice, PAUSE, RENDERING, RESUME, RenderProgress, clock, position_us,
};
use crate::waveform_source::Reader;
use anyhow::{Result, ensure};
use kira::{
    AudioManager, Frame,
    backend::Backend,
    info::Info,
    sound::{PlaybackState, Sound, SoundData},
};
use library_core::listening;
use library_core::store::{Ticket, markers::MarkerLease};
use library_core::timeline::Source;
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    convert::Infallible,
    sync::{
        Arc, Mutex,
        atomic::{
            AtomicBool, AtomicPtr,
            Ordering::{AcqRel, Acquire, Release},
        },
        mpsc,
    },
    time::{Duration, Instant},
};

pub const MAX_REGIONS: usize = 16;
const PREFIX_FRAMES: usize = 32_768;
const AHEAD: usize = 16_384;
const CHUNK: usize = 2_048;
/// A position request has latest-value semantics within an output block.
struct Latest<T: Send>(AtomicPtr<T>, std::marker::PhantomData<Box<T>>);

impl<T: Send> Latest<T> {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicPtr::default(), std::marker::PhantomData))
    }
    fn replace(&self, value: Box<T>) {
        let old = self.0.swap(Box::into_raw(value), AcqRel);
        if !old.is_null() {
            // SAFETY: swap transfers sole ownership of this unpublished box.
            drop(unsafe { Box::from_raw(old) });
        }
    }
    fn take(&self) -> Option<Box<T>> {
        let old = self.0.swap(std::ptr::null_mut(), AcqRel);
        // SAFETY: no other swap can return this box while we own it.
        (!old.is_null()).then(|| unsafe { Box::from_raw(old) })
    }
}

// The pointee is never shared by reference. Ownership crosses threads by swap.
unsafe impl<T: Send> Sync for Latest<T> {}

impl<T: Send> Drop for Latest<T> {
    fn drop(&mut self) {
        drop(self.take());
    }
}

pub struct Region {
    pub source: Arc<Source>,
    pub frame: usize,
    /// The pin qualifies both the physical recording and the authored interval.
    pub lease: MarkerLease,
    ticket: Ticket,
    generation: u64,
    revoked: AtomicBool,
    prefix: Box<[Frame]>,
    reader: Mutex<Option<Reader>>,
}

impl std::fmt::Debug for Region {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Region")
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}
impl PartialEq for Region {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Region {
    pub fn prepare(
        source: Arc<Source>,
        frame: usize,
        lease: MarkerLease,
        decoder: library_core::playback_reader::PlaybackReader,
        ticket: Ticket,
        generation: u64,
        pending: &dyn Fn() -> bool,
    ) -> Result<Arc<Self>> {
        let alive = || ticket.is_current(generation) && pending();
        ensure!(
            frame < source.frames && alive(),
            "Cue preparation superseded"
        );
        let mut reader = Reader::from_decoder(&source, decoder)?;
        let mut prefix =
            vec![Frame::ZERO; PREFIX_FRAMES.min(source.frames - frame)].into_boxed_slice();
        reader.read_into(frame, &mut prefix, super::kira_frame, &alive)?;
        ensure!(alive(), "Cue preparation superseded");
        Ok(Arc::new(Self {
            source,
            frame,
            lease,
            ticket,
            generation,
            revoked: AtomicBool::new(false),
            prefix,
            reader: Mutex::new(Some(reader)),
        }))
    }

    pub(super) fn read_ahead(
        &self,
        start: usize,
        output: &mut [Frame],
        current: &impl Fn() -> bool,
    ) -> Result<()> {
        let mut slot = self.reader.lock().unwrap();
        let reader = match slot.as_mut() {
            Some(reader) => reader,
            None => slot.insert(Reader::from_decoder(
                &self.source,
                self.lease.reopen_reader(&self.source, current)?,
            )?),
        };
        let result = reader.read_into(start, output, super::kira_frame, current);
        if result.is_err() {
            // Cancellation can arrive after a demuxer consumed a packet and
            // before the caller received it. Its cached cursor is now unknown.
            slot.take();
        }
        result
    }

    pub fn current(&self) -> bool {
        self.ticket.is_current(self.generation) && !self.revoked.load(Acquire)
    }

    pub fn revoke(&self) {
        self.revoked.store(true, Release);
    }

    pub fn bytes(&self) -> usize {
        std::mem::size_of_val(&*self.prefix)
    }
}

struct ReadAhead {
    region: Arc<Region>,
    state: Arc<OutputState>,
    end: usize,
    next: usize,
    samples: Producer<Frame>,
}

impl ReadAhead {
    fn fill(&mut self, scratch: &mut [Frame]) -> bool {
        let current = || self.state.gate.load(Acquire) & CLOSED == 0;
        let count = scratch
            .len()
            .min(self.samples.slots())
            .min(self.end.saturating_sub(self.next));
        if count == 0 || !current() {
            return false;
        }
        let result = self
            .region
            .read_ahead(self.next, &mut scratch[..count], &current);
        if let Err(error) = result {
            if current() {
                *self.state.error.lock().unwrap() = Some(std::io::Error::other(error.to_string()));
                self.state.decode_failed.store(true, Release);
            }
            self.next = self.end;
            return false;
        }
        let slot = self
            .samples
            .write_chunk_uninit(count)
            .expect("one producer reserved capacity");
        slot.fill_from_iter(scratch[..count].iter().copied());
        self.next += count;
        true
    }
}

pub(super) struct Output {
    incoming: Arc<Latest<Session>>,
    retired: Consumer<Box<Session>>,
    jobs: Arc<Latest<ReadAhead>>,
    wake: mpsc::SyncSender<()>,
}

impl Output {
    pub fn install<B: Backend>(device: &mut AudioManager<B>) -> Result<Self> {
        let incoming = Latest::new();
        let commands = incoming.clone();
        let (returns, retired) = RingBuffer::new(2);
        let jobs = Latest::<ReadAhead>::new();
        let queued = jobs.clone();
        let (wake, worker) = mpsc::sync_channel::<()>(1);
        let sound = Bus {
            commands,
            returns,
            active: None,
        };
        device.play(sound)?;
        std::thread::Builder::new()
            .name("dekzer-cue-read-ahead".into())
            .spawn(move || {
                let mut active = None;
                let mut scratch = vec![Frame::ZERO; CHUNK];
                loop {
                    // Superseded jobs carry a closed logical voice. Only the newest
                    // accepted position needs continuation beyond its resident attack.
                    if let Some(job) = queued.take() {
                        active = Some(job);
                    }
                    if let Some(job) = &mut active {
                        if job.state.gate.load(Acquire) & CLOSED != 0 || job.next == job.end {
                            active = None;
                            continue;
                        }
                        if job.fill(&mut scratch) {
                            continue;
                        }
                        let refill = Duration::from_secs_f64(
                            CHUNK as f64 / f64::from(job.region.source.rate),
                        );
                        match worker.recv_timeout(refill.min(Duration::from_millis(32))) {
                            Ok(()) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                        }
                    } else {
                        match worker.recv() {
                            Ok(()) => {}
                            Err(_) => break,
                        }
                    }
                }
            })?;
        Ok(Self {
            incoming,
            retired,
            jobs,
            wake,
        })
    }

    pub fn collect(&mut self) {
        while self.retired.pop().is_ok() {}
    }

    pub fn start(
        &mut self,
        region: Arc<Region>,
        interval: std::ops::Range<usize>,
        volume: f32,
        paused: bool,
        progress: Option<Producer<RenderProgress>>,
        previous: Option<&OutputVoice>,
    ) -> Result<Option<OutputVoice>> {
        self.collect();
        if !region.current() {
            return Ok(None);
        }
        let origin = interval.start;
        let end = interval.end;
        ensure!(
            origin <= region.frame && region.frame < end && end <= region.source.frames,
            "Invalid prepared interval"
        );
        let start = region.frame - origin;
        let rate = f64::from(region.source.rate);
        let tail = (region.frame + region.prefix.len()).min(end);
        let state = Arc::new(OutputState {
            cursor: start.into(),
            volume: volume.to_bits().into(),
            state: (if paused {
                PlaybackState::Paused
            } else {
                PlaybackState::Playing
            } as u8)
                .into(),
            ..Default::default()
        });
        let clock = Arc::new(clock::Clock::new(start));
        let (samples, ahead) = RingBuffer::new(AHEAD);
        if tail < end {
            self.jobs.replace(Box::new(ReadAhead {
                region: region.clone(),
                state: state.clone(),
                end,
                next: tail,
                samples,
            }));
            let _ = self.wake.try_send(());
        }
        #[cfg(all(windows, feature = "qualification"))]
        let (trace, trace_rx) = diagnostics::AudioTrace::channel().unzip();
        let session = Box::new(Session {
            region,
            origin,
            end,
            position: (origin + start) as f64,
            tail,
            ahead,
            state: state.clone(),
            clock: clock.clone(),
            timing: Default::default(),
            progress,
            gain: volume,
            paused,
            #[cfg(all(windows, feature = "qualification"))]
            trace,
            #[cfg(all(windows, feature = "qualification"))]
            first: true,
        });
        // Publish before the transport reconciles the retired voice’s final listening block.
        if let Some(old) = previous {
            old.state.gate.fetch_or(CLOSED, AcqRel);
        }
        self.incoming.replace(session);
        Ok(Some(OutputVoice {
            state,
            clock,
            rate,
            #[cfg(all(windows, feature = "qualification"))]
            trace: trace_rx,
        }))
    }
}

struct Bus {
    commands: Arc<Latest<Session>>,
    returns: Producer<Box<Session>>,
    active: Option<Box<Session>>,
}

impl Bus {
    fn reclaim_closed(&mut self) {
        if self
            .active
            .as_ref()
            .is_some_and(|s| s.state.gate.load(Acquire) & CLOSED != 0)
            && !self.returns.is_full()
            && let Some(old) = self.active.take()
        {
            self.returns.push(old).expect("single return producer");
        }
    }
}

impl SoundData for Bus {
    type Error = Infallible;
    type Handle = ();
    fn into_sound(self) -> Result<(Box<dyn Sound>, ()), Infallible> {
        Ok((Box::new(self), ()))
    }
}
impl Sound for Bus {
    fn on_start_processing(&mut self) {
        self.reclaim_closed();
        if (self.active.is_none() || !self.returns.is_full())
            && let Some(next) = self.commands.take()
        {
            let old = self.active.replace(next);
            #[cfg(all(windows, feature = "qualification"))]
            if let Some(session) = &mut self.active
                && let Some(trace) = &mut session.trace
            {
                trace.cue_execute(session.region.frame);
            }
            if let Some(old) = old {
                self.returns.push(old).expect("single return producer");
            }
        }
        if let Some(s) = &mut self.active {
            match s.state.command.swap(0, AcqRel) {
                PAUSE => s.paused = true,
                RESUME => s.paused = false,
                _ => {}
            }
            s.timing.begin(&s.clock, Instant::now());
            #[cfg(all(windows, feature = "qualification"))]
            if let Some(trace) = &mut s.trace {
                trace.callback(s.position - s.origin as f64);
            }
        }
    }
    fn process(&mut self, out: &mut [Frame], dt: f64, _: &Info) {
        out.fill(Frame::ZERO);
        if let Some(s) = &mut self.active
            && s.state
                .gate
                .compare_exchange(0, RENDERING, Acquire, Acquire)
                .is_ok()
        {
            s.render(out, dt);
            s.state.gate.fetch_and(!RENDERING, Release);
        }
    }
    fn finished(&self) -> bool {
        Arc::strong_count(&self.commands) == 1
    }
}

struct Session {
    region: Arc<Region>,
    origin: usize,
    end: usize,
    position: f64,
    tail: usize,
    ahead: Consumer<Frame>,
    state: Arc<OutputState>,
    clock: Arc<clock::Clock>,
    timing: clock::Writer,
    progress: Option<Producer<RenderProgress>>,
    gain: f32,
    paused: bool,
    #[cfg(all(windows, feature = "qualification"))]
    trace: Option<diagnostics::AudioTrace>,
    #[cfg(all(windows, feature = "qualification"))]
    first: bool,
}

impl Session {
    fn render(&mut self, out: &mut [Frame], dt: f64) {
        let from = self.position;
        let ready = self.ahead.slots();
        let chunk = self.ahead.read_chunk(ready).expect("single audio consumer");
        let (a, b) = chunk.as_slices();
        let frame_at = |index: usize| {
            let index = index.clamp(self.region.frame, self.end - 1);
            if let Some(frame) = self.region.prefix.get(index - self.region.frame) {
                return *frame;
            }
            let i = index - self.tail;
            if i < a.len() { a[i] } else { b[i - a.len()] }
        };
        let available = (self.tail + ready).min(self.end);
        self.state.decoded.store(available - self.origin, Release);
        let rate = f64::from(self.region.source.rate);
        let target_gain = f32::from_bits(self.state.volume.load(Acquire));
        if self.state.settle_gain.swap(false, AcqRel) {
            self.gain = target_gain;
        }
        let gain_step = (target_gain - self.gain) / out.len().max(1) as f32;
        if !self.paused {
            for sample in out.iter_mut() {
                let frame = self.position as usize;
                if frame >= self.end {
                    break;
                }
                if (frame + 2).min(self.end - 1) >= available {
                    #[cfg(all(windows, feature = "qualification"))]
                    if let Some(trace) = &mut self.trace {
                        trace.underrun(frame);
                    }
                    break;
                }
                let pcm = kira::interpolate_frame(
                    frame_at(frame.saturating_sub(1)),
                    frame_at(frame),
                    frame_at(frame + 1),
                    frame_at(frame + 2),
                    self.position.fract() as f32,
                );
                self.gain += gain_step;
                *sample = pcm * self.gain;
                #[cfg(all(windows, feature = "qualification"))]
                if self.first {
                    if let Some(trace) = &mut self.trace {
                        trace.cue_pcm(
                            frame,
                            media_core::StereoFrame::new(sample.left, sample.right),
                        );
                    }
                    self.first = false;
                }
                self.position = (self.position + rate * dt).min(self.end as f64);
            }
        }
        let consume = (self.position as usize)
            .saturating_sub(1)
            .saturating_sub(self.tail)
            .min(ready);
        chunk.commit(consume);
        self.tail += consume;
        let from = from - self.origin as f64;
        let to = self.position - self.origin as f64;
        let frame = to as usize;
        if frame > from as usize {
            self.state.publish_cursor(
                frame,
                self.progress.as_mut().map(|queue| {
                    (
                        queue,
                        RenderProgress {
                            from: position_us((from as usize) as f64 / rate),
                            to: position_us(frame as f64 / rate),
                            at: listening::timestamp(),
                        },
                    )
                }),
                #[cfg(test)]
                || {},
            );
        }
        self.timing.rendered(
            &self.clock,
            from,
            to,
            out.len() as f64 * dt,
            rate,
            (available.saturating_sub(self.origin + 2) as f64).max(to),
        );
        let state = if self.position >= self.end as f64 {
            PlaybackState::Stopped
        } else if self.paused {
            PlaybackState::Paused
        } else {
            PlaybackState::Playing
        };
        self.state.state.store(state as u8, Release);
        #[cfg(all(windows, feature = "qualification"))]
        if let Some(trace) = &mut self.trace {
            trace.commit(
                frame,
                available.saturating_sub(self.origin),
                (state == PlaybackState::Playing).then_some(out.len() as f64 * dt * rate),
            );
        }
    }
}
