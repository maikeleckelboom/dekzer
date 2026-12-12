//! Cue points as waveform surfaces draw them: the placed overlay of one
//! program run, its stems and flags, and the native cue layer.
use gpui_kit::{component::h_flex, *};
use library_core::store::markers::{ProgramMarkers, ProjectedMarker};
use std::{cell::Cell, ops::Range, sync::Arc};

mod grid;
mod layer;
pub(crate) use grid::{Grid, GridStyle};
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
                        (-extent..=length + 2. * scale).contains(&time(m))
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
        let placed = self.placed(style, view, first, scale);
        let along = |stem: f32| {
            px(stem / scale)
                + if axis.vertical() {
                    bounds.top()
                } else {
                    bounds.left()
                }
        };
        window.with_content_mask(Some(ContentMask { bounds }), |w| {
            if let Some(grid) = &self.grid {
                for d in grid.divisions(view, first, scale) {
                    let at = along(d.stem);
                    let hair = px(if d.bar { 2. } else { 1. } / scale);
                    let rect = if axis.vertical() {
                        Bounds::new(
                            point(bounds.left(), at - hair / 2.),
                            size(bounds.size.width, hair),
                        )
                    } else {
                        Bounds::new(
                            point(at - hair / 2., bounds.top()),
                            size(hair, bounds.size.height),
                        )
                    };
                    w.paint_quad(fill(rect, Hsla::from(grid.ink).opacity(d.alpha)));
                }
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
