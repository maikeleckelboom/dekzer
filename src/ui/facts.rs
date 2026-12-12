//! Short facts set side by side, such as a count, a duration and a size.
//!
//! By default facts are separated by composition, not punctuation: the space
//! between them, their alignment and their weight already say where one
//! ends. A line of secondary text that reads as a sentence of names, such as
//! an artist and a year beneath a title, opts into a [`separator`]: a small
//! round mark drawn, not typed, and centered on the lowercase letters it
//! stands between. Technical facts, statistics and table cells stay plain.
//!
//! When a run is too wide, its facts give way with an ellipsis in proportion
//! to their length, so a long name yields before a short count or year. A
//! separator belongs to the fact after it, so a fact that steps aside, or
//! starts a new line, never leaves one behind; a fact compressed past
//! recognition steps aside with its separator. Text that has to say the same
//! thing in one string, such as an accessible name, joins the facts with
//! commas.
use crate::ui::theme::size;
use gpui_kit::{component::h_flex, prelude::*, *};

/// A count with thousands separators, as the interface writes every count.
pub fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The space between adjacent facts, a little wider than a word space so a
/// run reads as separate items at every type size.
pub fn gap() -> f32 {
    (0.8 * size::text_small()).round()
}

/// The space on each side of a separator, and its diameter, for type of
/// `text_size`. A little larger than a middle dot, so it holds its own
/// beside secondary text, and set closer than [`gap`] on each side, since
/// the mark itself already parts the facts.
fn separator_geometry(text_size: f32) -> (f32, f32) {
    (0.34 * text_size, 0.24 * text_size)
}

/// The width a [`separator`] takes between two facts in type of
/// `text_size`.
pub fn separator_width(text_size: f32) -> f32 {
    let (side, diameter) = separator_geometry(text_size);
    2. * side + diameter
}

/// How much quieter a separator is than the text it parts.
const SEPARATOR_OPACITY: f32 = 0.62;

/// A round separator between two facts in type of `text_size`, in the
/// color of the text around it. It sits on the middle of the lowercase
/// letters, as a bullet does, rather than on the middle of the line box,
/// and its diameter and position snap to whole device pixels so it stays
/// round and evenly weighted at every display scale. Place it inside a
/// row that centers its items, as [`Facts::run`] does.
pub fn separator(text_size: f32) -> Div {
    let diameter = separator_geometry(text_size).1;
    div()
        .flex_shrink_0()
        .w(px(separator_width(text_size)))
        .h(px(diameter.ceil()))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| paint_separator(bounds, diameter, window),
            )
            .size_full(),
        )
}

fn paint_separator(bounds: Bounds<Pixels>, diameter: f32, window: &mut Window) {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let color = style.color.opacity(style.color.a * SEPARATOR_OPACITY);
    let text = window.text_system();
    let font = text.resolve_font(&style.font());
    let ascent = text.ascent(font, font_size);
    let descent = text.descent(font, font_size).abs();
    let x_height = text.x_height(font, font_size);
    // The row centers the line box on this element, and a line box
    // centers ascent and descent, so the baseline lies half their
    // difference below. The mark centers on the x-height above it.
    let center = point(
        bounds.center().x,
        bounds.center().y + (ascent - descent) / 2. - x_height / 2.,
    );
    let scale = window.scale_factor();
    let side = (diameter * scale).round().max(2.);
    let snap = |at: Pixels| px((f32::from(at) * scale - side / 2.).round() / scale);
    let edge = px(side / scale);
    window.paint_quad(
        fill(
            Bounds::new(point(snap(center.x), snap(center.y)), size(edge, edge)),
            color,
        )
        .corner_radii(edge / 2.),
    );
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    facts: Vec<String>,
    /// The type size of an opted-in separator.
    separator: Option<f32>,
}

