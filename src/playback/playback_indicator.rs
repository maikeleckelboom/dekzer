//! The playback indicator: five rounded strokes that move around a shared
//! center while a recording plays and come to rest, low and even, while it is
//! paused. It describes state and is never an action, so it never takes the
//! shape of Play or Pause, which belong to the controls that perform them. A
//! stopped recording shows its track number again, so the glyph has no
//! stopped form.
//!
//! The motion describes the transport, not the audio: it measures no level
//! and reads nothing from decoding. One [`PlaybackIndicator`] belongs to the
//! player. Independent panels share its clock. Within a panel, the recording
//! owns the motion and its ancestors carry stationary cues.
//!
//! A change of state is semantic: the player reports it and the surfaces
//! that own playback draw again. Motion between those changes is visual
//! only: the player's existing status updates select a precomputed pose for
//! one retained sprite. The waveform presenter keeps its own cadence.
use crate::ui::theme::materials;
use audio_core::{Status, TransportState};
use gpui_kit::{prelude::*, *};
use std::{sync::OnceLock, time::Instant};

#[cfg(windows)]
mod sprite;
#[cfg(windows)]
use std::{rc::Weak, sync::atomic::Ordering, time::Duration};

/// The glyph's square in logical pixels, inside a stable slot.
pub(crate) const GLYPH: f32 = 18.;
/// The slot that keeps rows from moving between the glyph and a number.
pub(crate) const SLOT: f32 = 20.;
pub(crate) const ICON_SLOT: f32 = 14.;
pub(crate) const TITLE_CUE_GAP: f32 = 5.;
const ANCESTOR_SLOT: f32 = 12.;

/// A centered line box balances ascent and descent. Center a neighboring
/// glyph on the capital letters instead, using the current font's metrics.
fn title_glyph_bounds(mut bounds: Bounds<Pixels>, window: &Window) -> Bounds<Pixels> {
    let style = window.text_style();
    let size = style.font_size.to_pixels(window.rem_size());
    let text = window.text_system();
    let font = text.resolve_font(&style.font());
    let capital_band = text.cap_height(font, size);
    if capital_band > px(0.) {
        bounds.origin.y +=
            (text.ascent(font, size) - text.descent(font, size).abs() - capital_band) / 2.;
    }
    bounds
}

/// The artwork's own coordinate box.
const UNITS: f32 = 20.;
const LOOP_SECONDS: f64 = 2.4;
const TRANSITION_SECONDS: f64 = 0.18;
#[cfg(windows)]
const SAMPLE_INTERVAL: Duration = Duration::from_millis(40);
const CENTERS: [f32; 5] = [3., 6.5, 10., 13.5, 17.];
const MIDDLE: f32 = 10.;
const STROKE: f32 = 1.8;
const HEIGHT_RANGE: (f32, f32) = (3., 16.);
/// Eight authored poses, joined into one cyclic loop.
const POSES: [[f32; 5]; 8] = [
    [4., 9., 15., 11., 5.],
    [6., 13., 10., 6., 3.],
    [3., 7., 12., 15., 7.],
    [5., 11., 16., 8., 4.],
    [7., 14., 9., 5., 6.],
    [4., 8., 14., 12., 3.],
    [3., 6., 11., 16., 6.],
    [6., 12., 16., 9., 4.],
];
/// While paused every stroke rests at one low height on the shared baseline
/// of the playing strokes' range, so the glyph still reads as the current
/// recording without resembling a Pause button.
const RESTING_HEIGHT: f32 = 4.;
const RESTING_OPACITY: f32 = 0.7;

/// What a surface that owns playback shows. A stopped transport owns no
/// surface: rows show their numbers and disc headings lose their badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Playback {
    Playing,
    Paused,
    Waiting,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PlaybackOwner {
    Release,
    Disc,
    Track,
}

/// Ancestor names keep a quiet tint. The nearest visible ancestor can also
/// show a stationary mark of the current or resting playback.
#[derive(Clone, Copy)]
pub(crate) struct AncestorPlayback {
    state: Option<Playback>,
    nearest: bool,
}

