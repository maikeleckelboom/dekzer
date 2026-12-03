//! A workspace view of the player's verified Track or program snapshot.
use super::{
    editor::{Form, action_button, timestamp},
    *,
};
use crate::{
    panels::{Home, Instances, PaneContent, PanelType, header},
    theme::{materials, size},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use std::rc::Rc;

pub(crate) static TYPE: PanelType = PanelType {
    key: "dekzer.cue-points",
    title: "Cue Points",
    instances: Instances::Single,
    home: Home::Trailing,
    minimum_content: size(244., 156.),
    build: |services, _, _, cx| Rc::new(cx.new(|cx| CuePoints::new(&services.player, cx))),
};

pub(crate) fn edit_in_panel(
    pane: &Entity<crate::panels::Pane>,
    at: MarkerContext,
    row: ProjectedMarker,
    window: &mut Window,
    cx: &mut App,
) {
    let panel = pane
        .read(cx)
        .content
        .as_any()
        .downcast_ref::<Entity<CuePoints>>()
        .cloned();
    if let Some(panel) = panel {
        panel.update(cx, |p, cx| p.edit(row, at, window, cx));
    }
}

struct CuePoints {
    player: Entity<Player>,
    focus: FocusHandle,
    form: Option<Entity<Form>>,
    edit_focus: Rc<crate::disclosure::VirtualFocus<i64>>,
}

impl CuePoints {
    fn new(player: &Entity<Player>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(player, |_, _, e, cx| {
            if matches!(
                e,
                PlayerEvent::WaveChanged
                    | PlayerEvent::TrackChanged
                    | PlayerEvent::MarkersChanged
                    | PlayerEvent::StateChanged
            ) {
                cx.notify();
            }
        })
        .detach();
        Self {
            player: player.clone(),
            focus: cx.focus_handle(),
            form: None,
            edit_focus: Default::default(),
        }
    }

    fn edit(
        &mut self,
        row: ProjectedMarker,
        at: MarkerContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !at.current() {
            return;
        }
        if self.form.is_some() {
            self.player.update(cx, |_, cx| {
                cx.emit(PlayerEvent::Notice(
                    "Finish the open cue point edit first.".into(),
                ))
            });
            return;
        }
        let restore = self.edit_focus.handle(row.marker.id, cx);
        let form = Form::open(&self.player, at, row, window, cx);
        cx.subscribe_in(
            &form,
            window,
            move |p, _, closed: &editor::Closed, w, cx| {
                p.form = None;
                // A save can finish after the listener moves to another panel.
                if p.focus.contains_focused(w, cx) {
                    if closed.removed {
                        p.focus.focus(w, cx);
                    } else {
                        restore.focus(w, cx);
                    }
                }
                cx.notify();
            },
        )
        .detach();
        self.form = Some(form);
        cx.notify();
    }
}

fn navigation_button(
    row: &ProjectedMarker,
    track: &crate::timeline::Segment,
    full: bool,
    height: f32,
    selected: bool,
    m: &crate::theme::Materials,
) -> Button {
    let time = timestamp(if full {
        row.time
    } else {
        row.time - track.time.start
    });
    let id = row.marker.id as u64;
    let name = &row.marker.name;

    let color = rgb(row.marker.color);
    let content = v_flex()
        .min_w_0()
        .flex_1()
        .child(
            div()
                .w_full()
                .truncate()
                .text_size(px(size::TEXT))
                .child(name.clone()),
        )
        .when(full, |v| {
            v.child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(size::LABEL))
                    .text_color(m.text_muted)
                    .child(track.track.title.clone()),
            )
        });
    Button::new(("go-cue-point", id))
        .ghost()
        .w_full()
        .h(px(height))
        .selected(selected)
        .accessibility_label(format!("Go to {name}"))
        .tooltip(format!("{} · {name} · {time}", track.track.title))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, w, _| {
                    super::paint_cue(
                        bounds,
                        bounds.center().x,
                        waveform::TimeAxis::Right,
                        color,
                        w,
                    );
                },
            )
            .w(px(16.))
            .h(px(24.))
            .flex_shrink_0(),
        )
        .child(content)
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(size::TEXT_SMALL))
                .text_color(m.text_muted)
                .font_features(crate::theme::tabular())
                .child(time),
        )
}

