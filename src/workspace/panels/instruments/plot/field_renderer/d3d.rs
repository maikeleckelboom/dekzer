//! Direct3D 11 resources and passes of the Stereo Field. Everything belongs
//! to GPUI's device and is rebuilt on a new one.
use super::{Point, Readings, Surface};
use crate::instruments::stereo_field::{self as field, Settings};
use anyhow::{Context as _, Result};
use gpui_kit::{Bounds, DevicePixels, Pixels, Window, size};
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
            Direct3D11::*,
            Dxgi::Common::{
                DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32_FLOAT,
                DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT,
                DXGI_SAMPLE_DESC,
            },
        },
    },
    core::{Interface, PCSTR, s},
};

macro_rules! shader {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/stereo_field.", $name, ".cso"))
    };
}

/// What one frame draws.
pub(super) struct Frame<'a> {
    pub surface: Surface,
    pub settings: Settings,
    pub points: &'a [Point],
    pub clear: bool,
    pub rescale: Option<[f32; 2]>,
    /// Presentation scale of the fast and slow layer at this frame.
    pub layers: [f32; 2],
    /// Half-lives of the mass in the fast and slow layer.
    pub half_lives: (Option<f32>, f32),
    /// Seconds between the points.
    pub spacing: f64,
    /// Each band's share of the light.
    pub shares: [f32; 3],
    pub readings: Readings,
    /// Device pixels per logical pixel of the window.
    pub ui_scale: f32,
    pub seed: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Constants {
    size: [f32; 2],
    texel: [f32; 2],
    sigma: f32,
    reach: f32,
    segments: f32,
    compression: f32,
    deposit: [f32; 4],
    present: [f32; 4],
    knee: [f32; 4],
    tint: [[f32; 4]; 3],
    hot: [f32; 4],
    factors: [f32; 4],
    source: [f32; 4],
    shares: [f32; 4],
}

/// Colors of the spectral waveform's pure bands, in linear light: low red,
/// mid green, high blue. Bands that coincide add toward white.
const BANDS: [[f32; 4]; 3] = [
    [1.0, 0.012, 0.017, 0.],
    [0.012, 0.87, 0.017, 0.],
    [0.012, 0.038, 1.0, 0.],
];
const PHOSPHOR: [f32; 4] = [0.22, 0.68, 0.95, 0.];

/// The beam and glow of each Glow choice, in logical pixels.
struct Look {
    sigma: f32,
    strength: f32,
    threshold: f32,
    knee: f32,
    lift: bool,
}
fn look(glow: field::Glow) -> Look {
    match glow {
        field::Glow::Precise => Look {
            sigma: 0.5,
            strength: 0.,
            threshold: 1.,
            knee: 0.5,
            lift: false,
        },
        field::Glow::Soft => Look {
            sigma: 0.6,
            strength: 0.55,
            threshold: 0.55,
            knee: 0.45,
            lift: false,
        },
        field::Glow::Luminous => Look {
            sigma: 0.75,
            strength: 0.8,
            threshold: 0.3,
            knee: 0.4,
            lift: true,
        },
    }
}

/// Occupancy of a 1 px line across a 512 px plot is about 1e-3. The
/// exposure scales with the plot: a one-dimensional sweep spends half as
/// long in each pixel when the plot doubles.
const EXPOSURE: f32 = 900.;

struct Layer {
    target: ID3D11RenderTargetView,
    view: ID3D11ShaderResourceView,
    width: u32,
    height: u32,
}
impl Layer {
    fn new(device: &ID3D11Device, width: u32, height: u32, format: DXGI_FORMAT) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width.max(1),
            Height: height.max(1),
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let (mut texture, mut target, mut view) = (None, None, None);
        // SAFETY: the descriptor and output slots outlive the calls; the
        // texture is created on `device` with both bindings.
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.context("field layer texture")?;
            device.CreateRenderTargetView(&texture, None, Some(&mut target))?;
            device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
        }
        Ok(Self {
            target: target.context("field layer target")?,
            view: view.context("field layer view")?,
            width: desc.Width,
            height: desc.Height,
        })
    }
    fn viewport(&self) -> D3D11_VIEWPORT {
        D3D11_VIEWPORT {
            TopLeftX: 0.,
            TopLeftY: 0.,
            Width: self.width as f32,
            Height: self.height as f32,
            MinDepth: 0.,
            MaxDepth: 1.,
        }
    }
}

