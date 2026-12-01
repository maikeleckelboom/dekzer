//! Small native list and editor for the Cue Points commands.
use super::*;
use gpui_kit::component::{
    Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputState},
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

fn action_button(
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

struct List {
    player: WeakEntity<Player>,
    program: Arc<Program>,
    segment: Option<usize>,
}

pub(super) fn list(player: Entity<Player>, window: &mut Window, cx: &mut App) {
    let p = player.read(cx);
    let Some(program) = p.program.clone() else {
        return;
    };
    let segment = (!p.disc_view()).then_some(p.segment).flatten();
    let view = cx.new(|cx| {
        cx.subscribe(&player, |_, _, event, cx| {
            if matches!(
                event,
                PlayerEvent::WaveChanged | PlayerEvent::MarkersChanged
            ) {
                cx.notify();
            }
        })
        .detach();
        List {
            player: player.downgrade(),
            program,
            segment,
        }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title("Saved Cue Points").child(view.clone())
    });
}

impl Render for List {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(player) = self.player.upgrade() else {
            return div();
        };
        let p = player.read(cx);
        if !p
            .program
            .as_ref()
            .is_some_and(|program| Arc::ptr_eq(program, &self.program))
            || self.segment.is_some_and(|i| p.segment != Some(i))
        {
            return div().child("The playing recording changed.");
        }
        let Some(at) = p.marker_context() else {
            return div().child("Cue points unavailable.");
        };
        let Some(snapshot) = p.markers.snapshot.clone() else {
            return div().child(
                p.markers
                    .error
                    .clone()
                    .unwrap_or_else(|| "Loading cue points…".into()),
            );
        };
        let range = self.segment.map_or(0..snapshot.markers.len(), |i| {
            row_range(&snapshot, i..i + 1)
        });
        if range.is_empty() {
            return div().child("No cue points saved.");
        }
        let player = self.player.clone();
        let program = self.program.clone();
        let full = self.segment.is_none();
        div()
            .h(px((range.len().min(8) as f32) * crate::theme::size::ROW))
            .child(
                uniform_list("saved-cue-points", range.len(), move |visible, _, _| {
                    visible
                        .map(|index| {
                            let row = &snapshot.markers[range.start + index];
                            let segment = &program.segments[row.segment];
                            let seconds = if full {
                                row.time as f64 / crate::timeline::SECOND as f64
                            } else {
                                (row.marker.frame - segment.frames.start) as f64
                                    / f64::from(segment.source.rate)
                            };
                            let label = if full {
                                format!("{} · {}", segment.track.title, row.marker.name)
                            } else {
                                row.marker.name.clone()
                            };
                            let (go, edit) = (player.clone(), player.clone());
                            let (go_at, edit_at) = (at.clone(), at.clone());
                            let (go_row, edit_row) = (row.clone(), row.clone());
                            h_flex()
                                .h(px(crate::theme::size::ROW))
                                .w_full()
                                .gap_2()
                                .child(div().size(px(8.)).rounded_full().bg(rgb(row.marker.color)))
                                .child(div().flex_1().min_w_0().truncate().child(label))
                                .child(format!("{seconds:.3} s"))
                                .child(action_button(
                                    Button::new(("go-cue-point", row.marker.id as u64))
                                        .ghost()
                                        .xsmall()
                                        .label("Go")
                                        .accessibility_label(format!("Go to {}", row.marker.name)),
                                    false,
                                    move |w, cx| {
                                        let _ = go.update(cx, |p, cx| {
                                            if go_at.current() {
                                                p.go_to_marker(go_at.clone(), &go_row, cx);
                                                w.close_dialog(cx);
                                            }
                                        });
                                    },
                                ))
                                .child(action_button(
                                    Button::new(("edit-cue-point", row.marker.id as u64))
                                        .ghost()
                                        .xsmall()
                                        .label("Edit")
                                        .accessibility_label(format!("Edit {}", row.marker.name)),
                                    false,
                                    move |window, cx| {
                                        if edit_at.current() {
                                            edit_form(
                                                edit.clone(),
                                                edit_at.clone(),
                                                edit_row.clone(),
                                                window,
                                                cx,
                                            );
                                        }
                                    },
                                ))
                        })
                        .collect()
                })
                .size_full(),
            )
    }
}

struct Form {
    player: WeakEntity<Player>,
    at: MarkerContext,
    row: ProjectedMarker,
    name: Entity<InputState>,
    frame: Entity<InputState>,
    color: Entity<InputState>,
    pending: bool,
    complete: bool,
    feedback: Option<String>,
}

fn edit_form(
    player: WeakEntity<Player>,
    at: MarkerContext,
    row: ProjectedMarker,
    window: &mut Window,
    cx: &mut App,
) {
    let name = cx.new(|cx| InputState::new(window, cx).default_value(row.marker.name.clone()));
    let frame =
        cx.new(|cx| InputState::new(window, cx).default_value(row.marker.frame.to_string()));
    let color = cx
        .new(|cx| InputState::new(window, cx).default_value(format!("#{:06X}", row.marker.color)));
    let view = cx.new(|_| Form {
        player,
        at,
        row,
        name: name.clone(),
        frame,
        color,
        pending: false,
        complete: false,
        feedback: None,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let form = view.downgrade();
        dialog
            .title("Edit Cue Point")
            .child(view.clone())
            .on_ok(move |_, _, cx| {
                let _ = form.update(cx, |form, cx| form.save(false, cx));
                false
            })
    });
    name.update(cx, |input, cx| {
        input.focus(window, cx);
        input.select_all(window, cx);
    });
}

impl Form {
    fn save(&mut self, remove: bool, cx: &mut Context<Self>) {
        if self.pending || self.complete {
            return;
        }
        if !self.at.current() {
            self.feedback =
                Some("The recording or playback position changed. Reopen this cue point.".into());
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
                            form.complete = result.is_ok();
                            form.feedback = Some(result.err().unwrap_or_else(|| {
                                if remove {
                                    "Cue point removed.".into()
                                } else {
                                    "Cue point saved.".into()
                                }
                            }));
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
        let blocked = self.pending || self.complete;
        let save = cx.weak_entity();
        let remove = save.clone();
        v_flex()
            .gap_2()
            .child("Name")
            .child(
                Input::new(&self.name)
                    .aria_label("Cue point name")
                    .disabled(blocked),
            )
            .child("Source frame")
            .child(
                Input::new(&self.frame)
                    .aria_label("Source frame")
                    .disabled(blocked),
            )
            .child("Color (RGB)")
            .child(
                Input::new(&self.color)
                    .aria_label("Cue point color")
                    .disabled(blocked),
            )
            .when_some(self.feedback.clone(), |v, message| v.child(message))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(action_button(
                        Button::new("remove-cue-point")
                            .ghost()
                            .small()
                            .label("Remove"),
                        blocked,
                        move |_, cx| {
                            let _ = remove.update(cx, |form, cx| form.save(true, cx));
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
                    ))
                    .child(action_button(
                        Button::new("close-cue-point")
                            .small()
                            .label("Close")
                            .accessibility_label("Close cue point editor"),
                        false,
                        |w, cx| w.close_dialog(cx),
                    )),
            )
    }
}
