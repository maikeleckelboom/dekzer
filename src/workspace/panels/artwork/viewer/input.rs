//! Who owns a press on the stage, and what the wheel, a touchpad and the
//! keyboard do. At fit, a drag moves the sequence and follows the pointer
//! without lag; zoomed in, it moves the image. A press that never moves past
//! the threshold is a click: on a neighbor it travels there, on the backdrop
//! of the full-window view it closes that view. Releasing outside the stage
//! or the window, losing capture or focus ends the press without a click.
//!
//! At Fit a wheel notch steps along the sequence. Fine scrolling carries
//! it continuously. Both pan a magnified image. Ctrl+wheel and pinch
//! magnify at the pointer.
use super::{ArtworkViewer, Gesture, Pressing, ViewerEvent};
use crate::{
    artwork::edition::{View, Zoom},
    workspace::panels::artwork::{Chrome, carousel::Axis},
};
use gpui_kit::{prelude::*, *};
use std::time::{Duration, Instant};

actions!(artwork_viewer, [ToggleFullWindow, LeaveArtwork]);

/// The reader's commands that its buttons name, so their tooltips show the
/// keys that perform them.
pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("f", ToggleFullWindow, Some("ArtworkViewer")),
        KeyBinding::new("escape", LeaveArtwork, Some("ArtworkViewer")),
    ]);
}

/// Movement before a press becomes a drag, in logical pixels.
const DRAG_THRESHOLD: f32 = 4.;
/// A release faster than this moves on to the next image in its direction,
/// in logical pixels per second.
const FLICK: f32 = 420.;
/// How much of the pointer's recent path measures its speed.
const VELOCITY_WINDOW: Duration = Duration::from_millis(90);
/// Proportional zoom per line of a Ctrl wheel or pinch.
const PINCH_ZOOM: f32 = 0.06;
/// A key press zooms by this factor.
const KEY_ZOOM: f32 = 1.25;
/// Logical pixels a touchpad line moves.
const LINE: f32 = 32.;
/// A touchpad scroll settles on the nearest image once it pauses this long.
const SCROLL_SETTLE: Duration = Duration::from_millis(140);
/// How long scrolling counts as a touchpad after its last fine event.
const TOUCHPAD_HOLD: Duration = Duration::from_millis(250);

impl ArtworkViewer {
    fn local(&self, position: Point<Pixels>) -> Option<(f32, f32)> {
        let (bounds, _) = self.stage.bounds.get()?;
        Some((
            f32::from(position.x - bounds.origin.x),
            f32::from(position.y - bounds.origin.y),
        ))
    }

    fn axis(&self) -> Axis {
        self.stage
            .track
            .as_ref()
            .map_or(Axis::Horizontal, |t| t.axis)
    }

    pub(super) fn press(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        let Some(at) = self.local(e.position) else {
            return;
        };
        let hit = match &self.stage.track {
            Some(track) if self.stage.view.is_fit() => track.hit(self.stage.travel.drawn, at),
            _ => self.current_dims().map(|_| self.stage.travel.index),
        };
        if e.click_count == 2 {
            if hit == Some(self.stage.travel.index) || !self.stage.view.is_fit() {
                self.toggle_zoom(Some(e.position), cx);
            }
            return;
        }
        #[cfg(windows)]
        let capture =
            crate::ui::pointer_capture::PointerCapture::acquire(window, cx, |v, _, cx| {
                v.cancel_gesture(cx);
            });
        self.stage.gesture = Some(Gesture {
            down: e.position,
            last: e.position,
            kind: Pressing::Pressed {
                hit,
                backdrop: self.immersive.is_some() && hit.is_none(),
            },
            #[cfg(windows)]
            _capture: capture,
        });
        cx.notify();
    }

    pub(super) fn drag(
        &mut self,
        position: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !window.is_window_active() {
            self.cancel_gesture(cx);
            return;
        }
        let fit = self.stage.view.is_fit();
        let several = self.count() > 1;
        let drawn = self.stage.travel.drawn;
        let dims = self.current_dims();
        let Some(track) = self.stage.track.clone() else {
            return;
        };
        let Some(gesture) = &mut self.stage.gesture else {
            return;
        };
        let moved = position - gesture.down;
        let step = position - gesture.last;
        gesture.last = position;
        if let Pressing::Pressed { .. } = gesture.kind {
            if f32::from(moved.x).hypot(f32::from(moved.y)) < DRAG_THRESHOLD {
                return;
            }
            gesture.kind = if !fit {
                Pressing::Pan
            } else if several {
                Pressing::Travel {
                    start: drawn,
                    samples: Vec::new(),
                }
            } else {
                Pressing::Pan
            };
        }
        match &mut gesture.kind {
            Pressing::Travel { start, samples } => {
                let along = track.axis.split((f32::from(moved.x), f32::from(moved.y))).0;
                let now = Instant::now();
                samples.retain(|(at, _)| now.duration_since(*at) <= VELOCITY_WINDOW);
                samples.push((now, along));
                // The pointer carries the images with it.
                self.stage.travel.held = Some(track.moved(*start, -along));
            }
            Pressing::Pan => {
                let Some(dims) = dims.filter(|_| !fit) else {
                    return;
                };
                self.stage
                    .view
                    .pan_by((f32::from(step.x), f32::from(step.y)), dims, &track.frame);
                self.examined(cx);
            }
            Pressing::Pressed { .. } => return,
        }
        cx.notify();
    }

