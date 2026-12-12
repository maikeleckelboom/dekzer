//! Stereo observations cross the callback boundary in complete, sequence-stamped blocks.
//! Only output activation and the analysis worker access the consumer mutex.
use media_core::StereoFrame;
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{
            AtomicU64, AtomicUsize,
            Ordering::{AcqRel, Acquire, Relaxed, Release},
        },
    },
    time::{Duration, Instant},
};

pub const BLOCK: usize = 128;
const SLOTS: usize = 256;

pub struct Block {
    pub epoch: u64,
    pub start: u64,
    pub rate: u32,
    /// When the block's first frame is heard, on the clock the playhead
    /// uses: the render callback's start plus the frame's offset in its
    /// buffer. Later frames follow at the sample rate.
    pub heard: Instant,
    pub frames: [StereoFrame; BLOCK],
}

#[derive(Default)]
pub struct Capture {
    readers: AtomicUsize,
    epoch: AtomicU64,
    latest_end: AtomicU64,
    consumer: Mutex<Option<Arc<Mutex<Consumer<Block>>>>>,
}

pub struct Demand(Arc<Capture>);
impl Drop for Demand {
    fn drop(&mut self) {
        self.0.readers.fetch_sub(1, AcqRel);
    }
}

impl Capture {
    pub fn has_demand(&self) -> bool {
        self.readers.load(Relaxed) != 0
    }
    pub fn writer(&self) -> Writer {
        let (producer, reader) = RingBuffer::new(SLOTS);
        // A replacement device starts a new frame sequence. A panel can
        // subscribe after construction and before the first completed block.
        let mut consumer = self.consumer.lock().unwrap();
        self.latest_end.store(0, Release);
        let retired = consumer.replace(Arc::new(Mutex::new(reader)));
        drop(consumer);
        drop(retired);
        Writer {
            producer,
            epoch: 0,
            next: 0,
            partial: [StereoFrame::ZERO; BLOCK],
            filled: 0,
            heard: None,
        }
    }
    pub fn subscribe(self: &Arc<Self>) -> Demand {
        if self.readers.fetch_add(1, AcqRel) == 0 {
            self.reset();
        }
        Demand(self.clone())
    }
    pub fn reset(&self) {
        self.epoch.fetch_add(1, AcqRel);
    }
    pub fn position(&self) -> u64 {
        self.latest_end.load(Acquire)
    }
    pub fn epoch(&self) -> u64 {
        self.epoch.load(Acquire)
    }

    /// A stalled worker gets at most one ringful per pass. Missed blocks are
    /// visible as gaps even when the producer couldn't enqueue a newer block.
    pub fn drain(&self, mut take: impl FnMut(Block)) -> u64 {
        // The worker can run several transforms inside take(). Activation only
        // swaps the consumer slot, so an FFT on a retired ring cannot delay it.
        let reader = self.consumer.lock().unwrap().clone();
        if let Some(reader) = reader {
            let mut rx = reader.lock().unwrap();
            for _ in 0..rx.slots() {
                if let Ok(block) = rx.pop() {
                    take(block);
                }
            }
        }
        self.latest_end.load(Acquire)
    }
}

pub struct Writer {
    producer: Producer<Block>,
    epoch: u64,
    next: u64,
    partial: [StereoFrame; BLOCK],
    filled: usize,
    heard: Option<Instant>,
}

