//! A value the pointer scrubs and the keyboard types.
//!
//! At rest it is a quiet readout. Dragging it along its axis adjusts the
//! value continuously, on a logarithmic scale where the value spans orders of
//! magnitude, so every stretch of travel changes it by the same proportion.
//! Shift slows the travel for fine adjustment. A click without travel opens
//! the value for exact entry. Escape or a right click during a drag restores
//! the value the press began with.
//!
//! The owner keeps the value. The control reports each change as a preview
//! while the pointer moves, and as a commit or a cancellation when the
//! gesture or entry ends. Every gesture ends in one or the other: a drag the
//! listener does not finish, because the pointer is taken away, the window
//! deactivates or the owner interrupts it, settles where it is, as a release
//! would, so what is shown is always what is kept. An entry that does not
//! read as a value stays open and says so.
use crate::theme::{materials, size};
use gpui_kit::{
    IntoElement,
    assets::IconName,
    component::{
        Icon, Sizable, h_flex,
        input::{Input, InputEvent, InputState},
    },
    prelude::*,
    *,
};
use std::rc::Rc;

/// What a reported value means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// The pointer is still adjusting the value.
    Preview,
    /// The value is settled: a drag released, a key pressed, an entry made.
    Commit,
    /// The gesture was abandoned: the value is the one it began with.
    Cancel,
}

type OnChange = Rc<dyn Fn(f64, Change, &mut Window, &mut App)>;
type Parse = Rc<dyn Fn(&str) -> Option<f64>>;

/// Travel in logical pixels before a press becomes a drag, so a click with
/// a slightly unsteady hand still opens the entry.
const THRESHOLD: f32 = 3.;
/// Shift divides the travel's effect by this much.
const FINE: f64 = 10.;

/// How travel maps onto the value: proportionally, so a stretch of travel
/// changes a millisecond and a minute alike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    /// Each logical pixel multiplies the value by `e^per_pixel`.
    pub per_pixel: f64,
    /// Each key step multiplies the value by this much.
    pub step: f64,
}

impl Scale {
    fn travel(self, from: f64, pixels: f64) -> f64 {
        from * (self.per_pixel * pixels).exp()
    }

    /// `steps` key steps from `from`; fractional steps are finer.
    fn step(self, from: f64, steps: f64) -> f64 {
        from * self.step.powf(steps)
    }
}

#[derive(IntoElement)]
pub struct DragValue {
    id: ElementId,
    value: f64,
    range: (f64, f64),
    scale: Scale,
    label: SharedString,
    entry: SharedString,
    name: SharedString,
    icon: Option<IconName>,
    vertical: bool,
    width: Pixels,
    height: Pixels,
    parse: Parse,
    on_change: OnChange,
    state: Option<Entity<State>>,
}

