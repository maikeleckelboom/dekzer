use super::*;
use crate::drag_value::{Change, DragValue, Scale};
use gpui_kit::assets::IconName;

/// The span control's height, shared by its label and its editor, so
/// switching between them moves nothing.
const CONTROL_HEIGHT: f32 = 22.;

/// Preserve an entered frame span exactly at its recording rate. Across
/// recordings, carry the duration just as the wheel control does.
#[derive(Clone, Copy, Debug)]
pub(super) enum Zoom {
    Seconds(f64),
    Frames { span: f64, rate: u32 },
}

impl Zoom {
    pub(super) fn frames_at(span: f64, rate: u32) -> Self {
        Self::Frames { span, rate }
    }

    pub(super) fn frames(self, rate: u32) -> f64 {
        match self {
            Self::Seconds(s) => s * f64::from(rate),
            Self::Frames {
                span,
                rate: previous,
            } if previous == rate => span,
            Self::Frames {
                span,
                rate: previous,
            } => span * (f64::from(rate) / f64::from(previous)),
        }
    }

    fn parse(text: &str, rate: u32) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        let (number, unit) = text
            .strip_suffix("ms")
            .map(|v| (v, 0.001))
            .or_else(|| text.strip_suffix('s').map(|v| (v, 1.)))?;
        let seconds = number.trim().parse::<f64>().ok()? * unit;
        let frames = seconds * f64::from(rate);
        (frames.is_finite() && frames > 0.).then_some(Self::Seconds(seconds))
    }
}

pub(super) fn duration_label(seconds: f64) -> String {
    if seconds < 1. {
        format!("{:.3} ms", seconds * 1000.)
    } else {
        format!("{seconds:.3} s")
    }
}

pub(super) fn scale_label(seconds: f64) -> String {
    if seconds >= 60. {
        let whole = seconds.round() as u64;
        format!("{}:{:02}", whole / 60, whole % 60)
    } else if seconds >= 1. {
        format!("{seconds:.2} s")
    } else if seconds >= 0.010 {
        format!("{:.0} ms", seconds * 1000.)
    } else {
        format!("{:.2} ms", seconds * 1000.)
    }
}

/// The span readout's width: the longest label in tabular figures, so the
/// header holds still while the span is scrubbed.
pub(super) const CONTROL_WIDTH: f32 = 92.;

impl Waveform {
    /// Show `seconds` of the recording, around the same center. The deck
    /// keeps playing and redraws on its next frame.
    pub(super) fn set_span(
        &mut self,
        seconds: f64,
        change: Change,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(track) = self.player.read(cx).wave_track() else {
            return;
        };
        let rate = track.source.rate;
        let limit = (DETAIL_SECONDS * f64::from(rate)) as usize;
        let viewport =
            self.position
                .viewport
                .zoom(seconds * f64::from(rate), 0.5, limit, track.source.frames);
        let state = &mut self.position;
        if viewport.span != state.viewport.span {
            state.zoom = Zoom::frames_at(viewport.span, rate);
            if state.inspecting.is_some() {
                state.inspecting = Some(viewport.frame_at(0.5));
            }
            self.zoom_label.take();
            self.motion.request(cx.weak_entity(), window);
            cx.notify();
        }
        // The panel remembers a settled span, as it does its orientation.
        if change != Change::Preview {
            let span = Some(viewport.span / f64::from(rate));
            if self.settings.span != span {
                self.settings.span = span;
                cx.emit(SettingsChanged);
            }
        }
    }

    /// End a span gesture the listener did not finish. A drag keeps the
    /// span it showed, saved as a release would have saved it.
    pub(super) fn interrupt_span(&mut self, cx: &mut Context<Self>) {
        if self
            .span_control
            .update(cx, |c, cx| c.interrupt(cx))
            .is_some()
            && let Some(track) = self.player.read(cx).wave_track()
        {
            let span = Some(self.position.viewport.span / f64::from(track.source.rate));
            if self.settings.span != span {
                self.settings.span = span;
                cx.emit(SettingsChanged);
            }
        }
    }

    /// The visible span, read like a dimension along the time axis. Dragging
    /// it along that axis scrubs the span; clicking it types an exact one.
    pub(super) fn zoom_control(&self, title: String, cx: &mut Context<Self>) -> AnyElement {
        let Some(track) = self.player.read(cx).wave_track() else {
            return div().into_any_element();
        };
        let rate = f64::from(track.source.rate);
        let seconds = self.position.viewport.span / rate;
        let shortest = 32. / rate;
        let longest = (DETAIL_SECONDS).min((track.source.frames as f64 / rate).max(shortest));
        let along = if self.settings.vertical {
            IconName::MoveVertical
        } else {
            IconName::MoveHorizontal
        };
        let panel = cx.weak_entity();
        let control = DragValue::new(
            "waveform-zoom",
            "Visible span",
            seconds,
            (shortest, longest.max(shortest)),
            // Every 48 logical pixels doubles or halves the span.
            Scale {
                per_pixel: std::f64::consts::LN_2 / 48.,
                step: 1.25,
            },
        )
        .state(&self.span_control)
        .label(title, duration_label(seconds))
        .icon(along)
        .vertical(self.settings.vertical)
        .size(px(CONTROL_WIDTH), px(CONTROL_HEIGHT))
        .parse(move |text| match Zoom::parse(text, track.source.rate)? {
            Zoom::Seconds(seconds) => Some(seconds),
            Zoom::Frames { span, rate } => Some(span / f64::from(rate)),
        })
        .on_change(move |seconds, change, window, cx| {
            let _ = panel.update(cx, |p, cx| p.set_span(seconds, change, window, cx));
        });
        #[cfg(all(windows, feature = "qualification"))]
        let control = {
            use gpui_kit::component::ElementExt;
            let center = self.zoom_center.clone();
            let id = cx.entity_id().as_u64();
            div().child(control).on_prepaint(move |bounds, w, _| {
                let p = bounds.center();
                center.set(Some(p));
                let physical = |value: Pixels| (f32::from(value) * w.scale_factor()).round() as u32;
                crate::diagnostics::with_panel(id, || {
                    crate::diagnostics::stage(
                        crate::diagnostics::begin_stage(),
                        "wave_deck_layout",
                        u64::from(physical(p.x)) << 32 | u64::from(physical(p.y)),
                        0,
                    )
                });
            })
        };
        control.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::Zoom;
    #[test]
    fn duration_zoom_preserves_deep_zoom_and_rejects_inspection_units() {
        for rate in [44_100, 48_000, 192_000] {
            let frames = |text| Zoom::parse(text, rate).unwrap().frames(rate);
            assert_eq!(frames("78.846 s"), 78.846 * f64::from(rate));
            assert_eq!(frames("125 MS"), frames(".125 s"));
            assert!(frames("0.1 ms") < 32.);
        }
        for text in [
            "-1 s",
            "0 ms",
            "NaN ms",
            "inf s",
            "1e309 s",
            "1e308 s",
            "32 samples",
            "180 px/s",
            "0.5 samples/px",
            "100",
            "44 kHz",
        ] {
            assert!(Zoom::parse(text, 48_000).is_none(), "{text}");
        }
    }
}
