//! One previous layout. GPUI owns the geometry and restores the same live
//! panels, including their table selection, history and input entities.
use super::*;

/// A sidebar as it was: its layout, width and whether it was shown.
struct Sidebar {
    layout: DockLayout,
    size: Pixels,
    open: bool,
}

pub(super) struct Checkpoint {
    center: DockLayout,
    /// The leading and trailing sidebars, `None` where there was none.
    sidebars: [(DockPlacement, Option<Sidebar>); 2],
    active: Option<Entity<Browser>>,
    closed: Vec<ClosedPanel>,
    pub closed_id: Option<InstanceId>,
}

fn live_layout(node: &PaneNode, measured: &PanelState, dock: &DockArea, cx: &App) -> DockLayout {
    match node.kind() {
        PaneRef::Tabs { panels, active_ix } => panels
            .iter()
            .fold(DockLayout::tabs(), |tabs, id| {
                tabs.panel_view(dock.panel(*id).expect("registered dock panel").clone(), cx)
            })
            .active_index(active_ix),
        PaneRef::Split { axis, children, .. } => {
            let split = match axis {
                Axis::Horizontal => DockLayout::h_split(),
                Axis::Vertical => DockLayout::v_split(),
            };
            let sizes = measured.info.sizes().expect("measured dock split");
            children.iter().zip(&measured.children).zip(sizes).fold(
                split,
                |split, ((child, measured), size)| {
                    split.child(live_layout(child, measured, dock, cx), Some(*size))
                },
            )
        }
    }
}

impl Shell {
    fn checkpoint(&self, closed_id: Option<InstanceId>, cx: &App) -> Checkpoint {
        let dock = self.dock.read(cx);
        let dump = dock.dump(cx);
        let sidebar = |side: DockPlacement| {
            let tree = dock.layout(side)?;
            let state = match side {
                DockPlacement::Left => dump.left_dock.as_ref()?,
                _ => dump.right_dock.as_ref()?,
            };
            Some(Sidebar {
                layout: live_layout(tree.root(), state.panel(), dock, cx),
                size: state.size(),
                open: state.open(),
            })
        };
        let center = self.center(cx);
        Checkpoint {
            center: live_layout(center.root(), &dump.center, dock, cx),
            sidebars: [
                (DockPlacement::Left, sidebar(DockPlacement::Left)),
                (DockPlacement::Right, sidebar(DockPlacement::Right)),
            ],
            active: self.browser(cx),
            closed: self.closed.clone(),
            closed_id,
        }
    }

    pub(super) fn remember_layout(&mut self, closed_id: Option<InstanceId>, cx: &App) {
        self.drag_checkpoint = None;
        self.undo = Some(self.checkpoint(closed_id, cx));
    }

    pub(super) fn start_panel_drag(&mut self, panel: PanelId, node: NodeId, ix: usize, cx: &App) {
        self.drag_checkpoint = Some((panel, node, ix, self.checkpoint(None, cx)));
    }

    pub(super) fn finish_panel_drag(&mut self, cx: &App) {
        let Some((id, node, ix, _)) = &self.drag_checkpoint else {
            return;
        };
        let unchanged = self
            .pane_tabs(*node, cx)
            .is_some_and(|(panels, _)| panels.get(*ix) == Some(id));
        if !unchanged {
            self.undo = self.drag_checkpoint.take().map(|(_, _, _, before)| before);
        }
    }

    pub(super) fn undo_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drag_checkpoint = None;
        let Some(before) = self.undo.take() else {
            return;
        };
        self.dock.update(cx, |dock, cx| {
            // A panel may have crossed regions since, so no region is filled
            // while another still holds it. The checkpoint keeps every panel
            // alive meanwhile.
            dock.set_center(DockLayout::h_split(), window, cx);
            for (side, _) in &before.sidebars {
                dock.remove_dock(*side, window, cx);
            }
            dock.set_center(before.center, window, cx);
            for (side, sidebar) in before.sidebars {
                if let Some(sidebar) = sidebar {
                    dock.set_dock(side, sidebar.layout, window, cx);
                    dock.set_dock_size(side, sidebar.size, window, cx);
                    if dock.is_dock_open(side) != sidebar.open {
                        dock.toggle_dock(side, window, cx);
                    }
                }
            }
        });
        // Restoring an intentionally empty dock is not a last-panel removal.
        self.docks_populated = [false; 2];
        self.closed = before.closed;
        self.services
            .router
            .update(cx, |r, cx| r.set_active(before.active.as_ref(), cx));
        self.layout_changed(window, cx);
    }
}
