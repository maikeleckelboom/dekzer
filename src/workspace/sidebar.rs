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

impl Workspace {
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
    pub(super) fn region_of(&self, pane: &Entity<Pane>, cx: &App) -> Option<DockPlacement> {
        let id = Self::panel_id(pane);
        let dock = self.dock.read(cx);
        REGIONS.into_iter().find(|r| {
            dock.layout(*r)
                .is_some_and(|t| t.find_panel_node(id).is_some())
        })
    }

    /// Whether a sidebar is on screen with something in it.
    pub(super) fn sidebar_shown(&self, side: DockPlacement, cx: &App) -> bool {
        let dock = self.dock.read(cx);
        dock.is_dock_open(side) && !dock.is_empty(side, cx)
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
        // Tab strips present sidebar groups as navigation sheets.
        let mut sidebar = std::collections::HashSet::new();
        let dock = self.dock.read(cx);
        for side in [DockPlacement::Left, DockPlacement::Right] {
            if let Some(tree) = dock.layout(side) {
                sidebar.extend(tree.node_ids());
            }
        }
        self.skin.set_sidebar_groups(sidebar);
        self.skin
            .set_center_empty(dock.is_empty(DockPlacement::Center, cx));
        cx.notify();
        self.dock.update(cx, |_, cx| cx.notify());
    }

    /// An emptied sidebar closes, so no blank column remains; the next panel
    /// that opens there shows it again.
    pub(super) fn close_empty_sidebars(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for side in [DockPlacement::Left, DockPlacement::Right] {
            let dock = self.dock.read(cx);
            if dock.is_dock_open(side) && dock.layout(side).is_some_and(|t| t.panels().count() == 0)
            {
                self.dock
                    .update(cx, |d, cx| d.toggle_dock(side, window, cx));
            }
        }
    }

    /// Queue, whether it is in a sidebar, and whether it is the tab shown.
    /// A custom layout may place Queue among browsers or visualizers. In
    /// that case the control acts on Queue alone, preserving its companions.
    pub(super) fn queue_group(
        &self,
        cx: &App,
    ) -> Option<(Entity<Pane>, Option<DockPlacement>, bool)> {
        let pane = self.pane_of_type(&panels::queue::QUEUE, cx)?;
        let side = self
            .region_of(&pane, cx)
            .filter(|r| *r != DockPlacement::Center);
        Some((pane.clone(), side, self.is_displayed(&pane, cx)))
    }

    pub(super) fn toggle_queue(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.queue_group(cx) {
            Some((pane, Some(side), displayed)) => {
                if self.sidebar_shown(side, cx) && !displayed {
                    self.reveal(&pane, w, cx);
                } else {
                    self.toggle_sidebar(side, w, cx);
                }
            }
            Some((pane, None, true)) => self.close_pane(&pane, w, cx),
            Some((pane, None, false)) => self.reveal(&pane, w, cx),
            None => {
                self.open_panel(&panels::queue::QUEUE, None, w, cx);
            }
        }
    }

    /// Show or hide one sidebar. A sidebar that holds nothing opens with the
    /// panel whose home it is.
    pub(super) fn toggle_sidebar(
        &mut self,
        side: DockPlacement,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let empty = self
            .dock
            .read(cx)
            .layout(side)
            .is_none_or(|t| t.panels().count() == 0);
        if empty {
            let ty = match side {
                DockPlacement::Left => &panels::library::TYPE,
                DockPlacement::Right => &panels::queue::QUEUE,
                _ => return,
            };
            self.open_panel(ty, None, w, cx);
            return;
        }
        self.dock.update(cx, |d, cx| d.toggle_dock(side, w, cx));
        if !self.dock.read(cx).is_dock_open(side)
            && let Some(b) = self.browser(cx)
        {
            b.read(cx).list_focus(cx).focus(w, cx);
        }
    }

    /// Make sure the region holding `pane` is on screen.
    pub(super) fn show_region_of(
        &mut self,
        pane: &Entity<Pane>,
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

    /// The Library sidebar's button, at the title bar's leading edge. It
    /// says what pressing it will do.
    pub(super) fn sidebar_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.sidebar_shown(DockPlacement::Left, cx);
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
                .on_click(cx.listener(|s, _, w, cx| s.toggle_sidebar(DockPlacement::Left, w, cx))),
        )
    }
}

/// A layout written before the sidebars were docks of their own kept them
/// as the outer columns of the main area. A column whose every panel opens
/// in that sidebar becomes the sidebar, shown or hidden as it was; a column
/// that mixes in content panels stays in the main area, where it was always
/// visible.
pub(super) fn sidebars_from_columns(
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
    use super::{LAYOUT_VERSION, sidebars_from_columns};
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
        let migrated = sidebars_from_columns(layout, false, true);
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
        let migrated = sidebars_from_columns(layout, false, false);
        assert!(migrated.left_dock.is_none() && migrated.right_dock.is_none());
        assert_eq!(migrated.center.children.len(), 3);
    }

    #[test]
    fn the_only_column_is_never_taken_from_the_main_area() {
        let layout = columns(vec![tabs(vec![panel("dekzer.queue", 4)])], vec![0.]);
        let migrated = sidebars_from_columns(layout, false, false);
        assert!(migrated.right_dock.is_none());
        assert_eq!(migrated.center.children.len(), 1);
    }
}