impl Writer {
    /// `heard` is when the first of `frames` is heard.
    pub fn observe(
        &mut self,
        capture: &Capture,
        rate: u32,
        heard: Instant,
        mut frames: &[StereoFrame],
    ) {
        if !capture.has_demand() {
            return;
        }
        let epoch = capture.epoch();
        if epoch != self.epoch {
            self.filled = 0;
            self.epoch = epoch;
        }
        let mut offset = 0;
        while !frames.is_empty() {
            let n = frames.len().min(BLOCK - self.filled);
            if self.filled == 0 {
                // Integer nanoseconds: no float formatting or allocation here.
                let nanos = offset as u64 * 1_000_000_000 / u64::from(rate.max(1));
                self.heard = Some(heard + Duration::from_nanos(nanos));
            }
            self.partial[self.filled..self.filled + n].copy_from_slice(&frames[..n]);
            frames = &frames[n..];
            offset += n;
            self.filled += n;
            if self.filled == BLOCK {
                let accepted = self
                    .producer
                    .push(Block {
                        epoch,
                        start: self.next,
                        rate,
                        heard: self.heard.unwrap_or(heard),
                        frames: self.partial,
                    })
                    .is_ok();
                self.next += BLOCK as u64;
                self.filled = 0;
                capture.latest_end.store(self.next, Release);
                if let Some(d) = diagnostics::get() {
                    let counter = if accepted {
                        &d.capture_frames
                    } else {
                        &d.capture_drops
                    };
                    counter.fetch_add(BLOCK as u64, Relaxed);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overflow_restart_and_partial_blocks_preserve_stereo_and_report_gaps() {
        let capture = Arc::new(Capture::default());
        let mut writer = capture.writer();
        let chunk = [StereoFrame::new(0.25, -0.75); BLOCK];
        writer.observe(&capture, 48000, Instant::now(), &chunk);
        assert_eq!(capture.drain(|_| panic!()), 0);
        let first = capture.subscribe();
        for _ in 0..SLOTS + 3 {
            writer.observe(&capture, 48000, Instant::now(), &chunk);
        }
        let mut count = 0;
        let end = capture.drain(|b| {
            assert_eq!(b.start, count * BLOCK as u64);
            assert_eq!(b.frames, chunk);
            count += 1;
        });
        assert_eq!(count as usize, SLOTS);
        assert_eq!(end, ((SLOTS + 3) * BLOCK) as u64);
        let epoch = capture.epoch();
        let second = capture.subscribe();
        drop(first);
        writer.observe(&capture, 48000, Instant::now(), &chunk[..9]);
        assert_eq!(capture.epoch(), epoch);
        capture.reset();
        writer.observe(&capture, 96000, Instant::now(), &[StereoFrame::ZERO; BLOCK]);
        let mut seen = false;
        capture.drain(|b| {
            seen = true;
            assert_eq!((b.start, b.epoch, b.rate), (end, capture.epoch(), 96000));
            assert_eq!(b.frames, [StereoFrame::ZERO; BLOCK]);
        });
        assert!(seen);
        drop(second);
        let old = capture.epoch();
        let _new = capture.subscribe();
        assert_ne!(old, capture.epoch());
    }
    #[test]
    fn replacement_writer_starts_at_zero_while_an_old_block_is_still_being_analyzed() {
        let capture = Arc::new(Capture::default());
        let demand = capture.subscribe();
        let mut old = capture.writer();
        old.observe(
            &capture,
            48000,
            Instant::now(),
            &[StereoFrame::ZERO; BLOCK * 2],
        );
        assert_eq!(capture.position(), (BLOCK * 2) as u64);
        drop(old);
        std::thread::scope(|scope| {
            let (entered, draining) = std::sync::mpsc::sync_channel(0);
            let (release, proceed) = std::sync::mpsc::sync_channel(0);
            let old_capture = &capture;
            scope.spawn(move || {
                old_capture.drain(|block| {
                    if block.start == 0 {
                        entered.send(()).unwrap();
                        // A stalled spectral transform must not hold the route slot.
                        proceed
                            .recv_timeout(std::time::Duration::from_secs(3))
                            .unwrap();
                    }
                });
            });
            draining.recv().unwrap();
            let mut new = capture.writer();
            capture.reset();
            assert_eq!(capture.position(), 0);
            new.observe(&capture, 96000, Instant::now(), &[StereoFrame::ZERO; BLOCK]);
            release.send(()).unwrap();
        });
        capture.drain(|b| assert_eq!((b.start, b.rate, b.epoch), (0, 96000, capture.epoch())));
        drop(demand);
    }
    #[test]
    fn blocks_carry_when_their_first_frame_is_heard_across_callbacks() {
        let capture = Arc::new(Capture::default());
        let _demand = capture.subscribe();
        let mut writer = capture.writer();
        let callback = Instant::now();
        // 200 frames: one full block, then 72 frames of the next.
        writer.observe(
            &capture,
            48000,
            callback,
            &[StereoFrame::new(0.5, 0.5); 200],
        );
        let later = callback + Duration::from_millis(10);
        writer.observe(&capture, 48000, later, &[StereoFrame::new(0.5, 0.5); 200]);
        let mut heard = vec![];
        capture.drain(|b| heard.push((b.start, b.heard)));
        assert_eq!(heard.len(), 3);
        assert_eq!(heard[0], (0, callback));
        // The second block began 128 frames into the first callback.
        assert_eq!(
            heard[1].1 - callback,
            Duration::from_nanos(128 * 1_000_000_000 / 48000)
        );
        // The third began 56 frames into the second callback.
        assert_eq!(
            heard[2].1 - later,
            Duration::from_nanos(56 * 1_000_000_000 / 48000)
        );
    }
}
