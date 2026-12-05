//! Where panels are: the leading and trailing sidebars are docks of their
//! own beside the main area, and a panel belongs to the region the layout
//! places it in. Its type's [`Home`] only says where it opens when nothing
//! else decides. Hiding a sidebar closes its dock and nothing else, so a
//! panel moved into the main area stays there whatever its type.
use super::*;

/// The regions in reading order.
pub(super) const REGIONS: [DockPlacement; 3] = [
    DockPlacement::Left,
    DockPlacement::Center,
    DockPlacement::Right,
];

/// The region a type opens in when nothing else decides.
pub(super) fn region_of_home(home: Home) -> DockPlacement {
    match home {
        Home::Leading => DockPlacement::Left,
        Home::Main => DockPlacement::Center,
        Home::Trailing => DockPlacement::Right,
    }
}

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
    pub(super) fn region_of(&self, pane: &Entity<Panel>, cx: &App) -> Option<DockPlacement> {
        let id = Self::panel_id(pane);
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
            let shown = region == DockPlacement::Center || dock.is_dock_open(region);
            tree.root().walk(&mut |node| {
                if let PaneRef::Tabs { panels, active_ix } = node.kind() {
                    groups.push((shown, panels.to_vec(), active_ix));
                }
            });
        }
        for (shown, panels, active_ix) in groups {
            for (ix, id) in panels.iter().enumerate() {
                if let Some(t) = self.panes.get(id) {
                    let presented =
                        self.window_visible && !self.dock_covered && shown && ix == active_ix;
                    t.pane.update(cx, |p, cx| p.set_presented(presented, cx));
                }
            }
        }
        // Docked panes rest on the chrome surface; the panes along the top
        // edge are the window's caption.
        let mut docked = std::collections::HashSet::new();
        let dock = self.dock.read(cx);
        for side in [DockPlacement::Left, DockPlacement::Right] {
            if let Some(tree) = dock.layout(side) {
                docked.extend(tree.node_ids());
            }
        }
        let empty = |side| dock.is_dock_open(side) && dock.is_empty(side, cx);
        let empty_docks = [empty(DockPlacement::Left), empty(DockPlacement::Right)];
        let center_empty = dock.is_empty(DockPlacement::Center, cx);
        let top = self.top_row(cx);
        if self.skin.set_layout(docked, top, center_empty, empty_docks) {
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

    /// The first available panel at home on this side. A singleton the
    /// listener placed elsewhere belongs to that region.
    fn dock_default(&self, side: DockPlacement, cx: &App) -> Option<&'static PanelType> {
        panels::TYPES.iter().copied().find(|ty| {
            region_of_home(ty.home) == side
                && (ty.instances == Instances::Multiple || !self.is_open(ty, cx))
        })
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
        // A layout without this dock at all gets it with its home panel.
        if !self.dock.read(cx).has_dock(side) {
            if let Some(ty) = self.dock_default(side, cx) {
                let place = self.home_of(ty, cx);
                self.open_panel(ty, place, w, cx);
            }
            return;
        }
        self.dock.update(cx, |d, cx| d.toggle_dock(side, w, cx));
        self.sync_panel_display(cx);
        if !self.dock.read(cx).is_dock_open(side)
            && let Some(b) = self.browser(cx)
        {
            b.read(cx).list_focus(cx).focus(w, cx);
        }
    }

    /// Make sure the region holding `pane` is on screen.
    pub(super) fn show_region_of(
        &mut self,
        pane: &Entity<Panel>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(side) = self.region_of(pane, cx)
            && side != DockPlacement::Center
            && !self.dock.read(cx).is_dock_open(side)
        {
            self.dock.update(cx, |d, cx| d.toggle_dock(side, w, cx));
        }
        pane.update(cx, |p, cx| p.reveal_in(self.dock_scroll.clone(), cx));
    }

    /// A dock's button in a corner of the window. A dock shown empty counts
    /// as shown.
    pub(super) fn dock_button(
        &self,
        side: DockPlacement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let shown = self.dock.read(cx).is_dock_open(side);
        let (id, icon, direction, key) = match side {
            DockPlacement::Left => ("toggle-left", IconName::PanelLeft, "Left", "Left"),
            DockPlacement::Right => ("toggle-right", IconName::PanelRight, "Right", "Right"),
            _ => unreachable!("only the docks have corner buttons"),
        };
        let verb = if shown { "Hide" } else { "Show" };
        let label = format!("{verb} {direction} Dock");
        let m = *materials(cx);
        Button::new(id)
            .ghost()
            .toggled(shown)
            .size(px(crate::theme::metrics().icon_button))
            .icon(
                Icon::new(icon)
                    .size(px(crate::theme::size::ICON))
                    .text_color(if shown { m.text } else { m.text_muted }),
            )
            .tooltip(format!("{label} · Ctrl+Alt+{key}"))
            .accessibility_label(label)
            .on_click(cx.listener(move |s, _, w, cx| s.toggle_dock(side, w, cx)))
    }
}