impl AncestorPlayback {
    pub(crate) fn new(state: Option<Playback>, nearest: bool) -> Self {
        Self { state, nearest }
    }

    pub(crate) fn title_color(self, normal: Hsla, accent: Hsla) -> Hsla {
        if self.state.is_some() {
            normal.blend(accent.opacity(0.38))
        } else {
            normal
        }
    }

    /// Marks an owning cover without changing the tile or its hit target.
    pub(crate) fn on_artwork(self, artwork: Div, cx: &App) -> Div {
        let m = materials(cx);
        artwork.when_some(self.colored_marker(m.text, false), |artwork, marker| {
            artwork.relative().child(
                div()
                    .absolute()
                    .right(px(2.))
                    .bottom(px(2.))
                    .size(px(ANCESTOR_SLOT + 4.))
                    .rounded(px(3.))
                    .bg(m.canvas.opacity(0.74))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(marker),
            )
        })
    }

    /// Marks an owning disc with a round badge on its rim, outside any ring
    /// drawn around it, without changing the disc or its hit target.
    pub(crate) fn on_disc(self, disc: Div, cx: &App) -> Div {
        let m = materials(cx);
        disc.when_some(self.colored_marker(m.text, false), |disc, marker| {
            disc.relative().child(
                div()
                    .absolute()
                    .right(px(-2.))
                    .bottom(px(-2.))
                    .size(px(ANCESTOR_SLOT + 6.))
                    .rounded_full()
                    .bg(m.canvas)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(marker),
            )
        })
    }

    pub(crate) fn in_gutter(self, center: f32, cx: &App) -> Option<Div> {
        self.marker(cx).map(|marker| {
            div()
                .absolute()
                .left(px(center - ANCESTOR_SLOT / 2.))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .child(marker)
        })
    }

    pub(crate) fn marker(self, cx: &App) -> Option<Div> {
        self.colored_marker(materials(cx).text_muted, true)
    }

    fn colored_marker(self, color: Hsla, along_title: bool) -> Option<Div> {
        let state = self.state.filter(|_| self.nearest)?;
        let path: SharedString = match state {
            Playback::Playing => crate::ui::assets::PLAYBACK_CURRENT,
            Playback::Paused | Playback::Waiting => crate::ui::assets::PLAYBACK_RESTING,
        }
        .into();
        let marker = canvas(
            |_, _, _| (),
            move |slot, _, window, cx| {
                let slot = if along_title {
                    title_glyph_bounds(slot, window)
                } else {
                    slot
                };
                // Snap the icon as one square around its alignment center.
                // Independent layout and SVG rounding can bias its ink
                // upward by a device pixel at fractional scale factors.
                let scale = window.scale_factor();
                let side = (ANCESTOR_SLOT * scale).round().max(1.);
                let origin = slot
                    .center()
                    .map(|center| px((f32::from(center) * scale - side / 2.).round() / scale));
                let edge = px(side / scale);
                let _ = window.paint_svg(
                    Bounds::new(origin, size(edge, edge)),
                    path.clone(),
                    None,
                    TransformationMatrix::default(),
                    color,
                    cx,
                );
            },
        )
        .size_full();
        Some(div().size(px(ANCESTOR_SLOT)).flex_shrink_0().child(marker))
    }
}

pub(crate) fn icon_slot(icon: impl IntoElement) -> Div {
    div()
        .size(px(ICON_SLOT))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(icon)
}

impl Playback {
    pub(crate) fn of(status: &Status) -> Option<Self> {
        match status.playback_state() {
            TransportState::Waiting => Some(Self::Waiting),
            TransportState::Playing => Some(Self::Playing),
            TransportState::Paused => Some(Self::Paused),
            // Dragging the playhead keeps the state the gesture began in.
            TransportState::Scrubbing => Some(if status.scrub.is_some_and(|s| s.was_playing) {
                Self::Playing
            } else {
                Self::Paused
            }),
            TransportState::Finished | TransportState::Stopped => None,
        }
    }

