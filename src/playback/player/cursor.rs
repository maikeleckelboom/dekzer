//! The playhead of the player waveform. It moves at the display's refresh
//! rate over an overview that stays as it was drawn: each frame redraws only
//! a small GPU target holding the cursor, and the window presents its last
//! scene again, so the overview, artwork, labels and controls are neither
//! rebuilt nor laid out. Its position comes from the same stabilized audio
//! clock and the same rules as the detailed waveform's playhead.
use super::wave::WaveTrack;
use audio_core::PlaybackIdentity;
use gpui_kit::*;
use library_core::timeline::Program;
use std::{sync::Arc, time::Instant};

/// The cursor's width in logical pixels.
const WIDTH: f32 = 1.25;

/// The wedges at both amplitude edges of a detailed deck's playhead. The
/// compact overview draws only the line, so its cue triangles stay readable.
fn wedge_depth(cross: f32, caps: bool) -> f32 {
    if caps { (cross * 0.16).min(7.) } else { 0. }
}

/// Draw the same neutral locator used by the retained Windows strip.
pub(crate) fn paint_locator(
    bounds: Bounds<Pixels>,
    fraction: f64,
    vertical: bool,
    caps: bool,
    color: Hsla,
    window: &mut Window,
) {
    if !(0. ..=1.).contains(&fraction) {
        return;
    }
    let (length, cross) = if vertical {
        (bounds.size.height, bounds.size.width)
    } else {
        (bounds.size.width, bounds.size.height)
    };
    let mid = length * fraction as f32;
    let at = |t, a| {
        if vertical {
            bounds.origin + point(a, mid + t)
        } else {
            bounds.origin + point(mid + t, a)
        }
    };
    window.with_content_mask(Some(ContentMask { bounds }), |w| {
        let d = px(wedge_depth(f32::from(cross), caps));
        for (inset, ink) in [(px(1.), black().opacity(0.82)), (px(0.), color)] {
            let half = px(WIDTH * 0.5) + inset;
            w.paint_quad(fill(
                Bounds::from_corners(at(-half, px(0.)), at(half, cross)),
                ink,
            ));
            if !caps {
                continue;
            }
            for (edge, direction) in [(px(0.), 1.), (cross, -1.)] {
                let mut path = PathBuilder::fill();
                path.move_to(at(-d - inset, edge));
                path.line_to(at(d + inset, edge));
                path.line_to(at(px(0.), edge + (d + inset) * direction));
                path.close();
                if let Ok(path) = path.build() {
                    w.paint_path(path, ink);
                }
            }
        }
    });
}

/// What the strip shows, so the cursor maps a source frame to the same
/// horizontal position as the overview drawn beneath it.
#[derive(Clone)]
pub(super) struct Mapping {
    pub program: Arc<Program>,
    /// The segment the strip shows, or the playing one in full-program scope.
    pub segment: usize,
    pub full_program: bool,
}

impl Mapping {
    /// The fraction of the strip at source `frame`. Full-program scope finds the
    /// chapter of the shown source that holds it; Track stays within its
    /// chapter until the strip shows the next one.
    pub(super) fn fraction(&self, frame: f64) -> Option<f64> {
        let program = &self.program;
        let shown = program.segments.get(self.segment)?;
        if !self.full_program {
            let span = shown.nanos.end.saturating_sub(shown.nanos.start) as f64;
            let at = shown.at_fractional(frame) - shown.nanos.start as f64;
            return Some(if span > 0. {
                (at / span).clamp(0., 1.)
            } else {
                0.
            });
        }
        let segment = if shown.frames.contains(&(frame.max(0.) as usize)) {
            shown
        } else {
            program
                .segments
                .iter()
                .find(|s| s.source == shown.source && s.frames.contains(&(frame.max(0.) as usize)))
                .unwrap_or(shown)
        };
        let duration = program.duration_nanos as f64;
        Some(if duration > 0. {
            (segment.at_fractional(frame) / duration).clamp(0., 1.)
        } else {
            0.
        })
    }
}

/// The columns a vertical line `width` device pixels wide, centered at `x`,
/// covers, with the covered share of each, so the line moves continuously
/// between pixels instead of stepping from one to the next.
pub(super) fn columns(x: f64, width: f64, limit: i32) -> impl Iterator<Item = (i32, f32)> {
    let (left, right) = (x - width / 2., x + width / 2.);
    let first = left.floor() as i32;
    let last = right.ceil() as i32;
    (first.max(0)..last.min(limit)).filter_map(move |column| {
        let c = f64::from(column);
        let covered = (right.min(c + 1.) - left.max(c)).clamp(0., 1.) as f32;
        (covered > 1. / 512.).then_some((column, covered))
    })
}

