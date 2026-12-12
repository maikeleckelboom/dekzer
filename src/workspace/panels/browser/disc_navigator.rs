//! The disc navigator of a release page: **All Discs** and each of the
//! release's discs as scope choices.
//!
//! **All Discs** is a line of text. Each disc is drawn as one: the printed
//! face of its label from the release's artwork when the library has one, cut to its
//! circle, and otherwise a neutral drawn disc. A release's front cover is
//! never repeated as a disc.
//!
//! One navigator has two presentations of the same choices. Side by side,
//! each disc stands over its number; it is used while every disc fits on one
//! line and no disc has an authored title. Otherwise each disc takes a compact
//! row with a smaller disc, its number, its title and its duration.
//!
//! The browsing scope is marked by a thin ring around its disc and a
//! stronger name, never by a fill; the playing disc keeps the playback tint
//! and marker, so the two read apart.
use crate::{
    browse::browser::{Browser, DiscChoice},
    catalog::discs::Disc,
    playback::playback_indicator::{AncestorPlayback, Playback},
    ui::theme::{Materials, materials, size},
};
use gpui_kit::{
    assets::IconName,
    component::{Icon, h_flex, v_flex},
    prelude::*,
    *,
};
use std::sync::Arc;

/// How the navigator sets out its discs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Presentation {
    /// Discs side by side, each over its number.
    Row,
    /// One compact row for each disc.
    List,
}

/// A disc side by side: well under a quarter of the smallest artwork.
const ROW_DISC: f32 = 40.;
/// The space between discs side by side.
const ROW_GAP: f32 = 14.;
/// A disc in a list row, about the height of its text.
const LIST_DISC: f32 = 22.;
const LIST_ROW: f32 = 30.;
/// The ring that marks the browsing scope and its distance from the disc,
/// side by side and in a row. The ring hangs outside the disc's place, so
/// discs line up with the text by their own edge.
const RING: [(f32, f32); 2] = [(1.5, 2.), (1., 1.5)];
/// The focus outline's room around a choice. It stands outside the column
/// edge, so the first disc and **All Discs** start where the artwork does.
const OUTLINE: f32 = 3.;
/// How far a label scan reaches past the disc's edge on each side.
const LABEL_OVERSCAN: f32 = 0.03;
/// A disc's spindle hole, 15 mm of its 120 mm.
const SPINDLE_HOLE: f32 = 0.125;

/// One disc, ready to draw.
struct Entry {
    choice: DiscChoice,
    disc: Option<Arc<Disc>>,
    playback: Option<Playback>,
}

impl Entry {
    fn spoken(&self) -> String {
        if self.choice.subtitle.is_empty() {
            self.choice.label()
        } else {
            format!("{}, {}", self.choice.label(), self.choice.subtitle)
        }
    }
    fn duration(&self) -> Option<String> {
        let disc = self.disc.as_ref()?;
        (disc.has_known_duration() && disc.duration() > 0.)
            .then(|| library_core::library::clock(disc.duration()))
    }
}

