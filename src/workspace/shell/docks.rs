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
            let shown = region == DockPlacement::Center || dock.is_dock_shown(region);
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
        pane: &Entity<Panel>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(side) = self.region_of(pane, cx)
            && side != DockPlacement::Center
            && !self.dock.read(cx).is_dock_shown(side)
        {
            self.dock.update(cx, |d, cx| d.toggle_dock(side, w, cx));
        }
        pane.update(cx, |p, cx| p.reveal_in(self.dock_scroll.clone(), cx));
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

/// A layout written before the sidebars were docks of their own kept them
/// as the outer columns of the main area. A column made entirely of types
/// assigned to that side in version 3 becomes the original sidebar. A column
/// that mixes in content panels stays in the main area, where it was always
/// visible.
pub(super) fn docks_from_columns(
    mut layout: DockAreaState,
    left_hidden: bool,
    right_hidden: bool,
) -> DockAreaState {
    use gpui_kit::component::dock::{DockState, PanelInfo, PanelState};
    fn collect_v3_regions(state: &PanelState, regions: &mut Vec<DockPlacement>) {
        match &state.info {
            PanelInfo::Panel(_) => regions.push(match state.panel_name.as_str() {
                "dekzer.library" | "dekzer.files" => DockPlacement::Left,
                "dekzer.queue" | "dekzer.history" | "dekzer.analysis" | "dekzer.cue-points"
                | "dekzer.artwork" => DockPlacement::Right,
                _ => DockPlacement::Center,
            }),
            _ => state
                .children
                .iter()
                .for_each(|c| collect_v3_regions(c, regions)),
        }
    }
    let belongs = |state: &PanelState, side| {
        let mut regions = Vec::new();
        collect_v3_regions(state, &mut regions);
        !regions.is_empty() && regions.iter().all(|region| *region == side)
    };
    let center = &mut layout.center;
    let horizontal = matches!(center.info, PanelInfo::Stack { axis: 0, .. });
    if horizontal && center.children.len() >= 2 {
        let mut sizes = center.info.sizes().cloned().unwrap_or_default();
        sizes.resize(center.children.len(), px(0.));
        let size = |s: Pixels, default: f32| if s > px(0.) { s } else { px(default) };
        if belongs(&center.children[0], DockPlacement::Left) {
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
            && belongs(
                center.children.last().expect("two columns"),
                DockPlacement::Right,
            )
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
                tabs(vec![panel("dekzer.library", 1), panel("dekzer.files", 2)]),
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