impl Facts {
    pub fn new(facts: impl IntoIterator<Item = String>) -> Self {
        Self {
            facts: facts.into_iter().filter(|fact| !fact.is_empty()).collect(),
            separator: None,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }
    pub fn push(&mut self, fact: impl Into<String>) {
        let fact = fact.into();
        if !fact.is_empty() {
            self.facts.push(fact);
        }
    }
    pub fn extend(&mut self, other: Facts) {
        self.facts.extend(other.facts);
    }
    /// Parts the facts with a [`separator`] sized for type of `text_size`,
    /// the size the caller sets on the run, instead of space alone.
    pub fn separated(mut self, text_size: f32) -> Self {
        self.separator = Some(text_size);
        self
    }
    /// The facts as one phrase for an accessible name or a tooltip.
    pub fn spoken(&self) -> String {
        self.facts.join(", ")
    }
    /// The facts on one line. Style the text on the returned element; each
    /// fact inherits it.
    pub fn run(self) -> Div {
        let Some(text_size) = self.separator else {
            return h_flex()
                .min_w_0()
                .overflow_hidden()
                .gap(px(gap()))
                .children(
                    self.facts
                        .into_iter()
                        .map(|fact| div().min_w_0().truncate().child(fact)),
                );
        };
        h_flex()
            .min_w_0()
            .overflow_hidden()
            .children(self.facts.into_iter().enumerate().map(move |(i, fact)| {
                if i == 0 {
                    let fact = div().min_w_0().truncate().child(fact);
                    fact.into_any_element()
                } else {
                    // The separator leads its fact and shares its fate.
                    let (text, fit) = crate::ui::tooltips::fitted(fact);
                    Yielding {
                        group: h_flex()
                            .min_w_0()
                            .overflow_hidden()
                            .child(separator(text_size))
                            .child(div().min_w_0().truncate().child(text))
                            .into_any_element(),
                        fit,
                        least: px(separator_width(text_size) + YIELD_EMS * text_size),
                    }
                    .into_any_element()
                }
            }))
    }
    /// The facts wrapping onto further lines between facts when the run is
    /// too wide. Lines keep the same spacing as the facts within them, and
    /// only a fact wider than the whole run gives way with an ellipsis.
    ///
    /// Separated facts each lead with their separator, and the lines are
    /// set one separator to the left inside a clipping edge, so the
    /// separator of a fact that starts a line falls outside it.
    pub fn wrap(self) -> Div {
        let Some(text_size) = self.separator else {
            return div()
                .flex()
                .flex_row()
                .flex_wrap()
                .min_w_0()
                .gap_x(px(gap()))
                .children(self.facts.into_iter().map(|fact| {
                    div()
                        .flex_shrink_0()
                        .max_w_full()
                        .min_w_0()
                        .truncate()
                        .child(fact)
                }));
        };
        let lead = separator_width(text_size);
        gpui_kit::component::v_flex()
            .min_w_0()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .min_w_0()
                    .ml(px(-lead))
                    .children(self.facts.into_iter().map(move |fact| {
                        h_flex()
                            .flex_shrink_0()
                            .max_w_full()
                            .min_w_0()
                            .child(separator(text_size))
                            .child(div().min_w_0().truncate().child(fact))
                    })),
            )
    }
}

/// The least of a cut-short fact, in ems, worth showing beside its
/// separator: a letter or two and the ellipsis.
const YIELD_EMS: f32 = 2.;

/// A separator and its fact in a compressed run. It keeps its place in the
/// layout, but is drawn only while the fact is whole or still shows a
/// recognizable part beside the separator; narrower than that, the pair
/// steps aside together, so a separator never stands alone or before a
/// sliver of an ellipsis.
struct Yielding {
    group: AnyElement,
    fit: crate::ui::tooltips::Fit,
    least: Pixels,
}

impl Element for Yielding {
    type RequestLayoutState = ();
    type PrepaintState = bool;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.group.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let shown = shown(self.fit.truncated(), bounds.size.width, self.least);
        if shown {
            self.group.prepaint(window, cx);
        }
        shown
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        shown: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if *shown {
            self.group.paint(window, cx);
        }
    }
}

/// Whether a separated fact `width` wide is drawn: whole, or cut short with
/// at least `least` for its separator and what remains of it.
fn shown(truncated: bool, width: Pixels, least: Pixels) -> bool {
    !truncated || width >= least
}

#[cfg(test)]
mod tests {
    use super::Facts;

    #[test]
    fn empty_facts_are_left_out_and_spoken_facts_read_as_a_list() {
        let mut facts = Facts::new(["2 discs".to_owned(), String::new(), "23 tracks".to_owned()]);
        facts.push("");
        facts.push("0:51");
        assert_eq!(facts.spoken(), "2 discs, 23 tracks, 0:51");
        assert!(Facts::new([String::new()]).is_empty());
    }

    #[test]
    fn a_separator_steps_aside_with_a_fact_too_cut_short_to_read() {
        use gpui_kit::px;
        let least = px(super::separator_width(13.) + super::YIELD_EMS * 13.);
        // A whole fact is drawn however short it is.
        assert!(super::shown(false, px(12.), least));
        // A cut-short fact keeps its separator while a part of it reads.
        assert!(super::shown(true, least, least));
        assert!(super::shown(true, least + px(40.), least));
        // Below that the pair steps aside, down to nothing at all.
        assert!(!super::shown(true, least - px(1.), least));
        assert!(!super::shown(true, px(0.), least));
    }

    #[test]
    fn separators_change_the_presentation_but_not_the_spoken_facts() {
        let plain = Facts::new(["Artist".to_owned(), "1998".to_owned()]);
        let separated = plain.clone().separated(13.);
        assert_ne!(plain, separated);
        assert_eq!(plain.spoken(), separated.spoken());
        assert_eq!(separated.spoken(), "Artist, 1998");
    }
}