impl Browser {
    /// The release's disc navigator in a column `width` wide, or nothing for
    /// a single disc.
    pub(crate) fn disc_navigator(
        &self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let mut choices = self.disc_choices().into_iter();
        let all = choices.next()?;
        let m = *materials(cx);
        let entries: Vec<Entry> = choices
            .map(|choice| {
                let disc = choice.disc.as_ref().and_then(|id| self.choice_disc(id, cx));
                let playback = disc
                    .as_ref()
                    .and_then(|disc| self.table.read(cx).delegate().disc_playback(disc, cx));
                Entry {
                    choice,
                    disc,
                    playback,
                }
            })
            .collect();
        let count = entries.len();
        let titled = entries.iter().any(|e| !e.choice.subtitle.is_empty());
        let row = count as f32 * ROW_DISC + count.saturating_sub(1) as f32 * ROW_GAP;
        let presentation = if !titled && row <= width {
            Presentation::Row
        } else {
            Presentation::List
        };
        let (edge, ring) = match presentation {
            Presentation::Row => (ROW_DISC, RING[0]),
            Presentation::List => (LIST_DISC, RING[1]),
        };
        let browser = cx.weak_entity();
        let open = move |route: crate::browse::browser::Route| {
            let browser = browser.clone();
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                let route = route.clone();
                let _ = browser.update(cx, |b, cx| b.open_disc_choice(route, w, cx));
            }
        };
        // Give the whole-release scope the same affordance as the disc choices.
        let whole = choice(("disc-choice", 0usize), &all, &m)
            .aria_label(format!("All {count} discs"))
            .group("disc-choice-all")
            .h(px(26.))
            .px(px(6.))
            .gap(px(5.))
            .flex()
            .items_center()
            .when(all.current, |d| d.bg(m.control))
            .hover(|d| d.bg(m.hover))
            .child(
                Icon::new(IconName::Layers)
                    .size(px(size::ICON_SMALL))
                    .text_color(m.text_muted),
            )
            .text_size(px(size::text_small()))
            .child(name(
                "All Discs",
                all.current,
                AncestorPlayback::new(None, false),
                "disc-choice-all",
                &m,
            ))
            .on_click(open(all.route.clone()));
        let items: Vec<AnyElement> = entries
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let group: SharedString = format!("disc-choice-{}", i + 1).into();
                let current = entry.choice.current;
                let playback = AncestorPlayback::new(entry.playback, true);
                let face = entry
                    .disc
                    .as_ref()
                    .and_then(|disc| {
                        disc.cover_query(
                            crate::artwork::cover::View::Disc,
                            self.table.read(cx).delegate().cover_revision(disc.root, cx),
                        )
                    })
                    .and_then(|query| query.disc_label(edge, window, cx).flatten());
                let disc = ringed(disc_face(face, edge, &m), edge, ring, current, &group, &m);
                let description = [
                    entry.duration(),
                    entry.playback.map(|p| p.label().to_owned()),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", ");
                let label = name(entry.choice.label(), current, playback, &group, &m);
                let item = choice(("disc-choice", i + 1), &entry.choice, &m)
                    .aria_label(entry.spoken())
                    .when(!description.is_empty(), |d| d.aria_description(description))
                    .group(group.clone())
                    .on_click(open(entry.choice.route.clone()));
                match presentation {
                    // Keep the printed disc face intact; playback belongs with its label.
                    Presentation::Row => item
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(size::label()))
                        .child(disc)
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(3.))
                                .child(label)
                                .children(playback.marker(cx)),
                        )
                        // An authored title would take the list; a tooltip
                        // here would only repeat the disc's name.
                        .into_any_element(),
                    Presentation::List => {
                        // A title cut short shows itself whole within the
                        // disc's name and title, moving back over the name
                        // and wrapping only when wider, never over the
                        // duration or out of the column.
                        let (title, region) = match entry.choice.subtitle.is_empty() {
                            true => (None, None),
                            false => {
                                let (text, fit) =
                                    crate::ui::tooltips::fitted(entry.choice.subtitle.clone());
                                let region = fit.region();
                                let title = div()
                                    .id(("disc-choice-title", i))
                                    .min_w_0()
                                    .truncate()
                                    .text_color(m.text_faint)
                                    .child(text)
                                    .tooltip(crate::ui::tooltips::when_truncated(fit));
                                (Some(title), Some(region))
                            }
                        };
                        item.flex()
                            .flex_row()
                            .items_center()
                            .h(px(LIST_ROW))
                            .gap(px(size::GAP + 2.))
                            .text_size(px(size::text_small()))
                            .child(disc)
                            .child(
                                h_flex()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(size::GAP))
                                    .children(region)
                                    .child(label)
                                    .children(playback.marker(cx))
                                    .children(title),
                            )
                            .children(entry.duration().map(|duration| {
                                div()
                                    .flex_shrink_0()
                                    .text_color(m.text_faint)
                                    .font_features(crate::ui::theme::number_features())
                                    .child(duration)
                            }))
                            .into_any_element()
                    }
                }
            })
            .collect();
        let line = match presentation {
            Presentation::Row => h_flex().items_start().gap(px(ROW_GAP - 2. * OUTLINE)),
            Presentation::List => v_flex(),
        };
        Some(
            v_flex()
                .id("disc-navigator")
                .role(Role::Group)
                .aria_label("Discs")
                .mx(px(-OUTLINE))
                .gap(px(match presentation {
                    Presentation::Row => 8.,
                    Presentation::List => 2.,
                }))
                .child(div().flex().child(whole))
                .child(line.children(items)),
        )
    }
}