    /// The state an accessible label adds to an owning row or heading.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Playing => "Now playing",
            Self::Paused => "Paused",
            Self::Waiting => "Waiting for audio output",
        }
    }
}

/// Seconds on the one clock every indicator copy shares.
fn seconds() -> f64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64()
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Stroke {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    opacity: f32,
}

type Frame = [Stroke; 5];

#[derive(Clone, Copy, Debug)]
struct Transition {
    from: Frame,
    started: f64,
}

/// The indicator's state on the shared clock. Sampling does not change it,
/// so every copy drawn for one display frame draws the same geometry.
#[derive(Debug, Default)]
struct Animation {
    shown: Option<Playback>,
    transition: Option<Transition>,
    /// The last state change. A late frame cannot predate its transition.
    clock: f64,
}

impl Animation {
    fn time(&self, at: f64) -> f64 {
        if at.is_finite() {
            at.max(self.clock)
        } else {
            self.clock
        }
    }

    /// Retargets from the geometry drawn at `at`, including a morph still in
    /// progress. Appearing from stopped, or with reduced motion, is immediate.
    fn set(&mut self, shown: Option<Playback>, at: f64, reduced: bool, drawn: Option<Frame>) {
        let at = self.time(at);
        let from = drawn.or_else(|| self.frame(at, reduced));
        self.clock = at;
        if shown == self.shown {
            return;
        }
        self.shown = shown;
        self.transition = match (from, shown) {
            (Some(from), Some(_)) if !reduced => Some(Transition { from, started: at }),
            _ => None,
        };
    }

    fn frame(&self, at: f64, reduced: bool) -> Option<Frame> {
        let at = self.time(at);
        let target = target(self.shown?, at, reduced);
        Some(match self.transition {
            Some(t) if !reduced && at - t.started < TRANSITION_SECONDS => blend(
                t.from,
                target,
                smootherstep((at - t.started) / TRANSITION_SECONDS) as f32,
            ),
            _ => target,
        })
    }

    /// Whether the drawing at `at` changes with time. Pause, stop and reduced
    /// motion keep no frames coming once a morph has finished.
    fn transitioning(&self, at: f64) -> bool {
        self.transition
            .is_some_and(|t| self.time(at) - t.started < TRANSITION_SECONDS)
    }
}

fn target(shown: Playback, at: f64, reduced: bool) -> Frame {
    let heights = if shown == Playback::Playing && !reduced {
        // Reduce the clock first, keeping long sessions precise and bounded.
        let segment = at.rem_euclid(LOOP_SECONDS) / (LOOP_SECONDS / POSES.len() as f64);
        let index = segment.floor() as usize;
        let t = segment.fract();
        let pose = |offset: usize| POSES[(index + offset) % POSES.len()];
        let (p0, p1, p2, p3) = (pose(POSES.len() - 1), pose(0), pose(1), pose(2));
        std::array::from_fn(|bar| {
            catmull_rom(p0[bar], p1[bar], p2[bar], p3[bar], t).clamp(HEIGHT_RANGE.0, HEIGHT_RANGE.1)
        })
    } else {
        POSES[0]
    };
    std::array::from_fn(|bar| {
        let (width, height, radius, opacity) = match shown {
            Playback::Playing => (STROKE, heights[bar], STROKE / 2., 1.),
            Playback::Paused | Playback::Waiting => {
                (STROKE, RESTING_HEIGHT, STROKE / 2., RESTING_OPACITY)
            }
        };
        // Playing strokes move about the middle; resting ones sit low.
        let y = match shown {
            Playback::Playing => MIDDLE - height / 2.,
            _ => MIDDLE + HEIGHT_RANGE.1 / 2. - height,
        };
        Stroke {
            x: CENTERS[bar] - width / 2.,
            y,
            width,
            height,
            radius,
            opacity,
        }
    })
}

