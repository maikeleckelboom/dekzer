//! The seek slider, the player's default timeline. It shows and seeks the
//! same position, length and scope as the overview waveform, through the same
//! gesture and the same seek path, and needs no waveform evidence.
//!
//! In the full program the rail is one continuous time axis. Each chapter
//! after the first begins at a seam, a gap of about one logical pixel in the
//! transport's own surface, so the rail reads as one line and no chapter
//! gains or loses length to its edges. The rest of the current chapter is a
//! shade lighter than the rest of the recording. Under the pointer, the chapter
//! there stands out from the rail by its whole extent, over played and
//! unplayed time alike, and a readout above names it and the time pointed
//! at. The rail's geometry is its own: the interface's density never
//! changes it.
use super::*;
use crate::ui::theme::Materials;

/// The height that takes pointer input; the rail itself is thinner.
pub(super) const HIT: f32 = 24.;
/// The rail at rest, and under the pointer or while it is held: it
/// thickens to say it can be taken, without moving its center.
pub(super) const RAIL: f32 = 4.;
const RAIL_ACTIVE: f32 = 6.;
/// The chapter under the pointer stands this much proud of the rail.
const CHAPTER_RAISE: f32 = 4.;
const THUMB: f32 = 12.;
/// Seams closer than this many logical pixels merge, so a recording of
/// many short chapters reads as a texture rather than noise. Only the
/// drawing merges: hit-testing and the readout use each chapter's exact
/// extent.
const BOUNDARY_SPACING: f32 = 4.;
/// Clearance above the transport buttons and maximum readout width.
const READOUT_GAP: f32 = 4.;
const READOUT_MAX: f32 = 320.;
/// The readout's inner padding and the space between its parts.
const READOUT_PAD: f32 = 8.;
const READOUT_SPACE: f32 = 8.;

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
    seam: Hsla,
}