struct Targets {
    width: u32,
    height: u32,
    /// Each band's slow light in red, green and blue; the fast light of all
    /// bands in alpha.
    light: Layer,
    glow: Vec<Layer>,
    output: gpui_windows_gpu::GpuTexture,
    fresh: bool,
}

/// The correlation meter's target and its size in device pixels. It follows
/// the plot's width exactly, so it is replaced on its own.
type Meter = (gpui_windows_gpu::GpuTexture, u32, u32);

pub(super) struct Gpu {
    device: ID3D11Device,
    deposit_vertex: ID3D11VertexShader,
    screen_vertex: ID3D11VertexShader,
    deposit: ID3D11PixelShader,
    renormalize: ID3D11PixelShader,
    prefilter: ID3D11PixelShader,
    resample: ID3D11PixelShader,
    composite: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    constants: ID3D11Buffer,
    points: Option<(ID3D11Buffer, usize)>,
    add: ID3D11BlendState,
    scale: ID3D11BlendState,
    sampler: ID3D11SamplerState,
    rasterizer: ID3D11RasterizerState,
    layer_format: DXGI_FORMAT,
    targets: Option<Targets>,
    meter: Option<Meter>,
}

/// Glow levels below the half-resolution prefilter.
const GLOW_LEVELS: usize = 4;
const MAX_POINTS: usize = 1 << 20;

