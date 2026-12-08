//! Compact timeline coordinates. A fraction addresses program time across
//! independently clocked program sources, or physical frames within a single chapter.
use waveform::{Viewport, interaction::ZoomLimits};

#[derive(Clone, Copy)]
pub(super) struct Camera {
    /// None is explicit Fit. A short scope may display the whole track while
    /// retaining a longer preferred duration for the next recording.
    seconds: Option<f64>,
    pub view: Viewport,
    pub following: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            seconds: None,
            view: Viewport::fit(1),
            following: false,
        }
    }
}

impl Camera {
    pub fn is_fit(self) -> bool {
        self.seconds.is_none()
    }

    pub fn rebase(&mut self, frames: Option<usize>, duration: f64, position: f64) {
        if duration <= 0. {
            self.view = Viewport::fit(1);
            return;
        }
        let minimum = frames
            .filter(|&n| n > 0)
            .map_or(0., |n| 32.min(n) as f64 / n as f64);
        self.view.span = self
            .seconds
            .map_or(1., |s| (s / duration).clamp(minimum, 1.));
        self.follow(position / duration);
    }

    pub fn navigate(
        &mut self,
        frames: usize,
        duration: f64,
        delta: [f64; 2],
        shift: bool,
        pointer: f64,
        width: f64,
    ) {
        let Ok(limits) = ZoomLimits::new(32.min(frames as u64), frames as u64) else {
            return;
        };
        let scale = frames as f64;
        let view = Viewport {
            first: self.view.first * scale,
            span: self.view.span * scale,
        };
        let next = limits.navigate(view, delta, shift, pointer, width, frames, 0.5);
        let span = (next.span / scale).min(1.);
        self.view = Viewport {
            first: (next.first / scale).clamp(0., 1. - span),
            span,
        };
        let panning = shift || delta[0].abs() > delta[1].abs();
        if panning {
            self.following = false;
        } else if delta[1] != 0. {
            let was_fit = self.is_fit();
            self.seconds = (span < 1.).then_some(span * duration);
            self.following = !self.is_fit() && (self.following || was_fit);
        }
    }

    pub fn follow(&mut self, at: f64) {
        self.view.first = (at - self.view.span / 2.).clamp(0., 1. - self.view.span);
    }

    pub fn chapter(
        self,
        segment: &library_core::timeline::Segment,
        disc_duration: Option<u64>,
    ) -> Option<(f64, f64, Viewport)> {
        let (first, span) = disc_duration.map_or((0., 1.), |duration| {
            (
                segment.nanos.start as f64 / duration as f64,
                (segment.nanos.end - segment.nanos.start) as f64 / duration as f64,
            )
        });
        self.part(first, span, segment.frames.len())
    }

    /// Clip before allocating a render target. Even at maximum zoom a
    /// chapter occupies at most the width of the player.
    pub fn part(self, first: f64, span: f64, frames: usize) -> Option<(f64, f64, Viewport)> {
        let start = self.view.first.max(first);
        let end = self.view.frame_at(1.).min(first + span);
        if end <= start || frames == 0 {
            return None;
        }
        let physical = frames as f64 / span;
        Some((
            (start - self.view.first) / self.view.span,
            (end - start) / self.view.span,
            Viewport {
                first: (start - first) * physical,
                span: (end - start) * physical,
            },
        ))
    }

    pub fn screen(self, fraction: f64) -> f64 {
        (fraction - self.view.first) / self.view.span
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_scope_temporarily_clamps_zoom_without_erasing_scale_or_follow() {
        let mut camera = Camera::default();
        camera.navigate(480_000, 10., [0., 100.], false, 0.5, 800.);
        let seconds = camera.seconds.unwrap();
        for following in [true, false] {
            camera.following = following;
            for (duration, rate) in [(0.01, 48_000), (20., 44_100), (90., 96_000)] {
                camera.rebase(None, duration, duration / 2.);
                let provisional = camera.view;
                camera.rebase(
                    Some((duration * rate as f64) as usize),
                    duration,
                    duration / 2.,
                );
                assert_eq!(camera.view.span, provisional.span);
                assert_eq!(camera.following, following);
                assert!(!camera.is_fit());
                assert!((camera.view.span * duration - seconds.min(duration)).abs() < 1e-10);
                assert_eq!(camera.view.frame_at(0.5), 0.5);
            }
        }
        let mut camera = Camera::default();
        camera.rebase(Some(441_000), 10., 4.);
        assert!(camera.is_fit());
        assert_eq!(camera.view.span, 1.);
    }

    #[test]
    fn navigation_and_drawing_share_chapter_coordinates() {
        let mut camera = Camera::default();
        camera.navigate(480_000, 10., [0., 100.], false, 0.75, 800.);
        assert!((camera.view.frame_at(0.75) - 0.75).abs() < 1e-12);
        assert!(camera.following);
        let (left, width, part) = camera.part(0.5, 0.5, 240_000).unwrap();
        let fraction = (0.75 - left) / width;
        assert!((part.frame_at(fraction) - 120_000.).abs() < 1e-8);
        camera.navigate(480_000, 10., [32., 0.], false, 0.75, 800.);
        assert!(!camera.following);
        let anchor = camera.view.frame_at(0.75);
        camera.navigate(480_000, 10., [0., 80.], false, 0.75, 800.);
        assert!(!camera.following);
        assert!((camera.view.frame_at(0.75) - anchor).abs() < 1e-12);
        camera.follow(0.);
        assert_eq!(camera.view.first, 0.);
        camera.follow(1.);
        assert!((camera.view.frame_at(1.) - 1.).abs() < 1e-12);
    }
}
