use super::*;
use gpui_kit::component::ElementExt;

/// Gain and the sampled meter share bounds. Each keeps its own accessibility
/// node and invalidation, so moving gain never invalidates the waveform.
pub(super) struct MasterFader {
    player: WeakEntity<Player>,
    meter: Entity<LevelMeter>,
    volume: f32,
    muted_from: Option<f32>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
}

#[derive(Clone)]
struct GainDrag;
impl Render for GainDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl MasterFader {
    pub fn new(
        player: WeakEntity<Player>,
        meter: Entity<LevelMeter>,
        volume: f32,
        cx: &App,
    ) -> Self {
        Self {
            player,
            meter,
            volume,
            muted_from: None,
            bounds: Default::default(),
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn saved_volume(&self) -> f32 {
        self.muted_from.unwrap_or(self.volume)
    }

    fn apply(&mut self, volume: f32, muted_from: Option<f32>, cx: &mut Context<Self>) {
        let volume = volume.clamp(0., 1.);
        if self.volume == volume && self.muted_from == muted_from {
            return;
        }
        let Ok(applied) = self.player.update(cx, |p, cx| {
            match p.transport.send(Command::Volume(volume), p.status.entry) {
                Ok(()) => {
                    cx.emit(PlayerEvent::GainChanged);
                    true
                }
                Err(e) => {
                    cx.emit(PlayerEvent::Notice(e.to_string()));
                    false
                }
            }
        }) else {
            return;
        };
        if applied {
            self.volume = volume;
            self.muted_from = muted_from;
            cx.notify();
        }
    }

    fn at(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let bounds = self.bounds.get();
        let fraction = (x - bounds.left()) / bounds.size.width.max(px(1.));
        self.apply(fraction, None, cx);
    }
}

impl Render for MasterFader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let muted = self.volume == 0.;
        let mute = Button::new("mute")
            .ghost()
            .xsmall()
            .key_context("PanelIconButton")
            .icon(
                Icon::new(if muted {
                    IconName::VolumeX
                } else if self.volume < 0.5 {
                    IconName::Volume1
                } else {
                    IconName::Volume2
                })
                .size(px(16.))
                .text_color(if muted { m.accent } else { m.text_muted }),
            )
            .accessibility_label(if muted { "Unmute" } else { "Mute" })
            .tooltip(if muted { "Restore volume" } else { "Mute" })
            .on_click(cx.listener(|master, _, _, cx| {
                if master.volume > 0. {
                    master.apply(0., Some(master.volume), cx);
                } else {
                    master.apply(master.muted_from.unwrap_or(0.65), None, cx);
                }
            }));
        let value = format!("{:.0}%", self.volume * 100.);
        let engaged = self.focus.is_focused(window)
            && (window.last_input_was_keyboard() || cx.has_active_drag());
        let bounds = self.bounds.clone();
        let slider = div()
            .id("volume")
            .group("volume")
            .role(Role::Slider)
            .aria_label("Volume")
            .aria_description("Right-click to inspect left and right sample peaks.")
            .aria_value(value.clone())
            .track_focus(&self.focus)
            .absolute()
            .inset_0()
            .cursor_pointer()
            .on_prepaint(move |b, _, _| bounds.set(b))
            .child(
                div()
                    .absolute()
                    .left(relative(self.volume))
                    .ml(px(-2.))
                    .w(px(4.))
                    .top(px(6.))
                    .bottom(px(6.))
                    .rounded(px(1.5))
                    .bg(m.text.opacity(if engaged { 0.95 } else { 0.42 }))
                    .group_hover("volume", |d| d.bg(m.text.opacity(0.95))),
            )
            .child(
                div()
                    .absolute()
                    .right_0()
                    .bottom(relative(0.88))
                    .text_size(px(crate::ui::theme::size::label()))
                    .line_height(relative(1.))
                    .text_color(m.text_muted)
                    .font_features(crate::ui::theme::tabular_figures())
                    .when(!engaged, |d| {
                        d.invisible().group_hover("volume", |d| d.visible())
                    })
                    .child(value),
            )
            .on_key_down(cx.listener(|master, e: &KeyDownEvent, _, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                let volume = match e.keystroke.key.as_str() {
                    "left" | "down" => master.volume - 0.05,
                    "right" | "up" => master.volume + 0.05,
                    "home" => 0.,
                    "end" => 1.,
                    _ => return,
                };
                master.apply(volume, None, cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|master, e: &MouseDownEvent, w, cx| {
                    master.focus.focus(w, cx);
                    master.at(e.position.x, cx);
                }),
            )
            .on_drag(GainDrag, |_, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| GainDrag)
            })
            .on_drag_move(cx.listener(|master, e: &DragMoveEvent<GainDrag>, _, cx| {
                master.at(e.event.position.x, cx)
            }))
            .on_scroll(cx.listener(|master, e: &ScrollEvent, w, cx| {
                let line = w.line_height();
                let step = (e.delta.pixel_delta(line).y / line) / 20.;
                if step != 0. {
                    master.apply(master.volume + step, None, cx);
                    cx.stop_propagation();
                }
            }));
        let meter = self.meter.downgrade();
        h_flex()
            .w_full()
            .gap(px(8.))
            .items_center()
            .child(mute)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .child(self.meter.clone())
                    .child(slider)
                    .context_menu(move |menu, _, cx| {
                        let Some(meter) = meter.upgrade() else {
                            return menu;
                        };
                        let [left, right] = meter.read(cx).sample_peaks();
                        menu.label("Sample peak snapshot")
                            .label(format!("Left  {left:.1} dBFS"))
                            .label(format!("Right  {right:.1} dBFS"))
                    }),
            )
    }
}
