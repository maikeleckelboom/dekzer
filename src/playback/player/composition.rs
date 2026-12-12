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
pub(super) const MASTER_WIDTH: f32 = 156.;
/// Where the bar stops tightening its spacing.
const BAR_COMFORT: f32 = 900.;
/// From this width the bar centers its deck between two equal sides;
/// narrower, the Track takes the room the master output does not need.
const BAR_BALANCED: f32 = 1200.;
/// A docked bar given more height than its controls grows its artwork up
/// to this size.
pub(super) const BAR_ART_MAX: f32 = 96.;
/// The narrowest column large artwork leads. A smaller cover sits beside
/// the title instead, where it does not narrow the controls beneath it.
pub(super) const STACK_LEAD_MIN: f32 = 208.;
/// The rail draws thinner than its target. Stacked, the gaps are measured
/// from the drawn rail, so its target overlaps the space around it.
pub(super) const RAIL_SLACK: f32 = (slider::HIT - slider::RAIL) / 2.;
/// The stacked player's column. Every part shares its edges, so artwork,
/// title, timeline, transport and master output read as one object; beyond
/// this width the column stays put and the room around it grows.
pub(super) const STACK_COLUMN_MAX: f32 = 360.;
/// Between the artwork and the Track it shows.
pub(super) const STACK_ART_GAP: f32 = 16.;
/// Between the stack's groups: the Track, the timeline with the transport,
/// and the master output.
pub(super) const STACK_GROUP_GAP: f32 = 16.;
/// Between the timeline and the transport it belongs with.
pub(super) const STACK_CLOSE_GAP: f32 = 6.;
/// The stacked player's overview waveform, when the waveform presents the
/// timeline.
pub(super) const STACK_WAVE: f32 = 48.;
/// The master output's row.
pub(super) const MASTER_ROW: f32 = 28.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Composition {
    /// Identity, deck and master output side by side. `compact` tightens
    /// the spacing; a bar without `modes` leaves shuffle and repeat to the
    /// menus and keys, keeping every essential control.
    /// `art` is the cover's size, `balanced` whether the deck is centered
    /// between equal sides.
    Bar {
        compact: bool,
        modes: bool,
        balanced: bool,
        art: f32,
    },
    /// The Track, the timeline, the transport and the master output in one
    /// `column`, for a room too narrow for the bar, such as a sidebar. When
    /// there is artwork and the room is tall enough, `art` is the artwork
    /// leading them, and the column takes its width so every row shares its
    /// edges; otherwise the Track keeps a small cover beside its title.
    Stack { art: Option<f32>, column: f32 },
}

impl Composition {
    /// The dock solver needs one rectangular minimum that works for both
    /// timelines, even if the player switches while the split is constrained.
    pub(super) fn panel_minimum() -> Size<f32> {
        let geometry = PlayerGeometry::new(Timeline::Waveform);
        size(STACK_LEAD_MIN + 2. * EDGE, Self::inline_height(&geometry))
    }

    fn inline_height(geometry: &PlayerGeometry) -> f32 {
        2. * EDGE + Self::stack_rest(geometry, Self::text_height(geometry).max(geometry.artwork))
    }

    /// The arrangement for a room `width` × `height` logical pixels, given
    /// the bar's geometry and whether the Track has artwork. A room the
    /// player has not yet measured is laid out as a bar as wide as the
    /// window.
    pub(super) fn for_room(
        width: f32,
        height: f32,
        geometry: &PlayerGeometry,
        cover: bool,
    ) -> Self {
        let identity = geometry.artwork + 6. + TITLE_FLOOR;
        let bar = 2. * EDGE + identity + DECK_FLOOR + MASTER_WIDTH + 2. * 6.;
        let narrow = 2. * EDGE + identity + NARROW_DECK_FLOOR + MASTER_WIDTH + 2. * 6.;
        let column = (width - 2. * EDGE).min(STACK_COLUMN_MAX).floor();
        let room = height - 2. * EDGE;
        if width < bar && cover {
            let rest = Self::stack_rest(geometry, Self::lead_text_height(geometry, 2));
            let art = (room - rest - STACK_ART_GAP).min(column).floor();
            if art >= STACK_LEAD_MIN {
                return Self::Stack {
                    art: Some(art),
                    column: art,
                };
            }
        }
        // Narrower than even the narrow bar, the controls stack beneath the
        // Track. The centered stack can give up half its vertical padding:
        // rounding adjacent dock edges can leave less than the nominal floor.
        if width < narrow && height >= Self::inline_height(geometry) - EDGE {
            return Self::Stack { art: None, column };
        }
        // Only a docked bar with room to spare grows its cover; the foot's
        // bar is exactly as tall as its controls.
        let art = if height > geometry.controls + 1. && !geometry.wave {
            (height - 2. * EDGE)
                .clamp(geometry.artwork, BAR_ART_MAX)
                .floor()
        } else {
            geometry.artwork
        };
        Self::Bar {
            compact: width < BAR_COMFORT,
            modes: width >= narrow + (DECK_FLOOR - NARROW_DECK_FLOOR),
            balanced: width >= BAR_BALANCED,
            art,
        }
    }

    /// The title and credit lines.
    fn text_height(geometry: &PlayerGeometry) -> f32 {
        (crate::ui::theme::size::title() * 1.25).ceil()
            + geometry.clock_line
            + 2. * METADATA_LINE_GAP
    }

