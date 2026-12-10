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
//! gesture or entry ends. Every press ends exactly once, through
//! [`Gesture::end`]: a release commits a drag where the button came up or
//! opens the entry after a click, Escape or a right click cancels, and a
//! drag the listener does not finish, because the pointer is taken away or
//! the owner interrupts it, settles where it is. Each ending reports through
//! the same callback as the previews, so what is shown is always what is
//! kept. An entry that does not read as a value stays open and says so.
use crate::ui::theme::{materials, size};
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

type OnChange = Rc<dyn Fn(f64, Change, &mut App)>;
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
    /// The widest readouts the value can show, measured so the control
    /// keeps one width while it is scrubbed or typed into.
    reserve: Vec<SharedString>,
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
            reserve: Vec::new(),
            height: px(22.),
            parse: Rc::new(|text| text.trim().parse().ok()),
            on_change: Rc::new(|_, _, _| {}),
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

    /// A stable size, so the readout never shifts what sits beside it: as
    /// wide as the widest of `labels` in tabular figures, and `height` tall.
    pub fn reserve<L: Into<SharedString>>(
        mut self,
        labels: impl IntoIterator<Item = L>,
        height: Pixels,
    ) -> Self {
        self.reserve = labels.into_iter().map(Into::into).collect();
        self.height = height;
        self
    }

    pub fn parse(mut self, parse: impl Fn(&str) -> Option<f64> + 'static) -> Self {
        self.parse = Rc::new(parse);
        self
    }

    pub fn on_change(mut self, f: impl Fn(f64, Change, &mut App) + 'static) -> Self {
        self.on_change = Rc::new(f);
        self
    }
}

/// How a press ends. Each press ends exactly once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// The listener let go of the button.
    Release,
    /// The press was taken away: the pointer capture was lost, the window
    /// deactivated, or the owner left the screen or changed subject.
    Interrupt,
    /// Escape or a right click.
    Cancel,
}

/// What the end of a press means.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Outcome {
    Report(f64, Change),
    /// A click without travel: type the value.
    OpenEntry,
    /// A press that never became a drag and was not a click.
    Nothing,
}

/// A press from the button going down until it ends. It keeps the axis,
/// scale and range it began with, so a redraw between events never changes
/// what the travel means.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Gesture {
    /// Where travel is measured from, and the value there.
    origin: Point<Pixels>,
    anchor: f64,
    /// The value the press began with, restored on cancel.
    start: f64,
    current: f64,
    dragging: bool,
    fine: bool,
    vertical: bool,
    scale: Scale,
    range: (f64, f64),
}

impl Gesture {
    fn new(
        origin: Point<Pixels>,
        value: f64,
        fine: bool,
        vertical: bool,
        scale: Scale,
        range: (f64, f64),
    ) -> Self {
        Self {
            origin,
            anchor: value,
            start: value,
            current: value,
            dragging: false,
            fine,
            vertical,
            scale,
            range,
        }
    }

    /// Follow the pointer to `position`, returning the value when it changes.
    fn travel_to(&mut self, position: Point<Pixels>, fine: bool) -> Option<f64> {
        if !self.dragging {
            let distance = position - self.origin;
            if f32::from(distance.x.abs().max(distance.y.abs())) <= THRESHOLD {
                return None;
            }
            // Measure from here, so the threshold never jumps.
            self.dragging = true;
            self.origin = position;
        }
        if fine != self.fine {
            self.fine = fine;
            self.origin = position;
            self.anchor = self.current;
        }
        let travel = f64::from(DragValue::travel(self.vertical, self.origin, position));
        let travel = if self.fine { travel / FINE } else { travel };
        let value = self
            .scale
            .travel(self.anchor, travel)
            .clamp(self.range.0, self.range.1);
        (value != self.current).then(|| {
            self.current = value;
            value
        })
    }

    fn end(self, end: End) -> Outcome {
        match (end, self.dragging) {
            (End::Release | End::Interrupt, true) => Outcome::Report(self.current, Change::Commit),
            (End::Cancel, true) => Outcome::Report(self.start, Change::Cancel),
            (End::Release, false) => Outcome::OpenEntry,
            (End::Interrupt | End::Cancel, false) => Outcome::Nothing,
        }
    }
}

/// The gesture in progress.
struct Press {
    gesture: Gesture,
    /// Where the gesture's previews and its outcome are reported.
    on_change: OnChange,
    #[cfg(windows)]
    _capture: Option<crate::ui::pointer_capture::PointerCapture>,
}

