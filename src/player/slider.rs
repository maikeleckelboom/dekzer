//! The seek slider, the player's default timeline. It shows and seeks the
//! same position, length and scope as the overview waveform, through the same
//! gesture and the same seek path, and needs no waveform evidence.
//!
//! In a Full Recording the rail is one continuous time axis. Chapter
//! boundaries are notches cut where each chapter begins, so no chapter gains
//! or loses length to its edges. The rest of the current chapter is a shade
//! lighter than the rest of the recording, and the chapter under the pointer
//! names itself above the rail.
use super::*;
use crate::theme::Materials;

/// The height that takes pointer input; the rail itself is thinner.
pub(super) const HIT: f32 = 24.;
/// The rail at rest, and under the pointer or while it is held: it
/// thickens to say it can be taken, without moving its center.
const RAIL: f32 = 3.;
const RAIL_ACTIVE: f32 = 5.;
const THUMB: f32 = 12.;
/// Boundaries closer than this many notch widths merge, so a recording of
/// many short chapters reads as a texture rather than noise.
const BOUNDARY_SPACING: f32 = 3.;
/// The readout's distance above the rail, and its widest.
const READOUT_GAP: f32 = 6.;
const READOUT_MAX: f32 = 300.;

/// What the rail shows, as fractions of the timeline.
struct Rail {
    played: f32,
    active: bool,
    /// Where each chapter after the first begins.
    boundaries: Vec<f32>,
    current: Option<(f32, f32)>,
    hovered: Option<(f32, f32)>,
    unplayed: Hsla,
    ink: Hsla,
    current_tint: Hsla,
    hovered_tint: Hsla,
    notch: Hsla,
}

impl Rail {
    /// Drawn in physical pixels, so a boundary is equally crisp at every
    /// display scale, and the interface's density never changes it.
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let scale = window.scale_factor();
        let physical = |v: Pixels| (f32::from(v) * scale).round();
        let height = ((if self.active { RAIL_ACTIVE } else { RAIL }) * scale)
            .round()
            .max(2.);
        let top = (physical(bounds.top()) + (physical(bounds.size.height) - height) / 2.).round();
        let (left, right) = (physical(bounds.left()), physical(bounds.right()));
        let at = |fraction: f32| left + (fraction.clamp(0., 1.) * (right - left)).round();
        let logical = |v: f32| px(v / scale);
        let mut quad = |from: f32, to: f32, color: Hsla, round: bool| {
            if to <= from {
                return;
            }
            let area = Bounds::from_corners(
                point(logical(from), logical(top)),
                point(logical(to), logical(top + height)),
            );
            let radius = if round { logical(height / 2.) } else { px(0.) };
            window.paint_quad(fill(area, color).corner_radii(radius));
        };
        quad(left, right, self.unplayed, true);
        if let Some((start, end)) = self.current {
            quad(at(start), at(end), self.current_tint, true);
        }
        if let Some((start, end)) = self.hovered {
            quad(at(start), at(end), self.hovered_tint, true);
        }
        quad(left, at(self.played), self.ink, true);
        let notch = (1.5 * scale).round().max(2.);
        let mut last = f32::NEG_INFINITY;
        for &boundary in &self.boundaries {
            let x = at(boundary);
            if x - last < notch * BOUNDARY_SPACING || right - x < notch * BOUNDARY_SPACING {
                continue;
            }
            last = x;
            let from = x - (notch / 2.).floor();
            quad(from, from + notch, self.notch, false);
        }
    }
}

/// The thumb at `fraction` of the rail: shown while the pointer is over the
/// slider or while it is held.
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

/// A chapter as a readout names it: its number, its title and a time in
/// it, or where it lies. Shared by the timelines that divide a Full
/// Recording.
pub(super) fn chapter_readout(segment: &Segment, time: Option<f64>, m: &Materials) -> Div {
    let number = segment.track.display_number().map(|n| format!("{n:02}"));
    let detail = if !segment.source.available {
        "Source file unavailable".to_owned()
    } else if let Some(time) = time {
        crate::library::clock(time)
    } else {
        let at = |t: u64| crate::library::clock(t as f64 / SECOND as f64);
        format!("{}\u{2013}{}", at(segment.time.start), at(segment.time.end))
    };
    h_flex()
        .gap(px(8.))
        .items_baseline()
        .min_w_0()
        .text_size(px(crate::theme::size::text_small()))
        .when_some(number, |d, number| {
            d.child(
                div()
                    .flex_shrink_0()
                    .text_color(m.text_faint)
                    .font_features(crate::theme::tabular_figures())
                    .child(number),
            )
        })
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(m.text)
                .child(segment.track.title.clone()),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(m.text_muted)
                .font_features(crate::theme::tabular_figures())
                .child(detail),
        )
}

/// How far an arrow key moves playback.
const STEP_SECONDS: f64 = 5.;

