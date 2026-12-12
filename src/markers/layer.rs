//! Cue ink follows the same physical projection as the resident waveform.
//! GPUI owns the layer's position and stacking. Camera motion can update the
//! texture inside that scene without relaying out a panel or moving hitboxes.
use super::locator::CueStyle;
use super::*;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Default)]
pub(crate) struct CueLayer(Rc<RefCell<State>>);

#[derive(Default)]
struct State {
    #[cfg(windows)]
    target: Option<native::Target>,
    fallback_visible: bool,
}

impl CueLayer {
    pub fn clear(&self) {
        *self.0.borrow_mut() = State::default();
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "one paint pass over the cue overlay and its oriented view"
    )]
    pub fn paint(
        &self,
        marks: Option<&Overlay>,
        style: CueStyle,
        view: waveform::OrientedView,
        first: f64,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(marks) = marks else {
            self.clear();
            return;
        };
        #[cfg(windows)]
        {
            let mut state = self.0.borrow_mut();
            if native::Target::paint(&mut state.target, marks, style, view, first, bounds, window)
                .is_ok()
            {
                state.fallback_visible = false;
                return;
            }
            state.target = None;
        }
        marks.paint(style, view, first, bounds, window, cx);
        self.0.borrow_mut().fallback_visible = marks.grid.is_some()
            || !marks
                .placed(style, view, first, window.scale_factor(), 0.)
                .is_empty();
    }

    pub fn repaint(
        &self,
        marks: Option<&Overlay>,
        style: CueStyle,
        view: waveform::OrientedView,
        first: f64,
        window: &mut Window,
    ) -> bool {
        let mut state = self.0.borrow_mut();
        #[cfg(windows)]
        if let Some(target) = &mut state.target {
            if target.draw(marks, style, view, first, window).is_ok() {
                return true;
            }
            state.target = None;
            return false;
        }
        !state.fallback_visible
            && marks.is_none_or(|marks| {
                marks.grid.is_none()
                    && marks
                        .placed(style, view, first, window.scale_factor(), 0.)
                        .is_empty()
            })
    }
}