/// A layout written before the sidebars were docks of their own kept them
/// as the outer columns of the main area. A column whose every panel opens
/// in that sidebar becomes the sidebar, shown or hidden as it was; a column
/// that mixes in content panels stays in the main area, where it was always
/// visible.
pub(super) fn docks_from_columns(
    mut layout: DockAreaState,
    left_hidden: bool,
    right_hidden: bool,
) -> DockAreaState {
    use gpui_kit::component::dock::{DockState, PanelInfo, PanelState};
    fn homes(state: &PanelState, out: &mut Vec<Option<Home>>) {
        match &state.info {
            PanelInfo::Panel(_) => out.push(
                panels::TYPES
                    .iter()
                    .find(|t| t.key == state.panel_name)
                    .map(|t| t.home),
            ),
            _ => state.children.iter().for_each(|c| homes(c, out)),
        }
    }
    let belongs = |state: &PanelState, home: Home| {
        let mut found = Vec::new();
        homes(state, &mut found);
        !found.is_empty() && found.iter().all(|h| *h == Some(home))
    };
    let center = &mut layout.center;
    let horizontal = matches!(center.info, PanelInfo::Stack { axis: 0, .. });
    if horizontal && center.children.len() >= 2 {
        let mut sizes = center.info.sizes().cloned().unwrap_or_default();
        sizes.resize(center.children.len(), px(0.));
        let size = |s: Pixels, default: f32| if s > px(0.) { s } else { px(default) };
        if belongs(&center.children[0], Home::Leading) {
            let column = center.children.remove(0);
            let width = size(sizes.remove(0), LEADING_WIDTH);
            layout.left_dock = Some(DockState::new(
                column,
                DockPlacement::Left,
                width,
                !left_hidden,
            ));
        }
        if center.children.len() >= 2
            && belongs(center.children.last().expect("two columns"), Home::Trailing)
        {
            let column = center.children.pop().expect("two columns");
            let width = size(sizes.pop().unwrap_or_default(), TRAILING_WIDTH);
            layout.right_dock = Some(DockState::new(
                column,
                DockPlacement::Right,
                width,
                !right_hidden,
            ));
        }
        center.info = PanelInfo::stack(sizes, Axis::Horizontal);
    }
    layout.version = Some(LAYOUT_VERSION);
    layout
}

#[cfg(test)]
mod tests {
    // Named rather than globbed: the workspace's glob brings GPUI's own
    // `test` attribute, which would shadow the standard one here.
    use super::{LAYOUT_VERSION, docks_from_columns};
    use gpui::{Axis, px};
    use gpui_kit::component::dock::{DockAreaState, PanelInfo, PanelState};

    fn panel(key: &str, id: u64) -> PanelState {
        let mut state = PanelState::new(key);
        state.info = PanelInfo::panel(serde_json::json!({ "id": id }));
        state
    }
    fn tabs(children: Vec<PanelState>) -> PanelState {
        PanelState {
            panel_name: "TabPanel".into(),
            children,
            info: PanelInfo::tabs(0),
        }
    }
    fn columns(children: Vec<PanelState>, sizes: Vec<f32>) -> DockAreaState {
        DockAreaState {
            version: Some(3),
            center: PanelState {
                panel_name: "StackPanel".into(),
                children,
                info: PanelInfo::stack(sizes.into_iter().map(px).collect(), Axis::Horizontal),
            },
            ..Default::default()
        }
    }

    #[test]
    fn sidebar_columns_of_an_earlier_layout_become_sidebars() {
        let layout = columns(
            vec![
                tabs(vec![
                    panel("dekzer.library", 1),
                    panel("dekzer.locations", 2),
                ]),
                tabs(vec![panel("dekzer.browser", 3)]),
                tabs(vec![panel("dekzer.queue", 4), panel("dekzer.artwork", 5)]),
            ],
            vec![240., 0., 320.],
        );
        let migrated = docks_from_columns(layout, false, true);
        assert_eq!(migrated.version, Some(LAYOUT_VERSION));
        let left = migrated
            .left_dock
            .expect("the Library column is the left sidebar");
        assert_eq!((left.size(), left.open()), (px(240.), true));
        assert_eq!(left.panel().children.len(), 2);
        let right = migrated
            .right_dock
            .expect("the Queue column is the right sidebar");
        assert_eq!((right.size(), right.open()), (px(320.), false));
        assert_eq!(migrated.center.children.len(), 1);
        assert_eq!(
            migrated.center.children[0].children[0].panel_name,
            "dekzer.browser"
        );
    }

    #[test]
    fn a_column_holding_content_stays_in_the_main_area() {
        // Artwork moved beside the browser, and a browser dropped among the
        // trailing panels: neither column is a sidebar.
        let layout = columns(
            vec![
                tabs(vec![panel("dekzer.browser", 3)]),
                tabs(vec![panel("dekzer.artwork", 5)]),
                tabs(vec![panel("dekzer.queue", 4), panel("dekzer.browser", 6)]),
            ],
            vec![0., 300., 300.],
        );
        let migrated = docks_from_columns(layout, false, false);
        assert!(migrated.left_dock.is_none() && migrated.right_dock.is_none());
        assert_eq!(migrated.center.children.len(), 3);
    }

    #[test]
    fn the_only_column_is_never_taken_from_the_main_area() {
        let layout = columns(vec![tabs(vec![panel("dekzer.queue", 4)])], vec![0.]);
        let migrated = docks_from_columns(layout, false, false);
        assert!(migrated.right_dock.is_none());
        assert_eq!(migrated.center.children.len(), 1);
    }
}