impl Player {
    /// The slider, filled to `shown` of the timeline in the current scope.
    pub(super) fn seek_slider(
        &self,
        shown: f64,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
        // The pointer's place on the rail, or the thumb's while it is held.
        let pointer = if grabbed {
            Some(shown)
        } else {
            self.seek_hover.filter(|_| active)
        };
        let fraction_of =
            |time: u64, p: &crate::timeline::Program| (time as f64 / p.duration as f64) as f32;
        let chapter_at = |p: &crate::timeline::Program, fraction: f32| {
            let time = (f64::from(fraction) * p.duration as f64) as u64;
            p.segments
                .iter()
                .rposition(|s| s.time.start <= time)
                .unwrap_or(0)
        };
        let hovered = program
            .zip(pointer)
            .map(|(p, fraction)| chapter_at(p, fraction));
        let span = |i: usize| {
            program.map(|p| {
                let s = &p.segments[i];
                (fraction_of(s.time.start, p), fraction_of(s.time.end, p))
            })
        };
        let rail = Rail {
            played: shown,
            active: grabbed || pointer.is_some(),
            boundaries: program.map_or_else(Vec::new, |p| {
                p.segments
                    .iter()
                    .skip(1)
                    .map(|s| fraction_of(s.time.start, p))
                    .collect()
            }),
            current: self.segment.and_then(span),
            hovered: hovered.filter(|&i| Some(i) != self.segment).and_then(span),
            unplayed: m.control_hover,
            ink: if grabbed || pointer.is_some() {
                m.text
            } else {
                m.text_muted
            },
            current_tint: m.text.opacity(0.12),
            hovered_tint: m.text.opacity(0.2),
            notch: m.transport,
        };
        let readout = pointer.filter(|_| active && duration > 0.).map(|fraction| {
            let time = f64::from(fraction) * duration;
            let segment = program.zip(hovered).map(|(p, i)| &p.segments[i]);
            let content = match segment {
                Some(segment) => chapter_readout(segment, Some(time), &m),
                None => h_flex()
                    .text_size(px(crate::theme::size::text_small()))
                    .text_color(m.text)
                    .font_features(crate::theme::tabular_figures())
                    .child(crate::library::clock(time)),
            };
            // Centered over the pointer, inside the slider's ends.
            let estimate = segment.map_or(48., |s| {
                let text = px(crate::theme::size::text_small());
                f32::from(crate::theme::label_width(
                    s.track.title.clone().into(),
                    text,
                    window,
                )) + 92.
            });
            let width = estimate.min(READOUT_MAX);
            let slider = f32::from(self.seek_bounds.get().size.width);
            let left = (fraction * slider - width / 2.).clamp(0., (slider - width).max(0.));
            deferred(
                div()
                    .absolute()
                    .left(px(left))
                    .bottom(px(HIT - (HIT - RAIL_ACTIVE) / 2. + READOUT_GAP))
                    .max_w(px(READOUT_MAX))
                    .px_2()
                    .py(px(2.))
                    .rounded(px(crate::theme::size::radius()))
                    .bg(m.overlay)
                    .border_1()
                    .border_color(m.control_line)
                    .shadow_sm()
                    .child(content),
            )
            .with_priority(1)
        });
        let aria_value = match program.zip(self.segment) {
            Some((p, i)) => format!(
                "{} of {}, {}",
                clock(position),
                clock(duration),
                p.segments[i].track.title
            ),
            None => format!("{} of {}", clock(position), clock(duration)),
        };
        div()
            .id("seek-slider")
            .group("seek-slider")
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(HIT))
            .role(Role::Slider)
            .aria_label("Playback position")
            .aria_value(aria_value)
            .child(
                canvas(
                    move |b, _, _| bounds.set(b),
                    move |b, _, window, _| {
                        rail.paint(b, window);
                        if active {
                            Self::listen_for_overview_seek(&listener, window);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(readout)
            .when(!active, |d| {
                d.a11y_synthetic_children(|tree| tree.parent_node().set_disabled())
            })
            .when(active, |d| {
                d.cursor_pointer()
                    .child(thumb(shown, grabbed, &m))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|d| d.border_1().border_color(m.focus_line()))
                    .on_mouse_move(cx.listener(|p, e: &MouseMoveEvent, _, cx| {
                        let bounds = p.seek_bounds.get();
                        let width = f32::from(bounds.size.width).max(1.);
                        let fraction =
                            (f32::from(e.position.x - bounds.origin.x) / width).clamp(0., 1.);
                        let inside = bounds.contains(&e.position);
                        let hover = inside.then_some(fraction);
                        if p.seek_hover != hover {
                            p.seek_hover = hover;
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|p, inside: &bool, _, cx| {
                        if !inside && p.seek_hover.take().is_some() {
                            cx.notify();
                        }
                    }))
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