/// The player playhead's own state: where it last was, and its GPU target.
#[derive(Default)]
pub(super) struct Cursor {
    pub mapping: Option<Mapping>,
    last: Option<(PlaybackIdentity, f64)>,
    #[cfg(windows)]
    pub locator: Locator,
}

#[derive(Default)]
pub(crate) struct Locator {
    /// The compact overview's independent seek preview, in screen fractions.
    preview: Option<(f64, Hsla)>,
    #[cfg(windows)]
    drawn_preview: Option<f64>,
    #[cfg(windows)]
    drawn: Option<f64>,
    #[cfg(windows)]
    ink: Option<Hsla>,
    #[cfg(windows)]
    target: Option<Target>,
}

#[cfg(windows)]
struct Target {
    initialized: bool,
    texture: gpui_windows_gpu::GpuTexture,
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    size: Size<DevicePixels>,
    scale: f32,
    vertical: bool,
    caps: bool,
}

/// Where the cursor is at `at`, and whether playback moves it.
pub(super) struct Placement {
    pub fraction: f64,
    pub moving: bool,
}

impl Cursor {
    /// The fraction of the strip the playhead is at when `at` is shown.
    pub(super) fn place(&mut self, track: Option<&WaveTrack>, at: Instant) -> Option<Placement> {
        let track = track?;
        let mapping = self.mapping.as_ref()?;
        if mapping.program.segments.get(mapping.segment)?.source != track.source {
            return None;
        }
        let previous = self
            .last
            .filter(|(identity, _)| track.identity.continues(*identity))
            .map(|(_, frame)| frame);
        let presented = track.presented_frame(at, previous);
        self.last = Some((track.identity, presented.frame));
        Some(Placement {
            fraction: mapping.fraction(presented.frame)?,
            moving: presented.advancing,
        })
    }

    /// Forgets the playhead's last position, as when another recording or
    /// view starts.
    pub(super) fn reset(&mut self) {
        self.last = None;
    }
}

impl Locator {
    pub(super) fn set_preview(&mut self, preview: Option<f64>, color: Hsla) {
        self.preview = preview.map(|x| (x, color));
    }

    #[cfg(windows)]
    pub(super) fn press(&mut self, position: f64, ink: Hsla, window: &mut Window) {
        let Some(target) = self.target.as_ref().filter(|t| t.initialized) else {
            return;
        };
        let length = if target.vertical {
            target.size.height
        } else {
            target.size.width
        };
        let fraction = self.drawn.map(|x| x / f64::from(length.0));
        let Some(color) = self.ink else { return };
        self.set_preview(Some(position), ink);
        let _ = self.repaint(fraction, color, window);
    }

    /// Paints the cursor's target into the scene at `bounds`, drawn at
    /// `fraction`. Returns `false` when the strip must draw the cursor as an
    /// element instead.
    #[cfg(windows)]
    pub(crate) fn paint(
        &mut self,
        bounds: Bounds<Pixels>,
        vertical: bool,
        caps: bool,
        fraction: Option<f64>,
        color: Hsla,
        window: &mut Window,
    ) -> bool {
        let scale = window.scale_factor();
        let size = size(
            DevicePixels((f32::from(bounds.size.width) * scale).round().max(1.) as i32),
            DevicePixels((f32::from(bounds.size.height) * scale).round().max(1.) as i32),
        );
        let prepared = gpui_windows_gpu::with_d3d11(window, |_, device, _| {
            if self.target.as_ref().is_none_or(|target| {
                target.size != size
                    || target.vertical != vertical
                    || target.caps != caps
                    || target.scale != scale
                    || &target.device != device
            }) {
                self.drawn = None;
                self.drawn_preview = None;
                self.target = Some(Target {
                    initialized: false,
                    texture: gpui_windows_gpu::GpuTexture::new(device, size)?,
                    device: device.clone(),
                    size,
                    scale,
                    vertical,
                    caps,
                });
            }
            Ok(())
        });
        if prepared.is_err() || self.draw(fraction, color, window).is_err() {
            self.target = None;
            return false;
        }
        let Some(target) = &self.target else {
            return false;
        };
        if target.texture.paint(window, bounds).is_err() || target.texture.written(window).is_err()
        {
            self.target = None;
            return false;
        }
        true
    }

    /// Redraws the cursor in the target the scene already shows. Returns
    /// `false` when the strip must be painted first.
    #[cfg(windows)]
    pub(crate) fn repaint(
        &mut self,
        fraction: Option<f64>,
        color: Hsla,
        window: &mut Window,
    ) -> bool {
        if self.target.is_none() {
            return false;
        }
        let x = fraction.and_then(|fraction| self.device_x(fraction));
        if x == self.drawn && self.preview_pixel() == self.drawn_preview {
            return true;
        }
        if self.draw(fraction, color, window).is_err() {
            self.target = None;
            return false;
        }
        true
    }

