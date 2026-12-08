//! Short facts set side by side, such as a count, a duration and a size.
//!
//! Facts are separated by composition, not punctuation: the space between
//! them, their alignment and their weight already say where one ends. When a
//! run is too wide, its facts give way with an ellipsis in proportion to
//! their length, so a long name yields before a short count or year. Text
//! that has to say the same thing in one string, such as an accessible name,
//! joins the facts with commas.
use crate::theme::size;
use gpui_kit::{component::h_flex, prelude::*, *};

/// The space between adjacent facts, a little wider than a word space so a
/// run reads as separate items at every type size.
pub fn gap() -> f32 {
    (0.8 * size::text_small()).round()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts(Vec<String>);

impl Facts {
    pub fn new(facts: impl IntoIterator<Item = String>) -> Self {
        Self(facts.into_iter().filter(|fact| !fact.is_empty()).collect())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn push(&mut self, fact: impl Into<String>) {
        let fact = fact.into();
        if !fact.is_empty() {
            self.0.push(fact);
        }
    }
    pub fn extend(&mut self, other: Facts) {
        self.0.extend(other.0);
    }
    /// The facts as one phrase for an accessible name or a tooltip.
    pub fn spoken(&self) -> String {
        self.0.join(", ")
    }
    /// The facts set apart by space on one line. Style the text on the
    /// returned element; each fact inherits it.
    pub fn run(self) -> Div {
        h_flex()
            .min_w_0()
            .overflow_hidden()
            .gap(px(gap()))
            .children(
                self.0
                    .into_iter()
                    .map(|fact| div().min_w_0().truncate().child(fact)),
            )
    }
    /// The facts set apart by space, wrapping onto further lines between
    /// facts when the run is too wide. Lines keep the same spacing as the
    /// facts within them, and only a fact wider than the whole run gives
    /// way with an ellipsis.
    pub fn wrap(self) -> Div {
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .min_w_0()
            .gap_x(px(gap()))
            .children(self.0.into_iter().map(|fact| {
                div()
                    .flex_shrink_0()
                    .max_w_full()
                    .min_w_0()
                    .truncate()
                    .child(fact)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::Facts;

    #[test]
    fn empty_facts_are_left_out_and_spoken_facts_read_as_a_list() {
        let mut facts = Facts::new(["2 CDs".to_owned(), String::new(), "23 tracks".to_owned()]);
        facts.push("");
        facts.push("0:51");
        assert_eq!(facts.spoken(), "2 CDs, 23 tracks, 0:51");
        assert!(Facts::new([String::new()]).is_empty());
    }
}
