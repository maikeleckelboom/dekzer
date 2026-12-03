//! Cue ink follows the same physical projection as the resident waveform.
//! GPUI owns the layer's position and stacking. Camera motion can update the
//! texture inside that scene without relaying out a panel or moving hitboxes.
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

    pub fn paint(
        &self,
        marks: Option<&Overlay>,
        view: waveform::OrientedView,
        first: f64,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) {
        let Some(marks) = marks else {
            self.clear();
            return;
        };
        #[cfg(windows)]
        {
            let mut state = self.0.borrow_mut();
            if native::Target::paint(&mut state.target, marks, view, first, bounds, window).is_ok()
            {
                state.fallback_visible = false;
                return;
            }
            state.target = None;
        }
        marks.paint(view, first, bounds, window);
        self.0.borrow_mut().fallback_visible = !marks.visible(view, first).is_empty();
    }

    pub fn repaint(
        &self,
        marks: Option<&Overlay>,
        view: waveform::OrientedView,
        first: f64,
        window: &mut Window,
    ) -> bool {
        let mut state = self.0.borrow_mut();
        #[cfg(windows)]
        if let Some(target) = &mut state.target {
            if target.draw(marks, view, first, window).is_ok() {
                return true;
            }
            state.target = None;
            return false;
        }
        !state.fallback_visible && marks.is_none_or(|marks| marks.visible(view, first).is_empty())
    }
}