impl Rail {
    /// Drawn in physical pixels, so a boundary is equally crisp at every
    /// display scale.
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let scale = window.scale_factor();
        let physical = |v: Pixels| (f32::from(v) * scale).round();
        let thickness = |logical: f32| (logical * scale).round().max(2.);
        let base = thickness(if self.active { RAIL_ACTIVE } else { RAIL });
        // Even steps keep the raised chapter centered on the rail.
        let raised = base + 2. * (CHAPTER_RAISE * scale / 2.).round();
        let middle = physical(bounds.top()) + physical(bounds.size.height) / 2.;
        let (left, right) = (physical(bounds.left()), physical(bounds.right()));
        let at = |fraction: f32| left + (fraction.clamp(0., 1.) * (right - left)).round();
        let played = at(self.played);
        let logical = |v: f32| px(v / scale);
        // A piece of the rail `height` tall. Only the rail's own ends are
        // rounded; inside it every edge is a time and stays square.
        let mut quad = |from: f32, to: f32, height: f32, color: Hsla| {
            if to <= from {
                return;
            }
            let top = (middle - height / 2.).round();
            let area = Bounds::from_corners(
                point(logical(from), logical(top)),
                point(logical(to), logical(top + height)),
            );
            let r = logical(height / 2.);
            let (start, end) = (
                if from <= left { r } else { px(0.) },
                if to >= right { r } else { px(0.) },
            );
            window.paint_quad(fill(area, color).corner_radii(Corners {
                top_left: start,
                bottom_left: start,
                top_right: end,
                bottom_right: end,
            }));
        };
        // One stretch of the rail at `height`: unplayed, the rest of the
        // current chapter a shade lighter, then what has played.
        let mut stretch = |from: f32, to: f32, height: f32| {
            quad(from, to, height, self.unplayed);
            if let Some((start, end)) = self.current {
                quad(
                    at(start).max(from).max(played),
                    at(end).min(to),
                    height,
                    self.current_tint,
                );
            }
            quad(from, played.min(to), height, self.ink);
        };
        stretch(left, right, base);
        let hovered = self.hovered.map(|(start, end)| (at(start), at(end)));
        if let Some((start, end)) = hovered {
            stretch(start, end, raised);
        }
        // A gap through the rail at each boundary, the transport's own
        // surface, so it reads over unplayed time as clearly as over played
        // time. It is the nearest whole number of device pixels to one
        // logical pixel, centered on the boundary. The hovered chapter's own
        // edges always show.
        let seam = scale.round().max(1.);
        let spacing = BOUNDARY_SPACING * scale;
        let mut last = f32::NEG_INFINITY;
        for &boundary in &self.boundaries {
            let x = at(boundary);
            let edge = hovered.is_some_and(|(start, end)| x == start || x == end);
            if !edge && (x - last < spacing || right - x < spacing) {
                continue;
            }
            last = x;
            let height = match hovered {
                Some((start, end)) if (start..=end).contains(&x) => raised,
                _ => base,
            };
            let from = x - (seam / 2.).floor();
            quad(from, from + seam, height, self.seam);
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
    let (number, detail) = readout_parts(segment, time);
    h_flex()
        .gap(px(READOUT_SPACE))
        .items_baseline()
        .min_w_0()
        .text_size(px(crate::ui::theme::size::text_small()))
        .when_some(number, |d, number| {
            d.child(
                div()
                    .flex_shrink_0()
                    .text_color(m.text_faint)
                    .font_features(crate::ui::theme::tabular_figures())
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
                .font_features(crate::ui::theme::tabular_figures())
                .child(detail),
        )
}

/// A chapter readout's number and its time detail.
fn readout_parts(segment: &Segment, time: Option<f64>) -> (Option<String>, String) {
    let number = segment.track.display_number().map(|n| format!("{n:02}"));
    let detail = if !segment.source.available {
        "Source file unavailable".to_owned()
    } else if let Some(time) = time {
        library_core::library::clock(time)
    } else {
        let at = |t: u64| library_core::library::clock(t as f64 / SECOND as f64);
        format!(
            "{}\u{2013}{}",
            at(segment.nanos.start),
            at(segment.nanos.end)
        )
    };
    (number, detail)
}

/// The width the readout's content asks for, so it can be centered over
/// the pointer and kept within the slider before it is laid out.
fn readout_width(segment: Option<&Segment>, time: f64, window: &Window) -> f32 {
    let text = px(crate::ui::theme::size::text_small());
    // Measured as drawn: the title in proportional figures, the number and
    // time in tabular ones.
    let words = |t: String| f32::from(crate::ui::theme::label_width(t.into(), text, window));
    let figures = |t: String| f32::from(crate::ui::theme::tabular_width(t.into(), text, window));
    let content = match segment {
        Some(segment) => {
            let (number, detail) = readout_parts(segment, Some(time));
            let present = 2. + f32::from(u8::from(number.is_some()));
            number.map_or(0., figures)
                + words(segment.track.title.to_string())
                + figures(detail)
                + READOUT_SPACE * (present - 1.)
        }
        None => figures(library_core::library::clock(time)),
    };
    // Padding and the border on both sides.
    content + 2. * READOUT_PAD + 2.
}

/// How far an arrow key moves playback.
const STEP_SECONDS: f64 = 5.;

impl Player {
    /// The slider, filled to `shown` of the timeline in the current scope.
    pub(super) fn seek_slider(
        &self,
        shown: f64,
        geometry: &PlayerGeometry,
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
            .filter(|p| self.disc_view() && p.duration_nanos > 0);
        let shown = shown.clamp(0., 1.) as f32;
        // The pointer's place on the rail, or the thumb's while it is held.
        let pointer = if grabbed {
            Some(shown)
        } else {
            self.seek_hover.filter(|_| active)
        };
        let fraction_of = |time: u64, p: &library_core::timeline::Program| {
            (time as f64 / p.duration_nanos as f64) as f32
        };
        let chapter_at = |p: &library_core::timeline::Program, fraction: f32| {
            let time = (f64::from(fraction) * p.duration_nanos as f64) as u64;
            p.segments
                .iter()
                .rposition(|s| s.nanos.start <= time)
                .unwrap_or(0)
        };
        let hovered = program
            .zip(pointer)
            .map(|(p, fraction)| chapter_at(p, fraction));
        let span = |i: usize| {
            program.map(|p| {
                let s = &p.segments[i];
                (fraction_of(s.nanos.start, p), fraction_of(s.nanos.end, p))
            })
        };
        let rail = Rail {
            played: shown,
            active: grabbed || pointer.is_some(),
            boundaries: program.map_or_else(Vec::new, |p| {
                p.segments
                    .iter()
                    .skip(1)
                    .map(|s| fraction_of(s.nanos.start, p))
                    .collect()
            }),
            current: self.segment.and_then(span),
            // While held, the rail follows the thumb rather than naming
            // chapters under a pointer that may have left it.
            hovered: hovered.filter(|_| !grabbed).and_then(span),
            unplayed: m.control_hover,
            ink: if grabbed || pointer.is_some() {
                m.text
            } else {
                m.text_muted
            },
            current_tint: m.text.opacity(0.14),
            seam: self.surface(&m),
        };
        let readout = pointer.filter(|_| active && duration > 0.).map(|fraction| {
            let time = f64::from(fraction) * duration;
            let segment = program.zip(hovered).map(|(p, i)| &p.segments[i]);
            let content = match segment {
                Some(segment) => chapter_readout(segment, Some(time), &m),
                None => h_flex()
                    .text_size(px(crate::ui::theme::size::text_small()))
                    .text_color(m.text)
                    .font_features(crate::ui::theme::tabular_figures())
                    .child(library_core::library::clock(time)),
            };
            // Centered over the pointer and kept within the slider's ends:
            // as wide as it needs, never wider than the slider, and a long
            // title gives way first.
            let slider = f32::from(self.seek_bounds.get().size.width);
            let width = readout_width(segment, time, window)
                .min(READOUT_MAX)
                .min(slider);
            let left = (fraction * slider - width / 2.).clamp(0., (slider - width).max(0.));
            deferred(
                div()
                    .absolute()
                    .left(px(left))
                    .w(px(width))
                    .bottom(px((HIT + geometry.rail_row()) / 2.
                        + TRANSPORT_ROW_GAP
                        + geometry.play
                        + READOUT_GAP))
                    .px(px(READOUT_PAD))
                    .py(px(2.))
                    .rounded(px(crate::ui::theme::size::radius()))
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
