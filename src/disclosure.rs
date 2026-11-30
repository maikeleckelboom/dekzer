//! The expand and collapse control shared by Library section headings, the
//! Locations tree and the Music Browser Tree. Each surface places it where
//! its composition needs it; its size, chevron, materials, accessibility and
//! event handling are the same everywhere.
use crate::row_icon_button;
use gpui_kit::{IntoElement, assets::IconName, prelude::*, *};
use std::{cell::RefCell, collections::HashMap, hash::Hash, rc::Rc};

gpui_kit::actions!(disclosure, [ActivateDisclosure]);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", ActivateDisclosure, Some("Disclosure")),
        KeyBinding::new("space", ActivateDisclosure, Some("Disclosure")),
    ]);
}

/// Kit's virtual lists give row wrappers positional IDs. Keep the focus handle
/// keyed by item across a reorder while the rendered control owns it. Dead
/// entries are collected after each group of new keys.
pub(crate) struct VirtualFocus<K> {
    handles: RefCell<HashMap<K, WeakFocusHandle>>,
    insertions: std::cell::Cell<usize>,
}

impl<K> Default for VirtualFocus<K> {
    fn default() -> Self {
        Self {
            handles: Default::default(),
            insertions: Default::default(),
        }
    }
}

impl<K: Eq + Hash> VirtualFocus<K> {
    pub fn handle(&self, key: K, cx: &App) -> FocusHandle {
        let mut handles = self.handles.borrow_mut();
        if let Some(handle) = handles.get(&key).and_then(WeakFocusHandle::upgrade) {
            return handle;
        }
        let count = self.insertions.get() + 1;
        if count == 128 {
            handles.retain(|_, handle| handle.upgrade().is_some());
            self.insertions.set(0);
        } else {
            self.insertions.set(count);
        }
        let handle = cx.focus_handle().tab_stop(true);
        handles.insert(key, handle.downgrade());
        handle
    }
}

type Toggle = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

/// A chevron that expands or collapses `subject` and does nothing else: its
/// press never reaches the row around it, so a row that navigates or
/// selects on click keeps doing so everywhere but here.
#[derive(IntoElement)]
pub struct Disclosure {
    id: ElementId,
    open: bool,
    subject: SharedString,
    disabled: bool,
    focus: Option<FocusHandle>,
    on_toggle: Option<Toggle>,
    reveal: Option<SharedString>,
}

impl Disclosure {
    pub fn new(id: impl Into<ElementId>, open: bool, subject: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            open,
            subject: subject.into(),
            disabled: false,
            focus: None,
            on_toggle: None,
            reveal: None,
        }
    }

    /// While open, shows the disclosure only under the pointer anywhere in
    /// `group`, or with keyboard focus. Closed, it always shows, so a
    /// collapsed branch says so. Its space stays reserved either way.
    pub fn reveal_in(mut self, group: impl Into<SharedString>) -> Self {
        self.reveal = Some(group.into());
        self
    }

    /// Shows the state without accepting input, such as for a branch that
    /// is unavailable. The row around it shows why.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn track_focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    pub fn on_toggle(mut self, toggle: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(toggle));
        self
    }

    /// The empty space of an item that cannot expand, so its icon and label
    /// line up with those of items that can.
    pub fn slot() -> Div {
        div().size(px(row_icon_button::SIZE)).flex_shrink_0()
    }
}

impl RenderOnce for Disclosure {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (action, icon) = if self.open {
            ("Collapse", IconName::ChevronDown)
        } else {
            ("Expand", IconName::ChevronRight)
        };
        let interactive = !self.disabled && self.on_toggle.is_some();
        row_icon_button::new(
            self.id,
            format!("{action} {}", self.subject),
            icon,
            interactive,
            cx,
        )
        .aria_expanded(self.open)
        .when_some(self.reveal.filter(|_| self.open), |d, group| {
            d.invisible()
                .group_hover(group, |d| d.visible())
                .focus_visible(|d| d.visible())
        })
        .when(interactive, |d| {
            d.key_context("Disclosure")
                .when_some(self.focus, |d, focus| d.track_focus(&focus))
        })
        .when_some(self.on_toggle.filter(|_| interactive), |d, toggle| {
            let click = toggle.clone();
            d.on_action(move |_: &ActivateDisclosure, window, cx| toggle(window, cx))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    click(window, cx);
                })
        })
    }
}

#[cfg(test)]
mod tests;
