//! All decks in the workspace, and the compact waveform's playhead, use one
//! native frame request. Motion updates textures the scene already
//! references. Layout owns bounds and hit testing.
use gpui_kit::*;
use std::{cell::RefCell, rc::Rc, time::Instant};

/// Use the timing of this window's current native request. The scheduled
/// refresh slot removes immediate-mode wake jitter from the audio sample.
pub(crate) fn frame_nanos(now: Instant) -> Instant {
    #[cfg(windows)]
    if let Some(tick) = gpui_windows_gpu::frame_tick() {
        return tick.sample_at;
    }
    now
}

/// The display's frame period, when the native frame clock reports one.
pub(crate) fn frame_period() -> Option<std::time::Duration> {
    #[cfg(windows)]
    if let Some(tick) = gpui_windows_gpu::frame_tick() {
        return Some(tick.period);
    }
    None
}

#[cfg(windows)]
fn signed_ns(a: Instant, b: Instant) -> i64 {
    a.saturating_duration_since(b).as_nanos() as i64
        - b.saturating_duration_since(a).as_nanos() as i64
}

/// A surface that moves with the shared frame.
pub(crate) trait Animate: Sized + 'static {
    /// Draws the frame shown at `now`. Returns whether it keeps moving.
    fn advance(&mut self, now: Instant, window: &mut Window, cx: &mut Context<Self>) -> bool;
}

type Advance = fn(&Motion, &AnyWeakEntity, Instant, &mut Window, &mut App);

/// A surface waiting for the next frame. The function knows the surface's
/// type, so queuing one allocates nothing.
#[derive(Clone)]
struct Pending {
    surface: AnyWeakEntity,
    advance: Advance,
}

fn advance_deck<T: Animate>(
    motion: &Motion,
    surface: &AnyWeakEntity,
    now: Instant,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(deck) = surface.upgrade().and_then(|s| s.downcast::<T>().ok()) else {
        return;
    };
    deck.update(cx, |deck, cx| {
        if deck.advance(now, window, cx) {
            motion.request(cx.weak_entity(), window);
        }
    });
}

fn advance_strip<T: Animate>(
    motion: &Motion,
    surface: &AnyWeakEntity,
    now: Instant,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(strip) = surface.upgrade().and_then(|s| s.downcast::<T>().ok()) else {
        return;
    };
    strip.update(cx, |strip, cx| {
        if strip.advance(now, window, cx) {
            motion.request_strip(cx.weak_entity(), window);
        }
    });
}

#[derive(Clone, Default)]
pub(crate) struct Motion(Rc<RefCell<MotionState>>);

#[derive(Default)]
struct MotionState {
    decks: Vec<Pending>,
    presented: Vec<AnyWeakEntity>,
    spare: Vec<Pending>,
    /// The compact waveform waiting for the next frame.
    strip: Option<Pending>,
    armed: bool,
}

impl Motion {
    /// Records whether a deck is on screen. A deck leaving the screen also
    /// leaves the next frame.
    pub(crate) fn set_presented<T: 'static>(&self, deck: WeakEntity<T>, presented: bool) {
        let mut state = self.0.borrow_mut();
        let id = deck.entity_id();
        if presented {
            state.presented.push(deck.into());
        } else {
            state.presented.retain(|view| view.entity_id() != id);
            state.decks.retain(|view| view.surface.entity_id() != id);
        }
    }

    /// Moves `owner` and every presented deck that `follows` on the next
    /// frame.
    pub(crate) fn follow<T: Animate>(
        &self,
        owner: EntityId,
        follows: impl Fn(&T) -> bool,
        window: &mut Window,
        cx: &App,
    ) {
        let presented = self.0.borrow().presented.clone();
        for deck in presented {
            // The owner is being updated, so it is not read.
            let moves = deck.entity_id() == owner
                || deck
                    .upgrade()
                    .and_then(|view| view.downcast::<T>().ok())
                    .is_some_and(|view| follows(view.read(cx)));
            if moves {
                self.queue(Pending {
                    surface: deck,
                    advance: advance_deck::<T>,
                });
                self.request_frame(window);
            }
        }
    }

    /// Moves a deck on the next frame.
    pub(crate) fn request<T: Animate>(&self, deck: WeakEntity<T>, window: &mut Window) {
        self.queue(Pending {
            surface: deck.into(),
            advance: advance_deck::<T>,
        });
        self.request_frame(window);
    }

    fn queue(&self, deck: Pending) {
        let mut state = self.0.borrow_mut();
        let id = deck.surface.entity_id();
        if !state
            .decks
            .iter()
            .any(|held| held.surface.entity_id() == id)
        {
            state.decks.push(deck);
        }
    }

    /// Moves the compact waveform's playhead on the next frame, together
    /// with every deck that moves.
    pub(crate) fn request_strip<T: Animate>(&self, strip: WeakEntity<T>, window: &mut Window) {
        self.0.borrow_mut().strip = Some(Pending {
            surface: strip.into(),
            advance: advance_strip::<T>,
        });
        self.request_frame(window);
    }

    /// Requests a retained presentation unless one is already pending.
    pub(crate) fn request_frame(&self, window: &mut Window) -> bool {
        let mut state = self.0.borrow_mut();
        if state.armed {
            return false;
        }
        state.armed = true;
        drop(state);
        let requested = diagnostics::begin_stage();
        #[cfg(windows)]
        gpui_windows_gpu::present_retained_next_frame(window);
        let motion = self.clone();
        diagnostics::stage(requested, "wave_request", 0, 0);
        window.on_next_frame(move |window, cx| {
            let (decks, strip) = {
                let mut state = motion.0.borrow_mut();
                state.armed = false;
                let spare = std::mem::take(&mut state.spare);
                (
                    std::mem::replace(&mut state.decks, spare),
                    state.strip.take(),
                )
            };
            let mut decks = decks;
            let woke = Instant::now();
            let now = frame_nanos(woke);
            let start = diagnostics::begin_stage();
            let count = decks.len() as u64;
            diagnostics::stage(requested, "wave_request_to_dispatch", count, 0);
            #[cfg(windows)]
            if let Some(tick) = gpui_windows_gpu::frame_tick() {
                diagnostics::stage(
                    start,
                    "wave_frame_target",
                    signed_ns(tick.intended_at, woke) as u64,
                    tick.period.as_nanos() as u64,
                );
                diagnostics::stage(
                    start,
                    "wave_frame_signal",
                    woke.saturating_duration_since(tick.at).as_nanos() as u64,
                    signed_ns(tick.sample_at, tick.at) as u64,
                );
            }
            for deck in decks.drain(..) {
                (deck.advance)(&motion, &deck.surface, now, window, cx);
            }
            motion.0.borrow_mut().spare = decks;
            if let Some(strip) = strip {
                (strip.advance)(&motion, &strip.surface, now, window, cx);
            }
            let lag = woke.saturating_duration_since(now).as_micros() as u64;
            diagnostics::stage(start, "wave_frame", count, lag);
        });
        true
    }
}
