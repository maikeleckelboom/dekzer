//! Tooltip conventions shared across the window.
//!
//! A tooltip adds what the pointer cannot already see. Text that fits needs
//! none; text cut short shows itself whole. A control that names a command
//! shows the command, and a bound command shows its keys as keycaps through
//! Kit's `tooltip_with_action`. A tooltip with two kinds of content stacks
//! them, the subject first, rather than joining them with a separator.
use crate::theme::{materials, size};
use gpui_kit::{
    IntoElement,
    component::{tooltip::Tooltip, v_flex},
    prelude::*,
    *,
};

/// Single-line text that knows, once it is laid out, whether it was cut
/// short.
#[derive(Clone)]
pub struct Fit {
    layout: TextLayout,
    full: SharedString,
}

impl Fit {
    pub fn truncated(&self) -> bool {
        self.layout.text() != self.full.as_ref()
    }
}

/// `text` to place in a truncating element, and its [`Fit`].
pub fn fitted(text: impl Into<SharedString>) -> (StyledText, Fit) {
    let full: SharedString = text.into();
    let styled = StyledText::new(full.clone());
    let fit = Fit {
        layout: styled.layout().clone(),
        full,
    };
    (styled, fit)
}

/// A tooltip that shows the whole text only while it is cut short.
pub fn when_truncated(fit: Fit) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| {
        if fit.truncated() {
            Tooltip::new(fit.full.clone()).build(window, cx)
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
            return Tooltip::new(command.clone()).build(window, cx);
        }
        let (subject, command) = (fit.full.clone(), command.clone());
        Tooltip::element(move |_, cx| stacked(subject.clone(), command.clone(), cx))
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
