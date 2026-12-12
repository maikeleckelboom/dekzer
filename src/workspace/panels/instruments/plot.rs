use super::{Config, field, spec};
use crate::{
    instruments::spectrum_worker::VisualFrame, ui::theme::materials, waveform::motion::Motion,
};
use gpui_kit::{
    component::{h_flex, v_flex},
    prelude::*,
    *,
};
use image::RgbaImage;
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{Arc, atomic::Ordering::Relaxed},
};

pub(super) struct Plot {
    pub(super) config: Config,
    pub(super) frame: Option<Arc<VisualFrame>>,
    pub(super) failed: bool,
    pub(super) boundary: (u64, u64),
    /// Whether the panel is on screen. A hidden field neither draws nor
    /// holds GPU resources.
    pub(super) presented: bool,
    field: Rc<RefCell<FieldRenderer>>,
    /// The readings line as last painted, and when it was formatted.
    readout: Option<SharedString>,
    readout_at: Option<std::time::Instant>,
    /// The frame the field last drew, and whether it waits for the next.
    drawn: Option<std::time::Instant>,
    waiting: bool,
    motion: Motion,
    cache: Rc<RefCell<Cache>>,
}
impl Plot {
    pub(super) fn new(config: Config, motion: Motion, cx: &mut Context<Self>) -> Self {
        cx.on_release(|p, cx| {
            p.cache.borrow_mut().clear_images(cx);
            p.field.borrow_mut().release();
        })
        .detach();
        let settings = match config {
            Config::Field(s) => s,
            Config::Spectral(_) => Default::default(),
        };
        Self {
            config,
            frame: None,
            failed: false,
            boundary: (0, 0),
            presented: false,
            field: Rc::new(RefCell::new(FieldRenderer::new(settings))),
            readout: None,
            readout_at: None,
            drawn: None,
            waiting: false,
            motion,
            cache: Default::default(),
        }
    }
    pub(super) fn clear(&mut self, cx: &mut Context<Self>) {
        self.frame = None;
        self.failed = false;
        self.cache.borrow_mut().clear_images(cx);
        self.field.borrow_mut().release();
        cx.notify();
    }
    /// Attaches or detaches the field's feed. Light already deposited fades
    /// at its own persistence.
    pub(super) fn feed(
        &mut self,
        feed: Option<Arc<crate::instruments::stereo_field::Feed>>,
        cx: &mut Context<Self>,
    ) {
        self.field.borrow_mut().feed = feed;
        cx.notify();
    }
}
impl Plot {
    /// Asks for the next drawn frame. Below display rate, frames that are
    /// not due only wait: they run no drawing and present nothing.
    fn pace(&mut self, frame: std::time::Instant, w: &mut Window, cx: &mut Context<Self>) {
        let interval = match self.config {
            Config::Field(s) => s.frame_interval(),
            Config::Spectral(_) => None,
        };
        let period = crate::waveform::motion::frame_period()
            .unwrap_or(std::time::Duration::from_micros(16_667))
            .as_secs_f32();
        let drawn = self.drawn.unwrap_or(frame);
        // The next display frame shows the field once at least the interval,
        // less half a period, has passed since the last drawn frame.
        let next = frame.saturating_duration_since(drawn).as_secs_f32() + period;
        if interval.is_none_or(|t| next >= t - period / 2.) {
            self.waiting = false;
            self.motion.request(cx.weak_entity(), w);
            return;
        }
        self.waiting = true;
        let plot = cx.weak_entity();
        w.on_next_frame(move |w, cx| {
            let _ = plot.update(cx, |plot, cx| {
                if plot.waiting && plot.presented {
                    let frame = crate::waveform::motion::frame_nanos(std::time::Instant::now());
                    plot.pace(frame, w, cx);
                } else {
                    plot.waiting = false;
                }
            });
        });
    }
}
impl crate::waveform::motion::Animate for Plot {
    fn advance(&mut self, now: std::time::Instant, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.presented || !matches!(self.config, Config::Field(_)) {
            return false;
        }
        #[cfg(windows)]
        {
            let step = self.field.borrow_mut().frame(now, w);
            let moving = match step {
                Step::Continue => true,
                Step::Stop => false,
                Step::Paint => {
                    cx.notify();
                    return false;
                }
            };
            // The readings are text, painted with the panel: refresh them a
            // few times a second rather than repainting at display rate.
            let due = self
                .readout_at
                .is_none_or(|at| now.saturating_duration_since(at) >= READOUT_INTERVAL);
            if due || !moving {
                self.readout_at = Some(now);
                let text = self.field.borrow().readings.text();
                if text != self.readout {
                    self.readout = text;
                    cx.notify();
                }
            }
            if moving {
                self.drawn = Some(now);
                self.pace(now, w, cx);
            }
            false
        }
        #[cfg(not(windows))]
        {
            let _ = (now, w, cx);
            false
        }
    }
}
mod waterfall;
const EMBER: [[u8; 3]; 6] = [
    [0; 3],
    [37, 45, 70],
    [81, 63, 99],
    [154, 79, 96],
    [224, 139, 81],
    [255, 229, 168],
];
const MARINE: [[u8; 3]; 6] = [
    [0; 3],
    [29, 49, 68],
    [35, 81, 103],
    [42, 125, 138],
    [99, 182, 173],
    [222, 244, 201],
];
fn ramp(stops: &[[u8; 3]; 6], t: f32) -> [u8; 3] {
    let u = t.clamp(0., 1.) * 5.;
    let i = (u as usize).min(4);
    std::array::from_fn(|j| {
        (f32::from(stops[i][j])
            + (u - i as f32) * (f32::from(stops[i + 1][j]) - f32::from(stops[i][j])))
        .round() as u8
    })
}
fn color([r, g, b]: [u8; 3]) -> Hsla {
    rgb(u32::from_be_bytes([0, r, g, b])).into()
}
fn palette(p: spec::Palette) -> &'static [[u8; 3]; 6] {
    match p {
        spec::Palette::Ember => &EMBER,
        spec::Palette::Marine => &MARINE,
    }
}
fn normalized(s: spec::Settings, code: u8) -> f32 {
    ((spec::db(code) - s.floor.db()) / (s.ceiling.db() - s.floor.db())).clamp(0., 1.)
}
fn bitmap(w: usize, h: usize, pixels: Vec<u8>) -> Arc<RenderImage> {
    if let Some(d) = diagnostics::get() {
        d.texture_bytes.fetch_add(pixels.len() as u64, Relaxed);
    }
    Arc::new(RenderImage::new([image::Frame::new(
        RgbaImage::from_raw(w as u32, h as u32, pixels).expect("complete BGRA image"),
    )]))
}
fn bgra([r, g, b]: [u8; 3]) -> [u8; 4] {
    [b, g, r, 255]
}

