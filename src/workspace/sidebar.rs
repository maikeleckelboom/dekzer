//! Sidebar visibility and the queue's sidebar. The dock owns pane lifetimes,
//! geometry, dividers and drag targets.
use super::*;

impl Workspace {
    pub(super) fn sidebar_hidden(&self, side: Home) -> bool {
        match side {
            Home::Leading => self.left_hidden,
            Home::Trailing => self.right_hidden,
            Home::Main => false,
        }
    }
    pub(super) fn sync_panel_display(&self, cx: &mut Context<Self>) {
        // Mixed tab groups belong to the customized content area. Keep those tabs reachable.
        let tree = self.center(cx);
        tree.root().walk(&mut |node| {
            let PaneRef::Tabs { panels, active_ix } = node.kind() else {
                return;
            };
            let side = panels
                .first()
                .and_then(|id| self.panes.get(id))
                .map(|t| t.pane.read(cx).ty.home);
            let hidden = side.is_some_and(|side| {
                self.sidebar_hidden(side)
                    && panels.iter().all(|id| {
                        self.panes
                            .get(id)
                            .is_some_and(|t| t.pane.read(cx).ty.home == side)
                    })
            });
            for (ix, id) in panels.iter().enumerate() {
                if let Some(t) = self.panes.get(id) {
                    let presented =
                        self.window_visible && !self.dock_covered && !hidden && ix == active_ix;
                    t.pane
                        .update(cx, |p, cx| p.sync_display(hidden, presented, cx));
                }
            }
        });
        cx.notify();
        self.dock.update(cx, |_, cx| cx.notify());
    }
    // A custom layout may place Queue among browsers or visualizers. In
    // that case the control acts on Queue alone, preserving its companions.
    pub(super) fn queue_group(&self, cx: &App) -> Option<(Entity<Pane>, bool, bool)> {
        let pane = self.pane_of_type(&panels::queue::QUEUE, cx)?;
        let id = Self::panel_id(&pane);
        let tree = self.center(cx);
        let node = tree.find_node(tree.find_panel_node(id)?)?;
        let PaneRef::Tabs { panels, active_ix } = node.kind() else {
            return None;
        };
        let sidebar = panels.iter().all(|id| {
            self.panes
                .get(id)
                .is_some_and(|p| p.pane.read(cx).ty.home == Home::Trailing)
        });
        Some((pane, sidebar, panels.get(active_ix) == Some(&id)))
    }

    pub(super) fn toggle_queue(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.queue_group(cx) {
            Some((_, true, _)) => self.toggle_sidebar(Home::Trailing, w, cx),
            Some((pane, false, true)) => self.close_pane(&pane, w, cx),
            Some((pane, false, false)) => self.reveal(&pane, w, cx),
            None => {
                self.open_panel(&panels::queue::QUEUE, None, w, cx);
            }
        }
    }

    pub(super) fn toggle_sidebar(&mut self, side: Home, w: &mut Window, cx: &mut Context<Self>) {
        match side {
            Home::Leading => self.left_hidden = !self.left_hidden,
            Home::Trailing => self.right_hidden = !self.right_hidden,
            Home::Main => return,
        }
        self.sync_panel_display(cx);
        if self.sidebar_hidden(side)
            && let Some(b) = self.browser(cx)
        {
            b.read(cx).list_focus(cx).focus(w, cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }
    /// The Library sidebar's button, at the title bar's leading edge. It
    /// says what pressing it will do.
    pub(super) fn sidebar_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = !self.sidebar_hidden(Home::Leading);
        let label = if shown {
            "Hide left sidebar"
        } else {
            "Show left sidebar"
        };
        let m = *materials(cx);
        div().occlude().child(
            Button::new("toggle-left")
                .ghost()
                .small()
                .icon(Icon::new(IconName::PanelLeft).text_color(if shown {
                    m.text
                } else {
                    m.text_muted
                }))
                .accessibility_label(label)
                .tooltip(format!("{label} · Ctrl+Alt+Left"))
                .on_click(cx.listener(|s, _, w, cx| s.toggle_sidebar(Home::Leading, w, cx))),
        )
    }
}
