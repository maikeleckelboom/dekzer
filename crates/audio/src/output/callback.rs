//! A one-element, single-producer/single-consumer handoff in each direction.
//! The return envelope includes the unread inbox. Even if the device dies
//! between assignment and its next callback, the owner recovers the renderer.
use super::{Counters, MixConfig, OutputSettings};
use crate::signal::OutputTap;
use kira::backend::Renderer;
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

pub(super) struct Program {
    renderer: Renderer,
    tap: Option<OutputTap>,
    silent: bool,
    last_completion: Option<Instant>,
}

impl Program {
    pub fn new(renderer: Renderer) -> Self {
        Self {
            renderer,
            tap: None,
            silent: false,
            last_completion: None,
        }
    }

    pub fn attach(&mut self, settings: &OutputSettings, rate: u32) {
        self.renderer.on_change_sample_rate(rate);
        self.tap = Some(settings.signal.output_tap(rate));
        self.silent = settings.silent;
    }
}

struct Inbox {
    incoming: Consumer<Box<Program>>,
    program: Option<Box<Program>>,
}

pub(super) struct Exchange {
    pub send: Producer<Box<Program>>,
    returned: Consumer<Inbox>,
}

impl Exchange {
    pub fn recover(&mut self) -> Option<Box<Program>> {
        let mut inbox = self.returned.pop().ok()?;
        inbox.program.take().or_else(|| inbox.incoming.pop().ok())
    }
}

pub(super) struct Callback {
    #[cfg(all(windows, feature = "qualification"))]
    first_signal: Option<fn() -> i64>,
    inbox: Option<Inbox>,
    return_inbox: Producer<Inbox>,
    counters: Arc<Counters>,
    mix: MixConfig,
    cpu: Producer<f32>,
}

impl Callback {
    pub fn new(mix: MixConfig, counters: Arc<Counters>) -> (Self, Exchange, Consumer<f32>) {
        let (send, incoming) = RingBuffer::new(1);
        let (return_inbox, returned) = RingBuffer::new(1);
        let (cpu, ratios) = RingBuffer::new(100);
        let callback = Self {
            #[cfg(all(windows, feature = "qualification"))]
            first_signal: diagnostics::sample_clock(),
            inbox: Some(Inbox {
                incoming,
                program: None,
            }),
            return_inbox,
            counters,
            mix,
            cpu,
        };
        (callback, Exchange { send, returned }, ratios)
    }

    pub fn render(&mut self, output: &mut [f32], latency: Option<Duration>) {
        let start = Instant::now();
        let frames = output.len() / usize::from(self.mix.channels);
        self.counters.last_callback_us.store(
            start.duration_since(self.counters.epoch).as_micros() as u64,
            Ordering::Relaxed,
        );
        self.counters
            .callback_frames
            .store(frames as u32, Ordering::Relaxed);
        self.counters.latency_us.store(
            latency.map_or(u64::MAX, |t| t.as_micros() as u64),
            Ordering::Relaxed,
        );
        if self.counters.invalidated.load(Ordering::Acquire) {
            output.fill(0.);
            return;
        }
        let inbox = self.inbox.as_mut().expect("live callback inbox");
        if inbox.program.is_none()
            && let Ok(program) = inbox.incoming.pop()
        {
            if let Some(last) = program.last_completion {
                self.counters.switch_gap_us.store(
                    start.saturating_duration_since(last).as_micros() as u64,
                    Ordering::Relaxed,
                );
            }
            inbox.program = Some(program);
        }
        if let Some(program) = &mut inbox.program {
            program.renderer.on_start_processing();
            program.renderer.process(output, self.mix.channels);
            #[cfg(all(windows, feature = "qualification"))]
            if program.silent
                && let Some(clock) = self.first_signal
                && output.iter().any(|sample| sample.abs() > 0.)
            {
                self.counters.first_pcm.store(clock(), Ordering::Relaxed);
                self.first_signal = None;
            }
            program
                .tap
                .as_mut()
                .expect("attached output observer")
                .finish_buffer(output, self.mix.channels, program.silent, start);
            let end = Instant::now();
            program.last_completion = Some(end);
            self.counters
                .rendered_frames
                .fetch_add(frames as u64, Ordering::Relaxed);
            if frames != 0 {
                let ratio =
                    (end - start).as_secs_f32() * self.mix.sample_rate as f32 / frames as f32;
                let _ = self.cpu.push(ratio);
            }
        } else {
            output.fill(0.);
        }
        self.counters.callbacks.fetch_add(1, Ordering::Release);
    }
}

impl Drop for Callback {
    fn drop(&mut self) {
        if let Some(inbox) = self.inbox.take() {
            // Exactly one producer pushes exactly once into the one-place
            // queue, when CPAL retires its capture after the last callback.
            let _ = self.return_inbox.push(inbox);
        }
    }
}