// The first palette interval fades measured energy into the host surface.
fn ramp_pixel(stops: &[[u8; 3]; 6], t: f32) -> [u8; 4] {
    if t < 0.2 {
        let [b, g, r, _] = bgra(stops[1]);
        [b, g, r, (t.clamp(0., 0.2) * 1275.).round() as u8]
    } else {
        bgra(ramp(stops, t))
    }
}
fn ramp_color(stops: &[[u8; 3]; 6], t: f32) -> Hsla {
    let [b, g, r, a] = ramp_pixel(stops, t);
    color([r, g, b]).opacity(f32::from(a) / 255.)
}

#[derive(Default)]
struct Cache {
    last_painted: Option<std::time::Instant>,
    tiles: HashMap<u64, (usize, Arc<RenderImage>)>,
    waterfall: waterfall::Backdrop,
    paint_key: Option<(u64, u64, spec::Palette, spec::Floor, spec::Ceiling, usize)>,
    guide: Option<field_geometry::Guide>,
    label_style: Option<(Font, Hsla)>,
    labels: HashMap<(&'static str, bool), ShapedLine>,
    luts: Option<[[u8; 4]; 256]>,
}
impl Cache {
    fn clear_images(&mut self, cx: &mut App) {
        let images = std::mem::take(&mut self.tiles);
        let backdrop = self.waterfall.take_image();
        cx.defer(move |cx| {
            for (_, (_, im)) in images {
                cx.drop_image(im, None);
            }
            if let Some(im) = backdrop {
                cx.drop_image(im, None);
            }
        });
        self.paint_key = None;
    }
    fn shaped(
        &mut self,
        text: &'static str,
        quiet: bool,
        w: &mut Window,
        cx: &mut App,
    ) -> ShapedLine {
        let m = materials(cx);
        let style = (w.text_style().font(), m.text_muted);
        if self.label_style.as_ref() != Some(&style) {
            self.labels.clear();
            self.label_style = Some(style);
        }
        let color = if quiet { m.text_faint } else { m.text_muted };
        self.labels
            .entry((text, quiet))
            .or_insert_with(|| shape(text.into(), color, w))
            .clone()
    }
    fn label(
        &mut self,
        text: &'static str,
        x: Pixels,
        y: Pixels,
        align: f32,
        w: &mut Window,
        cx: &mut App,
    ) {
        let line = self.shaped(text, false, w, cx);
        let _ = line.paint(
            point(x - line.width * align, y - px(7.)),
            px(14.),
            TextAlign::Left,
            None,
            w,
            cx,
        );
    }
    /// A quiet label whose capitals are centered on `at`.
    fn cap_label(
        &mut self,
        text: &'static str,
        at: Point<Pixels>,
        align: f32,
        w: &mut Window,
        cx: &mut App,
    ) {
        let line = self.shaped(text, true, w, cx);
        paint_capitals(&line, at, align, w, cx);
    }
}
fn shape(text: SharedString, color: Hsla, w: &mut Window) -> ShapedLine {
    let len = text.len();
    w.text_system().shape_line(
        text,
        px(10.),
        &[TextRun {
            len,
            font: w.text_style().font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    )
}
/// Paints `line` with its capitals centered on `at`: the line box is placed
/// from the font's ascent and descent, so the glyphs, not the box, balance
/// against the graticule.
fn paint_capitals(line: &ShapedLine, at: Point<Pixels>, align: f32, w: &mut Window, cx: &mut App) {
    let height = px(14.);
    // Capitals of the interface faces stand about 0.7 em.
    let cap = line.font_size * 0.7;
    let baseline = at.y + cap * 0.5;
    let top = baseline - (height + line.ascent - line.descent) * 0.5;
    let x = at.x - line.width * align;
    let scale = w.scale_factor();
    let snap = |p: Pixels| px((f32::from(p) * scale).round() / scale);
    let _ = line.paint(
        point(snap(x), snap(top)),
        height,
        TextAlign::Left,
        None,
        w,
        cx,
    );
}
impl Cache {
    fn heat(
        &mut self,
        area: Bounds<Pixels>,
        f: &VisualFrame,
        ring: &spec::History,
        s: spec::Settings,
        first: u64,
        w: &mut Window,
    ) {
        let duration = u64::from(ring.rate) * u64::from(s.span.seconds());
        let pixel_width = f32::from(area.size.width) * w.scale_factor();
        let columns_per_pixel =
            (duration as f32 / (ring.hop as f32 * pixel_width)).max(1.) as usize;
        let stride = (1usize << columns_per_pixel.ilog2()).min(spec::TILE);
        let key = (f.epoch, f.continuity, s.palette, s.floor, s.ceiling, stride);
        if self.paint_key != Some(key) {
            for (_, (_, im)) in self.tiles.drain() {
                let _ = w.drop_image(im);
            }
            self.luts = Some(std::array::from_fn(|i| {
                ramp_pixel(palette(s.palette), normalized(s, i as u8))
            }));
            self.paint_key = Some(key);
        }
        let first = first.max(ring.end.saturating_sub(duration));
        let x = |sample: u64| {
            area.right()
                - area.size.width * ((ring.end.saturating_sub(sample)) as f32 / duration as f32)
        };
        self.tiles.retain(|start, (n, im)| {
            let keep = *start + *n as u64 * ring.hop > first;
            if !keep {
                let _ = w.drop_image(im.clone());
            }
            keep
        });
        let lut = self.luts.as_ref().unwrap();
        for t in &ring.tiles {
            let n = t.columns.len();
            let end = t.center + n as u64 * ring.hop;
            if end <= first {
                continue;
            }
            if self.tiles.get(&t.center).is_none_or(|(len, _)| *len != n) {
                // Whole tiles have exact equal-duration buckets. Keep the
                // incomplete live edge at its original hop spacing.
                let stride = if n == spec::TILE { stride } else { 1 };
                let width = n / stride;
                let mut pixels = vec![0; spec::ROWS * width * 4];
                for (x, group) in t.columns.chunks(stride).enumerate() {
                    for y in 0..spec::ROWS {
                        let peak = group
                            .iter()
                            .map(|col| col[spec::ROWS - 1 - y])
                            .max()
                            .unwrap();
                        let i = (y * width + x) * 4;
                        pixels[i..i + 4].copy_from_slice(&lut[peak as usize]);
                    }
                }
                if let Some((_, old)) = self
                    .tiles
                    .insert(t.center, (n, bitmap(width, spec::ROWS, pixels)))
                {
                    let _ = w.drop_image(old);
                }
            }
            let full =
                Bounds::from_corners(point(x(t.center), area.top()), point(x(end), area.bottom()));
            let clip = Bounds::from_corners(
                point(x(t.center.max(first)), area.top()),
                full.bottom_right(),
            );
            let _ = w.paint_image(
                clip,
                full,
                Default::default(),
                self.tiles[&t.center].1.clone(),
                0,
                false,
            );
        }
    }
}
fn rect(w: &mut Window, x: Pixels, y: Pixels, width: Pixels, height: Pixels, c: Hsla) {
    w.paint_quad(fill(Bounds::new(point(x, y), size(width, height)), c));
}
const FREQ: [(f32, &str); 10] = [
    (20., "20 Hz"),
    (50., "50"),
    (100., "100"),
    (200., "200"),
    (500., "500"),
    (1000., "1k"),
    (2000., "2k"),
    (5000., "5k"),
    (10000., "10k"),
    (20000., "20k"),
];
fn time_labels(span: spec::Span) -> [&'static str; 5] {
    match span {
        spec::Span::Short => ["−15 s", "−11.25", "−7.5", "−3.75", "0 s"],
        spec::Span::Normal => ["−30 s", "−22.5", "−15", "−7.5", "0 s"],
        spec::Span::Long => ["−60 s", "−45", "−30", "−15", "0 s"],
    }
}
fn graph(
    b: Bounds<Pixels>,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
) -> Option<Bounds<Pixels>> {
    let a = Bounds::from_corners(
        point(b.left() + px(left), b.top() + px(top)),
        point(b.right() - px(right), b.bottom() - px(bottom)),
    );
    (a.size.width > px(12.) && a.size.height > px(12.)).then_some(a)
}
struct SpectralScene<'a> {
    frame: Option<&'a Arc<VisualFrame>>,
    settings: spec::Settings,
    boundary: (u64, u64),
}
impl SpectralScene<'_> {
    fn paint(&self, b: Bounds<Pixels>, cache: &mut Cache, w: &mut Window, cx: &mut App) {
        let s = self.settings;
        let rate = self.frame.map_or(48000, |f| f.rate);
        let high = s.analysis.range.high(rate);
        let data = self.frame.map(|f| (f, &f.data));
        let start = if self.frame.is_some_and(|f| f.epoch == self.boundary.0) {
            self.boundary.1 + s.analysis.resolution.len(rate) as u64 / 2
        } else {
            0
        };
        if s.view == spec::View::Waterfall {
            let Some(a) = graph(b, 13., 12., 16., 20.) else {
                return;
            };
            if let Some((f, ring)) = data {
                cache.waterfall.paint(a, f, ring, s, start, w);
            }
            let width = a.size.width * 0.84;
            let mut previous = a.left() - px(60.);
            for (hz, label) in FREQ.into_iter().take_while(|(hz, _)| *hz <= high) {
                let x = a.left() + width * s.analysis.mapping.fraction(hz, high);
                if x >= previous + px(33.) {
                    cache.label(label, x, a.bottom() + px(10.), 0.3, w, cx);
                    previous = x;
                }
            }
            cache.label(
                time_labels(s.span)[0],
                a.right(),
                a.top() + px(6.),
                1.,
                w,
                cx,
            );
            return;
        }
        let Some(a) = graph(b, 36., 9., 12., 20.) else {
            return;
        };
        if let Some((f, ring)) = data {
            cache.heat(a, f, ring, s, start, w);
        }
        let grid = rgb(0xb4c2d0).opacity(0.12).into();
        let mut last = a.bottom() + px(25.);
        for (hz, label) in FREQ.into_iter().take_while(|(hz, _)| *hz <= high) {
            let y = a.bottom() - a.size.height * s.analysis.mapping.fraction(hz, high);
            if last - y < px(17.) {
                continue;
            }
            rect(w, a.left(), y, a.size.width, px(0.6), grid);
            cache.label(label, a.left() - px(5.), y, 1., w, cx);
            last = y;
        }
        for (i, label) in time_labels(s.span).into_iter().enumerate() {
            if a.size.width < px(225.) && i % 2 == 1 {
                continue;
            }
            let x = a.left() + a.size.width * (i as f32 / 4.);
            rect(w, x, a.top(), px(0.6), a.size.height, grid);
            cache.label(label, x, a.bottom() + px(10.), i as f32 / 4., w, cx);
        }
    }
}
mod field_geometry;
mod field_renderer;
use field_renderer::FieldRenderer;
#[cfg(windows)]
use field_renderer::Step;

/// How often the readings line changes.
const READOUT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

/// Decibel labels of the polar rings.
const POLAR_LABELS: [&str; 5] = ["−12", "−24", "−36", "−48", "−60"];

struct FieldScene<'a> {
    settings: field::Settings,
    renderer: &'a RefCell<FieldRenderer>,
    readout: Option<&'a SharedString>,
}
impl FieldScene<'_> {
    fn paint(&self, b: Bounds<Pixels>, cache: &mut Cache, w: &mut Window, cx: &mut App) {
        let s = self.settings;
        let scale = w.scale_factor();
        let Some(layout) = field_geometry::layout(b, s.axes, s.measures, scale) else {
            return;
        };
        let range = s.range_db();
        if cache
            .guide
            .as_ref()
            .is_none_or(|g| !g.matches(&layout, range, scale))
        {
            cache.guide = Some(field_geometry::Guide::new(layout, range, scale));
        }
        if let Some(guide) = &cache.guide {
            let strong: Hsla = rgb(0x35414b).into();
            guide.paint(strong, strong.opacity(0.55), w);
        }
        {
            let mut renderer = self.renderer.borrow_mut();
            renderer.configure(s);
            renderer.set_surface(layout.device);
            // The light surface may reach past the panel; the panel clips it.
            #[cfg(windows)]
            w.with_content_mask(Some(ContentMask { bounds: b }), |w| {
                renderer.paint(layout.surface, layout.meter, w)
            });
        }
        let (o, r) = (layout.origin, layout.radius);
        let label_gap = px(8.);
        match s.axes {
            field::Axes::MidSide => {
                cache.cap_label("M", point(o.x, o.y - r - label_gap), 0.5, w, cx);
                // Each channel alone runs to the middle of an upper edge.
                let reach = r * 0.5 + label_gap * std::f32::consts::FRAC_1_SQRT_2;
                cache.cap_label("L", point(o.x - reach, o.y - reach), 0.5, w, cx);
                cache.cap_label("R", point(o.x + reach, o.y - reach), 0.5, w, cx);
            }
            field::Axes::XY => {
                cache.cap_label("L", point(o.x, o.y - r - label_gap), 0.5, w, cx);
                cache.cap_label("R", point(o.x + r + label_gap, o.y), 0.5, w, cx);
            }
            field::Axes::Polar => {
                cache.cap_label("M", point(o.x, o.y - r - label_gap), 0.5, w, cx);
                let reach = (r + label_gap) * std::f32::consts::FRAC_1_SQRT_2;
                cache.cap_label("L", point(o.x - reach, o.y - reach), 0.5, w, cx);
                cache.cap_label("R", point(o.x + reach, o.y - reach), 0.5, w, cx);
                // The scale reads along the right half of the baseline, its
                // full-scale end flush with the rim.
                let y = o.y + px(8.);
                cache.cap_label("0 dB", point(o.x + r, y), 1., w, cx);
                let mut last = o.x + r - px(22.);
                for (db, text) in field_geometry::polar_rings(range).zip(POLAR_LABELS) {
                    let x = o.x + r * ((range + db) / range);
                    if last - x >= px(18.) {
                        cache.cap_label(text, point(x, y), 0.5, w, cx);
                        last = x - px(12.);
                    }
                }
            }
        }
        if s.levels == field::Levels::Matched && s.color == field::Color::Bands {
            cache.cap_label(
                "Matched levels",
                point(b.left() + px(8.), b.top() + px(8.)),
                0.,
                w,
                cx,
            );
        }
        if let Some(m) = layout.meter {
            let y = m.center().y;
            cache.cap_label("−1", point(m.left() - px(5.), y), 1., w, cx);
            cache.cap_label("+1", point(m.right() + px(5.), y), 0., w, cx);
        }
        if let (Some(at), Some(text)) = (layout.readout, self.readout) {
            // Readings that do not fit are left out from the end.
            let room = b.size.width - px(12.);
            let color = materials(cx).text_faint;
            let parts: Vec<&str> = text.split(field_renderer::SEPARATOR).collect();
            for n in (1..=parts.len()).rev() {
                let line = shape(parts[..n].join(field_renderer::SEPARATOR).into(), color, w);
                if line.width <= room {
                    paint_capitals(&line, at, 0.5, w, cx);
                    break;
                }
            }
        }
    }
}
impl Render for Plot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let frame = self.frame.clone();
        let cache = self.cache.clone();
        let config = self.config;
        let boundary = self.boundary;
        let field = self.field.clone();
        let readout = self.readout.clone();
        if matches!(config, Config::Field(_))
            && self.presented
            && !self.waiting
            && field.borrow().active(std::time::Instant::now())
        {
            // Light moves with the shared display frame, not with renders.
            self.motion.request(cx.weak_entity(), window);
        }
        let plot = canvas(
            |_, _, _| {},
            move |b, _, w, cx| {
                let _timer = diagnostics::Timer::measure(|d| &d.visual_paint_us);
                if let Some(d) = diagnostics::get() {
                    d.visual_paints.fetch_add(1, Relaxed);
                }
                let mut cache = cache.borrow_mut();
                if let Some(d) = diagnostics::get()
                    && let Some(f) = &frame
                    && cache.last_painted.replace(f.published) != Some(f.published)
                {
                    d.visual_latency_us
                        .fetch_max(f.published.elapsed().as_micros() as u64, Relaxed);
                }
                match config {
                    Config::Spectral(settings) => SpectralScene {
                        frame: frame.as_ref(),
                        settings,
                        boundary,
                    }
                    .paint(b, &mut cache, w, cx),
                    Config::Field(settings) => FieldScene {
                        settings,
                        renderer: &field,
                        readout: readout.as_ref().filter(|_| settings.measures),
                    }
                    .paint(b, &mut cache, w, cx),
                }
            },
        )
        .w_full()
        .flex_1()
        .min_h_0();
        let legend = if let Config::Spectral(s) = config {
            let bar = h_flex()
                .gap(px(4.))
                .items_center()
                .text_color(m.text_muted)
                .child(format!("{:.0}", s.floor.db()))
                .when(s.view != spec::View::Waterfall, |bar| {
                    bar.child(h_flex().children((0..16).map(|i| {
                        div()
                            .w(px(3.))
                            .h(px(4.))
                            .bg(ramp_color(palette(s.palette), i as f32 / 15.))
                    })))
                })
                .child(format!("{:.0} dBFS", s.ceiling.db()));
            Some(bar)
        } else {
            None
        };
        v_flex()
            .size_full()
            .relative()
            .text_size(px(10.5))
            .child(plot)
            .when_some(legend, |p, l| {
                p.child(div().absolute().right(px(8.)).top(px(2.)).child(l))
            })
            .when(self.failed, |p| {
                p.child(div().text_color(m.text_muted).child("Analysis unavailable"))
            })
    }
}