/// What the control keeps between frames.
pub struct State {
    focus: FocusHandle,
    press: Option<Press>,
    /// The value last reported to the owner since the control was last
    /// drawn. Until the owner draws it, the next gesture or key step starts
    /// from it rather than from the value on screen, so input that arrives
    /// faster than frames is never measured from a stale value.
    latest: Option<f64>,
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
            latest: None,
            editor: None,
            invalid: false,
            _entry: None,
        }
    }

    /// The value input starts from: the one last reported, or the one shown.
    fn base(&self, shown: f64) -> f64 {
        self.latest.unwrap_or(shown)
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
    /// changes. An open entry closes unapplied. A drag settles where it is
    /// and reports it as a release would have.
    pub fn interrupt(&mut self, cx: &mut Context<Self>) {
        self.discard_entry(cx);
        if let Some(ended) = self.end(End::Interrupt, None, cx) {
            // The owner may be the one interrupting; report once it is free.
            cx.defer(move |cx| ended.report(cx));
        }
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

    /// End the press, if there is one, and say what it meant. Every way a
    /// press can end comes through here, so each reports exactly one
    /// outcome. A release follows the pointer to where the button came up.
    fn end(
        &mut self,
        end: End,
        at: Option<(Point<Pixels>, bool)>,
        cx: &mut Context<Self>,
    ) -> Option<Ended> {
        let mut press = self.press.take()?;
        if let Some((position, fine)) = at {
            press.gesture.travel_to(position, fine);
        }
        let outcome = press.gesture.end(end);
        if let Outcome::Report(value, _) = outcome {
            self.latest = Some(value);
        }
        cx.notify();
        Some(Ended {
            outcome,
            on_change: press.on_change,
        })
    }

    /// The pointer capture was lost mid-gesture: a drag settles where it is.
    fn capture_lost(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ended) = self.end(End::Interrupt, None, cx) {
            cx.defer(move |cx| ended.report(cx));
        }
    }
}

/// A press that has ended, with where its outcome goes.
struct Ended {
    outcome: Outcome,
    on_change: OnChange,
}

impl Ended {
    /// Report the value outcome. Opening an entry is the caller's to do.
    fn report(self, cx: &mut App) {
        if let Outcome::Report(value, change) = self.outcome {
            (self.on_change)(value, change, cx);
        }
    }
}

/// The readout's inner spacing: the inset from its edges, and the gap that
/// keeps the icon and the figures together as one reading.
const PAD: f32 = 6.;
const ICON_GAP: f32 = 4.;

impl DragValue {
    fn clamp(&self, value: f64) -> f64 {
        value.clamp(self.range.0, self.range.1)
    }

