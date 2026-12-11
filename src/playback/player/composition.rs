//! How the player arranges itself in the room it is given. The player is one
//! playback, wherever it is presented: the window's foot, or a panel the
//! listener placed in the workspace. Its arrangement follows the room, not
//! the window, so a player in a sidebar stacks while the same player along
//! the window's foot is a bar.
use super::*;

/// The widths the bar's parts read at. The deck keeps its transport and a
/// seek rail; the identity keeps the artwork and a recognizable title; the
/// master output keeps a usable fader.
const DECK_FLOOR: f32 = 300.;
const NARROW_DECK_FLOOR: f32 = 216.;
const TITLE_FLOOR: f32 = 112.;
const MASTER_FLOOR: f32 = 112.;
/// Where the bar stops tightening its spacing.
const BAR_COMFORT: f32 = 900.;
/// The stacked player's artwork, between a thumbnail that still reads as a
/// cover and the size beyond which it only takes room from the controls.
pub(super) const STACK_ART_MIN: f32 = 96.;
pub(super) const STACK_ART_MAX: f32 = 320.;
pub(super) const STACK_GAP: f32 = 12.;
/// The stacked player's overview waveform, when the waveform presents the
/// timeline.
pub(super) const STACK_WAVE: f32 = 48.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Composition {
    /// Identity, deck and master output side by side. `compact` tightens
    /// the spacing; a bar without `modes` leaves shuffle and repeat to the
    /// menus and keys, keeping every essential control.
    Bar { compact: bool, modes: bool },
    /// The Track, the timeline, the transport and the master output above
    /// one another, for a room too narrow for the bar, such as a sidebar.
    /// Where the room is tall enough, `art` is the artwork leading them;
    /// otherwise the Track keeps the bar's small artwork beside its title.
    Stack { art: Option<f32> },
}

impl Composition {
    /// The arrangement for a room `width` × `height` logical pixels, given
    /// the bar's artwork and controls height. A room the player has not yet
    /// measured is laid out as a bar as wide as the window.
    pub(super) fn for_room(width: f32, height: f32, geometry: &PlayerGeometry) -> Self {
        let identity = geometry.artwork + 6. + TITLE_FLOOR;
        let bar = 2. * EDGE + identity + DECK_FLOOR + MASTER_FLOOR + 2. * 6.;
        let narrow = 2. * EDGE + identity + NARROW_DECK_FLOOR + MASTER_FLOOR + 2. * 6.;
        let stack_rest = Self::stack_rest(geometry);
        if width < bar && height >= stack_rest + STACK_ART_MIN + 2. * EDGE {
            let art = (height - stack_rest - 2. * EDGE)
                .min(width - 2. * EDGE)
                .clamp(STACK_ART_MIN, STACK_ART_MAX)
                .floor();
            return Self::Stack { art: Some(art) };
        }
        // Narrower than even the narrow bar, the controls stack beneath the
        // Track rather than crowd one another.
        let row = stack_rest - crate::ui::theme::size::title() * 1.25 - geometry.clock_line - 4.
            + geometry.artwork;
        if width < narrow && height >= row + 2. * EDGE {
            return Self::Stack { art: None };
        }
        Self::Bar {
            compact: width < BAR_COMFORT,
            modes: width >= narrow + (DECK_FLOOR - NARROW_DECK_FLOOR),
        }
    }

    /// What the stacked player needs beside its artwork: two lines of
    /// identity, the timeline, the transport and the master output, with
    /// the gaps between them.
    pub(super) fn stack_rest(geometry: &PlayerGeometry) -> f32 {
        let identity = crate::ui::theme::size::title() * 1.25 + geometry.clock_line + 4.;
        let timeline = if geometry.wave {
            STACK_WAVE + 4. + geometry.clock_line
        } else {
            geometry.clock_line.max(slider::HIT)
        };
        let transport = geometry.play;
        let master = 28.;
        identity + timeline + transport + master + 4. * STACK_GAP
    }

    pub(super) fn deck_floor(self) -> f32 {
        match self {
            Self::Bar { modes: false, .. } => NARROW_DECK_FLOOR,
            _ => DECK_FLOOR,
        }
    }

    pub(super) fn compact(self) -> bool {
        matches!(self, Self::Bar { compact: true, .. })
    }

    pub(super) fn modes(self) -> bool {
        !matches!(self, Self::Bar { modes: false, .. })
    }
}

#[cfg(test)]
mod tests {
    use super::{Composition, PlayerGeometry, STACK_ART_MAX, STACK_ART_MIN, Timeline};

    fn geometry() -> PlayerGeometry {
        PlayerGeometry::new(Timeline::Slider)
    }

    #[test]
    fn the_foot_of_a_wide_window_is_a_bar() {
        let g = geometry();
        assert_eq!(
            Composition::for_room(1600., g.controls, &g),
            Composition::Bar {
                compact: false,
                modes: true
            }
        );
        assert!(Composition::for_room(800., g.controls, &g).compact());
    }

    #[test]
    fn a_low_narrow_room_keeps_a_bar_with_every_essential_control() {
        let g = geometry();
        let narrow = Composition::for_room(560., g.controls, &g);
        assert!(matches!(narrow, Composition::Bar { modes: false, .. }));
        assert!(narrow.deck_floor() < Composition::for_room(1600., g.controls, &g).deck_floor());
    }

    #[test]
    fn a_tall_narrow_room_stacks_with_artwork_that_fits_its_width() {
        let g = geometry();
        let Composition::Stack { art: Some(art) } = Composition::for_room(300., 640., &g) else {
            panic!("a sidebar stacks");
        };
        assert!((STACK_ART_MIN..=300. - 2. * super::EDGE).contains(&art));
        let Composition::Stack { art: Some(art) } = Composition::for_room(420., 1200., &g) else {
            panic!("a tall sidebar stacks");
        };
        assert_eq!(art, STACK_ART_MAX);
    }

    #[test]
    fn a_sidebar_too_low_for_large_artwork_stacks_its_controls_beside_a_small_one() {
        let g = geometry();
        assert_eq!(
            Composition::for_room(283., 300., &g),
            Composition::Stack { art: None }
        );
    }

    #[test]
    fn a_room_too_low_for_any_stack_stays_a_bar() {
        let g = geometry();
        assert!(matches!(
            Composition::for_room(300., 120., &g),
            Composition::Bar { .. }
        ));
        assert!(matches!(
            Composition::for_room(600., 300., &g),
            Composition::Bar { .. }
        ));
    }
}