    /// Beneath large artwork: the title lines, then the credit and
    /// the release. The block keeps this height for every Track, so the
    /// controls beneath it never move when the Track changes.
    pub(super) fn lead_text_height(geometry: &PlayerGeometry, lines: usize) -> f32 {
        lines as f32 * (crate::ui::theme::size::title() * 1.25).ceil()
            + 2. * geometry.clock_line
            + 3. * METADATA_LINE_GAP
    }

    /// A narrow cover column can give a long remix title another line when
    /// the allocated height already fits the artwork and transport.
    pub(super) fn title_lines(geometry: &PlayerGeometry, height: f32, art: f32) -> usize {
        let required = 2. * EDGE
            + art
            + STACK_ART_GAP
            + Self::stack_rest(geometry, Self::lead_text_height(geometry, 3));
        if art < STACK_COLUMN_MAX && height >= required {
            3
        } else {
            2
        }
    }

    /// The stacked timeline as drawn: the rail or waveform with the clocks
    /// beneath.
    pub(super) fn stack_timeline(geometry: &PlayerGeometry) -> f32 {
        let lane = if geometry.wave {
            STACK_WAVE
        } else {
            slider::RAIL
        };
        lane + geometry.clock_line
    }

    /// What the stacked player needs beneath its artwork: the Track, the
    /// timeline, the transport and the master output, with the gaps
    /// between them.
    fn stack_rest(geometry: &PlayerGeometry, text: f32) -> f32 {
        text + STACK_GROUP_GAP
            + Self::stack_timeline(geometry)
            + STACK_CLOSE_GAP
            + geometry.play
            + STACK_GROUP_GAP
            + MASTER_ROW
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
    use super::{Composition, PlayerGeometry, STACK_COLUMN_MAX, STACK_LEAD_MIN, Timeline};

    fn geometry() -> PlayerGeometry {
        PlayerGeometry::new(Timeline::Slider)
    }

    #[test]
    fn the_foot_of_a_wide_window_is_a_bar() {
        let g = geometry();
        assert_eq!(
            Composition::for_room(1600., g.controls, &g, true),
            Composition::Bar {
                compact: false,
                modes: true,
                balanced: true,
                art: g.artwork,
            }
        );
        assert!(Composition::for_room(800., g.controls, &g, true).compact());
    }

    #[test]
    fn a_low_narrow_room_keeps_a_bar_with_every_essential_control() {
        let g = geometry();
        let narrow = Composition::for_room(560., g.controls, &g, true);
        assert!(matches!(narrow, Composition::Bar { modes: false, .. }));
        assert!(
            narrow.deck_floor() < Composition::for_room(1600., g.controls, &g, true).deck_floor()
        );
    }

    #[test]
    fn a_tall_narrow_room_stacks_with_artwork_that_fits_its_width() {
        let g = geometry();
        let Composition::Stack {
            art: Some(art),
            column,
        } = Composition::for_room(300., 640., &g, true)
        else {
            panic!("a sidebar stacks");
        };
        assert_eq!(column, art);
        assert!((STACK_LEAD_MIN..=300. - 2. * super::EDGE).contains(&art));
        // A wide sidebar keeps one column, and its artwork spans it.
        assert_eq!(
            Composition::for_room(520., 1200., &g, true),
            Composition::Stack {
                art: Some(STACK_COLUMN_MAX),
                column: STACK_COLUMN_MAX
            }
        );
    }

    #[test]
    fn a_track_without_artwork_keeps_a_small_cover_rather_than_an_empty_square() {
        let g = geometry();
        assert!(matches!(
            Composition::for_room(300., 640., &g, false),
            Composition::Stack { art: None, .. }
        ));
    }

    #[test]
    fn a_sidebar_too_low_for_large_artwork_stacks_its_controls_beside_a_small_one() {
        let g = geometry();
        assert!(matches!(
            Composition::for_room(283., 260., &g, true),
            Composition::Stack { art: None, .. }
        ));
    }

    #[test]
    fn a_docked_bar_with_height_to_spare_grows_its_cover_but_the_foot_does_not() {
        let g = geometry();
        let art = |height| match Composition::for_room(900., height, &g, true) {
            Composition::Bar { art, .. } => art,
            other => panic!("{other:?}"),
        };
        assert_eq!(art(g.controls), g.artwork);
        assert!(art(g.controls + 20.) > g.artwork);
        assert_eq!(art(400.), super::BAR_ART_MAX);
    }

    #[test]
    fn minimum_player_panel_keeps_the_transport_and_master_in_both_timelines() {
        let floor = Composition::panel_minimum();
        for timeline in Timeline::ALL {
            let g = PlayerGeometry::new(timeline);
            for cover in [false, true] {
                let arrangement = Composition::for_room(floor.width, floor.height, &g, cover);
                assert!(
                    matches!(arrangement, Composition::Stack { column, .. } if column >= STACK_LEAD_MIN)
                );
                assert!(floor.height >= Composition::inline_height(&g));
                // At 150% the native slot can be a third of a pixel shorter.
                assert!(matches!(
                    Composition::for_room(floor.width, floor.height - 1. / 3., &g, cover),
                    Composition::Stack { art: None, .. }
                ));
            }
        }
    }

    #[test]
    fn a_room_too_low_for_any_stack_stays_a_bar() {
        let g = geometry();
        assert!(matches!(
            Composition::for_room(300., 120., &g, true),
            Composition::Bar { .. }
        ));
        assert!(matches!(
            Composition::for_room(600., 300., &g, true),
            Composition::Bar { .. }
        ));
    }
}