    #[cfg(windows)]
    fn preview_pixel(&self) -> Option<f64> {
        self.preview
            .and_then(|(fraction, _)| self.device_x(fraction))
    }

    #[cfg(windows)]
    fn device_x(&self, fraction: f64) -> Option<f64> {
        let target = self.target.as_ref()?;
        Some(
            fraction.clamp(0., 1.)
                * f64::from(if target.vertical {
                    target.size.height.0
                } else {
                    target.size.width.0
                }),
        )
    }

    #[cfg(windows)]
    fn draw(
        &mut self,
        fraction: Option<f64>,
        color: Hsla,
        window: &mut Window,
    ) -> anyhow::Result<()> {
        use windows::{
            Win32::{Foundation::RECT, Graphics::Direct3D11::ID3D11DeviceContext1},
            core::Interface,
        };
        let Some(target) = &self.target else {
            anyhow::bail!("no cursor target");
        };
        let x = fraction.and_then(|fraction| self.device_x(fraction));
        let preview = self.preview_pixel();
        let (width, height) = if target.vertical {
            (target.size.height.0, target.size.width.0)
        } else {
            (target.size.width.0, target.size.height.0)
        };
        let rect = |left, top, right, bottom| {
            if target.vertical {
                RECT {
                    left: top,
                    top: left,
                    right: bottom,
                    bottom: right,
                }
            } else {
                RECT {
                    left,
                    top,
                    right,
                    bottom,
                }
            }
        };
        let preview_rect = |x: f64| {
            let left = (x.round() as i32).clamp(0, width - 1);
            rect(
                left,
                0,
                (left + target.scale.round().max(1.) as i32).min(width),
                height,
            )
        };
        let line = f64::from(WIDTH * target.scale);
        let rgba = Rgba::from(color);
        let view = target.texture.target().clone();
        gpui_windows_gpu::with_d3d11(window, |_, device, context| {
            anyhow::ensure!(&target.device == device, "Compact playhead device changed");
            let context: ID3D11DeviceContext1 = context.cast()?;
            let view: windows::Win32::Graphics::Direct3D11::ID3D11View = view.cast()?;
            // SAFETY: the view belongs to this device and stays alive for the
            // call; every rectangle lies inside the target.
            unsafe {
                let depth = f64::from(
                    wedge_depth(height as f32 / target.scale, target.caps) * target.scale,
                );
                let rim = f64::from(target.scale);
                // Only clear the previous locator footprint. New or resized
                // targets need one full clear before their first presentation.
                let reach = depth + rim + 2.;
                let redraw_neutral = !target.initialized
                    || self.ink != Some(color)
                    || self.drawn != x
                    || self
                        .drawn_preview
                        .zip(x)
                        .is_some_and(|(previous, x)| (previous - x).abs() <= reach + rim);
                if let Some(previous) = self.drawn.filter(|_| redraw_neutral) {
                    let dirty = rect(
                        ((previous - reach).floor() as i32).max(0),
                        0,
                        ((previous + reach).ceil() as i32).min(width),
                        height,
                    );
                    context.ClearView(&view, &[0.; 4], Some(&[dirty]));
                } else if !target.initialized {
                    context.ClearView(&view, &[0.; 4], None);
                }
                if let Some(previous) = self.drawn_preview {
                    let dirty = preview_rect(previous);
                    context.ClearView(&view, &[0.; 4], Some(&[dirty]));
                }
                if let Some(x) = x.filter(|_| redraw_neutral) {
                    for (inset, ink) in [
                        (rim, [0., 0., 0., 0.82]),
                        (0., [rgba.r, rgba.g, rgba.b, rgba.a]),
                    ] {
                        for (column, covered) in columns(x, line + 2. * inset, width) {
                            let rect = rect(column, 0, column + 1, height);
                            context.ClearView(
                                &view,
                                &[ink[0], ink[1], ink[2], ink[3] * covered],
                                Some(&[rect]),
                            );
                        }
                        if !target.caps {
                            continue;
                        }
                        // Submit both wedges together, using bounded stack storage at every DPI.
                        let mut rects = [RECT::default(); 64];
                        let mut used = 0;
                        for row in 0..((depth + inset).ceil() as i32).min(height / 2) {
                            let half = (depth + inset - f64::from(row) - 0.5).max(0.);
                            let left = ((x - half).round() as i32).max(0);
                            let right = ((x + half).round() as i32).min(width);
                            if left >= right {
                                continue;
                            }
                            for top in [row, height - 1 - row] {
                                rects[used] = rect(left, top, right, top + 1);
                                used += 1;
                            }
                            if used == rects.len() {
                                context.ClearView(&view, &ink, Some(&rects));
                                used = 0;
                            }
                        }
                        if used > 0 {
                            context.ClearView(&view, &ink, Some(&rects[..used]));
                        }
                    }
                }
                if let Some((x, (_, color))) = preview.zip(self.preview) {
                    let ink = Rgba::from(color);
                    let line = preview_rect(x);
                    context.ClearView(&view, &[ink.r, ink.g, ink.b, ink.a], Some(&[line]));
                }
            }
            Ok(())
        })?;
        self.drawn = x;
        self.ink = Some(color);
        self.drawn_preview = preview;
        if let Some(target) = &mut self.target {
            target.initialized = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Mapping, columns};
    use library_core::library::DiscContext;
    use library_core::timeline::Program;
    use media_core::fixtures::stereo_wav as fixture;
    use std::{fs, sync::Arc};

    #[test]
    fn track_and_full_program_place_the_playhead_by_program_time_at_mixed_rates() {
        let dir = tempfile::tempdir().unwrap();
        let mut cue = String::new();
        let mut number = 0;
        for (name, rate, frames, ticks) in [
            ("a", 44100, 44117, &[3, 12][..]),
            ("b", 48000, 48011, &[2, 40]),
            ("c", 96000, 96007, &[0, 7]),
        ] {
            fixture(&dir.path().join(format!("{name}.wav")), rate, frames);
            cue.push_str(&format!("FILE {name}.wav WAVE\n"));
            for tick in ticks {
                number += 1;
                cue.push_str(&format!(
                    "TRACK {number:02} AUDIO\nINDEX 01 00:00:{tick:02}\n"
                ));
            }
        }
        let sheet = dir.path().join("mix.cue");
        fs::write(&sheet, cue).unwrap();
        let track = Arc::new(library_core::cue::read(&sheet).unwrap().remove(1));
        let program = Arc::new(Program::resolve(&track, DiscContext::Inferred, None).unwrap());
        let duration = program.duration_nanos as f64;
        for (index, segment) in program.segments.iter().enumerate() {
            let track_view = Mapping {
                program: program.clone(),
                segment: index,
                full_program: false,
            };
            let full_program = Mapping {
                full_program: true,
                ..track_view.clone()
            };
            let (start, end) = (segment.frames.start as f64, segment.frames.end as f64);
            assert!(track_view.fraction(start).unwrap().abs() < 1e-6);
            assert!((track_view.fraction(end).unwrap() - 1.).abs() < 1e-6);
            // Before and after the chapter, Track stays at its edges.
            assert_eq!(track_view.fraction(start - 10.).unwrap(), 0.);
            assert!((track_view.fraction(end + 10.).unwrap() - 1.).abs() < 1e-6);
            // Full-program scope agrees with program time at every whole frame, and
            // moves on between them.
            for frame in [start, ((start + end) / 2.).floor(), end - 1.] {
                let expected = segment.at(frame as usize) as f64 / duration;
                assert!((full_program.fraction(frame).unwrap() - expected).abs() < 2. / duration);
            }
            let between = full_program.fraction(start + 0.5).unwrap();
            assert!(between > full_program.fraction(start).unwrap());
            assert!(between < full_program.fraction(start + 1.).unwrap());
            // A full-program playhead past the shown chapter, in the same source,
            // is placed in the chapter that holds it.
            if let Some(next) = program.segments.get(index + 1)
                && next.source == segment.source
            {
                let frame = next.frames.start as f64 + 3.;
                let expected = next.at(next.frames.start + 3) as f64 / duration;
                assert!((full_program.fraction(frame).unwrap() - expected).abs() < 2. / duration);
            }
        }
    }

    #[test]
    fn the_cursor_moves_continuously_between_device_pixels() {
        // Three device pixels wide, as two logical pixels at 150%.
        let mut previous: Option<f64> = None;
        for step in 0..400 {
            let x = 100. + f64::from(step) * 0.013;
            let covered: Vec<_> = columns(x, 3., 1000).collect();
            let total: f32 = covered.iter().map(|(_, c)| c).sum();
            assert!((total - 3.).abs() < 1e-3, "{covered:?}");
            // The coverage-weighted center follows the position exactly.
            let center: f64 = covered
                .iter()
                .map(|(column, c)| (f64::from(*column) + 0.5) * f64::from(*c))
                .sum::<f64>()
                / f64::from(total);
            assert!((center - x).abs() < 1e-3, "{x} drew at {center}");
            if let Some(previous) = previous {
                assert!(center > previous);
            }
            previous = Some(center);
        }
        // Clipped at both edges of the strip.
        assert!(columns(0.4, 3., 1000).all(|(c, _)| c >= 0));
        assert!(columns(999.8, 3., 1000).all(|(c, _)| c < 1000));
    }
}