    pub(super) fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gesture) = self.stage.gesture.take() else {
            return;
        };
        match gesture.kind {
            Pressing::Pressed { hit, backdrop } => {
                if let Some(index) = hit
                    && index != self.stage.travel.index
                {
                    self.choose(index, cx);
                } else if backdrop {
                    self.exit_immersive(window, cx);
                }
            }
            Pressing::Travel { mut samples, .. } => {
                let held = self.stage.travel.held.unwrap_or(self.stage.travel.drawn);
                // A pointer held still before release does not flick.
                let now = Instant::now();
                samples.retain(|(at, _)| now.duration_since(*at) <= VELOCITY_WINDOW);
                let velocity = match (samples.first(), samples.last()) {
                    (Some((t0, a)), Some((t1, b))) if t1 > t0 => {
                        (b - a) / t1.duration_since(*t0).as_secs_f32()
                    }
                    _ => 0.,
                };
                // The pointer moving back along the axis brings later images.
                let index = if velocity <= -FLICK {
                    held.floor() + 1.
                } else if velocity >= FLICK {
                    held.ceil() - 1.
                } else {
                    held
                };
                self.release_travel(index, cx);
            }
            Pressing::Pan => {}
        }
        cx.notify();
    }

    /// End a press without a click: capture or focus was lost, or the
    /// button was released where the stage could not see it.
    pub(super) fn cancel_gesture(&mut self, cx: &mut Context<Self>) {
        if let Some(gesture) = self.stage.gesture.take()
            && let Pressing::Travel { .. } = gesture.kind
        {
            let held = self.stage.travel.held.unwrap_or(self.stage.travel.drawn);
            self.release_travel(held, cx);
        }
        cx.notify();
    }

    pub(super) fn gesture_active(&self) -> bool {
        self.stage.gesture.is_some()
    }

    pub(super) fn dragging(&self) -> bool {
        self.stage
            .gesture
            .as_ref()
            .is_some_and(|g| !matches!(g.kind, Pressing::Pressed { .. }))
    }

    // Zoom.

    fn zoom(
        &mut self,
        factor: Option<f32>,
        pointer: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let (Some(dims), Some(track), Some((stage, _))) = (
            self.current_dims(),
            self.stage.track.clone(),
            self.stage_size(),
        ) else {
            return;
        };
        // Zoom applies to the image at rest in the middle.
        if !self.stage.travel.settled() {
            let index = self.stage.travel.target().round() as isize;
            self.go_index(index, super::Motion::Jump, cx);
        }
        let at = pointer
            .and_then(|p| self.local(p))
            .unwrap_or((stage.0 / 2., stage.1 / 2.));
        match factor {
            Some(factor) => self.stage.view.zoom_at(factor, at, dims, &track.frame),
            None => self
                .stage
                .view
                .set_zoom(Zoom::Actual, at, dims, &track.frame),
        }
        self.stage.zoomed_at = Some(Instant::now());
        self.examined(cx);
        cx.emit(ViewerEvent::Changed);
        cx.notify();
    }

    fn fit(&mut self, cx: &mut Context<Self>) {
        if !self.stage.view.is_fit() {
            self.stage.view = View::default();
            self.sync_slideshow(cx);
            cx.notify();
        }
    }

    /// Fit, or show the source's own pixels: what a double-click and the
    /// zoom label toggle between.
    pub(super) fn toggle_zoom(&mut self, pointer: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.stage.view.is_fit() {
            self.zoom(None, pointer, cx);
        } else {
            self.fit(cx);
        }
    }

    pub(super) fn wheel(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        if self.edition.is_none() || self.stage.gesture.is_some() {
            return;
        }
        let now = Instant::now();
        match e.delta {
            ScrollDelta::Lines(lines) if e.modifiers.control => {
                self.zoom(Some((lines.y * PINCH_ZOOM).exp()), Some(e.position), cx);
            }
            ScrollDelta::Pixels(delta) if e.modifiers.control => {
                self.zoom(
                    Some((f32::from(delta.y) / 200.).exp()),
                    Some(e.position),
                    cx,
                );
            }
            ScrollDelta::Lines(lines) => {
                let notches = lines.y / crate::platform::system::wheel_lines();
                let whole =
                    lines.x == 0. && notches != 0. && (notches - notches.round()).abs() < 0.001;
                let touchpad = self.stage.touchpad_until.is_some_and(|until| now < until);
                if whole && !touchpad && self.stage.view.is_fit() {
                    if self.count() > 1 {
                        self.step(-notches.round() as isize, cx);
                    }
                } else {
                    if !whole {
                        self.stage.touchpad_until = Some(now + TOUCHPAD_HOLD);
                    }
                    self.scroll_by((lines.x * LINE, lines.y * LINE), cx);
                }
            }
            ScrollDelta::Pixels(delta) => {
                self.scroll_by((f32::from(delta.x), f32::from(delta.y)), cx);
            }
        }
        cx.stop_propagation();
    }

    /// A touchpad moves a zoomed image, or the sequence at fit, then settles
    /// on the nearest image once it pauses.
    fn scroll_by(&mut self, delta: (f32, f32), cx: &mut Context<Self>) {
        if self.stage.gesture.is_some() {
            return;
        }
        let Some(track) = self.stage.track.clone() else {
            return;
        };
        if !self.stage.view.is_fit() {
            if let Some(dims) = self.current_dims() {
                self.stage.view.pan_by(delta, dims, &track.frame);
                self.examined(cx);
                cx.notify();
            }
            return;
        }
        if self.count() < 2 {
            return;
        }
        let (along, across) = track.axis.split(delta);
        let along = if along.abs() >= across.abs() {
            along
        } else {
            across
        };
        let from = self.stage.travel.held.unwrap_or(self.stage.travel.drawn);
        self.stage.travel.held = Some(track.moved(from, -along));
        self.stage.scroll_settle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SCROLL_SETTLE).await;
            let _ = this.update(cx, |v, cx| {
                if v.stage.gesture.is_none()
                    && let Some(held) = v.stage.travel.held
                {
                    v.release_travel(held, cx);
                }
            });
        }));
        cx.notify();
    }

    /// Escape steps back one level: out of arranging, out of the full
    /// window, back to the whole picture, and finally out of the reader
    /// where it stands in for a release's tracks.
    pub(super) fn leave(&mut self, _: &LeaveArtwork, window: &mut Window, cx: &mut Context<Self>) {
        if self.arrangement.is_some() {
            self.cancel_arrangement(cx);
        } else if self.immersive.is_some() {
            self.exit_immersive(window, cx);
        } else if !self.stage.view.is_fit() {
            self.fit(cx);
        } else if self.chrome == Chrome::Browser {
            cx.emit(ViewerEvent::Close);
        } else {
            cx.propagate();
        }
    }

    pub(super) fn full_window_key(
        &mut self,
        _: &ToggleFullWindow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.arrangement.is_some() {
            cx.propagate();
        } else {
            self.toggle_immersive(window, cx);
        }
    }

    pub(super) fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.arrangement.is_some() {
            return;
        }
        let modifiers = e.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        let axis = self.axis();
        match (e.keystroke.key.as_str(), axis) {
            ("left", Axis::Horizontal) | ("up", Axis::Vertical) | ("pageup", _) => {
                self.step(-1, cx)
            }
            ("right", Axis::Horizontal) | ("down", Axis::Vertical) | ("pagedown", _) => {
                self.step(1, cx)
            }
            ("home", _) => self.select(0, cx),
            ("end", _) => self.select(self.count().saturating_sub(1), cx),
            ("+" | "=", _) => self.zoom(Some(KEY_ZOOM), None, cx),
            ("-", _) => self.zoom(Some(1. / KEY_ZOOM), None, cx),
            ("0", _) => self.fit(cx),
            ("1", _) => self.zoom(None, None, cx),
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    /// Follow the press wherever the pointer goes until its button is
    /// released. Installed while painting the stage.
    pub(super) fn listen_for_press(viewer: &WeakEntity<Self>, window: &mut Window) {
        let moving = viewer.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let _ = moving.update(cx, |v, cx| {
                if v.stage.gesture.is_none() {
                    return;
                }
                if e.pressed_button == Some(MouseButton::Left) {
                    v.drag(e.position, window, cx);
                    if v.dragging() {
                        cx.stop_propagation();
                    }
                } else {
                    // The button came up where no event reached the stage.
                    v.cancel_gesture(cx);
                }
            });
        });
        let releasing = viewer.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                return;
            }
            let _ = releasing.update(cx, |v, cx| {
                if v.stage.gesture.is_some() {
                    v.release(window, cx);
                }
            });
        });
    }
}