/// Uniform Catmull–Rom with tension 0.5.
fn catmull_rom(p0: f32, p1: f32, p2: f32, p3: f32, t: f64) -> f32 {
    let [p0, p1, p2, p3] = [p0, p1, p2, p3].map(f64::from);
    (0.5 * (2. * p1
        + (p2 - p0) * t
        + (2. * p0 - 5. * p1 + 4. * p2 - p3) * t * t
        + (3. * p1 - p0 - 3. * p2 + p3) * t * t * t)) as f32
}

/// Quintic smootherstep: 6t⁵ − 15t⁴ + 10t³.
fn smootherstep(t: f64) -> f64 {
    let t = t.clamp(0., 1.);
    t * t * t * (t * (t * 6. - 15.) + 10.)
}

fn blend(from: Frame, to: Frame, amount: f32) -> Frame {
    let lerp = |a: f32, b: f32| a + (b - a) * amount;
    std::array::from_fn(|i| {
        let (a, b) = (from[i], to[i]);
        Stroke {
            x: lerp(a.x, b.x),
            y: lerp(a.y, b.y),
            width: lerp(a.width, b.width),
            height: lerp(a.height, b.height),
            radius: lerp(a.radius, b.radius),
            opacity: lerp(a.opacity, b.opacity),
        }
    })
}

/// The transport state and the sprite shared by the visible indicator copies.
pub(crate) struct PlaybackIndicator {
    animation: Animation,
    #[cfg(windows)]
    sprite: Weak<sprite::Sprite>,
    #[cfg(windows)]
    window: Option<AnyWindowHandle>,
    #[cfg(windows)]
    frames: crate::waveform::motion::Motion,
    #[cfg(windows)]
    settle: Option<Task<()>>,
}

impl PlaybackIndicator {
    pub(crate) fn new(frames: crate::waveform::motion::Motion) -> Self {
        Self {
            animation: Animation::default(),
            #[cfg(windows)]
            sprite: Weak::new(),
            #[cfg(windows)]
            window: None,
            #[cfg(windows)]
            frames,
            #[cfg(windows)]
            settle: None,
        }
    }

    /// Follows the transport. Surfaces that own playback draw again for the
    /// state change itself; motion between those draws needs no view.
    pub(crate) fn set(&mut self, shown: Option<Playback>, cx: &App) {
        #[cfg(windows)]
        let drawn = {
            self.settle.take();
            self.sprite.upgrade().and_then(|sprite| sprite.displayed())
        };
        #[cfg(not(windows))]
        let drawn = None;
        self.animation
            .set(shown, seconds(), cx.reduce_motion(), drawn);
    }

    /// Hidden windows cancel the bounded pause transition immediately.
    #[cfg(windows)]
    pub(crate) fn hide(&mut self) {
        self.settle.take();
    }

    /// Playing follows the transport's existing UI pulse, even without a
    /// waveform. The audio callback and the waveform frame loop stay independent.
    #[cfg(windows)]
    pub(crate) fn pulse(indicator: &Entity<Self>, cx: &mut App) {
        let state = indicator.read(cx);
        if !cx.reduce_motion()
            && let Some(handle) = state.window
            && let Some(sprite) = state.sprite.upgrade()
            && let Some(pose) = state.pose(seconds())
            && !sprite.displays(pose)
        {
            let _ = handle.update(cx, |_, window, cx| {
                if window.visibility() == WindowVisibility::Visible {
                    Self::present(&sprite, pose, window, &indicator.read(cx).frames);
                }
            });
        }
    }

    /// The glyph in its stable slot.
    pub(crate) fn glyph(indicator: &Entity<Self>, slot: f32) -> Div {
        let indicator = indicator.downgrade();
        div()
            .size(px(slot))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let bounds = title_glyph_bounds(bounds, window);
                        if bounds.intersects(&window.content_mask().bounds) {
                            let _ = indicator
                                .update(cx, |indicator, cx| indicator.paint(bounds, window, cx));
                        }
                    },
                )
                .size(px(GLYPH.min(slot))),
            )
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let color = materials(cx).accent;
        #[cfg(windows)]
        if let Some(trace) = diagnostics::get() {
            trace.indicator_paints.fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(windows)]
        if !cx.reduce_motion()
            && window.visibility() == WindowVisibility::Visible
            && let Some(pose) = self.pose(seconds())
            && self.paint_sprite(pose, color, bounds, window, cx)
        {
            return;
        }
        if let Some(still) = self.animation.shown.map(|shown| target(shown, 0., true)) {
            paint_quads(&still, color, bounds, window);
        }
    }
}