impl DragValue {
    /// A value in `range`, read as `label` and adjusted along the horizontal
    /// axis unless [`Self::vertical`] says otherwise.
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        value: f64,
        range: (f64, f64),
        scale: Scale,
    ) -> Self {
        Self {
            id: id.into(),
            value,
            range,
            scale,
            label: SharedString::default(),
            entry: SharedString::default(),
            name: name.into(),
            icon: None,
            vertical: false,
            width: px(88.),
            height: px(22.),
            parse: Rc::new(|text| text.trim().parse().ok()),
            on_change: Rc::new(|_, _, _, _| {}),
            state: None,
        }
    }

    /// Keep the control's state with its owner, which can then focus it,
    /// close its entry or inspect it. Otherwise the element keeps it.
    pub fn state(mut self, state: &Entity<State>) -> Self {
        self.state = Some(state.clone());
        self
    }

    /// The readout at rest, and the text an entry starts from.
    pub fn label(mut self, label: impl Into<SharedString>, entry: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self.entry = entry.into();
        self
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Drag along the vertical axis: up increases. Otherwise right does.
    pub fn vertical(mut self, vertical: bool) -> Self {
        self.vertical = vertical;
        self
    }

    /// A stable size, so the readout never shifts what sits beside it.
    pub fn size(mut self, width: Pixels, height: Pixels) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    pub fn parse(mut self, parse: impl Fn(&str) -> Option<f64> + 'static) -> Self {
        self.parse = Rc::new(parse);
        self
    }

    pub fn on_change(mut self, f: impl Fn(f64, Change, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Rc::new(f);
        self
    }
}

/// The gesture in progress.
struct Press {
    /// Where travel is measured from, and the value there.
    origin: Point<Pixels>,
    anchor: f64,
    /// The value the press began with, restored on cancel.
    start: f64,
    current: f64,
    dragging: bool,
    fine: bool,
    /// Where the gesture's outcome is reported.
    on_change: OnChange,
    #[cfg(windows)]
    _capture: Option<crate::pointer_capture::PointerCapture>,
}

/// What the control keeps between frames.
pub struct State {
    focus: FocusHandle,
    press: Option<Press>,
    editor: Option<Entity<InputState>>,
    /// The entry's text does not read as a value.
    invalid: bool,
    _entry: Option<Subscription>,
}

impl State {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            press: None,
            editor: None,
            invalid: false,
            _entry: None,
        }
    }

    #[cfg(all(windows, feature = "qualification"))]
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The exact entry, while it is open.
    #[cfg(all(windows, feature = "qualification"))]
    pub fn entry(&self) -> Option<&Entity<InputState>> {
        self.editor.as_ref()
    }

    /// End whatever the control is doing without the listener, as when the
    /// window deactivates, the owner leaves the screen or its subject
    /// changes. An open entry closes unapplied. A drag settles where it is,
    /// and its value is returned for the owner to keep, as a release would
    /// have reported it.
    pub fn interrupt(&mut self, cx: &mut Context<Self>) -> Option<f64> {
        let entry = self.editor.take().is_some();
        self._entry = None;
        self.invalid = false;
        let press = self.press.take();
        if entry || press.is_some() {
            cx.notify();
        }
        press.filter(|p| p.dragging).map(|p| p.current)
    }

    /// Close an open entry without applying it, as when what it would have
    /// applied to is gone.
    pub fn discard_entry(&mut self, cx: &mut Context<Self>) {
        if self.editor.take().is_some() {
            self._entry = None;
            self.invalid = false;
            cx.notify();
        }
    }

    /// The pointer was taken away mid-gesture: a drag settles where it is.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(press) = self.press.take() {
            if press.dragging {
                (press.on_change)(press.current, Change::Commit, window, cx);
            }
            cx.notify();
        }
    }

    /// Abandon a drag and report the value it began with.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(press) = self.press.take() {
            if press.dragging {
                (press.on_change)(press.start, Change::Cancel, window, cx);
            }
            cx.notify();
        }
    }
}

impl DragValue {
    fn clamp(&self, value: f64) -> f64 {
        value.clamp(self.range.0, self.range.1)
    }

    /// Travel along the control's axis, positive toward a larger value.
    fn travel(vertical: bool, from: Point<Pixels>, to: Point<Pixels>) -> f32 {
        if vertical {
            f32::from(from.y - to.y)
        } else {
            f32::from(to.x - from.x)
        }
    }

