//! The seek slider, the player's default timeline. It shows and seeks the
//! same position, length and scope as the overview waveform, through the same
//! gesture and the same seek path, and needs no waveform evidence.
use super::*;
use crate::theme::Materials;

/// The height that takes pointer input; the rail itself is thinner.
pub(super) const HIT: f32 = 24.;
/// The rail at rest, and under the pointer or while it is held: it
/// thickens to say it can be taken, without moving its center.
const RAIL: f32 = 3.;
const RAIL_ACTIVE: f32 = 5.;
const THUMB: f32 = 12.;

fn rail_band(held: bool) -> Div {
    let band = |d: Div, height: f32| d.top(px((HIT - height) / 2.)).h(px(height));
    band(
        div().absolute().left_0().right_0(),
        if held { RAIL_ACTIVE } else { RAIL },
    )
    .group_hover("seek-slider", |d| {
        d.top(px((HIT - RAIL_ACTIVE) / 2.)).h(px(RAIL_ACTIVE))
    })
}

fn rail(fraction: f32, ink: Hsla, held: bool, m: &Materials) -> Div {
    rail_band(held)
        .rounded_full()
        .overflow_hidden()
        .bg(m.control_hover)
        .child(
            div()
                .h_full()
                .w(relative(fraction.clamp(0., 1.)))
                .rounded_full()
                .bg(ink)
                .group_hover("seek-slider", |d| d.bg(m.text)),
        )
}

/// The thumb at `fraction` of a [`rail`]: shown while the pointer is over
/// the slider or while it is held.
fn thumb(fraction: f32, held: bool, m: &Materials) -> Div {
    div()
        .absolute()
        .top(px((HIT - THUMB) / 2.))
        .left(relative(fraction.clamp(0., 1.)))
        .ml(px(-THUMB / 2.))
        .size(px(THUMB))
        .rounded_full()
        .bg(m.text)
        .shadow_sm()
        .when(!held, |d| {
            d.invisible().group_hover("seek-slider", |d| d.visible())
        })
}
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
        let program = self
            .program
            .as_ref()
            .filter(|p| self.disc_view() && p.duration > 0);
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
            .child(rail(shown, ink, grabbed, &m))
            .when_some(program, |mut surface, p| {
                // Chapter hits tile the same continuous axis as the rail. All
                // pointer gestures still bubble to the single scrub owner.
                for (i, segment) in p.segments.iter().enumerate() {
                    let start = (segment.time.start as f64 / p.duration as f64) as f32;
                    let width =
                        ((segment.time.end - segment.time.start) as f64 / p.duration as f64) as f32;
                    let program = p.clone();
                    surface = surface.child(
                        div()
                            .id(("seek-chapter", i))
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(relative(start))
                            .w(relative(width))
                            .child(
                                rail_band(grabbed)
                                    .when(Some(i) == self.segment, |d| d.bg(m.accent.opacity(0.42)))
                                    .when(i > 0, |d| d.border_l_1().border_color(m.transport)),
                            )
                            .tooltip(move |w, cx| {
                                Tooltip::new(program.segments[i].timeline_label()).build(w, cx)
                            }),
                    );
                }
                surface
            })
            .when(!active, |d| {
                d.a11y_synthetic_children(|tree| tree.parent_node().set_disabled())
            })
            .when(active, |d| {
                d.cursor_pointer()
                    .child(thumb(shown, grabbed, &m))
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