impl Gpu {
    pub(super) fn new(device: &ID3D11Device) -> Result<Self> {
        let deposit_vertex_code = shader!("deposit_vertex");
        let mut gpu_vertex = [None, None];
        let mut pixels = [None, None, None, None, None];
        let (mut layout, mut constants, mut add, mut scale, mut sampler, mut rasterizer) =
            (None, None, None, None, None, None);
        let element =
            |name: PCSTR, index: u32, format, slot: u32, offset: u32| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: name,
                SemanticIndex: index,
                Format: format,
                InputSlot: slot,
                AlignedByteOffset: offset,
                InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA,
                InstanceDataStepRate: 1,
            };
        let elements = [
            element(s!("START"), 0, DXGI_FORMAT_R32G32_FLOAT, 0, 0),
            element(s!("START"), 1, DXGI_FORMAT_R32_FLOAT, 0, 8),
            element(s!("START"), 2, DXGI_FORMAT_R32_UINT, 0, 12),
            element(s!("END"), 0, DXGI_FORMAT_R32G32_FLOAT, 1, 0),
            element(s!("END"), 1, DXGI_FORMAT_R32_FLOAT, 1, 8),
            element(s!("END"), 2, DXGI_FORMAT_R32_UINT, 1, 12),
        ];
        let blend = |src, dst, src_alpha, dst_alpha| {
            let mut desc = D3D11_BLEND_DESC::default();
            desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: src,
                DestBlend: dst,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: src_alpha,
                DestBlendAlpha: dst_alpha,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            desc
        };
        let check = |format: DXGI_FORMAT| {
            let needed = D3D11_FORMAT_SUPPORT_RENDER_TARGET.0 | D3D11_FORMAT_SUPPORT_BLENDABLE.0;
            // SAFETY: a capability query on a live device.
            unsafe { device.CheckFormatSupport(format) }
                .is_ok_and(|support| support & needed as u32 == needed as u32)
        };
        // Half precision loses a point's mass against a bright
        // core; it is only the fallback.
        let layer_format = if check(DXGI_FORMAT_R32G32B32A32_FLOAT) {
            DXGI_FORMAT_R32G32B32A32_FLOAT
        } else {
            DXGI_FORMAT_R16G16B16A16_FLOAT
        };
        // SAFETY: bytecode comes from D3DCompile for each stage, and every
        // descriptor and output slot outlives its call.
        unsafe {
            device.CreateVertexShader(deposit_vertex_code, None, Some(&mut gpu_vertex[0]))?;
            device.CreateVertexShader(shader!("screen_vertex"), None, Some(&mut gpu_vertex[1]))?;
            for (slot, code) in pixels.iter_mut().zip([
                &shader!("deposit_pixel")[..],
                shader!("renormalize_pixel"),
                shader!("prefilter_pixel"),
                shader!("resample_pixel"),
                shader!("composite_pixel"),
            ]) {
                device.CreatePixelShader(code, None, Some(slot))?;
            }
            device.CreateInputLayout(&elements, deposit_vertex_code, Some(&mut layout))?;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: size_of::<Constants>() as u32,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut constants),
            )?;
            device.CreateBlendState(
                &blend(
                    D3D11_BLEND_ONE,
                    D3D11_BLEND_ONE,
                    D3D11_BLEND_ONE,
                    D3D11_BLEND_ONE,
                ),
                Some(&mut add),
            )?;
            device.CreateBlendState(
                &blend(
                    D3D11_BLEND_ZERO,
                    D3D11_BLEND_SRC_COLOR,
                    D3D11_BLEND_ZERO,
                    D3D11_BLEND_SRC_ALPHA,
                ),
                Some(&mut scale),
            )?;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            device.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut rasterizer),
            )?;
        }
        let [deposit_vertex, screen_vertex] = gpu_vertex;
        let [deposit, renormalize, prefilter, resample, composite] = pixels;
        Ok(Self {
            device: device.clone(),
            deposit_vertex: deposit_vertex.context("field vertex shader")?,
            screen_vertex: screen_vertex.context("field vertex shader")?,
            deposit: deposit.context("field pixel shader")?,
            renormalize: renormalize.context("field pixel shader")?,
            prefilter: prefilter.context("field pixel shader")?,
            resample: resample.context("field pixel shader")?,
            composite: composite.context("field pixel shader")?,
            layout: layout.context("field input layout")?,
            constants: constants.context("field constants")?,
            points: None,
            add: add.context("field blend")?,
            scale: scale.context("field blend")?,
            sampler: sampler.context("field sampler")?,
            rasterizer: rasterizer.context("field rasterizer")?,
            layer_format,
            targets: None,
            meter: None,
        })
    }

    pub(super) fn belongs_to(&self, device: &ID3D11Device) -> bool {
        &self.device == device
    }

    /// Whether the targets fit `surface` and the meter.
    pub(super) fn fits(&self, surface: &Surface, meter: Option<(u32, u32)>) -> bool {
        self.targets
            .as_ref()
            .is_some_and(|t| (t.width, t.height) == (surface.width, surface.height))
            && self.meter.as_ref().map(|(_, w, h)| (*w, *h)) == meter
    }

    /// Makes targets for `surface` and the meter. New targets start clear.
    pub(super) fn prepare(
        &mut self,
        context: &ID3D11DeviceContext,
        surface: &Surface,
        meter: Option<(u32, u32)>,
    ) -> Result<()> {
        let device = &self.device;
        let texture = |w: u32, h: u32| {
            gpui_windows_gpu::GpuTexture::new(
                device,
                size(DevicePixels(w.max(1) as i32), DevicePixels(h.max(1) as i32)),
            )
        };
        if self.meter.as_ref().map(|(_, w, h)| (*w, *h)) != meter {
            self.meter = None;
            if let Some((w, h)) = meter {
                let target = texture(w, h)?;
                // SAFETY: the target was just created on the context's device.
                unsafe { context.ClearRenderTargetView(target.target(), &[0.; 4]) };
                self.meter = Some((target, w, h));
            }
        }
        if self
            .targets
            .as_ref()
            .is_some_and(|t| (t.width, t.height) == (surface.width, surface.height))
        {
            return Ok(());
        }
        let (width, height) = (surface.width.max(1), surface.height.max(1));
        let mut glow = Vec::with_capacity(GLOW_LEVELS + 1);
        let (mut w, mut h) = (width, height);
        for _ in 0..=GLOW_LEVELS {
            w = w.div_ceil(2).max(1);
            h = h.div_ceil(2).max(1);
            glow.push(Layer::new(device, w, h, DXGI_FORMAT_R16G16B16A16_FLOAT)?);
        }
        // Release the old surfaces before allocating their replacements.
        self.targets = None;
        self.targets = Some(Targets {
            width,
            height,
            light: Layer::new(device, width, height, self.layer_format)?,
            glow,
            output: texture(width, height)?,
            fresh: true,
        });
        let targets = self.targets.as_ref().expect("created above");
        // SAFETY: the targets were just created on the context's device.
        unsafe {
            context.ClearRenderTargetView(targets.output.target(), &[0.; 4]);
            // The replaced targets are released only once the device has
            // consumed the work that used them: submit it now, so a live
            // resize does not pile up surfaces of every intermediate size.
            context.Flush();
        }
        Ok(())
    }

    pub(super) fn paint(
        &self,
        bounds: Bounds<Pixels>,
        meter: Option<Bounds<Pixels>>,
        window: &mut Window,
    ) -> Result<()> {
        let targets = self.targets.as_ref().context("no field targets")?;
        targets.output.paint(window, bounds)?;
        if let (Some((texture, ..)), Some(bounds)) = (&self.meter, meter) {
            texture.paint(window, bounds)?;
        }
        Ok(())
    }

    pub(super) fn written(&self, window: &mut Window) -> Result<()> {
        let targets = self.targets.as_ref().context("no field targets")?;
        targets.output.written(window)?;
        if let Some((texture, ..)) = &self.meter {
            texture.written(window)?;
        }
        Ok(())
    }

    fn upload(&mut self, context: &ID3D11DeviceContext, points: &[Point]) -> Result<()> {
        let needed = points.len().min(MAX_POINTS);
        if self.points.as_ref().is_none_or(|(_, n)| *n < needed) {
            let capacity = needed.next_power_of_two().max(4096);
            let mut buffer = None;
            // SAFETY: the descriptor and output slot outlive the call.
            unsafe {
                self.device.CreateBuffer(
                    &D3D11_BUFFER_DESC {
                        ByteWidth: (capacity * size_of::<Point>()) as u32,
                        Usage: D3D11_USAGE_DYNAMIC,
                        BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut buffer),
                )?;
            }
            self.points = Some((buffer.context("field point buffer")?, capacity));
        }
        let (buffer, _) = self.points.as_ref().expect("created above");
        write(context, buffer, &points[..needed])
    }

    pub(super) fn draw(&mut self, context: &ID3D11DeviceContext, f: &Frame) -> Result<()> {
        let look = look(f.settings.glow);
        let s = f.surface;
        let (fast_h, slow_h) = f.half_lives;
        let side = 2. * s.radius;
        let mass = |h: f32| (std::f64::consts::LN_2 * f.spacing / f64::from(h)) as f32;
        let tint = if f.settings.color == field::Color::Bands {
            BANDS
        } else {
            [PHOSPHOR; 3]
        };
        let sigma = (look.sigma * s.scale).max(0.45);
        let constants = Constants {
            size: [s.width as f32, s.height as f32],
            texel: [1. / s.width as f32, 1. / s.height as f32],
            sigma,
            reach: 3.5 * sigma,
            segments: if f.settings.drawing() == field::Ink::Trace {
                1.
            } else {
                0.
            },
            compression: super::COMPRESSION,
            deposit: [
                fast_h.map_or(0., mass),
                mass(slow_h),
                fast_h.map_or(0., |h| 1. / h),
                1. / slow_h,
            ],
            present: [
                f.layers[0] * 0.6,
                f.layers[1],
                EXPOSURE * side / 512.,
                look.strength,
            ],
            knee: [
                look.threshold,
                look.knee,
                if look.lift { 1. } else { 0. },
                f.seed,
            ],
            tint,
            hot: [0.55, 0.55, 0.55, 0.],
            factors: f.rescale.map_or([1.; 4], |[a, b]| [a, b, 0., 0.]),
            source: [0.; 4],
            shares: [f.shares[0], f.shares[1], f.shares[2], 0.],
        };
        if !f.points.is_empty() {
            self.upload(context, f.points)?;
        }
        let targets = self.targets.as_mut().context("no field targets")?;
        let constants_buffer = self.constants.clone();
        let set = |context: &ID3D11DeviceContext, c: &Constants| {
            // SAFETY: a dynamic constant buffer of exactly `Constants`.
            unsafe { write_constants(context, &constants_buffer, c) }
        };
        set(context, &constants)?;
        // SAFETY: every resource belongs to the context's device. Targets
        // are unbound before their views are sampled and before return, and
        // the host's rasterizer state is restored.
        unsafe {
            let host_rasterizer = context.RSGetState().ok();
            context.RSSetState(&self.rasterizer);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.GSSetShader(None, None);
            context.HSSetShader(None, None);
            context.DSSetShader(None, None);
            context.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            context.PSSetShaderResources(0, Some(&[None, None]));
            let layers = [Some(targets.light.target.clone())];
            if f.clear || targets.fresh {
                context.ClearRenderTargetView(&targets.light.target, &[0.; 4]);
                targets.fresh = false;
            } else if f.rescale.is_some() {
                context.OMSetRenderTargets(Some(&layers), None);
                context.RSSetViewports(Some(&[targets.light.viewport()]));
                context.OMSetBlendState(&self.scale, None, u32::MAX);
                context.IASetInputLayout(None);
                context.VSSetShader(&self.screen_vertex, None);
                context.PSSetShader(&self.renormalize, None);
                context.Draw(3, 0);
            }
            if f.points.len() >= 2
                && let Some((buffer, _)) = &self.points
            {
                let stride = size_of::<Point>() as u32;
                context.OMSetRenderTargets(Some(&layers), None);
                context.RSSetViewports(Some(&[targets.light.viewport()]));
                context.OMSetBlendState(&self.add, None, u32::MAX);
                context.IASetInputLayout(&self.layout);
                context.IASetVertexBuffers(
                    0,
                    2,
                    Some([Some(buffer.clone()), Some(buffer.clone())].as_ptr()),
                    Some([stride, stride].as_ptr()),
                    Some([0, stride].as_ptr()),
                );
                context.VSSetShader(&self.deposit_vertex, None);
                context.PSSetShader(&self.deposit, None);
                let count = f.points.len().min(MAX_POINTS) as u32 - 1;
                context.DrawInstanced(4, count, 0, 0);
                context.IASetVertexBuffers(
                    0,
                    2,
                    Some([None, None].as_ptr()),
                    Some([0, 0].as_ptr()),
                    Some([0, 0].as_ptr()),
                );
                context.IASetInputLayout(None);
            }
            context.VSSetShader(&self.screen_vertex, None);
            let accumulation = [Some(targets.light.view.clone())];
            let glows = look.strength > 0.;
            if glows {
                context.OMSetBlendState(None, None, u32::MAX);
                bind_target(context, &targets.glow[0]);
                context.PSSetShaderResources(0, Some(&accumulation));
                context.PSSetShader(&self.prefilter, None);
                context.Draw(3, 0);
                context.PSSetShader(&self.resample, None);
                // Down the chain, then back up adding each level to the next.
                let pairs: Vec<(usize, usize)> = (1..targets.glow.len())
                    .map(|i| (i - 1, i))
                    .chain((1..targets.glow.len()).rev().map(|i| (i, i - 1)))
                    .collect();
                for (k, (from, to)) in pairs.into_iter().enumerate() {
                    let up = k >= targets.glow.len() - 1;
                    let source = &targets.glow[from];
                    let c = Constants {
                        source: [
                            if up { 0.5 } else { 1. } / source.width as f32,
                            if up { 0.5 } else { 1. } / source.height as f32,
                            0.,
                            0.,
                        ],
                        ..constants
                    };
                    context.PSSetShaderResources(1, Some(&[None]));
                    set(context, &c)?;
                    context.OMSetBlendState(
                        if up { Some(&self.add) } else { None },
                        None,
                        u32::MAX,
                    );
                    bind_target(context, &targets.glow[to]);
                    context.PSSetShaderResources(1, Some(&[Some(source.view.clone())]));
                    context.Draw(3, 0);
                }
                set(context, &constants)?;
            }
            context.OMSetBlendState(None, None, u32::MAX);
            context.OMSetRenderTargets(Some(&[Some(targets.output.target().clone())]), None);
            context.RSSetViewports(Some(&[targets.light.viewport()]));
            context.PSSetShaderResources(0, Some(&accumulation));
            context.PSSetShaderResources(1, Some(&[glows.then(|| targets.glow[0].view.clone())]));
            context.PSSetShader(&self.composite, None);
            context.Draw(3, 0);
            context.PSSetShaderResources(0, Some(&[None, None]));
            context.OMSetRenderTargets(None, None);
            context.RSSetState(host_rasterizer.as_ref());
        }
        if let Some((meter, width, height)) = &self.meter {
            draw_meter(
                context,
                meter,
                *width,
                *height,
                f.ui_scale,
                f.settings,
                &f.readings,
            )?;
        }
        Ok(())
    }
}