#[cfg(windows)]
impl PlaybackIndicator {
    fn pose(&self, at: f64) -> Option<sprite::Pose> {
        let shown = self.animation.shown?;
        if self.animation.transitioning(at) {
            let start = self.animation.clock;
            let interval = SAMPLE_INTERVAL.as_secs_f64();
            let step = ((self.animation.time(at) - start) / interval).floor();
            return self
                .animation
                .frame(start + step * interval, false)
                .map(sprite::Pose::Morph);
        }
        Some(match shown {
            Playback::Playing => sprite::Pose::playing(self.animation.time(at)),
            Playback::Paused | Playback::Waiting => sprite::Pose::Paused,
        })
    }

    fn paint_sprite(
        &mut self,
        pose: sprite::Pose,
        color: Hsla,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let handle = window.window_handle();
        let old = self.sprite.upgrade();
        // A newly visible, settled pause can paint two ordinary quads.
        if old.is_none() && pose == sprite::Pose::Paused {
            return false;
        }
        let sprite = match sprite::Sprite::paint(old, pose, color, bounds, window) {
            Ok(sprite) => sprite,
            Err(error) => {
                if diagnostics::get().is_some() {
                    eprintln!("Playback indicator sprite unavailable: {error:#}");
                }
                return false;
            }
        };
        self.window = Some(handle);
        self.sprite = std::rc::Rc::downgrade(&sprite);
        if matches!(
            self.animation.shown,
            Some(Playback::Paused | Playback::Waiting)
        ) && self.animation.transitioning(seconds())
            && self.settle.as_ref().is_none_or(Task::is_ready)
        {
            // The transport can sleep as soon as it pauses. This task only
            // lives through the remaining pause morph.
            self.settle = Some(cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(SAMPLE_INTERVAL).await;
                    if !cx
                        .update(|window, cx| {
                            this.upgrade().is_some_and(|this| {
                                let state = this.read(cx);
                                if cx.reduce_motion()
                                    || window.visibility() != WindowVisibility::Visible
                                {
                                    return false;
                                }
                                let at = seconds();
                                if let Some(sprite) = state.sprite.upgrade()
                                    && let Some(pose) = state.pose(at)
                                {
                                    Self::present(&sprite, pose, window, &state.frames);
                                    return state.animation.transitioning(at);
                                }
                                false
                            })
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            }));
        }
        true
    }

    fn present(
        sprite: &sprite::Sprite,
        pose: sprite::Pose,
        window: &mut Window,
        frames: &crate::waveform::motion::Motion,
    ) {
        if sprite.select(pose, window) {
            let requested = frames.request_frame(window);
            if let Some(trace) = diagnostics::get() {
                trace.indicator_frames.fetch_add(1, Ordering::Relaxed);
                trace
                    .indicator_requests
                    .fetch_add(u64::from(requested), Ordering::Relaxed);
            }
        }
    }
}

