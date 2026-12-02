//! In-panel editor. Keep the captured row and draft until the write succeeds.
use super::*;
use gpui_kit::component::{
    Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use std::rc::Rc;

gpui_kit::actions!(cue_points, [ActivateCuePointControl]);

pub(crate) fn bind_keys(cx: &mut App) {
    for key in ["enter", "space"] {
        cx.bind_keys([KeyBinding::new(
            key,
            ActivateCuePointControl,
            Some("CuePointControl"),
        )]);
    }
}

pub(super) fn action_button(
    button: Button,
    disabled: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let activate = Rc::new(run);
    let click = activate.clone();
    div()
        .key_context("CuePointControl")
        .on_action(move |_: &ActivateCuePointControl, window, cx| {
            cx.stop_propagation();
            if !disabled {
                activate(window, cx);
            }
        })
        .child(
            button
                .disabled(disabled)
                .on_click(move |_, w, cx| click(w, cx)),
        )
}

pub(super) struct Closed;
impl EventEmitter<Closed> for Form {}

pub(super) struct Form {
    title: String,
    player: WeakEntity<Player>,
    at: MarkerContext,
    row: ProjectedMarker,
    name: Entity<InputState>,
    frame: Entity<InputState>,
    color: Entity<InputState>,
    pending: bool,
    feedback: Option<String>,
}

impl Form {
    pub(super) fn open(
        player: &Entity<Player>,
        at: MarkerContext,
        row: ProjectedMarker,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let title = player.read(cx).program.as_ref().unwrap().segments[row.segment]
            .track
            .title
            .clone();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(row.marker.name.clone()));
        let frame =
            cx.new(|cx| InputState::new(window, cx).default_value(row.marker.frame.to_string()));
        let color = cx.new(|cx| {
            InputState::new(window, cx).default_value(format!("#{:06X}", row.marker.color))
        });
        name.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.new(|cx| {
            for input in [&name, &frame, &color] {
                cx.subscribe(input, |form: &mut Self, input, event, cx| match event {
                    InputEvent::PressEnter { .. } => form.save(false, cx),
                    InputEvent::Change if input == form.color => cx.notify(),
                    _ => {}
                })
                .detach();
            }
            Self {
                player: player.downgrade(),
                at,
                row,
                title,
                name,
                frame,
                color,
                pending: false,
                feedback: None,
            }
        })
    }

    // Sampling is a new, explicit position capture. A seek within this occurrence
    // can supply its new fence. A replaced queue, program, track or scope cannot.
    fn playhead(&self, cx: &App) -> Option<(MarkerContext, Position)> {
        let player = self.player.upgrade()?;
        let p = player.read(cx);
        let at = p.marker_context()?;
        let point = p.marker_playhead()?;
        (self.at.ticket.is_current(self.at.generation)
            && at.identity.same_queue_occurrence(self.at.identity)
            && at.current()
            && point.segment == self.row.segment)
            .then_some((at, point))
    }

    fn save(&mut self, remove: bool, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        if !self.at.current() {
            self.feedback = Some(if self.playhead(cx).is_some() {
                "Playback moved. Choose Use playhead to update the position, or reopen this cue point."
            } else {
                "The playback context changed. Reopen this cue point."
            }.into());
            cx.notify();
            return;
        }
        let expected = self.row.marker.clone();
        let edit = if remove {
            MarkerEdit::Remove { expected }
        } else {
            let color = self.color.read(cx).value();
            let color = color.trim().trim_start_matches('#');
            let Some(color) = u32::from_str_radix(color, 16)
                .ok()
                .filter(|_| color.len() == 6)
            else {
                self.feedback = Some("Use a six-digit RGB color.".into());
                cx.notify();
                return;
            };
            let Ok(frame) = self.frame.read(cx).value().trim().parse::<usize>() else {
                self.feedback = Some("Enter a whole source frame.".into());
                cx.notify();
                return;
            };
            MarkerEdit::Update {
                expected,
                frame,
                color,
                name: self.name.read(cx).value().to_string(),
            }
        };
        self.pending = true;
        self.feedback = None;
        let form = cx.weak_entity();
        let _ = self.player.update(cx, |p, cx| {
            p.submit_marker_edit(
                self.at.clone(),
                self.row.segment,
                edit,
                move |result, cx| {
                    cx.defer(move |cx| {
                        let _ = form.update(cx, |form, cx| {
                            form.pending = false;
                            match result {
                                Ok(()) => cx.emit(Closed),
                                Err(message) => form.feedback = Some(message),
                            }
                            cx.notify();
                        });
                    });
                },
                cx,
            );
        });
        cx.notify();
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::theme::{materials, size};
        let m = *materials(cx);
        let blocked = self.pending;
        let save = cx.weak_entity();
        let remove = save.clone();
        let close = save.clone();
        let sample = cx.weak_entity();
        let can_sample = self.playhead(cx).is_some();
        let selected = self.color.read(cx).value();
        let mut swatches = h_flex().gap_1();
        for &(name, color) in crate::store::markers::CUE_COLORS {
            let input = self.color.clone();
            let hex = format!("#{color:06X}");
            swatches = swatches.child(action_button(
                Button::new(("cue-color", color as u64))
                    .ghost()
                    .small()
                    .size(px(26.))
                    .selected(selected.eq_ignore_ascii_case(&hex))
                    .toggled(selected.eq_ignore_ascii_case(&hex))
                    .accessibility_label(format!("{name} cue color"))
                    .tooltip(name)
                    .child(div().size(px(14.)).rounded_full().bg(rgb(color))),
                blocked,
                move |w, cx| {
                    input.update(cx, |input, cx| input.replace_all(hex.clone(), w, cx));
                },
            ));
        }
        let label = |text| {
            div()
                .text_size(px(size::LABEL))
                .text_color(m.text_muted)
                .child(text)
        };
        v_flex()
            .id("cue-point-editor")
            .size_full()
            .overflow_y_scroll()
            .p(px(size::INSET))
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Edit cue point"),
            )
            .child(label(self.title.clone()))
            .child(label("Name".into()))
            .child(
                Input::new(&self.name)
                    .aria_label("Cue point name")
                    .disabled(blocked),
            )
            .child(
                h_flex()
                    .justify_between()
                    .child(label("Source frame".into()))
                    .child(action_button(
                        Button::new("cue-use-playhead")
                            .ghost()
                            .xsmall()
                            .label("Use playhead"),
                        blocked || !can_sample,
                        move |w, cx| {
                            let _ = sample.update(cx, |form, cx| {
                                if let Some((at, point)) = form.playhead(cx) {
                                    form.at = at;
                                    form.feedback = None;
                                    form.frame.update(cx, |input, cx| {
                                        input.replace_all(point.frame.to_string(), w, cx)
                                    });
                                    cx.notify();
                                }
                            });
                        },
                    )),
            )
            .child(
                Input::new(&self.frame)
                    .aria_label("Source frame")
                    .disabled(blocked),
            )
            .child(label("Color".into()))
            .child(swatches)
            .child(
                Input::new(&self.color)
                    .aria_label("Cue point color")
                    .disabled(blocked),
            )
            .when_some(self.feedback.clone(), |v, message| {
                v.child(div().text_color(m.warning).child(message))
            })
            .child(
                h_flex()
                    .gap_1()
                    .child(action_button(
                        Button::new("remove-cue-point")
                            .ghost()
                            .small()
                            .label("Remove")
                            .text_color(m.danger),
                        blocked,
                        move |_, cx| {
                            let _ = remove.update(cx, |form, cx| form.save(true, cx));
                        },
                    ))
                    .child(div().flex_1())
                    .child(action_button(
                        Button::new("close-cue-point")
                            .small()
                            .label("Cancel")
                            .accessibility_label("Cancel cue point edit"),
                        blocked,
                        move |_, cx| {
                            let _ = close.update(cx, |_, cx| cx.emit(Closed));
                        },
                    ))
                    .child(action_button(
                        Button::new("save-cue-point")
                            .primary()
                            .small()
                            .label("Save"),
                        blocked,
                        move |_, cx| {
                            let _ = save.update(cx, |form, cx| form.save(false, cx));
                        },
                    )),
            )
    }
}