fn bind_target(context: &ID3D11DeviceContext, layer: &Layer) {
    // SAFETY: the layer belongs to the context's device; its view was
    // unbound from the pixel shader before it becomes a target.
    unsafe {
        context.OMSetRenderTargets(Some(&[Some(layer.target.clone())]), None);
        context.RSSetViewports(Some(&[layer.viewport()]));
    }
}

fn write<T: Copy>(context: &ID3D11DeviceContext, buffer: &ID3D11Buffer, items: &[T]) -> Result<()> {
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: the dynamic buffer holds at least `items`; the mapping is
    // released before return.
    unsafe {
        context.Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
        std::ptr::copy_nonoverlapping(items.as_ptr(), mapped.pData.cast::<T>(), items.len());
        context.Unmap(buffer, 0);
    }
    Ok(())
}

/// # Safety
/// `buffer` is a dynamic constant buffer of exactly `Constants`.
unsafe fn write_constants(
    context: &ID3D11DeviceContext,
    buffer: &ID3D11Buffer,
    constants: &Constants,
) -> Result<()> {
    write(context, buffer, std::slice::from_ref(constants))
}

/// The correlation meter: a track from −1 to +1 with the whole signal's
/// reading, and each band's reading in its color above it. Rectangles only,
/// cleared straight into the target.
fn draw_meter(
    context: &ID3D11DeviceContext,
    meter: &gpui_windows_gpu::GpuTexture,
    width: u32,
    height: u32,
    scale: f32,
    settings: Settings,
    readings: &Readings,
) -> Result<()> {
    let context: ID3D11DeviceContext1 = context.cast()?;
    let view: ID3D11View = meter.target().cast()?;
    let (w, h) = (width as i32, height as i32);
    let px = |logical: f32| (logical * scale).round().max(1.) as i32;
    let x = |value: f64| ((value + 1.) / 2. * f64::from(w - 1)).round() as i32;
    let mid = h / 2;
    let rect = |left: i32, top: i32, right: i32, bottom: i32| RECT {
        left: left.clamp(0, w),
        top: top.clamp(0, h),
        right: right.clamp(0, w),
        bottom: bottom.clamp(0, h),
    };
    let track = [0.29, 0.32, 0.36, 1.];
    let tick = [0.42, 0.45, 0.5, 1.];
    // SAFETY: the view belongs to the context's device and every rectangle
    // lies inside the target.
    unsafe {
        context.ClearView(&view, &[0.; 4], None);
        let line = px(1.);
        context.ClearView(&view, &track, Some(&[rect(0, mid, w, mid + line)]));
        for at in [0, w / 2 - line / 2, w - line] {
            context.ClearView(
                &view,
                &tick,
                Some(&[rect(at, mid - px(3.), at + line, mid + px(3.) + line)]),
            );
        }
        if readings.bands > 1 && settings.color == field::Color::Bands {
            for (band, reading) in readings.correlation[1..].iter().enumerate() {
                if let Some(value) = reading {
                    let c = BANDS[band];
                    let color = [encode(c[0]), encode(c[1]), encode(c[2]), 1.];
                    let at = x(*value) - px(1.);
                    context.ClearView(
                        &view,
                        &color,
                        Some(&[rect(at, mid - px(5.), at + px(2.), mid - px(1.))]),
                    );
                }
            }
        }
        if let Some(value) = readings.correlation[0] {
            // Warm when side energy exceeds mid energy: summing to mono then
            // loses more than it would for uncorrelated channels. Unlike the
            // sign of the correlation, this weighs in the channels' levels,
            // so a quiet antiphase component alone raises no alarm.
            let color = if readings.width.is_some_and(|w| w > 0.5) {
                [0.93, 0.62, 0.36, 1.]
            } else {
                [0.88, 0.9, 0.93, 1.]
            };
            let at = x(value) - px(1.);
            context.ClearView(
                &view,
                &color,
                Some(&[rect(at, mid - px(2.), at + px(2.), mid + px(4.))]),
            );
        }
    }
    Ok(())
}

fn encode(l: f32) -> f32 {
    if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1. / 2.4) - 0.055
    }
}