/// The still form of a frame, where no live image is available.
fn paint_quads(frame: &Frame, color: Hsla, bounds: Bounds<Pixels>, window: &mut Window) {
    let edge = f32::from(bounds.size.width.min(bounds.size.height));
    let scale = edge / UNITS;
    let left = f32::from(bounds.origin.x) + (f32::from(bounds.size.width) - edge) / 2.;
    let top = f32::from(bounds.origin.y) + (f32::from(bounds.size.height) - edge) / 2.;
    for stroke in frame.iter().filter(|s| s.opacity > 0.) {
        let rect = Bounds::new(
            point(px(left + stroke.x * scale), px(top + stroke.y * scale)),
            size(px(stroke.width * scale), px(stroke.height * scale)),
        );
        window.paint_quad(
            fill(rect, color.opacity(stroke.opacity)).corner_radii(px(stroke.radius * scale)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{Animation, Playback, STROKE, TRANSITION_SECONDS, target};

    #[test]
    fn a_paused_recording_rests_without_taking_the_shape_of_pause() {
        // Pause is the transport's action. The paused state keeps all five
        // strokes, equal and as thin as while playing, on one baseline.
        for state in [Playback::Paused, Playback::Waiting] {
            let frame = target(state, 0., false);
            let first = frame[0];
            for stroke in frame {
                assert_eq!(stroke.width, STROKE);
                assert_eq!(stroke.height, first.height);
                assert_eq!(stroke.y + stroke.height, first.y + first.height);
                assert!(stroke.opacity > 0.);
            }
            assert!(first.height < target(Playback::Playing, 0., true)[2].height);
        }
    }

    #[test]
    fn scrubbing_keeps_its_transport_ownership_and_finish_releases_it() {
        use audio_core::{ScrubPosition, Status};
        let mut status = Status::default();
        assert_eq!(Playback::of(&status), None);
        for (was_playing, expected) in [(true, Playback::Playing), (false, Playback::Paused)] {
            status.scrub = Some(ScrubPosition {
                id: 1,
                frame: 100.,
                was_playing,
            });
            assert_eq!(Playback::of(&status), Some(expected));
        }
        status.scrub = None;
        status.duration = 10.;
        status.position = 10.;
        assert_eq!(Playback::of(&status), None);
    }

    #[test]
    fn interrupted_morphs_continue_from_the_drawn_geometry() {
        let mut motion = Animation::default();
        motion.set(Some(Playback::Playing), 0., false, None);
        motion.set(Some(Playback::Paused), 1., false, None);
        let drawn = motion.frame(1.07, false);
        motion.set(Some(Playback::Playing), 1.07, false, None);
        assert_eq!(drawn, motion.frame(1.07, false));
        assert!(!motion.transitioning(1.07 + TRANSITION_SECONDS + 0.01));
        motion.set(Some(Playback::Paused), 2., false, None);
        assert!(motion.transitioning(2. + TRANSITION_SECONDS - 0.01));
        assert!(!motion.transitioning(2. + TRANSITION_SECONDS));
    }

    #[test]
    fn stopping_hides_the_glyph_and_playing_again_does_not_morph_in() {
        let mut motion = Animation::default();
        motion.set(Some(Playback::Paused), 0., false, None);
        motion.set(None, 1., false, None);
        assert_eq!(motion.frame(1., false), None);
        assert!(!motion.transitioning(1.));
        motion.set(Some(Playback::Playing), 2., false, None);
        let first = motion.frame(2., false).unwrap();
        assert!(
            first
                .iter()
                .all(|s| s.opacity == 1. && s.width == super::STROKE)
        );
    }

    #[test]
    fn reduced_motion_is_still_and_immediate() {
        let mut motion = Animation::default();
        motion.set(Some(Playback::Playing), 0., true, None);
        assert_eq!(motion.frame(0., true), motion.frame(1234.5, true));
        assert!(!motion.transitioning(1234.5));
        motion.set(Some(Playback::Paused), 1235., true, None);
        assert_eq!(
            motion.frame(1235., true),
            Some(super::target(Playback::Paused, 0., true))
        );
    }

    #[test]
    fn long_and_invalid_clocks_stay_centered_and_in_bounds() {
        let mut motion = Animation::default();
        motion.set(Some(Playback::Playing), 0., false, None);
        let samples = (0..2400).map(|ms| f64::from(ms) / 1000.);
        for at in samples.chain([86_400., 1e12, f64::MAX, f64::NAN, -1.]) {
            for s in motion.frame(at, false).unwrap() {
                assert!((3. ..=16.).contains(&s.height), "{at}: {s:?}");
                assert!((s.y + s.height / 2. - 10.).abs() < 1e-5);
                assert!(s.x >= 0. && s.x + s.width <= 20.);
            }
        }
    }
}
