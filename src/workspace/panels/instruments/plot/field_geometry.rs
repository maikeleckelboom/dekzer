//! Physical-pixel geometry of the Stereo Field: the plot, the surface the
//! light is drawn on, the graticule and where labels and the meter go.
use super::field_renderer::Surface;
use crate::instruments::stereo_field as field;
use gpui_kit::*;

/// Logical spacing around the plot.
const TOP: f32 = 15.;
const SIDE: f32 = 6.;
const SIDE_LABELED: f32 = 15.;
const BOTTOM: f32 = 6.;
const POLAR_SCALE: f32 = 13.;
const METER: f32 = 16.;
const READOUT: f32 = 13.;
/// The glow may reach this far past the plot, as a share of its size.
const GLOW_MARGIN: f32 = 0.035;
/// Largest accumulation edge, in device pixels. Larger plots draw at this
/// resolution and scale up.
const MAX_EDGE: u32 = 1600;
/// The light surface grows and shrinks in steps of this many device pixels,
/// so resizing a panel replaces its GPU surfaces only now and then.
const SURFACE_STEP: u32 = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    pub axes: field::Axes,
    /// The square, or the polar half-disc's bounding box.
    pub plot: Bounds<Pixels>,
    /// The plot's origin and full scale, logical.
    pub origin: Point<Pixels>,
    pub radius: Pixels,
    /// Where the light is drawn: the plot and the glow margin.
    pub surface: Bounds<Pixels>,
    pub device: Surface,
    pub meter: Option<Bounds<Pixels>>,
    /// The center of the readings line.
    pub readout: Option<Point<Pixels>>,
}

/// Lays out the plot in `b`, with the correlation meter and the readings
/// beneath it when `measures` is set.
pub(super) fn layout(
    b: Bounds<Pixels>,
    axes: field::Axes,
    measures: bool,
    scale: f32,
) -> Option<Layout> {
    let meter = measures;
    let side = if axes == field::Axes::XY {
        SIDE_LABELED
    } else {
        SIDE
    };
    let bottom = BOTTOM
        + if meter { METER + READOUT } else { 0. }
        + if axes == field::Axes::Polar {
            POLAR_SCALE
        } else {
            0.
        };
    let width = f32::from(b.size.width) - 2. * side;
    let height = f32::from(b.size.height) - TOP - bottom;
    let dev = |logical: f32| (logical * scale).floor().max(0.) as u32;
    // Odd widths put the origin on a pixel center, so mono and silence land
    // on one column.
    let (w, h, radius) = if axes == field::Axes::Polar {
        let r = dev((width / 2.).min(height)).saturating_sub(1);
        (2 * r + 1, r + 1, r)
    } else {
        let d = dev(width.min(height)).saturating_sub(1) | 1;
        (d, d, d / 2)
    };
    if radius < 6 {
        return None;
    }
    let to = |device: f32| px(device / scale);
    let snap = |logical: Pixels| (f32::from(logical) * scale).round();
    // Center the plot in its space on whole device pixels.
    let left = snap(b.left() + px(side)) + ((dev(width) - w) / 2) as f32;
    let top = snap(b.top() + px(TOP)) + ((dev(height) - h) / 2) as f32;
    let plot = Bounds::new(point(to(left), to(top)), size(to(w as f32), to(h as f32)));
    let origin_device = if axes == field::Axes::Polar {
        (w as f32 / 2., radius as f32 + 0.5)
    } else {
        (w as f32 / 2., h as f32 / 2.)
    };
    let margin = ((w.max(h) as f32 * GLOW_MARGIN).round() as u32).max((3. * scale) as u32);
    // The plot and its glow margin, rounded up to whole steps around the
    // plot's center. The panel clips whatever reaches past its bounds.
    let step = |n: u32| n.div_ceil(SURFACE_STEP).max(1) * SURFACE_STEP;
    let (sw, sh) = (step(w + 2 * margin), step(h + 2 * margin));
    let surface_left = left - ((sw - w) / 2) as f32;
    let surface_top = top - ((sh - h) / 2) as f32;
    let surface_right = surface_left + sw as f32;
    let surface_bottom = surface_top + sh as f32;
    // Very large plots accumulate at a bounded resolution.
    let shrink = (MAX_EDGE as f32 / sw.max(sh) as f32).min(1.);
    let device = Surface {
        width: ((sw as f32 * shrink).round() as u32).max(1),
        height: ((sh as f32 * shrink).round() as u32).max(1),
        origin: (
            (left - surface_left + origin_device.0) * shrink,
            (top - surface_top + origin_device.1) * shrink,
        ),
        radius: radius as f32 * shrink,
        scale: scale * shrink,
    };
    let meter = meter.then(|| {
        let below = if axes == field::Axes::Polar {
            POLAR_SCALE
        } else {
            0.
        };
        let inset = px(18.);
        let y = plot.bottom() + px(below + 5.);
        let x0 = plot.left() + inset;
        let x1 = plot.right() - inset;
        Bounds::from_corners(
            point(px(snap(x0) / scale), px(snap(y) / scale)),
            point(px(snap(x1) / scale), px(snap(y + px(9.)) / scale)),
        )
    });
    Some(Layout {
        axes,
        plot,
        origin: point(to(left + origin_device.0), to(top + origin_device.1)),
        radius: to(radius as f32),
        surface: Bounds::from_corners(
            point(to(surface_left), to(surface_top)),
            point(to(surface_right), to(surface_bottom)),
        ),
        device,
        readout: meter.map(|m| point(plot.center().x, m.bottom() + px(READOUT * 0.5 + 2.))),
        meter: meter.filter(|m| m.size.width > px(24.)),
    })
}