#[cfg(windows)]
mod native {
    use super::super::locator::{
        STEM_BACKING_ALPHA, STEM_DEVICE_PIXELS, STEM_RIM, WEDGE_BACKING_ALPHA, WEDGE_STROKE, Wedge,
        backing_color,
    };
    use super::*;
    use gpui_windows_gpu::{GpuTexture, with_d3d11};
    use windows::Win32::Graphics::{
        Direct2D::{Common::*, *},
        Direct3D11::ID3D11Device,
        Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGISurface},
    };
    use windows::core::Interface;

    pub(super) struct Target {
        texture: GpuTexture,
        device: ID3D11Device,
        size: [usize; 2],
        scale: f32,
        vertical: bool,
        render: ID2D1RenderTarget,
        brush: ID2D1SolidColorBrush,
        wedges: ID2D1PathGeometry,
        last: Option<(Overlay, waveform::OrientedView, f64)>,
        empty: bool,
    }

    impl Target {
        fn new(
            device: &ID3D11Device,
            dimensions: [usize; 2],
            scale: f32,
            vertical: bool,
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
                let brush = render.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
                let wedges = factory.CreatePathGeometry()?;
                let sink = wedges.Open()?;
                let cross = if vertical { width } else { height } as f32;
                let wedge = Wedge::for_height(cross / scale);
                let pt = |along, across| {
                    let mut p = D2D1_TRIANGLE::default().point1;
                    (p.X, p.Y) = if vertical {
                        (across, along)
                    } else {
                        (along, across)
                    };
                    p
                };
                for (edge, dir) in [
                    (wedge.inset * scale, 1.),
                    (cross - wedge.inset * scale, -1.),
                ] {
                    sink.BeginFigure(
                        pt(-wedge.half_width * scale, edge),
                        D2D1_FIGURE_BEGIN_FILLED,
                    );
                    sink.AddLine(pt(wedge.half_width * scale, edge));
                    sink.AddLine(pt(0., edge + dir * wedge.depth * scale));
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                }
                sink.Close()?;
                Ok(Self {
                    texture,
                    device: device.clone(),
                    size: dimensions,
                    scale,
                    vertical,
                    render,
                    brush,
                    wedges,
                    last: None,
                    empty: false,
                })
            }
        }

        pub fn paint(
            slot: &mut Option<Self>,
            marks: &Overlay,
            view: waveform::OrientedView,
            first: f64,
            bounds: Bounds<Pixels>,
            window: &mut Window,
        ) -> anyhow::Result<()> {
            let scale = window.scale_factor();
            let dimensions = view.surface_size();
            let vertical = view.axis.vertical();
            with_d3d11(window, |_, device, _| {
                if slot.as_ref().is_none_or(|t| {
                    t.size != dimensions
                        || t.scale != scale
                        || t.vertical != vertical
                        || &t.device != device
                }) {
                    *slot = Some(Self::new(device, dimensions, scale, vertical)?);
                }
                Ok(())
            })?;
            let target = slot.as_mut().expect("prepared cue target");
            target.draw(Some(marks), view, first, window)?;
            target.texture.paint(window, bounds)?;
            target.texture.written(window)
        }

        pub fn draw(
            &mut self,
            marks: Option<&Overlay>,
            view: waveform::OrientedView,
            first: f64,
            window: &mut Window,
        ) -> anyhow::Result<()> {
            anyhow::ensure!(
                self.size == view.surface_size()
                    && self.scale == window.scale_factor()
                    && self.vertical == view.axis.vertical(),
                "Cue target geometry changed"
            );
            if let Some((old, projection, origin)) = &self.last
                && *projection == view
                && *origin == first
                && marks.is_some_and(|m| {
                    Arc::ptr_eq(&old.snapshot, &m.snapshot) && old.range == m.range
                })
            {
                return Ok(());
            }
            let rows = marks.map_or(&[][..], |m| m.visible(view, first));
            if rows.is_empty() && self.empty {
                return Ok(());
            }
            let start = crate::diagnostics::begin_stage();
            with_d3d11(window, |_, device, _| {
                anyhow::ensure!(device == &self.device, "Cue target device changed");
                // SAFETY: reusable geometry and brush belong to this window-thread
                // render target. EndDraw finishes this batch before GPUI reads it.
                unsafe {
                    self.render.BeginDraw();
                    self.render.Clear(None);
                    let mut transform = D2D1_BRUSH_PROPERTIES::default().transform;
                    transform.M11 = 1.;
                    transform.M22 = 1.;
                    let cross = if self.vertical {
                        self.size[0]
                    } else {
                        self.size[1]
                    } as f32;
                    let line = |width: f32| {
                        if self.vertical {
                            D2D_RECT_F {
                                left: 0.,
                                top: -width / 2.,
                                right: cross,
                                bottom: width / 2.,
                            }
                        } else {
                            D2D_RECT_F {
                                left: -width / 2.,
                                top: 0.,
                                right: width / 2.,
                                bottom: cross,
                            }
                        }
                    };
                    let ink = |c: Rgba, a| D2D1_COLOR_F {
                        r: c.r,
                        g: c.g,
                        b: c.b,
                        a,
                    };
                    for row in rows {
                        let [x, y] = view.marker_point(first, row.marker.frame as u64, 0.);
                        transform.M31 = if self.vertical { 0. } else { x as f32 };
                        transform.M32 = if self.vertical { y as f32 } else { 0. };
                        self.render.SetTransform(&transform);
                        let color = rgb(row.marker.color);
                        let backing = Rgba::from(backing_color(color));
                        self.brush.SetColor(&ink(backing, STEM_BACKING_ALPHA));
                        self.render.FillRectangle(
                            &line(STEM_DEVICE_PIXELS + STEM_RIM * self.scale),
                            &self.brush,
                        );
                        self.brush.SetColor(&ink(color, 1.));
                        self.render
                            .FillRectangle(&line(STEM_DEVICE_PIXELS), &self.brush);
                        self.brush.SetColor(&ink(backing, WEDGE_BACKING_ALPHA));
                        self.render.FillGeometry(&self.wedges, &self.brush, None);
                        self.brush.SetColor(&ink(color, 1.));
                        self.render.DrawGeometry(
                            &self.wedges,
                            &self.brush,
                            WEDGE_STROKE * self.scale,
                            None,
                        );
                    }
                    self.render.EndDraw(None, None)?;
                }
                Ok(())
            })?;
            self.empty = rows.is_empty();
            self.last = marks.map(|m| (m.clone(), view, first));
            crate::diagnostics::stage(start, "wave_cue_layer", rows.len() as u64, 0);
            Ok(())
        }
    }
}
