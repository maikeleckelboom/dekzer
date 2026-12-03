//! Paired cue locators on either time axis. Paint and hit testing share proportions.
use super::*;
use std::rc::Rc;

pub(super) const STEM_DEVICE_PIXELS: f32 = 2.;
pub(super) const STEM_RIM: f32 = 1.;
pub(super) const STEM_BACKING_ALPHA: f32 = 0.7;
pub(super) const WEDGE_BACKING_ALPHA: f32 = 0.85;
pub(super) const WEDGE_STROKE: f32 = 1.4;

/// Keep the colored shoulders exposed beyond the neutral stem at coincidence.
pub(super) struct Wedge {
    pub(super) inset: f32,
    pub(super) depth: f32,
    pub(super) half_width: f32,
}
impl Wedge {
    pub(super) fn for_height(height: f32) -> Self {
        let depth = (height * 0.20).min(5.5);
        Self {
            inset: (height * 0.10).min(8.),
            depth,
            half_width: depth * 1.15,
        }
    }
}

pub(crate) fn cue_at(
    rows: &[ProjectedMarker],
    bounds: Bounds<Pixels>,
    axis: waveform::TimeAxis,
    pointer: Point<Pixels>,
    fraction: impl Fn(&ProjectedMarker) -> f64,
) -> Option<&ProjectedMarker> {
    if !bounds.contains(&pointer) {
        return None;
    }
    let delta = pointer - bounds.origin;
    let [time, cross] = axis.dimensions([delta.x, delta.y].map(f32::from));
    let [length, height] = axis.dimensions([bounds.size.width, bounds.size.height].map(f32::from));
    let wedge = Wedge::for_height(height);
    let edge = cross.min(height - cross);
    if edge > wedge.inset + wedge.depth + 3. || length <= 0. {
        return None;
    }
    let reach = wedge.half_width + 3.;
    let time = if axis.reversed() { length - time } else { time };
    let stem = |row: &ProjectedMarker| fraction(row) * f64::from(length);
    // Prefer the nearest visible pole. Later paint order breaks exact ties.
    let lo = rows.partition_point(|m| stem(m) < f64::from((time - reach).max(0.)));
    rows[lo..]
        .iter()
        .take_while(|m| stem(m) <= f64::from((time + reach).min(length)))
        .min_by(|a, b| {
            (stem(a) - f64::from(time))
                .abs()
                .total_cmp(&(stem(b) - f64::from(time)).abs())
                .then_with(|| b.marker.id.cmp(&a.marker.id))
        })
}

#[derive(Clone, Default)]
pub(crate) struct CueHover(Rc<Cell<Option<i64>>>);

impl CueHover {
    pub(crate) fn update(&self, id: Option<i64>, w: &mut Window) {
        if self.0.replace(id) != id {
            w.refresh();
        }
    }

    pub(crate) fn active(&self) -> bool {
        self.0.get().is_some()
    }

    pub(crate) fn label(
        &self,
        hit: &ProjectedMarker,
        text: String,
        bounds: Bounds<Pixels>,
        pointer: Point<Pixels>,
        m: &crate::theme::Materials,
    ) -> Option<Div> {
        if self.0.get() != Some(hit.marker.id) {
            return None;
        }
        let at = pointer - bounds.origin;
        let width = bounds.size.width.min(px(220.));
        Some(
            div()
                .absolute()
                .left(at.x.max(px(0.)).min(bounds.size.width - width))
                .top((at.y + px(14.)).min((bounds.size.height - px(22.)).max(px(0.))))
                .max_w(width)
                .truncate()
                .px_2()
                .rounded_sm()
                .bg(m.canvas)
                .text_color(m.text)
                .text_size(px(crate::theme::size::TEXT_SMALL))
                .child(text),
        )
    }
}
/// The saved position passes through both hollow triangle tips. Inset the
/// wedges from the lane edges so a coincident playhead leaves them legible.
pub(super) fn paint_cue(
    bounds: Bounds<Pixels>,
    stem: Pixels,
    axis: waveform::TimeAxis,
    color: Rgba,
    w: &mut Window,
) {
    let cross = if axis.vertical() {
        bounds.size.width
    } else {
        bounds.size.height
    };
    let wedge = Wedge::for_height(f32::from(cross));
    let at = |along: Pixels, across: Pixels| {
        if axis.vertical() {
            point(bounds.left() + across, stem + along)
        } else {
            point(stem + along, bounds.top() + across)
        }
    };
    let backing = backing_color(color);
    let hair = px(STEM_DEVICE_PIXELS / w.scale_factor());
    let line = |width: Pixels| Bounds::from_corners(at(-width / 2., px(0.)), at(width / 2., cross));
    w.paint_quad(fill(
        line(hair + px(STEM_RIM)).intersect(&bounds),
        backing.opacity(STEM_BACKING_ALPHA),
    ));
    w.paint_quad(fill(line(hair).intersect(&bounds), color));
    for (edge, direction) in [(px(wedge.inset), 1.), (cross - px(wedge.inset), -1.)] {
        let left = at(-px(wedge.half_width), edge);
        let right = at(px(wedge.half_width), edge);
        let tip = at(px(0.), edge + px(wedge.depth) * direction);
        let mut body = PathBuilder::fill();
        body.move_to(left);
        body.line_to(right);
        body.line_to(tip);
        body.close();
        if let Ok(path) = body.build() {
            w.paint_path(path, backing.opacity(WEDGE_BACKING_ALPHA));
        }
        let mut outline = PathBuilder::stroke(px(WEDGE_STROKE));
        outline.move_to(left);
        outline.line_to(right);
        outline.line_to(tip);
        outline.close();
        if let Ok(path) = outline.build() {
            w.paint_path(path, color);
        }
    }
}

pub(super) fn backing_color(color: Rgba) -> Hsla {
    if color.r * 0.2126 + color.g * 0.7152 + color.b * 0.0722 < 0.30 {
        white()
    } else {
        black()
    }
}
