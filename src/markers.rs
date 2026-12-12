//! Cue points as waveform surfaces draw them: the placed overlay of one
//! program run, its stems and flags, and the native cue layer.
use gpui_kit::{component::h_flex, *};
use library_core::store::markers::{ProgramMarkers, ProjectedMarker};
use std::{cell::Cell, ops::Range, sync::Arc};

mod grid;
mod layer;
pub(crate) use grid::{Chapter, Grid, GridStyle};
mod locator;
pub(crate) use layer::CueLayer;
pub(crate) use locator::{CueHover, CueStyle, cue_at};
use locator::{flag_bounds, flag_extent, lanes, paint_cue, paint_flag};

/// A cue placed on a waveform surface. `stem` is in device pixels along the
/// surface's time dimension. `lane` stacks detail flags that would overlap.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placed {
    pub stem: f32,
    pub color: Rgba,
    pub number: usize,
    pub lane: usize,
}

/// A slice of one program in increasing physical frame order. Adjacent deck
/// segments must continue in the same file. A new use of a file starts a new run.
#[derive(Clone)]
pub(crate) struct Overlay {
    snapshot: Arc<ProgramMarkers>,
    range: Range<usize>,
    grid: Option<GridStyle>,
}

impl Overlay {
    pub(crate) fn new(snapshot: Arc<ProgramMarkers>, range: Range<usize>) -> Self {
        Self {
            snapshot,
            range,
            grid: None,
        }
    }

    pub(crate) fn with_grid(mut self, grid: GridStyle) -> Self {
        self.grid = Some(grid);
        self
    }

    pub(crate) fn rows(&self) -> &[ProjectedMarker] {
        &self.snapshot.markers[self.range.clone()]
    }

