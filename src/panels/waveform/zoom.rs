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

/// The readouts that need the most room in tabular figures, so the header
/// holds still while the span is scrubbed or typed.
const WIDEST_LABELS: [&str; 3] = ["88.88 s", "8.88 ms", "888 ms"];

/// The shortest span the deck draws, in frames.
const SHORTEST: f64 = 32.;

/// The span the deck draws for a request of `frames` at `rate`.
pub(super) fn drawn_frames(frames: f64, rate: u32) -> f64 {
    frames.clamp(SHORTEST, DETAIL_SECONDS * f64::from(rate))
}

impl DeckPosition {
    /// The span the listener asked for, in frames at `rate`. The drawn
    /// viewport follows it on the next frame; until then this, not the
    /// viewport on screen, is the authoritative span.
    pub(super) fn requested_frames(&self, rate: u32) -> f64 {
        drawn_frames(self.zoom.frames(rate), rate)
    }

    /// Ask for `seconds` of a recording at `rate` around the same center.
    /// Returns the span in seconds the deck will draw, and whether it
    /// differs from the one asked for before.
    pub(super) fn request_span(&mut self, seconds: f64, rate: u32) -> (f64, bool) {
        let before = self.requested_frames(rate);
        let frames = drawn_frames(seconds * f64::from(rate), rate);
        self.zoom = Zoom::frames_at(frames, rate);
        (frames / f64::from(rate), frames != before)
    }
}

impl Waveform {
    /// Show `seconds` of the recording around the same center. The deck
    /// keeps playing and redraws on its next frame. A commit is the span the
    /// panel keeps; previews and cancellations leave the preference alone.
    pub(super) fn set_span(&mut self, seconds: f64, change: Change, cx: &mut Context<Self>) {
        let settled = match self.player.read(cx).wave_track() {
            Some(track) => {
                let (settled, changed) = self.position.request_span(seconds, track.source.rate);
                if changed {
                    self.zoom_label.take();
                    cx.notify();
                }
                settled
            }
            // Without a recording the span is still the panel's to keep.
            None => {
                self.position.zoom = Zoom::Seconds(seconds);
                seconds
            }
        };
        if change == Change::Commit && self.settings.span != Some(settled) {
            self.settings.span = Some(settled);
            cx.emit(SettingsChanged);
        }
    }

    /// End a span gesture the listener did not finish. A drag settles on
    /// the span it last asked for and reports it as a release would.
    pub(super) fn interrupt_span(&mut self, cx: &mut Context<Self>) {
        self.span_control.update(cx, |c, cx| c.interrupt(cx));
    }

    /// The span the deck is asked to draw, in seconds.
    pub(super) fn requested_seconds(&self, rate: u32) -> f64 {
        self.position.requested_frames(rate) / f64::from(rate)
    }

    /// The visible span, read like a dimension along the time axis. Dragging
    /// it along that axis scrubs the span; clicking it types an exact one.
    pub(super) fn zoom_control(&self, title: String, cx: &mut Context<Self>) -> AnyElement {
        let Some(track) = self.player.read(cx).wave_track() else {
            return div().into_any_element();
        };
        let rate = f64::from(track.source.rate);
        let seconds = self.requested_seconds(track.source.rate);
        let shortest = SHORTEST / rate;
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
        .reserve(WIDEST_LABELS, px(CONTROL_HEIGHT))
        .parse(move |text| match Zoom::parse(text, track.source.rate)? {
            Zoom::Seconds(seconds) => Some(seconds),
            Zoom::Frames { span, rate } => Some(span / f64::from(rate)),
        })
        .on_change(move |seconds, change, cx| {
            let _ = panel.update(cx, |p, cx| p.set_span(seconds, change, cx));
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
    use super::super::DeckPosition;
    use super::Zoom;

    #[test]
    fn the_requested_span_is_authoritative_before_the_next_frame() {
        let mut position = DeckPosition::default();
        let rate = 48_000;
        // A drawn viewport from an earlier frame.
        position.viewport = waveform::Viewport::centered(96_000., 8. * f64::from(rate));
        // A preview and its reversal arrive before the deck draws again.
        assert_eq!(position.request_span(16., rate), (16., true));
        assert_eq!(position.request_span(8., rate), (8., true));
        assert_eq!(position.requested_frames(rate), 8. * f64::from(rate));
        // Asking again for what is already asked changes nothing.
        assert_eq!(position.request_span(8., rate), (8., false));
        // Limits are the deck's: the shortest span and the detail horizon.
        assert_eq!(position.request_span(1e-9, rate).0, 32. / f64::from(rate));
        assert_eq!(position.request_span(1e9, rate).0, super::DETAIL_SECONDS);
    }

    #[test]
    fn a_span_carries_its_duration_across_sample_rates() {
        let mut position = DeckPosition::default();
        position.request_span(0.125, 44_100);
        assert_eq!(position.requested_frames(44_100), 0.125 * 44_100.);
        assert!((position.requested_frames(192_000) - 0.125 * 192_000.).abs() < 1e-6);
    }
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