/// The graticule: the outline of full scale strongest, the references a
/// signal is read against quieter, all on device pixels.
pub(super) struct Guide {
    layout: Layout,
    range: f32,
    scale: f32,
    lines: Vec<(Bounds<Pixels>, bool)>,
    outline: Option<Path>,
    references: Option<Path>,
}
impl Guide {
    pub(super) fn matches(&self, layout: &Layout, range: f32, scale: f32) -> bool {
        self.layout == *layout && self.range == range && self.scale == scale
    }
    pub(super) fn new(layout: Layout, range: f32, scale: f32) -> Self {
        let o = layout.origin;
        let r = layout.radius;
        let hair = px(1. / scale);
        let half = hair * 0.5;
        let mut lines = Vec::new();
        let mut outline = PathBuilder::stroke(hair);
        let mut references = PathBuilder::stroke(hair);
        let polygon = |path: &mut PathBuilder, points: &[Point<Pixels>]| {
            path.move_to(points[0]);
            for &p in &points[1..] {
                path.line_to(p);
            }
            path.close();
        };
        match layout.axes {
            field::Axes::MidSide => {
                // Full scale is the diamond |x| + |y| = 1; half scale, −6 dB,
                // the diamond inside it. The diagonals are each channel alone.
                for (path, k) in [(&mut outline, 1.), (&mut references, 0.5)] {
                    let k = r * k - half;
                    polygon(
                        path,
                        &[
                            point(o.x, o.y - k),
                            point(o.x + k, o.y),
                            point(o.x, o.y + k),
                            point(o.x - k, o.y),
                        ],
                    );
                }
                let d = r * 0.5;
                for sign in [-1., 1.] {
                    references.move_to(o);
                    references.line_to(point(o.x + d * sign, o.y - d));
                }
                lines.push((
                    Bounds::new(point(o.x - half, o.y - r), size(hair, r * 2.)),
                    true,
                ));
                lines.push((
                    Bounds::new(point(o.x - r, o.y - half), size(r * 2., hair)),
                    true,
                ));
            }
            field::Axes::XY => {
                for (path, k) in [(&mut outline, 1.), (&mut references, 0.5)] {
                    let k = r * k - half;
                    polygon(
                        path,
                        &[
                            point(o.x - k, o.y - k),
                            point(o.x + k, o.y - k),
                            point(o.x + k, o.y + k),
                            point(o.x - k, o.y + k),
                        ],
                    );
                }
                // Mono and antiphase.
                references.move_to(point(o.x - r, o.y + r));
                references.line_to(point(o.x + r, o.y - r));
                references.move_to(point(o.x - r, o.y - r));
                references.line_to(point(o.x + r, o.y + r));
                lines.push((
                    Bounds::new(point(o.x - half, o.y - r), size(hair, r * 2.)),
                    true,
                ));
                lines.push((
                    Bounds::new(point(o.x - r, o.y - half), size(r * 2., hair)),
                    true,
                ));
            }
            field::Axes::Polar => {
                let arc = |path: &mut PathBuilder, radius: Pixels| {
                    let steps = 96;
                    for i in 0..=steps {
                        let a = std::f32::consts::PI * i as f32 / steps as f32;
                        let p = point(o.x - radius * a.cos(), o.y - radius * a.sin());
                        if i == 0 {
                            path.move_to(p);
                        } else {
                            path.line_to(p);
                        }
                    }
                };
                arc(&mut outline, r - half);
                for db in polar_rings(range) {
                    arc(&mut references, r * ((range + db) / range));
                }
                for degrees in [-45f32, 45.] {
                    let a = degrees.to_radians();
                    references.move_to(o);
                    references.line_to(point(o.x + r * a.sin(), o.y - r * a.cos()));
                }
                lines.push((Bounds::new(point(o.x - half, o.y - r), size(hair, r)), true));
                lines.push((
                    Bounds::new(point(o.x - r, o.y - half), size(r * 2., hair)),
                    false,
                ));
            }
        }
        Self {
            layout,
            range,
            scale,
            lines,
            outline: outline.build().ok(),
            references: references.build().ok(),
        }
    }
    pub(super) fn paint(&self, strong: Hsla, quiet: Hsla, w: &mut Window) {
        if let Some(path) = &self.references {
            w.paint_path(path.clone(), quiet);
        }
        for &(bounds, reference) in &self.lines {
            w.paint_quad(fill(bounds, if reference { quiet } else { strong }));
        }
        if let Some(path) = &self.outline {
            w.paint_path(path.clone(), strong);
        }
    }
}

/// Decibel rings of the polar plot, every 12 dB below full scale.
pub(super) fn polar_rings(range: f32) -> impl Iterator<Item = f32> {
    (1..)
        .map(|i| -12. * i as f32)
        .take_while(move |db| -db < range)
}