    /// The control's width: its widest readout, its icon and its insets.
    fn width(&self, window: &Window) -> Pixels {
        let text = px(size::text_small());
        let figures = self
            .reserve
            .iter()
            .chain(std::iter::once(&self.label))
            .map(|label| crate::ui::theme::tabular_width(label.clone(), text, window))
            .fold(px(0.), Pixels::max);
        let icon = if self.icon.is_some() {
            px(size::ICON_SMALL + ICON_GAP)
        } else {
            px(0.)
        };
        // The border is reserved on both sides for the focus outline.
        px(2. * PAD + 2.) + icon + figures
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
                            state.update(cx, |s, _| s.latest = Some(value));
                            on_change(value, Change::Commit, cx);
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
        // What was reported is now drawn, so input starts from the value shown.
        state.update(cx, |s, _| s.latest = None);
        let width = self.width(window);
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
                        .w(width)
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
                s.press.as_ref().is_some_and(|p| p.gesture.dragging),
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
                // A press whose release never arrived ends before a new one.
                let stale = state.update(cx, |s, cx| s.end(End::Interrupt, None, cx));
                if let Some(stale) = stale {
                    stale.report(cx);
                }
                state.update(cx, |s, cx| {
                    s.focus.focus(window, cx);
                    let value = s.base(this.value);
                    s.press = Some(Press {
                        gesture: Gesture::new(
                            event.position,
                            value,
                            event.modifiers.shift,
                            this.vertical,
                            this.scale,
                            this.range,
                        ),
                        on_change: this.on_change.clone(),
                        #[cfg(windows)]
                        _capture: crate::ui::pointer_capture::PointerCapture::acquire(
                            window,
                            cx,
                            State::capture_lost,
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
                    if let Some(ended) = state.update(cx, |s, cx| s.end(End::Cancel, None, cx)) {
                        ended.report(cx);
                    }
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
                let value = state.read(cx).base(this.value);
                let target = match key {
                    "right" | "up" => this.scale.step(value, fine),
                    "left" | "down" => this.scale.step(value, -fine),
                    "pageup" => this.scale.step(value, 4.),
                    "pagedown" => this.scale.step(value, -4.),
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
                let target = this.clamp(target);
                state.update(cx, |s, _| s.latest = Some(target));
                (this.on_change)(target, Change::Commit, cx);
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
                move |_, _, window, _| {
                    // A fast click can release before the press gets a paint.
                    // Install the handlers now and check ownership at dispatch.
                    if pressed {
                        window.set_window_cursor_style(cursor);
                    }
                    let moves = state.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture || moves.read(cx).press.is_none() {
                            return;
                        }
                        if e.pressed_button != Some(MouseButton::Left) {
                            // The release went elsewhere: settle where it is.
                            if let Some(ended) =
                                moves.update(cx, |s, cx| s.end(End::Interrupt, None, cx))
                            {
                                ended.report(cx);
                            }
                            return;
                        }
                        let changed = moves.update(cx, |s, cx| {
                            let press = s.press.as_mut()?;
                            let was_dragging = press.gesture.dragging;
                            let value = press.gesture.travel_to(e.position, e.modifiers.shift);
                            if press.gesture.dragging != was_dragging {
                                cx.notify();
                            }
                            let value = value?;
                            s.latest = Some(value);
                            Some((value, press.on_change.clone()))
                        });
                        if let Some((value, on_change)) = changed {
                            on_change(value, Change::Preview, cx);
                        }
                        cx.stop_propagation();
                    });
                    let (ups, this_ups) = (state.clone(), this.clone());
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                            return;
                        }
                        let at = (e.position, e.modifiers.shift);
                        let Some(ended) = ups.update(cx, |s, cx| s.end(End::Release, Some(at), cx))
                        else {
                            return;
                        };
                        if ended.outcome == Outcome::OpenEntry {
                            let this = &this_ups;
                            Self::open_entry(
                                &ups,
                                this.entry.clone(),
                                this.parse.clone(),
                                ended.on_change,
                                window,
                                cx,
                            );
                        } else {
                            ended.report(cx);
                        }
                        cx.stop_propagation();
                    });
                    let rights = state.clone();
                    window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture
                            || e.button != MouseButton::Right
                            || rights.read(cx).press.is_none()
                        {
                            return;
                        }
                        if let Some(ended) = rights.update(cx, |s, cx| s.end(End::Cancel, None, cx))
                        {
                            ended.report(cx);
                        }
                        cx.stop_propagation();
                    });
                },
            )
            .absolute()
            .size_full()
        };
        let label = this.label.clone();
        // The icon and the figures read as one dimension: they sit together
        // at the start, and the reserved width trails them, so neither moves
        // while the value changes.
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
            .w(width)
            .h(this.height)
            .px(px(PAD))
            .gap(px(ICON_GAP))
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
                    .min_w_0()
                    .whitespace_nowrap()
                    .font_features(crate::ui::theme::tabular_figures())
                    .child(label),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, End, Gesture, Outcome, Scale};
    use gpui_kit::{point, px};

    const SCALE: Scale = Scale {
        per_pixel: std::f64::consts::LN_2 / 48.,
        step: 1.25,
    };

    fn press(value: f64) -> Gesture {
        Gesture::new(
            point(px(100.), px(10.)),
            value,
            false,
            false,
            SCALE,
            (0.5, 64.),
        )
    }

    fn at(x: f32) -> gpui_kit::Point<gpui_kit::Pixels> {
        point(px(x), px(10.))
    }

    #[test]
    fn every_press_ends_in_exactly_one_outcome() {
        // A click: no travel past the threshold.
        let mut click = press(8.);
        assert_eq!(click.travel_to(at(102.), false), None);
        assert_eq!(click.end(End::Release), Outcome::OpenEntry);
        assert_eq!(click.end(End::Interrupt), Outcome::Nothing);
        assert_eq!(click.end(End::Cancel), Outcome::Nothing);
        // A drag commits where it is, whether released or interrupted, and
        // a cancel restores the value the press began with.
        let mut drag = press(8.);
        drag.travel_to(at(110.), false);
        let doubled = drag.travel_to(at(158.), false).unwrap();
        assert!((doubled - 16.).abs() < 1e-9);
        assert_eq!(
            drag.end(End::Release),
            Outcome::Report(doubled, Change::Commit)
        );
        assert_eq!(
            drag.end(End::Interrupt),
            Outcome::Report(doubled, Change::Commit)
        );
        assert_eq!(drag.end(End::Cancel), Outcome::Report(8., Change::Cancel));
    }

    #[test]
    fn a_reversal_returns_exactly_to_the_start_and_limits_hold() {
        let mut drag = press(8.);
        drag.travel_to(at(110.), false);
        drag.travel_to(at(300.), false);
        // Back to where the drag began measuring: the original value.
        assert_eq!(drag.travel_to(at(110.), false), Some(8.));
        // Far past a limit the value holds there, and coming back follows
        // the pointer from where it is, not from where the limit was met.
        assert_eq!(drag.travel_to(at(2_000.), false), Some(64.));
        assert_eq!(drag.travel_to(at(1_000.), false), None);
        assert_eq!(drag.travel_to(at(-2_000.), false), Some(0.5));
        assert_eq!(drag.travel_to(at(110.), false), Some(8.));
    }

    #[test]
    fn fine_travel_continues_from_the_value_shown() {
        let mut drag = press(8.);
        drag.travel_to(at(110.), false);
        let coarse = drag.travel_to(at(158.), false).unwrap();
        // Shift re-anchors at the pointer, so the value never jumps.
        assert_eq!(drag.travel_to(at(158.), true), None);
        let fine = drag.travel_to(at(206.), true).unwrap();
        assert!((fine / coarse - 2f64.powf(0.1)).abs() < 1e-9);
    }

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