/// A focusable choice of `scope`, with room for its focus outline.
fn choice(id: impl Into<ElementId>, scope: &DiscChoice, m: &Materials) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_selected(scope.current)
        .key_context("PanelIconButton")
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .p(px(OUTLINE - 1.))
        .rounded(px(size::radius()))
        .border_1()
        .border_color(transparent_black())
        .focus_visible(|d| d.border_color(m.focus_line()))
}

/// A choice's name: full strength while it is the scope, quieter otherwise
/// and brightening under the pointer.
fn name(
    text: impl Into<SharedString>,
    current: bool,
    playback: AncestorPlayback,
    group: &str,
    m: &Materials,
) -> Div {
    let color = if current { m.text } else { m.text_muted };
    let hover = playback.title_color(m.text, m.accent);
    // Tabular figures keep CD 1 and CD 2 the same width, so the titles
    // beside them line up.
    div()
        .flex_shrink_0()
        .font_features(crate::ui::theme::number_features())
        .font_weight(if current {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(playback.title_color(color, m.accent))
        .group_hover(group.to_owned(), move |s| s.text_color(hover))
        .child(text.into())
}

/// A disc `edge` across inside the ring that marks the scope, `ring` being
/// its width and distance. Every disc keeps the ring's room outside its own
/// place, so choosing one moves nothing.
fn ringed(
    face: Div,
    edge: f32,
    (width, gap): (f32, f32),
    current: bool,
    group: &str,
    m: &Materials,
) -> Div {
    let outer = edge + 2. * (width + gap);
    let ring = if current {
        m.text.opacity(0.72)
    } else {
        transparent_black()
    };
    div()
        .size(px(outer))
        .flex_shrink_0()
        .m(px(-(width + gap)))
        .rounded_full()
        .border(px(width))
        .border_color(ring)
        .when(!current, |d| {
            d.group_hover(group.to_owned(), |s| {
                s.border_color(m.text_faint.opacity(0.3))
            })
        })
        .flex()
        .items_center()
        .justify_center()
        .child(face)
}

/// The printed face of a disc cut to its circle, or a neutral drawn disc: a
/// quiet surface with a hairline rim around a small hub.
fn disc_face(face: Option<Arc<RenderImage>>, edge: f32, m: &Materials) -> Div {
    let rim = div()
        .absolute()
        .inset_0()
        .rounded_full()
        .border_1()
        .border_color(m.text.opacity(0.1));
    let disc = div()
        .relative()
        .size(px(edge))
        .flex_shrink_0()
        .rounded_full()
        .overflow_hidden();
    match face {
        // Label scans stand on the scanner's white: a slight overscan keeps
        // that white off the edge, and the spindle hole shows the page
        // through, as a disc does.
        Some(image) => {
            let over = (edge * LABEL_OVERSCAN).round().max(1.);
            let hole = (edge * SPINDLE_HOLE).round().max(2.);
            disc.child(
                img(image)
                    .absolute()
                    .left(px(-over))
                    .top(px(-over))
                    .size(px(edge + 2. * over))
                    .object_fit(ObjectFit::Cover),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(hole)).rounded_full().bg(m.canvas)),
            )
            .child(rim)
        }
        None => {
            let hub = (edge * 0.3).round();
            disc.bg(m.placeholder())
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(hub))
                        .rounded_full()
                        .border_1()
                        .border_color(m.text_faint.opacity(0.35))
                        .bg(m.canvas),
                )
                .child(rim)
        }
    }
}