#[cfg(windows)]
mod native {
    use super::super::locator::{
        CueStyle, FLAG_TEXT, KEYLINE, KEYLINE_ALPHA, STEM_DEVICE_PIXELS, STEM_RIM, STEM_RIM_ALPHA,
        TICK_DEPTH, TICK_HALF, flag_bounds, ink_on,
    };
    use super::*;
    use gpui_windows_gpu::{GpuTexture, with_d3d11};
    use windows::Win32::Graphics::{
        Direct2D::{Common::*, *},
        Direct3D11::ID3D11Device,
        DirectWrite::*,
        Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGISurface},
    };
    use windows::core::{HSTRING, Interface};

    pub(super) struct Target {
        texture: GpuTexture,
        device: ID3D11Device,
        size: [usize; 2],
        scale: f32,
        axis: waveform::TimeAxis,
        style: CueStyle,
        render: ID2D1RenderTarget,
        brush: ID2D1SolidColorBrush,
        /// The overview triangle and its keyline, at the origin of the time axis.
        tick: [ID2D1PathGeometry; 2],
        numerals: Option<IDWriteTextFormat>,
        ruler: Option<RulerType>,
        last: Option<(Overlay, waveform::OrientedView, f64)>,
        empty: bool,
    }

    // Shape the ten digits and minus sign once per target and scale. The
    // conservative maximum advance keeps groups stable even in proportional fonts.
    struct RulerType {
        cells: Vec<IDWriteTextLayout>,
        metrics: grid::Metrics,
    }

    impl RulerType {
        fn new(scale: f32) -> anyhow::Result<Self> {
            // SAFETY: all layouts and formats are local to the render thread.
            unsafe {
                let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
                let format = write.CreateTextFormat(
                    &HSTRING::from(crate::ui::theme::interface_font()),
                    None,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    grid::NUMERAL * scale,
                    &HSTRING::from("en-us"),
                )?;
                format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let mut metrics = grid::Metrics {
                    digit: 0.,
                    minus: 0.,
                    height: 0.,
                };
                let mut cells = Vec::with_capacity(11);
                for glyph in "0123456789−".encode_utf16() {
                    let layout =
                        write.CreateTextLayout(&[glyph], &format, 128. * scale, 64. * scale)?;
                    let mut m = DWRITE_TEXT_METRICS::default();
                    layout.GetMetrics(&mut m)?;
                    if glyph == 0x2212 {
                        metrics.minus = m.width;
                    } else {
                        metrics.digit = metrics.digit.max(m.width);
                    }
                    metrics.height = metrics.height.max(m.height);
                    cells.push(layout);
                }
                let mut top = metrics.height;
                for (i, c) in cells.iter().enumerate() {
                    c.SetMaxWidth(if i == 10 {
                        metrics.minus
                    } else {
                        metrics.digit
                    })?;
                    c.SetMaxHeight(metrics.height)?;
                    top = top.min(-c.GetOverhangMetrics()?.top);
                }
                // Move the baseline within the original cells. A single lift for
                // the entire font keeps signed and changing counts aligned.
                let lift = grid::numeral_lift(top, scale);
                if lift > 0. {
                    let mut line = [DWRITE_LINE_METRICS::default()];
                    let mut count = 0;
                    cells[0].GetLineMetrics(Some(&mut line), &mut count)?;
                    for cell in &cells {
                        cell.SetLineSpacing(
                            DWRITE_LINE_SPACING_METHOD_UNIFORM,
                            metrics.height,
                            line[0].baseline - lift,
                        )?;
                    }
                }
                Ok(Self { cells, metrics })
            }
        }

        fn draw(
            &self,
            label: &grid::Label,
            [dx, dy]: [f32; 2],
            render: &ID2D1RenderTarget,
            brush: &ID2D1SolidColorBrush,
        ) {
            let mut p = D2D1_TRIANGLE::default().point1;
            p.X = label.rect.left() + dx;
            p.Y = label.rect.top() + dy;
            let mut cell = |i: usize| {
                // SAFETY: layouts and render target share this window thread.
                unsafe {
                    render.DrawTextLayout(p, &self.cells[i], brush, D2D1_DRAW_TEXT_OPTIONS_NO_SNAP);
                }
                p.X += if i == 10 {
                    self.metrics.minus
                } else {
                    self.metrics.digit
                };
            };
            if label.number < 0 {
                cell(10);
            }
            let n = label.number.unsigned_abs();
            let mut divisor = 10u64.pow(n.ilog10());
            while divisor > 0 {
                cell(((n / divisor) % 10) as usize);
                divisor /= 10;
            }
        }
    }

    /// The triangle hanging from the positive amplitude edge at the origin.
    /// Drawing translates it to each stem. Vertical decks hang it from the
    /// right edge, pointing left.
    fn triangle(
        factory: &ID2D1Factory,
        vertical: bool,
        half: f32,
        depth: f32,
    ) -> anyhow::Result<ID2D1PathGeometry> {
        let pt = |time: f32, row: f32| {
            let mut p = D2D1_TRIANGLE::default().point1;
            (p.X, p.Y) = if vertical { (-row, time) } else { (time, row) };
            p
        };
        // SAFETY: the geometry and sink belong to this factory on the window thread.
        unsafe {
            let geometry = factory.CreatePathGeometry()?;
            let sink = geometry.Open()?;
            sink.BeginFigure(pt(-half, 0.), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(pt(half, 0.));
            sink.AddLine(pt(0., depth));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            Ok(geometry)
        }
    }

    impl Target {
        fn new(
            device: &ID3D11Device,
            dimensions: [usize; 2],
            scale: f32,
            axis: waveform::TimeAxis,
            style: CueStyle,
        ) -> anyhow::Result<Self> {
            let [width, height] = dimensions;
            let texture = GpuTexture::new(
                device,
                size(
                    DevicePixels(width.try_into()?),
                    DevicePixels(height.try_into()?),
                ),
            )?;
            // SAFETY: the surface and render target share GPUI's current D3D11
            // device. All writes happen on its window thread before composition.
            unsafe {
                let surface: IDXGISurface = texture.target().GetResource()?.cast()?;
                let factory: ID2D1Factory =
                    D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
                let render = factory.CreateDxgiSurfaceRenderTarget(
                    &surface,
                    &D2D1_RENDER_TARGET_PROPERTIES {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.,
                        dpiY: 96.,
                        ..Default::default()
                    },
                )?;
                // ClearType needs an opaque background. The layer is composited.
                render.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                let brush = render.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
                let vertical = axis.vertical();
                let tick = [
                    triangle(&factory, vertical, TICK_HALF * scale, TICK_DEPTH * scale)?,
                    triangle(
                        &factory,
                        vertical,
                        (TICK_HALF + KEYLINE) * scale,
                        (TICK_DEPTH + KEYLINE * 1.4) * scale,
                    )?,
                ];
                let numerals = if style == CueStyle::Detail {
                    let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
                    let format = [crate::ui::theme::interface_font(), "Segoe UI"]
                        .into_iter()
                        .find_map(|family| {
                            write
                                .CreateTextFormat(
                                    &HSTRING::from(family),
                                    None,
                                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                                    DWRITE_FONT_STYLE_NORMAL,
                                    DWRITE_FONT_STRETCH_NORMAL,
                                    FLAG_TEXT * scale,
                                    &HSTRING::from("en-us"),
                                )
                                .ok()
                        });
                    if let Some(format) = &format {
                        format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                    }
                    format
                } else {
                    None
                };
                Ok(Self {
                    texture,
                    device: device.clone(),
                    size: dimensions,
                    scale,
                    axis,
                    style,
                    render,
                    brush,
                    tick,
                    numerals,
                    ruler: if style == CueStyle::Detail {
                        RulerType::new(scale).ok()
                    } else {
                        None
                    },
                    last: None,
                    empty: false,
                })
            }
        }

        pub fn paint(
            slot: &mut Option<Self>,
            marks: &Overlay,
            style: CueStyle,
            view: waveform::OrientedView,
            first: f64,
            bounds: Bounds<Pixels>,
            window: &mut Window,
        ) -> anyhow::Result<()> {
            let scale = window.scale_factor();
            let dimensions = view.surface_size();
            with_d3d11(window, |_, device, _| {
                if slot.as_ref().is_none_or(|t| {
                    t.size != dimensions
                        || t.scale != scale
                        || t.axis != view.axis
                        || t.style != style
                        || &t.device != device
                }) {
                    *slot = Some(Self::new(device, dimensions, scale, view.axis, style)?);
                }
                Ok(())
            })?;
            let target = slot.as_mut().expect("prepared cue target");
            target.draw(Some(marks), style, view, first, window)?;
            target.texture.paint(window, bounds)?;
            target.texture.written(window)
        }

        pub fn draw(
            &mut self,
            marks: Option<&Overlay>,
            style: CueStyle,
            view: waveform::OrientedView,
            first: f64,
            window: &mut Window,
        ) -> anyhow::Result<()> {
            anyhow::ensure!(
                self.size == view.surface_size()
                    && self.scale == window.scale_factor()
                    && self.axis == view.axis
                    && self.style == style,
                "Cue target geometry changed"
            );
            if let Some((old, projection, origin)) = &self.last
                && *projection == view
                && *origin == first
                && marks.is_some_and(|m| old.same(m))
            {
                return Ok(());
            }
            let grid = marks.and_then(|m| m.grid.as_ref());
            let reach = self.ruler.as_ref().zip(grid).map_or(0., |(f, g)| {
                f.metrics
                    .reach(view.axis.vertical(), self.scale, g.grid.digits)
            });
            let placed = marks.map(|m| m.placed(style, view, first, self.scale, reach));
            let rows = placed.as_deref().unwrap_or_default();
            let projection = diagnostics::begin_stage();
            let lines = grid
                .map(|g| g.divisions(view, first, self.scale, reach))
                .unwrap_or_default();
            if grid.is_some() {
                diagnostics::stage(projection, "wave_ruler_projection", lines.len() as u64, 0);
            }
            if rows.is_empty() && grid.is_none() && self.empty {
                self.last = marks.map(|m| (m.clone(), view, first));
                return Ok(());
            }
            let start = diagnostics::begin_stage();
            let vertical = view.axis.vertical();
            let [width, height] = self.size.map(|v| v as f32);
            let cross = if vertical { width } else { height };
            with_d3d11(window, |_, device, _| {
                anyhow::ensure!(device == &self.device, "Cue target device changed");
                let ink = |c: Rgba, a: f32| D2D1_COLOR_F {
                    r: c.r,
                    g: c.g,
                    b: c.b,
                    a,
                };
                let line = |stem: f32, width: f32| {
                    if vertical {
                        D2D_RECT_F {
                            left: 0.,
                            top: stem - width / 2.,
                            right: cross,
                            bottom: stem + width / 2.,
                        }
                    } else {
                        D2D_RECT_F {
                            left: stem - width / 2.,
                            top: 0.,
                            right: stem + width / 2.,
                            bottom: cross,
                        }
                    }
                };
                let mut identity = D2D1_BRUSH_PROPERTIES::default().transform;
                identity.M11 = 1.;
                identity.M22 = 1.;
                // SAFETY: reusable geometry and brush belong to this window-thread
                // render target. EndDraw finishes this batch before GPUI reads it.
                unsafe {
                    self.render.BeginDraw();
                    self.render.Clear(None);
                    match style {
                        CueStyle::Overview => {
                            for cue in rows {
                                let mut at = identity;
                                (at.M31, at.M32) = if vertical {
                                    (width, cue.stem)
                                } else {
                                    (cue.stem, 0.)
                                };
                                self.render.SetTransform(&at);
                                self.brush.SetColor(&ink(rgb(0), KEYLINE_ALPHA));
                                self.render.FillGeometry(&self.tick[1], &self.brush, None);
                                self.brush.SetColor(&ink(cue.color, 1.));
                                self.render.FillGeometry(&self.tick[0], &self.brush, None);
                            }
                        }
                        CueStyle::Detail => {
                            self.render.SetTransform(&identity);
                            if let Some(g) = grid {
                                let unit = self.scale;
                                let strip = |span: std::ops::Range<f32>| {
                                    let mut rect = D2D_RECT_F {
                                        left: 0.,
                                        top: 0.,
                                        right: width,
                                        bottom: height,
                                    };
                                    if vertical {
                                        (rect.left, rect.right) = (span.start, span.end);
                                    } else {
                                        (rect.top, rect.bottom) = (span.start, span.end);
                                    }
                                    rect
                                };
                                self.brush.SetColor(&ink(g.ink, 0.13));
                                for span in [0.0..1., cross - 1. ..cross] {
                                    self.render.FillRectangle(&strip(span), &self.brush);
                                }
                                for d in &lines {
                                    if d.stem < -2. * unit
                                        || d.stem > view.view.width as f32 + 2. * unit
                                    {
                                        continue;
                                    }
                                    let hair = d.width(unit);
                                    for (span, alpha) in d.strokes(cross, unit) {
                                        let stroke = |w| {
                                            let mut rect = line(d.stem, w);
                                            if vertical {
                                                (rect.left, rect.right) = (span.start, span.end);
                                            } else {
                                                (rect.top, rect.bottom) = (span.start, span.end);
                                            }
                                            rect
                                        };
                                        self.brush.SetColor(&ink(g.background, 0.65 * alpha));
                                        self.render.FillRectangle(
                                            &stroke(hair + 2. * grid::RIM * unit),
                                            &self.brush,
                                        );
                                        self.brush.SetColor(&ink(g.ink, alpha));
                                        self.render.FillRectangle(&stroke(hair), &self.brush);
                                    }
                                }
                                if let Some(font) = &self.ruler {
                                    for label in grid::labels(
                                        &lines,
                                        rows,
                                        view.axis,
                                        [width, height],
                                        unit,
                                        font.metrics,
                                    ) {
                                        self.brush.SetColor(&ink(g.background, label.alpha));
                                        for [dx, dy] in grid::TEXT_RIM {
                                            font.draw(
                                                &label,
                                                [dx * unit, dy * unit],
                                                &self.render,
                                                &self.brush,
                                            );
                                        }
                                        self.brush.SetColor(&ink(g.ink, label.alpha));
                                        font.draw(&label, [0., 0.], &self.render, &self.brush);
                                    }
                                }
                            }
                            for cue in rows {
                                self.brush.SetColor(&ink(rgb(0), STEM_RIM_ALPHA));
                                self.render.FillRectangle(
                                    &line(
                                        cue.stem,
                                        STEM_DEVICE_PIXELS + 2. * STEM_RIM * self.scale,
                                    ),
                                    &self.brush,
                                );
                                self.brush.SetColor(&ink(cue.color, 1.));
                                self.render.FillRectangle(
                                    &line(cue.stem, STEM_DEVICE_PIXELS),
                                    &self.brush,
                                );
                            }
                            // Flags cover the lines that pass beneath them.
                            let lane = Bounds::new(point(0., 0.), size(width, height));
                            for cue in rows {
                                let flag = flag_bounds(
                                    lane, cue.stem, view.axis, cue.number, cue.lane, self.scale,
                                );
                                let rect = D2D_RECT_F {
                                    left: flag.left(),
                                    top: flag.top(),
                                    right: flag.right(),
                                    bottom: flag.bottom(),
                                };
                                self.brush.SetColor(&ink(cue.color, 1.));
                                self.render.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect,
                                        radiusX: 2. * self.scale,
                                        radiusY: 2. * self.scale,
                                    },
                                    &self.brush,
                                );
                                if let Some(format) = &self.numerals {
                                    let text: Vec<u16> =
                                        cue.number.to_string().encode_utf16().collect();
                                    self.brush.SetColor(&ink(ink_on(cue.color), 1.));
                                    self.render.DrawText(
                                        &text,
                                        format,
                                        &rect,
                                        &self.brush,
                                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                                        DWRITE_MEASURING_MODE_NATURAL,
                                    );
                                }
                            }
                        }
                    }
                    self.render.EndDraw(None, None)?;
                }
                Ok(())
            })?;
            self.empty = rows.is_empty() && grid.is_none();
            self.last = marks.map(|m| (m.clone(), view, first));
            diagnostics::stage(start, "wave_cue_layer", rows.len() as u64, 0);
            Ok(())
        }
    }
}