impl Render for CuePoints {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let root = v_flex()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .bg(m.canvas)
            .track_focus(&self.focus);
        if let Some(form) = &self.form {
            return root.child(form.clone());
        }
        let p = self.player.read(cx);
        let note = |message: String| {
            div()
                .px(px(size::INSET))
                .py_2()
                .text_size(px(size::TEXT_SMALL))
                .text_color(m.text_muted)
                .child(message)
        };
        let Some(track) = &p.status.track else {
            return root.child(note("Play a track to see or add cue points.".into()));
        };
        let full = p.disc_view();
        let scope_label = if full {
            p.overview().map_or("Full CD", |o| o.label)
        } else {
            "Track"
        };
        let scope = p.marker_scope();
        let at = p.marker_context();
        let snapshot = p.program_markers().cloned();
        let playable = p.marker_playhead().is_some_and(|point| {
            snapshot
                .as_ref()
                .and_then(|s| s.segments.get(point.segment))
                .is_some_and(Option::is_some)
        });
        let player = self.player.downgrade();
        let captured = at.clone();
        let title = if full && !track.album.is_empty() {
            &track.album
        } else if full {
            p.program
                .as_ref()
                .and_then(|program| program.sheet.as_ref()?.0.file_stem()?.to_str())
                .unwrap_or(scope_label)
        } else {
            &track.title
        };
        let root = root.child(
            header::panel_header()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(title.to_owned()),
                )
                .child(action_button(
                    Button::new("add-cue-at-playhead")
                        .small()
                        .label("Add cue")
                        .accessibility_label("Add cue point at playhead"),
                    !playable || at.is_none(),
                    move |_, cx| {
                        let _ = player.update(cx, |p, cx| {
                            if let Some(at) = captured.as_ref().filter(|at| at.current())
                                && let Some(point) = p.marker_playhead()
                            {
                                p.add_cue_point(at.clone(), point, cx);
                            }
                        });
                    },
                )),
        );
        let (Some(program), Some(scope), Some(snapshot)) = (p.program.clone(), scope, snapshot)
        else {
            let message = if p.markers.store.is_none() {
                "Cue point storage unavailable.".into()
            } else {
                p.markers
                    .error
                    .clone()
                    .or_else(|| p.unavailable.clone())
                    .unwrap_or_else(|| "Loading cue points…".into())
            };
            return root.child(note(message));
        };
        let range = row_range(&snapshot, scope.clone());
        let count = range.len();
        let unit = if count == 1 { "point" } else { "points" };
        let summary = format!("{scope_label} · {count} {unit}");
        let mut nav = h_flex().flex_shrink_0();
        for (next, label, icon) in [
            (false, "Previous cue", IconName::ChevronLeft),
            (true, "Next cue", IconName::ChevronRight),
        ] {
            let weak = self.player.downgrade();
            let disabled = at.is_none()
                || count == 0
                || (!p.status.playing && p.adjacent_marker(scope.clone(), next).is_none());
            nav = nav.child(action_button(
                Button::new(label)
                    .ghost()
                    .xsmall()
                    .icon(icon)
                    .tooltip(label)
                    .accessibility_label(label),
                disabled,
                move |_, cx| {
                    let _ = weak.update(cx, |p, cx| {
                        if let Some((at, row)) = p.marker_context().zip(
                            p.marker_scope()
                                .and_then(|scope| p.adjacent_marker(scope, next).cloned()),
                        ) {
                            p.go_to_marker(at, &row, cx);
                        }
                    });
                },
            ));
        }
        let here = p.marker_playhead();
        let mut root = root.child(
            h_flex()
                .id("cue-scope-summary")
                .role(Role::Status)
                .aria_label(summary.clone())
                .px(px(size::INSET))
                .h(px(28.))
                .justify_between()
                .text_size(px(size::LABEL))
                .text_color(m.text_muted)
                .border_b_1()
                .border_color(m.line)
                .child(summary)
                .child(nav),
        );
        if let Some((_, reason)) = snapshot.unavailable.iter().find(|(i, _)| scope.contains(i)) {
            root = root.child(note(format!("Cue points unavailable · {reason}")));
        }
        if count == 0 {
            return if playable {
                root.child(note(
                    "Move the playhead to a moment you want to return to, then choose Add cue."
                        .into(),
                ))
            } else {
                root
            };
        }
        let edit_focus = self.edit_focus.clone();
        let panel = cx.weak_entity();
        let player = self.player.downgrade();
        let height = if full {
            size::ROW + size::SECTION
        } else {
            size::ROW + 6.
        };
        root.child(
            uniform_list("cue-point-list", count, move |visible, _, cx| {
                visible
                    .map(|index| {
                        let row = &snapshot.markers[range.start + index];
                        let track = &program.segments[row.segment];
                        let (id, name) = (row.marker.id as u64, &row.marker.name);
                        let selected = here.is_some_and(|point| {
                            point.segment == row.segment && point.frame == row.marker.frame
                        });
                        let go = navigation_button(row, track, full, height, selected, &m);
                        let (go_at, edit_at) = (at.clone(), at.clone());
                        let (go_row, edit_row) = (row.clone(), row.clone());
                        let (player, panel) = (player.clone(), panel.clone());
                        h_flex()
                            .w_full()
                            .h(px(height))
                            .px_1()
                            .gap_1()
                            .border_b_1()
                            .border_color(m.line)
                            .child(
                                action_button(go, at.is_none(), move |_, cx| {
                                    if let Some(at) = go_at.as_ref().filter(|at| at.current()) {
                                        let _ = player.update(cx, |p, cx| {
                                            p.go_to_marker(at.clone(), &go_row, cx)
                                        });
                                    }
                                })
                                .flex_1()
                                .min_w_0(),
                            )
                            .child(action_button(
                                Button::new(("edit-cue-point", id))
                                    .track_focus(&edit_focus.handle(row.marker.id, cx))
                                    .ghost()
                                    .small()
                                    .icon(IconName::Ellipsis)
                                    .tooltip(format!("Edit {name}"))
                                    .accessibility_label(format!("Edit {name}")),
                                at.is_none(),
                                move |w, cx| {
                                    if let Some(at) = &edit_at {
                                        let _ = panel.update(cx, |p, cx| {
                                            p.edit(edit_row.clone(), at.clone(), w, cx)
                                        });
                                    }
                                },
                            ))
                    })
                    .collect()
            })
            .flex_1()
            .min_h_0()
            .w_full(),
        )
    }
}

impl PaneContent for Entity<CuePoints> {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus.clone()
    }
    fn title(&self, _: &App) -> SharedString {
        TYPE.title.into()
    }
}
