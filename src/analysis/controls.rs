//! Analysis text commands that Enter and Space activate even while global
//! shortcuts are bound, in the Analysis panel and in track rows.
use crate::ui::theme::size;
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable, Icon, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
    },
    prelude::*,
    *,
};
use std::rc::Rc;

gpui_kit::actions!(analysis_panel, [ActivateAnalysisControl]);
pub(crate) fn bind_keys(cx: &mut App) {
    for key in ["enter", "space"] {
        cx.bind_keys([KeyBinding::new(
            key,
            ActivateAnalysisControl,
            Some("AnalysisControl"),
        )]);
    }
}

/// A text command that Enter and Space activate even while global
/// shortcuts are bound.
pub(crate) fn action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    disabled: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    leading_action(id, None, label, description, disabled, run)
}

/// [`action`] with a leading icon.
pub(crate) fn leading_action(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    disabled: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let run = Rc::new(run);
    let click = run.clone();
    h_flex()
        .min_w_0()
        .key_context("AnalysisControl")
        .on_action(move |_: &ActivateAnalysisControl, w, cx| {
            cx.stop_propagation();
            if !disabled {
                run(w, cx);
            }
        })
        .child(
            Button::new(id)
                .ghost()
                .xsmall()
                .key_context("PanelIconButton")
                .when_some(icon, |b, icon| {
                    b.icon(Icon::new(icon).size(px(size::ICON_SMALL)))
                })
                .label(label)
                .accessibility_label(description)
                .disabled(disabled)
                .on_click(move |_, w, cx| {
                    cx.stop_propagation();
                    click(w, cx);
                }),
        )
}
