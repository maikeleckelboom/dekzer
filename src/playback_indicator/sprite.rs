use super::{Frame, GLYPH, LOOP_SECONDS, Playback, SAMPLE_INTERVAL, UNITS, target};
use anyhow::{Context as _, Result};
use gpui_kit::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::atomic::Ordering::Relaxed,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_IMMUTABLE, ID3D11Device, ID3D11DeviceContext, ID3D11Resource, ID3D11Texture2D,
};
use windows::core::Interface;

const LOOP_POSES: usize = 60;
const PAUSE_TILE: usize = LOOP_POSES;
const ATLAS_COLUMNS: u32 = 8;
const MAX_EDGE: u32 = 96;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pose {
    Playing(usize),
    Paused,
    Morph(Frame),
}

impl Pose {
    pub(super) fn playing(at: f64) -> Self {
        let frame = (at.rem_euclid(LOOP_SECONDS) / SAMPLE_INTERVAL.as_secs_f64()) as usize;
        Self::Playing(frame.min(LOOP_POSES - 1))
    }

    fn geometry(self) -> Frame {
        match self {
            Self::Playing(i) => target(
                Playback::Playing,
                i as f64 * SAMPLE_INTERVAL.as_secs_f64(),
                false,
            ),
            Self::Paused => target(Playback::Paused, 0., false),
            Self::Morph(frame) => frame,
        }
    }
}

/// One drawable tile and its immutable source. The scene holds the texture
/// alive while it contains copies of the sprite, including retained paints.
pub(super) struct Sprite {
    texture: gpui_windows_gpu::GpuTexture,
    drawable: ID3D11Resource,
    atlas: ID3D11Texture2D,
    device: ID3D11Device,
    color: Hsla,
    edge: u32,
    displayed: Cell<Option<Pose>>,
    // Only the brief morph needs pixels that aren't in the atlas.
    morph: RefCell<Vec<u8>>,
}

impl Sprite {
    fn new(device: &ID3D11Device, edge: u32, color: Hsla) -> Result<Self> {
        let texture = gpui_windows_gpu::GpuTexture::new(
            device,
            size(DevicePixels(edge as i32), DevicePixels(edge as i32)),
        )?;
        // SAFETY: the render target belongs to this device and owns a 2D
        // texture. Reuse its descriptor to match the copy destination format.
        let drawable = unsafe { texture.target().GetResource()? };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { drawable.cast::<ID3D11Texture2D>()?.GetDesc(&mut desc) };
        desc.Width = edge * ATLAS_COLUMNS;
        desc.Height = edge * ((PAUSE_TILE as u32 + 1).div_ceil(ATLAS_COLUMNS));
        desc.Usage = D3D11_USAGE_IMMUTABLE;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        let stride = desc.Width * 4;
        let mut bytes = vec![0; (stride * desc.Height) as usize];
        for i in 0..=PAUSE_TILE {
            let pose = if i == PAUSE_TILE {
                Pose::Paused
            } else {
                Pose::Playing(i)
            };
            let tile = tile_bounds(i, edge);
            let offset = (tile.top * stride + tile.left * 4) as usize;
            rasterize(pose.geometry(), color, edge, stride, &mut bytes[offset..]);
        }
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: bytes.as_ptr().cast(),
            SysMemPitch: stride,
            SysMemSlicePitch: 0,
        };
        let mut atlas = None;
        // SAFETY: the initial data covers every row of this single-subresource
        // texture and stays alive until creation returns.
        unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut atlas))? };
        if let Some(trace) = crate::diagnostics::get() {
            trace.indicator_atlases.fetch_add(1, Relaxed);
        }
        Ok(Self {
            texture,
            drawable,
            atlas: atlas.context("creating playback indicator texture")?,
            device: device.clone(),
            color,
            edge,
            displayed: Cell::new(None),
            morph: RefCell::new(vec![0; (edge * edge * 4) as usize]),
        })
    }

    pub(super) fn paint(
        existing: Option<Rc<Self>>,
        pose: Pose,
        color: Hsla,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) -> Result<Rc<Self>> {
        let scale = window.scale_factor();
        let edge = (f32::from(bounds.size.width.min(bounds.size.height)) * scale)
            .round()
            .max(1.);
        let square = Bounds::centered_at(bounds.center(), size(px(edge / scale), px(edge / scale)));
        // The smaller Tree and title slots sample the same atlas as the
        // number gutter. Placement size never changes the resource key.
        let edge = ((GLYPH * scale).round().max(1.) as u32).min(MAX_EDGE);
        gpui_windows_gpu::with_d3d11(window, |window, device, context| {
            let sprite = match existing {
                Some(held)
                    if held.edge == edge && held.color == color && &held.device == device =>
                {
                    held
                }
                _ => Rc::new(Self::new(device, edge, color)?),
            };
            sprite.write(pose, context);
            sprite.texture.paint(window, square)?;
            // GPUI replays the element state with the cached paint. It releases
            // the sprite when none of the visible glyphs reference it.
            let key = ("playback-indicator", Rc::as_ptr(&sprite) as usize);
            window.with_global_id(key.into(), |id, window| {
                window.with_element_state(id, |_: Option<Rc<Self>>, _| ((), sprite.clone()));
            });
            Ok(sprite)
        })
    }

    pub(super) fn displayed(&self) -> Option<Frame> {
        self.displayed.get().map(Pose::geometry)
    }

    pub(super) fn displays(&self, pose: Pose) -> bool {
        self.displayed.get() == Some(pose)
    }

    pub(super) fn select(&self, pose: Pose, window: &mut Window) -> bool {
        if self.displays(pose) {
            return false;
        }
        gpui_windows_gpu::with_d3d11(window, |_, device, context| {
            anyhow::ensure!(&self.device == device, "playback indicator device changed");
            self.write(pose, context);
            Ok(())
        })
        .is_ok()
    }

    fn write(&self, pose: Pose, context: &ID3D11DeviceContext) {
        if self.displays(pose) {
            return;
        }
        let tile = match pose {
            Pose::Playing(i) => Some(i),
            Pose::Paused => Some(PAUSE_TILE),
            Pose::Morph(frame) => {
                let stride = self.edge * 4;
                let mut bytes = self.morph.borrow_mut();
                bytes.fill(0);
                rasterize(frame, self.color, self.edge, stride, &mut bytes);
                // SAFETY: the destination belongs to the context's device.
                // The buffer contains every BGRA row at the supplied pitch.
                unsafe {
                    context.UpdateSubresource(
                        &self.drawable,
                        0,
                        None,
                        bytes.as_ptr().cast(),
                        stride,
                        0,
                    );
                }
                None
            }
        };
        if let Some(tile) = tile {
            let bounds = tile_bounds(tile, self.edge);
            // SAFETY: both resources belong to this device, use the same
            // format, and the atlas box is exactly one drawable tile.
            unsafe {
                context.CopySubresourceRegion(
                    &self.drawable,
                    0,
                    0,
                    0,
                    0,
                    &self.atlas,
                    0,
                    Some(&bounds),
                );
            }
        }
        if let Some(trace) = crate::diagnostics::get() {
            if tile.is_some() {
                trace.indicator_copies.fetch_add(1, Relaxed);
            } else {
                trace.indicator_uploads.fetch_add(1, Relaxed);
            }
        }
        self.displayed.set(Some(pose));
    }
}

