//! Tooltip conventions shared across the window.
//!
//! A tooltip adds what the pointer cannot already see. Text that fits needs
//! none; text cut short shows itself whole where it stands, in its own face
//! and size, within the room its owner gives it, so it covers its own place
//! rather than what lies below the pointer or in a neighboring panel. A
//! control that names a command shows the command, and a bound command
//! shows its keys as keycaps through Kit's `tooltip_with_action`. A
//! tooltip with two kinds of content stacks them, the subject first, rather
//! than joining them with a separator.
use crate::ui::theme::{materials, size};
use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    IntoElement,
    component::{tooltip::Tooltip, v_flex},
    prelude::*,
    *,
};

/// The widest a tooltip grows before its text wraps, so a long name or
/// message stays beside its target instead of crossing the window.
pub const MAX_WIDTH: f32 = 320.;

/// A tooltip that says `label`, wrapping within [`MAX_WIDTH`].
pub fn text(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label: SharedString = label.into();
    move |window, cx| {
        Tooltip::new(label.clone())
            .max_w(px(MAX_WIDTH))
            .build(window, cx)
    }
}

/// Single-line text that knows, once it is laid out, whether it was cut
/// short.
#[derive(Clone)]
pub struct Fit {
    layout: TextLayout,
    full: SharedString,
    /// The room the whole text may take when it is revealed, once laid out.
    region: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Fit {
    pub fn truncated(&self) -> bool {
        self.layout.text() != self.full.as_ref()
    }

    /// Marks the room the revealed text may take: place it in a relatively
    /// positioned container, such as the text's column or the space it has
    /// before its neighbors. The reveal then wraps within that room rather
    /// than crossing into what lies beside it. Without one, the text keeps
    /// to one line within the window.
    pub fn region(&self) -> impl IntoElement + use<> {
        let region = self.region.clone();
        canvas(
            move |bounds, _, _| region.set(Some(bounds)),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

/// `text` to place in a truncating element, and its [`Fit`].
pub fn fitted(text: impl Into<SharedString>) -> (StyledText, Fit) {
    let full: SharedString = text.into();
    let styled = StyledText::new(full.clone());
    let fit = Fit {
        layout: styled.layout().clone(),
        full,
        region: Rc::default(),
    };
    (styled, fit)
}

/// A tooltip that shows the whole text only while it is cut short, in
/// place over the text itself.
pub fn when_truncated(fit: Fit) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| {
        if fit.truncated() {
            cx.new(|_| Reveal(fit.clone())).into()
        } else {
            cx.new(|_| Nothing).into()
        }
    }
}

/// The space around revealed text, and the least it keeps from the
/// window's edges.
const REVEAL_PAD: Point<f32> = Point { x: 6., y: 2. };
const REVEAL_MARGIN: f32 = 8.;

/// The left edge and width of revealed text `natural` wide, frame
/// included, that would start at `x`, kept between `left` and `right`: it
/// stays where it stands while it fits there, moves back toward `left`
/// when it does not, and takes the whole region, wrapping, when it is wider.
fn within_region(x: f32, natural: f32, left: f32, right: f32) -> (f32, f32) {
    let width = natural.min(right - left);
    (x.min(right - width).max(left), width)
}

/// Text cut short, shown whole over the place it stands. Within a marked
/// region it keeps to the region: where the rest of the line will not fit
/// after the text, it moves back toward the region's start, and only text
/// wider than the whole region wraps. Without one it stays on one line as
/// far as the window allows. It takes no pointer input, so the text beneath
/// stays hovered and a click or a drag reaches it.
struct Reveal(Fit);
impl Render for Reveal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let layout = &self.0.layout;
        let bounds = layout.bounds();
        let line = layout.line_layouts();
        let shaped = line.first().map(|line| &line.unwrapped_layout);
        let font = shaped
            .and_then(|line| line.runs.first())
            .and_then(|run| window.text_system().get_font_for_id(run.font_id))
            .unwrap_or_else(|| window.text_style().font());
        let font_size = shaped.map_or(px(size::text()), |line| line.font_size);
        let pad = point(px(REVEAL_PAD.x), px(REVEAL_PAD.y));
        let mut origin = bounds.origin - pad - point(px(1.), px(1.));
        // The padding and border stand outside the text, so the text starts
        // where its region does; at the far end they stay inside it, clear
        // of whatever follows.
        let frame = pad.x * 2. + px(2.);
        let widest = match self.0.region.get() {
            Some(region) => {
                let natural = crate::ui::theme::shaped_width(
                    self.0.full.clone(),
                    font_size,
                    font.clone(),
                    window,
                )
                .ceil()
                    + frame;
                let (x, width) = within_region(
                    f32::from(origin.x),
                    f32::from(natural),
                    f32::from(region.left() - frame / 2.),
                    f32::from(region.right()),
                );
                origin.x = px(x);
                px(width)
            }
            // Never narrower than the line it covers, which may already be
            // wider than the cap.
            None => (window.viewport_size().width - origin.x - px(REVEAL_MARGIN))
                .min(px(2. * MAX_WIDTH))
                .max(bounds.size.width + frame),
        };
        anchored()
            .position(origin)
            .snap_to_window_with_margin(px(REVEAL_MARGIN))
            .child(
                div()
                    .max_w(widest)
                    .px(pad.x)
                    .py(pad.y)
                    .rounded(px(size::radius()))
                    .bg(m.overlay)
                    .border_1()
                    .border_color(m.control_line)
                    .shadow_sm()
                    .font(font)
                    .text_size(font_size)
                    .line_height(layout.line_height())
                    .text_color(m.text)
                    .child(self.0.full.clone()),
            )
    }
}

/// A tooltip that describes text in full, such as a location by its whole
/// route, only while the text is cut short. Text that fits already says it.
pub fn describe_when_truncated(
    fit: Fit,
    description: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let description: SharedString = description.into();
    move |window, cx| {
        if fit.truncated() {
            text(description.clone())(window, cx)
        } else {
            cx.new(|_| Nothing).into()
        }
    }
}

/// A command on a piece of text, such as a link: the command, led by the
/// whole text while it is cut short.
pub fn command_on(
    fit: Fit,
    command: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let command: SharedString = command.into();
    move |window, cx| {
        if !fit.truncated() {
            return text(command.clone())(window, cx);
        }
        let (subject, command) = (fit.full.clone(), command.clone());
        Tooltip::element(move |_, cx| stacked(subject.clone(), command.clone(), cx))
            .max_w(px(MAX_WIDTH))
            .build(window, cx)
    }
}

/// A subject over a quieter line that qualifies it, such as a disc's title
/// over the folder it comes from.
pub fn stacked(subject: impl Into<SharedString>, detail: impl Into<SharedString>, cx: &App) -> Div {
    let m = *materials(cx);
    v_flex()
        .py(px(2.))
        .gap(px(1.))
        .child(div().text_color(m.text).child(subject.into()))
        .child(
            div()
                .text_size(px(size::label()))
                .text_color(m.text_muted)
                .child(detail.into()),
        )
}

/// Shown in place of a tooltip that has nothing to add.
struct Nothing;
impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[cfg(test)]
mod tests {
    use super::within_region;

    #[test]
    fn revealed_text_keeps_to_its_region() {
        // It fits where it stands.
        assert_eq!(within_region(120., 200., 100., 400.), (120., 200.));
        // It would cross the region's end, so it moves back as far as needed.
        assert_eq!(within_region(250., 200., 100., 400.), (200., 200.));
        // Wider than the region, it takes all of it and wraps there.
        assert_eq!(within_region(250., 500., 100., 400.), (100., 300.));
    }
}
