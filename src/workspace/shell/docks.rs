//! The workspace layout owns panel membership in the center and both sidebars.
use super::*;

/// The regions in reading order.
pub(super) const REGIONS: [DockPlacement; 3] = [
    DockPlacement::Left,
    DockPlacement::Center,
    DockPlacement::Right,
];

impl Shell {
    /// The layout of one region, if the workspace has it.
    pub(super) fn tree(&self, region: DockPlacement, cx: &App) -> Option<PaneTree> {
        self.dock.read(cx).layout(region).cloned()
    }

    /// The region holding a layout node.
    pub(super) fn region_of_node(&self, node: NodeId, cx: &App) -> Option<DockPlacement> {
        let dock = self.dock.read(cx);
        REGIONS
            .into_iter()
            .find(|r| dock.layout(*r).is_some_and(|t| t.find_node(node).is_some()))
    }

    /// The region holding a pane.
    pub(super) fn region_of(&self, panel: &Entity<Panel>, cx: &App) -> Option<DockPlacement> {
        let id = Self::panel_id(panel);
        let dock = self.dock.read(cx);
        REGIONS.into_iter().find(|r| {
            dock.layout(*r)
                .is_some_and(|t| t.find_panel_node(id).is_some())
        })
    }

    pub(super) fn sync_panel_display(&self, cx: &mut Context<Self>) {
        let dock = self.dock.read(cx);
        let mut groups = Vec::new();
        for region in REGIONS {
            let Some(tree) = dock.layout(region) else {
                continue;
            };
            let shown = region == DockPlacement::Center || dock.is_dock_shown(region);
            tree.root().walk(&mut |node| {
                if let PaneRef::Tabs { panels, active_ix } = node.kind() {
                    groups.push((shown, panels.to_vec(), active_ix));
                }
            });
        }
        // A shown Player panel presents the player; otherwise the window's
        // foot does, so the transport is always reachable.
        let mut player_shown = false;
        let mut activity_shown = false;
        for (shown, panels, active_ix) in groups {
            for (ix, id) in panels.iter().enumerate() {
                if let Some(t) = self.panels.get(id) {
                    let presented =
                        self.window_visible && !self.dock_covered && shown && ix == active_ix;
                    let kind = t.panel.read(cx).kind;
                    player_shown |= presented && kind == PanelKind::Player;
                    activity_shown |= presented && kind == PanelKind::Preparation;
                    t.panel.update(cx, |p, cx| p.set_presented(presented, cx));
                }
            }
        }
        self.services
            .player
            .update(cx, |p, cx| p.set_docked(player_shown, cx));
        self.activity_shown.set(activity_shown);
        // The panes along the top edge are the window's caption.
        let dock = self.dock.read(cx);
        let empty = |side| dock.is_dock_shown(side) && dock.is_empty(side, cx);
        let empty_docks = [empty(DockPlacement::Left), empty(DockPlacement::Right)];
        let center_empty = dock.is_empty(DockPlacement::Center, cx);
        let top = self.top_row(cx);
        if self.skin.set_layout(top, center_empty, empty_docks) {
            // Headers read the layout from the skin, not from an entity, so
            // every one of them draws again.
            cx.refresh_windows();
        }
        cx.notify();
        self.dock.update(cx, |_, cx| cx.notify());
    }

    /// A dock whose last panel left closes, so no blank column remains; the
    /// next panel that opens there shows it again. A dock the listener shows
    /// empty stays, offering panels to open there.
    pub(super) fn close_empty_docks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (ix, side) in [DockPlacement::Left, DockPlacement::Right]
            .into_iter()
            .enumerate()
        {
            let dock = self.dock.read(cx);
            let populated = dock.layout(side).is_some_and(|t| t.panels().count() > 0);
            if self.docks_populated[ix] && !populated && dock.is_dock_open(side) {
                self.dock
                    .update(cx, |d, cx| d.toggle_dock(side, window, cx));
            }
            self.docks_populated[ix] = populated;
        }
    }

    /// Show or hide one dock. Its composition, sizes and active tabs stay as
    /// they are while it is hidden. A dock that holds nothing shows empty and
    /// offers panels to open there; nothing is created behind the listener's
    /// back.
    pub(super) fn toggle_dock(
        &mut self,
        side: DockPlacement,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_settings(w, cx);
        let edit = self.begin_layout(cx);
        self.dock.update(cx, |dock, cx| {
            if dock.has_dock(side) {
                dock.toggle_dock(side, w, cx);
            } else {
                let width = match side {
                    DockPlacement::Left => LEADING_WIDTH,
                    DockPlacement::Right => TRAILING_WIDTH,
                    _ => return,
                };
                dock.set_dock(side, DockLayout::tabs(), w, cx);
                dock.set_dock_size(side, px(width), w, cx);
            }
        });
        self.finish_layout("Toggle Sidebar", edit, cx);
        self.sync_panel_display(cx);
        if !self.dock.read(cx).is_dock_shown(side)
            && let Some(b) = self.browser(cx)
        {
            b.read(cx).list_focus(cx).focus(w, cx);
        }
    }

    /// Make sure the region holding `pane` is on screen.
    pub(super) fn show_region_of(
        &mut self,
        panel: &Entity<Panel>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(side) = self.region_of(panel, cx)
            && side != DockPlacement::Center
            && !self.dock.read(cx).is_dock_shown(side)
        {
            self.dock.update(cx, |d, cx| d.toggle_dock(side, w, cx));
        }
        panel.update(cx, |p, cx| p.reveal_in(self.dock_scroll.clone(), cx));
    }

    /// A dock's button in a corner of the window. A dock shown empty counts
    /// as shown; one folded away while the window is too narrow does not,
    /// and showing it lets the other sidebar give way instead.
    pub(super) fn dock_button(
        &self,
        side: DockPlacement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let shown = self.dock.read(cx).is_dock_shown(side);
        let (id, icon, direction, action): (_, _, _, &dyn Action) = match side {
            DockPlacement::Left => ("toggle-left", IconName::PanelLeft, "Left", &ToggleLeftDock),
            DockPlacement::Right => (
                "toggle-right",
                IconName::PanelRight,
                "Right",
                &ToggleRightDock,
            ),
            _ => unreachable!("only the docks have corner buttons"),
        };
        let verb = if shown { "Hide" } else { "Show" };
        let label = format!("{verb} {direction} Dock");
        let m = *materials(cx);
        Button::new(id)
            .ghost()
            .toggled(shown)
            .size(px(crate::ui::theme::metrics().icon_button))
            .icon(
                Icon::new(icon)
                    .size(px(crate::ui::theme::size::ICON))
                    .text_color(if shown { m.text } else { m.text_muted }),
            )
            .tooltip_with_action(label.clone(), action, Some("Dekzer"))
            .accessibility_label(label)
            .on_click(cx.listener(move |s, _, w, cx| s.toggle_dock(side, w, cx)))
    }
}
