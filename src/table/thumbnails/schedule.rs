//! Give each visible browser one FIFO turn for a bounded decode operation.
use async_channel::{Receiver, Sender};
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};
use waveform::thumbnail::BackgroundDuty;

static DECODER: DecodeQueue = DecodeQueue::new();

pub(super) async fn decode<T>(
    current: &impl Fn() -> bool,
    work: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let turn = DECODER.acquire().await;
    // The Windows executor timer rounds short cooldowns to a system tick.
    // Only the holder uses the background thread. Other browsers await their turn.
    while current() {
        let rest = DECODER.rest();
        if rest.is_zero() {
            break;
        }
        std::thread::sleep(rest.min(Duration::from_millis(5)));
    }
    anyhow::ensure!(current(), "Thumbnail superseded");
    let stamp = crate::diagnostics::begin_stage();
    let started = Instant::now();
    let result = work();
    let duty = BackgroundDuty::new(25).expect("valid thumbnail duty");
    DECODER.0.lock().unwrap().ready_at = Some(Instant::now() + duty.rest_after(started.elapsed()));
    drop(turn);
    crate::diagnostics::stage(stamp, "thumbnail_decode_slice", 0, 0);
    result
}

struct QueueState {
    turns: VecDeque<Sender<()>>,
    ready_at: Option<Instant>,
}

struct DecodeQueue(Mutex<QueueState>);

impl DecodeQueue {
    const fn new() -> Self {
        Self(Mutex::new(QueueState {
            turns: VecDeque::new(),
            ready_at: None,
        }))
    }

    async fn acquire(&self) -> Turn<'_> {
        let (wake, ready) = async_channel::bounded(1);
        let first = {
            let mut state = self.0.lock().unwrap();
            let first = state.turns.is_empty();
            state.turns.push_back(wake.clone());
            first
        };
        let turn = Turn {
            queue: self,
            wake,
            ready,
        };
        if !first {
            turn.ready.recv().await.expect("queued decode turn");
        }
        turn
    }

    fn rest(&self) -> Duration {
        self.0
            .lock()
            .unwrap()
            .ready_at
            .map_or(Duration::ZERO, |ready| {
                ready.saturating_duration_since(Instant::now())
            })
    }
}

struct Turn<'a> {
    queue: &'a DecodeQueue,
    wake: Sender<()>,
    ready: Receiver<()>,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut state = self.queue.0.lock().unwrap();
        let position = state
            .turns
            .iter()
            .position(|wake| wake.same_channel(&self.wake))
            .expect("registered decode turn");
        state.turns.remove(position);
        if position == 0
            && let Some(wake) = state.turns.front()
        {
            wake.try_send(()).expect("wake next decode turn");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Context, Poll, Waker};

    #[test]
    fn queued_browsers_keep_their_turn_and_canceled_waiters_leave() {
        let queue = DecodeQueue::new();
        let mut cx = Context::from_waker(Waker::noop());
        let mut first = Box::pin(queue.acquire());
        let Poll::Ready(first) = first.as_mut().poll(&mut cx) else {
            panic!("first browser should get the decoder");
        };
        let mut canceled = Box::pin(queue.acquire());
        let mut second = Box::pin(queue.acquire());
        assert!(canceled.as_mut().poll(&mut cx).is_pending());
        assert!(second.as_mut().poll(&mut cx).is_pending());
        drop(canceled);
        drop(first);

        let mut next_chunk = Box::pin(queue.acquire());
        assert!(next_chunk.as_mut().poll(&mut cx).is_pending());
        let Poll::Ready(second) = second.as_mut().poll(&mut cx) else {
            panic!("waiting browser should precede the next chunk");
        };
        assert!(next_chunk.as_mut().poll(&mut cx).is_pending());
        drop(second);
        assert!(next_chunk.as_mut().poll(&mut cx).is_ready());
        assert!(queue.0.lock().unwrap().turns.is_empty());
    }
}
