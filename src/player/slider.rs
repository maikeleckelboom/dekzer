//! The seek slider, the player's default timeline. It shows and seeks the
//! same position, length and scope as the overview waveform, through the same
//! gesture and the same seek path, and needs no waveform evidence.
use super::*;

/// The height that takes pointer input; the rail itself is thinner.
const HIT: f32 = 16.;
const RAIL: f32 = 4.;
const THUMB: f32 = 12.;
/// How far an arrow key moves playback.
const STEP_SECONDS: f64 = 5.;

impl Player {
    /// The slider, filled to `shown` of the timeline in the current scope.
    pub(super) fn seek_slider(&self, shown: f64, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let active = self.status.track.is_some();
        let grabbed = self.scrub.is_some();
        let (position, duration) = self.wave_time();
        let bounds = self.seek_bounds.clone();
        let listener = cx.weak_entity();
        let menu_player = cx.weak_entity();
        // Showing a whole program, the rail parts at each chapter, so the
        // larger scope reads at a glance.
        let chapters: Vec<f32> = match self.program.as_deref() {
            Some(p) if self.disc_view() && p.duration > 0 => p
                .segments
                .iter()
                .skip(1)
                .map(|s| (s.time.start as f64 / p.duration as f64) as f32)
                .collect(),
            _ => Vec::new(),
        };
        let shown = shown.clamp(0., 1.) as f32;
        let ink = if grabbed { m.text } else { m.text_muted };
        div()
            .id("seek-slider")
            .group("seek-slider")
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(HIT))
            .role(Role::Slider)
            .aria_label("Playback position")
            .aria_value(format!("{} of {}", clock(position), clock(duration)))
            .child(
                canvas(
                    move |b, _, _| bounds.set(b),
                    move |_, _, window, _| {
                        if active {
                            Self::listen_for_overview_seek(&listener, window);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px((HIT - RAIL) / 2.))
                    .h(px(RAIL))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(m.control_hover)
                    .child(
                        div()
                            .h_full()
                            .w(relative(shown))
                            .bg(ink)
                            .when(active, |d| d.group_hover("seek-slider", |d| d.bg(m.text))),
                    )
                    .children(chapters.into_iter().map(|at| {
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(relative(at))
                            .ml(px(-1.))
                            .w(px(2.))
                            .bg(m.wave.lane)
                    })),
            )
            .when(active, |d| {
                d.cursor_pointer()
                    .child(
                        div()
                            .absolute()
                            .top(px((HIT - THUMB) / 2.))
                            .left(relative(shown))
                            .ml(px(-THUMB / 2.))
                            .size(px(THUMB))
                            .rounded_full()
                            .bg(m.text)
                            .when(!grabbed, |d| {
                                d.invisible().group_hover("seek-slider", |d| d.visible())
                            }),
                    )
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|d| d.border_1().border_color(m.focus_line()))
                    .on_key_down(cx.listener(|p, e: &KeyDownEvent, _, cx| {
                        if e.keystroke.modifiers.modified() {
                            return;
                        }
                        let direction = match e.keystroke.key.as_str() {
                            "left" => -1.,
                            "right" => 1.,
                            _ => return,
                        };
                        let (position, duration) = p.wave_time();
                        if duration > 0. {
                            let target = (position + direction * STEP_SECONDS) / duration;
                            p.seek_fraction(target, cx);
                        }
                        cx.stop_propagation();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|p, e: &MouseDownEvent, w, cx| {
                            if p.grab_timeline(e.position.x, w, cx) {
                                w.prevent_default();
                                cx.stop_propagation();
                            }
                        }),
                    )
            })
            .context_menu(move |menu, _, cx| match menu_player.upgrade() {
                Some(player) => Self::timeline_items(&player, menu, cx),
                None => menu,
            })
    }
}