    /// The same published rows.
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.snapshot, &other.snapshot)
            && self.range == other.range
            && match (&self.grid, &other.grid) {
                (Some(a), Some(b)) => a.same(b),
                (None, None) => true,
                _ => false,
            }
    }

    /// Cues whose ink reaches the surface. Detail lanes are assigned over the
    /// whole run so a flag keeps its lane while the deck scrolls.
    pub(crate) fn placed(
        &self,
        style: CueStyle,
        view: waveform::OrientedView,
        first: f64,
        scale: f32,
        reach: f32,
    ) -> Vec<Placed> {
        let rows = self.rows();
        if rows.is_empty() || !first.is_finite() {
            return Vec::new();
        }
        let vertical = view.axis.vertical();
        let length = view.view.width as f32;
        let time = |m: &ProjectedMarker| {
            waveform::inspection::frame_x(&view.view, first, m.marker.frame as u64) as f32
        };
        let stem = |m: &ProjectedMarker| {
            let [x, y] = view.marker_point(first, m.marker.frame as u64, 0.);
            if vertical { y as f32 } else { x as f32 }
        };
        match style {
            CueStyle::Overview => {
                let reach = (locator::TICK_HALF + locator::KEYLINE + 1.) * scale;
                rows.iter()
                    .filter(|m| (-reach..=length + reach).contains(&time(m)))
                    .map(|m| Placed {
                        stem: stem(m),
                        color: rgb(m.marker.color),
                        number: m.number,
                        lane: 0,
                    })
                    .collect()
            }
            CueStyle::Detail => {
                let numbers: Vec<usize> = rows.iter().map(|m| m.number).collect();
                let stack = lanes(
                    rows.iter()
                        .zip(&numbers)
                        .map(|(m, &n)| (time(m) / scale, flag_extent(n, vertical)[0])),
                );
                rows.iter()
                    .zip(numbers)
                    .zip(stack)
                    .filter(|((m, n), _)| {
                        let extent = (flag_extent(*n, vertical)[0] + 2.) * scale;
                        (-extent - reach..=length + 2. * scale + reach).contains(&time(m))
                    })
                    .map(|((m, number), lane)| Placed {
                        stem: stem(m),
                        color: rgb(m.marker.color),
                        number,
                        lane,
                    })
                    .collect()
            }
        }
    }

    /// GPUI's drawing of the same ink as the retained layer.
    pub(crate) fn paint(
        &self,
        style: CueStyle,
        view: waveform::OrientedView,
        first: f64,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let scale = window.scale_factor();
        let axis = view.axis;

        let along = |stem: f32| {
            px(stem / scale)
                + if axis.vertical() {
                    bounds.top()
                } else {
                    bounds.left()
                }
        };
        window.with_content_mask(Some(ContentMask { bounds }), |w| {
            let placed;
            if let Some(grid) = &self.grid {
                let font = Font {
                    weight: FontWeight::SEMIBOLD,
                    ..font(crate::ui::theme::interface_font())
                };
                let shape = |w: &Window, text: SharedString, color: Rgba, alpha| {
                    let run = TextRun {
                        len: text.len(),
                        font: font.clone(),
                        color: Hsla::from(color).opacity(alpha),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    w.text_system()
                        .shape_line(text, px(grid::NUMERAL), &[run], None)
                };
                let metrics = shape(w, "0123456789−".into(), grid.ink, 1.);
                let digit = metrics
                    .text
                    .char_indices()
                    .take(10)
                    .map(|(i, c)| metrics.x_for_index(i + c.len_utf8()) - metrics.x_for_index(i))
                    .fold(px(0.), Pixels::max);
                let system = w.text_system();
                let id = system.resolve_font(&font);
                let em = px(grid::NUMERAL);
                let cap = system.cap_height(id, em);
                let ink = system
                    .typographic_bounds(id, em, '0')
                    .map_or(cap, |b| cap.max(b.size.height));
                let lift = grid::numeral_lift(f32::from(metrics.ascent - ink) * scale, scale);
                let dimensions = view.surface_size().map(|n| n as f32);
                let m = grid::Metrics {
                    digit: f32::from(digit) * scale,
                    minus: f32::from(metrics.width - metrics.x_for_index(10)) * scale,
                    height: f32::from(metrics.ascent + metrics.descent.abs()) * scale,
                };
                let reach = m.reach(axis.vertical(), scale, grid.grid.digits);
                let lines = grid.divisions(view, first, scale, reach);
                let cross = if axis.vertical() {
                    bounds.size.width
                } else {
                    bounds.size.height
                };
                let strip = |span: std::ops::Range<f32>, at, hair: Pixels| {
                    let len = px(span.end - span.start);
                    if axis.vertical() {
                        Bounds::new(
                            point(bounds.left() + px(span.start), at - hair / 2.),
                            size(len, hair),
                        )
                    } else {
                        Bounds::new(
                            point(at - hair / 2., bounds.top() + px(span.start)),
                            size(hair, len),
                        )
                    }
                };
                let length = px(view.view.width as f32 / scale);
                for end in [0., f32::from(cross) - 1. / scale] {
                    w.paint_quad(fill(
                        strip(end..end + 1. / scale, along(0.) + length / 2., length),
                        Hsla::from(grid.ink).opacity(0.13),
                    ));
                }
                for d in &lines {
                    for (span, alpha) in d.strokes(f32::from(cross), 1.) {
                        let rim = strip(
                            span.clone(),
                            along(d.stem),
                            px(d.width(1.) + 2. * grid::RIM),
                        );
                        w.paint_quad(fill(rim, Hsla::from(grid.background).opacity(0.65 * alpha)));
                        let rect = strip(span, along(d.stem), px(d.width(1.)));
                        w.paint_quad(fill(rect, Hsla::from(grid.ink).opacity(alpha)));
                    }
                }
                placed = self.placed(style, view, first, scale, reach);
                // GPUI centers the ascent and descent in the paint height.
                // Keep the measured box intact for clipping and cue priority.
                let line_height = px((m.height - 2. * lift) / scale);
                for l in grid::labels(&lines, &placed, axis, dimensions, scale, m) {
                    let origin =
                        bounds.origin + point(px(l.rect.left() / scale), px(l.rect.top() / scale));
                    let width = px(l.rect.size.width / scale);
                    let value: SharedString = l.text().into();
                    let rim = shape(w, value.clone(), grid.background, l.alpha);
                    for [dx, dy] in grid::TEXT_RIM {
                        let _ = rim.paint(
                            origin + point(px(dx), px(dy)),
                            line_height,
                            TextAlign::Center,
                            Some(width),
                            w,
                            cx,
                        );
                    }
                    let text = shape(w, value, grid.ink, l.alpha);
                    let _ = text.paint(origin, line_height, TextAlign::Center, Some(width), w, cx);
                }
            } else {
                placed = self.placed(style, view, first, scale, 0.);
            }
            for cue in &placed {
                paint_cue(bounds, along(cue.stem), axis, style, cue.color, w);
            }
            if style == CueStyle::Detail {
                let lane = Bounds::new(
                    point(0., 0.),
                    size(f32::from(bounds.size.width), f32::from(bounds.size.height)),
                );
                for cue in &placed {
                    let flag = flag_bounds(lane, cue.stem / scale, axis, cue.number, cue.lane, 1.);
                    let flag = Bounds::new(
                        bounds.origin + point(px(flag.left()), px(flag.top())),
                        size(px(flag.size.width), px(flag.size.height)),
                    );
                    paint_flag(flag, cue.color, cue.number, w, cx);
                }
            }
        });
    }
}

/// A cue's time as minutes, seconds and milliseconds.
pub(crate) fn timestamp(nanos: u64) -> String {
    let ms = nanos / 1_000_000 + u64::from(nanos % 1_000_000 >= 500_000);
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}