fn tile_bounds(i: usize, edge: u32) -> D3D11_BOX {
    let left = i as u32 % ATLAS_COLUMNS * edge;
    let top = i as u32 / ATLAS_COLUMNS * edge;
    D3D11_BOX {
        left,
        top,
        front: 0,
        right: left + edge,
        bottom: top + edge,
        back: 1,
    }
}

/// Signed distance coverage at physical pixel centers. This runs when an
/// atlas is created and during the brief play/pause morph.
fn rasterize(frame: Frame, color: Hsla, edge: u32, stride: u32, bytes: &mut [u8]) {
    let rgba = Rgba::from(color);
    let [b, g, r] = [rgba.b, rgba.g, rgba.r].map(|c| (c.clamp(0., 1.) * 255.).round() as u8);
    let scale = edge as f32 / UNITS;
    for stroke in frame.iter().filter(|s| s.opacity > 0.) {
        let (x0, y0) = (stroke.x * scale, stroke.y * scale);
        let (w, h) = (stroke.width * scale, stroke.height * scale);
        let radius = (stroke.radius * scale).min(w / 2.).min(h / 2.);
        let (mx, my) = (x0 + w / 2., y0 + h / 2.);
        let columns = (x0.floor().max(0.) as u32)..((x0 + w).ceil() as u32).min(edge);
        let rows = (y0.floor().max(0.) as u32)..((y0 + h).ceil() as u32).min(edge);
        for y in rows {
            for x in columns.clone() {
                let qx = (x as f32 + 0.5 - mx).abs() - (w / 2. - radius);
                let qy = (y as f32 + 0.5 - my).abs() - (h / 2. - radius);
                let (dx, dy) = (qx.max(0.), qy.max(0.));
                let distance = (dx * dx + dy * dy).sqrt() + qx.max(qy).min(0.) - radius;
                let coverage = (0.5 - distance).clamp(0., 1.) * stroke.opacity * rgba.a;
                let alpha = (coverage * 255.).round() as u8;
                let at = (y * stride + x * 4) as usize;
                let pixel = &mut bytes[at..at + 4];
                if alpha > pixel[3] {
                    pixel.copy_from_slice(&[b, g, r, alpha]);
                }
            }
        }
    }
}