    fn open_entry(
        state: &Entity<State>,
        entry: SharedString,
        parse: Parse,
        on_change: OnChange,
        window: &mut Window,
        cx: &mut App,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(entry.clone()));
        let subscription = window.subscribe(&input, cx, {
            let state = state.downgrade();
            move |input, event: &InputEvent, window, cx| {
                let Some(state) = state.upgrade() else { return };
                if state.read(cx).editor.as_ref() != Some(&input) {
                    return;
                }
                match event {
                    InputEvent::PressEnter { .. } => {
                        let text = input.read(cx).value();
                        if text.as_ref() == entry.as_ref() {
                            Self::close_entry(&state, true, window, cx);
                        } else if let Some(value) = parse(&text) {
                            on_change(value, Change::Commit, window, cx);
                            Self::close_entry(&state, true, window, cx);
                        } else {
                            // Keep the text to correct, marked, rather than
                            // discarding it or guessing what was meant.
                            state.update(cx, |s, cx| {
                                s.invalid = true;
                                cx.notify();
                            });
                            input.update(cx, |input, cx| input.select_all(window, cx));
                        }
                    }
                    InputEvent::Change if state.read(cx).invalid => {
                        state.update(cx, |s, cx| {
                            s.invalid = false;
                            cx.notify();
                        });
                    }
                    InputEvent::Blur => Self::close_entry(&state, false, window, cx),
                    _ => {}
                }
            }
        });
        state.update(cx, |s, cx| {
            s.editor = Some(input.clone());
            s._entry = Some(subscription);
            cx.notify();
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    /// Close the entry, returning focus to the readout when asked.
    fn close_entry(state: &Entity<State>, refocus: bool, window: &mut Window, cx: &mut App) {
        state.update(cx, |s, cx| {
            if s.editor.take().is_some() {
                s._entry = None;
                s.invalid = false;
                if refocus {
                    s.focus.focus(window, cx);
                }
                cx.notify();
            }
        });
    }
}

impl RenderOnce for DragValue {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let m = *materials(cx);
        let state = match &self.state {
            Some(state) => state.clone(),
            None => window.use_keyed_state(self.id.clone(), cx, |_, cx| State::new(cx)),
        };
        if let Some(input) = state.read(cx).editor.clone() {
            let invalid = state.read(cx).invalid;
            let escape = state.clone();
            return div()
                .id(self.id.clone())
                .flex_shrink_0()
                .capture_key_down(move |event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        Self::close_entry(&escape, true, window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                })
                .child(
                    Input::new(&input)
                        .xsmall()
                        .w(self.width)
                        .h(self.height)
                        .when(invalid, |input| input.border_color(m.danger))
                        .aria_label(if invalid {
                            format!("{}, not a valid value", self.name).into()
                        } else {
                            self.name.clone()
                        }),
                )
                .into_any_element();
        }
        let this = Rc::new(self);
        let (focus, pressed) = {
            let s = state.read(cx);
            (
                s.focus.clone(),
                s.press.as_ref().is_some_and(|p| p.dragging),
            )
        };
        let cursor = if this.vertical {
            CursorStyle::ResizeUpDown
        } else {
            CursorStyle::ResizeLeftRight
        };
        let down = {
            let (state, this) = (state.clone(), this.clone());
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                if state.read(cx).press.is_some() {
                    return;
                }
                state.update(cx, |s, cx| {
                    s.focus.focus(window, cx);
                    s.press = Some(Press {
                        origin: event.position,
                        anchor: this.value,
                        start: this.value,
                        current: this.value,
                        dragging: false,
                        fine: event.modifiers.shift,
                        on_change: this.on_change.clone(),
                        #[cfg(windows)]
                        _capture: crate::pointer_capture::PointerCapture::acquire(
                            window,
                            cx,
                            |s: &mut State, window, cx| s.settle(window, cx),
                        ),
                    });
                    cx.notify();
                });
                window.prevent_default();
                cx.stop_propagation();
            }
        };
        let keys = {
            let (state, this) = (state.clone(), this.clone());
            move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                let key = event.keystroke.key.as_str();
                if key == "escape" && state.read(cx).press.is_some() {
                    state.update(cx, |s, cx| s.cancel(window, cx));
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.modifiers.control || event.keystroke.modifiers.alt {
                    return;
                }
                let fine = if event.keystroke.modifiers.shift {
                    1. / FINE
                } else {
                    1.
                };
                let target = match key {
                    "right" | "up" => this.scale.step(this.value, fine),
                    "left" | "down" => this.scale.step(this.value, -fine),
                    "pageup" => this.scale.step(this.value, 4.),
                    "pagedown" => this.scale.step(this.value, -4.),
                    "home" => this.range.0,
                    "end" => this.range.1,
                    "enter" | "space" => {
                        Self::open_entry(
                            &state,
                            this.entry.clone(),
                            this.parse.clone(),
                            this.on_change.clone(),
                            window,
                            cx,
                        );
                        window.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                    _ => return,
                };
                (this.on_change)(this.clamp(target), Change::Commit, window, cx);
                window.prevent_default();
                cx.stop_propagation();
            }
        };
        // While a press lasts the pointer may leave the readout, and the
        // window, so the gesture listens to the whole window.
        let listen = {
            let (state, this) = (state.clone(), this.clone());
            canvas(
                |_, _, _| {},
                move |_, _, window, cx| {
                    // A fast click can release before the press gets a paint.
                    // Install the handlers now and check ownership at dispatch.
                    if state.read(cx).press.as_ref().is_some_and(|p| p.dragging) {
                        window.set_window_cursor_style(cursor);
                    }
                    let (moves, this_moves) = (state.clone(), this.clone());
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || moves.read(cx).press.is_none() {
                            return;
                        }
                        if e.pressed_button != Some(MouseButton::Left) {
                            return;
                        }
                        let this = &this_moves;
                        let changed = moves.update(cx, |s, cx| {
                            let press = s.press.as_mut()?;
                            if !press.dragging {
                                let distance = e.position - press.origin;
                                if f32::from(distance.x.abs().max(distance.y.abs())) <= THRESHOLD {
                                    return None;
                                }
                                // Measure from here, so the threshold never jumps.
                                press.dragging = true;
                                press.origin = e.position;
                                cx.notify();
                            }
                            if e.modifiers.shift != press.fine {
                                press.fine = e.modifiers.shift;
                                press.origin = e.position;
                                press.anchor = press.current;
                            }
                            let travel =
                                f64::from(Self::travel(this.vertical, press.origin, e.position));
                            let travel = if press.fine { travel / FINE } else { travel };
                            let value = this.clamp(this.scale.travel(press.anchor, travel));
                            if value == press.current {
                                return None;
                            }
                            press.current = value;
                            Some(value)
                        });
                        if let Some(value) = changed {
                            (this.on_change)(value, Change::Preview, window, cx);
                        }
                        cx.stop_propagation();
                    });
                    let (ups, this_ups) = (state.clone(), this.clone());
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                            return;
                        }
                        let Some(press) = ups.update(cx, |s, cx| {
                            let press = s.press.take()?;
                            cx.notify();
                            Some(press)
                        }) else {
                            return;
                        };
                        let this = &this_ups;
                        if press.dragging {
                            (this.on_change)(press.current, Change::Commit, window, cx);
                        } else {
                            Self::open_entry(
                                &ups,
                                this.entry.clone(),
                                this.parse.clone(),
                                this.on_change.clone(),
                                window,
                                cx,
                            );
                        }
                        cx.stop_propagation();
                    });
                    let rights = state.clone();
                    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture
                            || e.button != MouseButton::Right
                            || rights.read(cx).press.is_none()
                        {
                            return;
                        }
                        rights.update(cx, |s, cx| s.cancel(window, cx));
                        cx.stop_propagation();
                    });
                },
            )
            .absolute()
            .size_full()
        };
        let label = this.label.clone();
        h_flex()
            .id(this.id.clone())
            .track_focus(&focus)
            .key_context("PanelIconButton")
            .role(Role::SpinButton)
            .aria_label(this.name.clone())
            .aria_value(label.clone())
            .aria_numeric_value(this.value)
            .aria_min_numeric_value(this.range.0)
            .aria_max_numeric_value(this.range.1)
            .relative()
            .flex_shrink_0()
            .w(this.width)
            .h(this.height)
            .px(px(6.))
            .gap(px(5.))
            .items_center()
            .rounded(px(size::radius()))
            .border_1()
            .border_color(transparent_black())
            .text_size(px(size::text_small()))
            .text_color(if pressed { m.text } else { m.text_muted })
            .when(pressed, |d| d.bg(m.hover))
            .cursor(cursor)
            .hover(|s| s.bg(m.hover).text_color(m.text))
            .focus_visible(|s| s.border_color(m.focus_line()))
            .on_mouse_down(MouseButton::Left, down)
            .on_key_down(keys)
            .child(listen)
            .when_some(this.icon, |d, icon| {
                d.child(
                    Icon::new(icon)
                        .size(px(size::ICON_SMALL))
                        .flex_shrink_0()
                        .text_color(if pressed { m.text_muted } else { m.text_faint }),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .whitespace_nowrap()
                    .font_features(crate::theme::tabular_figures())
                    .child(label),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::Scale;

    #[test]
    fn logarithmic_travel_changes_by_the_same_proportion_everywhere() {
        let scale = Scale {
            per_pixel: std::f64::consts::LN_2 / 48.,
            step: 1.25,
        };
        // 48 pixels doubles the value, whether it is a millisecond or a minute.
        for from in [0.001, 1., 60.] {
            let doubled = scale.travel(from, 48.);
            assert!((doubled / from - 2.).abs() < 1e-9);
            assert!((scale.travel(doubled, -48.) - from).abs() < 1e-12 * from.max(1.));
        }
        assert!((scale.step(8., -1.) - 6.4).abs() < 1e-9);
    }
}
