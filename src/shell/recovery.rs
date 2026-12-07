//! Structural edits retain live panels and only replace the regions they changed.
use super::*;
use gpui_kit::base::dock::DockResize;

struct Region {
    tree: PaneTree,
    panels: HashMap<PanelId, Arc<dyn BasePanelView>>,
    size: Option<Pixels>,
    open: bool,
}
impl Region {
    fn selected(&self, id: PanelId) -> bool {
        self.tree
            .find_panel_node(id)
            .and_then(|node| self.tree.find_node(node))
            .is_some_and(|node| match node.kind() {
                PaneRef::Tabs { panels, active_ix } => panels.get(active_ix) == Some(&id),
                PaneRef::Split { .. } => false,
            })
    }
    fn layout(
        &self,
        node: &PaneNode,
        selected: &std::collections::HashSet<PanelId>,
        cx: &App,
    ) -> DockLayout {
        match node.kind() {
            PaneRef::Tabs { panels, active_ix } => panels
                .iter()
                .fold(DockLayout::tabs(), |tabs, id| {
                    tabs.panel_view(self.panels[id].clone(), cx)
                })
                .active_index(
                    panels
                        .iter()
                        .position(|id| selected.contains(id))
                        .unwrap_or(active_ix),
                ),
            PaneRef::Split {
                axis,
                children,
                sizes,
            } => {
                let split = match axis {
                    Axis::Horizontal => DockLayout::h_split(),
                    Axis::Vertical => DockLayout::v_split(),
                };
                children
                    .iter()
                    .zip(sizes)
                    .fold(split, |layout, (child, size)| {
                        layout.child(self.layout(child, selected, cx), *size)
                    })
            }
        }
    }
}

fn same_node(a: &PaneNode, b: &PaneNode, compare_sizes: bool) -> bool {
    match (a.kind(), b.kind()) {
        (PaneRef::Tabs { panels: a, .. }, PaneRef::Tabs { panels: b, .. }) => a == b,
        (
            PaneRef::Split {
                axis: a,
                children: ac,
                sizes: az,
            },
            PaneRef::Split {
                axis: b,
                children: bc,
                sizes: bz,
            },
        ) => {
            a == b
                && (!compare_sizes || az == bz)
                && ac.len() == bc.len()
                && ac
                    .iter()
                    .zip(bc)
                    .all(|(a, b)| same_node(a, b, compare_sizes))
        }
        _ => false,
    }
}
fn same_region(a: &Option<Region>, b: &Option<Region>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.size == b.size && a.open == b.open && same_node(a.tree.root(), b.tree.root(), true)
        }
        _ => false,
    }
}

pub(super) struct Checkpoint {
    regions: [Option<Region>; 3],
    active: Option<Entity<Browser>>,
    closed: Arc<Vec<ClosedPanel>>,
}

impl Shell {
    fn checkpoint(&self, cx: &App) -> Checkpoint {
        let dock = self.dock.read(cx);
        let regions = docks::REGIONS.map(|side| {
            let tree = dock.measured_layout(side, cx)?;
            let panels = tree
                .panels()
                .map(|id| (id, dock.panel(id).expect("registered dock panel").clone()))
                .collect();
            Some(Region {
                tree,
                panels,
                size: dock.dock_size(side),
                open: dock.is_dock_open(side),
            })
        });
        Checkpoint {
            regions,
            active: self.browser(cx),
            closed: self.closed.clone(),
        }
    }

    pub(super) fn begin_layout(
        &mut self,
        cx: &mut Context<Self>,
    ) -> (crate::editing::Intent, Checkpoint) {
        self.drag_checkpoint = None;
        (crate::editing::begin(cx), self.checkpoint(cx))
    }

    pub(super) fn finish_layout(
        &self,
        label: &'static str,
        (intent, before): (crate::editing::Intent, Checkpoint),
        cx: &mut Context<Self>,
    ) {
        let after = self.checkpoint(cx);
        let regions: Vec<_> = docks::REGIONS
            .into_iter()
            .zip(before.regions.into_iter().zip(after.regions))
            .filter(|(_, (a, b))| !same_region(a, b))
            .collect();
        if regions.is_empty() && before.closed == after.closed {
            return;
        }
        let shell = cx.weak_entity();
        let closed = (before.closed, after.closed);
        let active = (before.active, after.active);
        let bytes = regions
            .iter()
            .flat_map(|(_, (a, b))| a.iter().chain(b))
            .map(|r| r.panels.len() * 128)
            .sum();
        intent.commit(label, bytes, move |dir, window, cx, replay| {
            let result = shell
                .update(cx, |s, cx| {
                    s.drag_checkpoint = None;
                    s.dock.update(cx, |dock, cx| {
                        let mut selected = std::collections::HashSet::new();
                        for (side, (a, b)) in &regions {
                            let (expected, _) = dir.values(a, b);
                            let current = dock.layout(*side);
                            match (current, expected) {
                                (None, None) => {}
                                (Some(current), Some(expected))
                                    if same_node(current.root(), expected.tree.root(), false) =>
                                {
                                    // Preserve passive tab selections made since this edit.
                                    current.root().walk(&mut |n| {
                                        if let PaneRef::Tabs { panels, active_ix } = n.kind()
                                            && let Some(id) = panels.get(active_ix)
                                            && !expected.selected(*id)
                                        {
                                            selected.insert(*id);
                                        }
                                    });
                                }
                                _ => anyhow::bail!("The workspace layout changed since this edit."),
                            }
                        }
                        // Release both ends of a cross-dock move first. Visibility-only edits
                        // keep the existing groups, focus handles and layout nodes.
                        let rebuild = |a: &Option<Region>, b: &Option<Region>| match (a, b) {
                            (Some(a), Some(b)) => !same_node(a.tree.root(), b.tree.root(), true),
                            _ => true,
                        };
                        for (side, (a, b)) in &regions {
                            if !rebuild(a, b) {
                                continue;
                            }
                            if *side == DockPlacement::Center {
                                dock.set_center(DockLayout::h_split(), window, cx);
                            } else {
                                dock.remove_dock(*side, window, cx);
                            }
                        }
                        for (side, (a, b)) in &regions {
                            let (_, Some(target)) = dir.values(a, b) else {
                                continue;
                            };
                            if rebuild(a, b) {
                                let layout = target.layout(target.tree.root(), &selected, cx);
                                if *side == DockPlacement::Center {
                                    dock.set_center(layout, window, cx);
                                } else {
                                    dock.set_dock(*side, layout, window, cx);
                                }
                            }
                            if *side != DockPlacement::Center {
                                if let Some(size) = target.size {
                                    dock.set_dock_size(*side, size, window, cx);
                                }
                                if target.open != dock.is_dock_open(*side) {
                                    dock.toggle_dock(*side, window, cx);
                                }
                            }
                        }
                        Ok(())
                    })?;
                    s.docks_populated = [false; 2];
                    if closed.0 != closed.1 {
                        s.closed = dir.values(&closed.0, &closed.1).1.clone();
                    }
                    if active.0 != active.1 {
                        let (expected, target) = dir.values(&active.0, &active.1);
                        if s.browser(cx) == *expected {
                            s.services
                                .router
                                .update(cx, |r, cx| r.set_active(target.as_ref(), cx));
                        }
                    }
                    s.layout_changed(window, cx);
                    anyhow::Ok(())
                })
                .and_then(|r| r);
            match result {
                Ok(()) => replay.complete(),
                Err(error) => crate::editing::notify(window, format!("{error:#}"), cx),
            }
        });
    }

    pub(super) fn start_panel_drag(&mut self, panel: PanelId, node: NodeId, ix: usize, cx: &App) {
        self.drag_checkpoint = Some((panel, node, ix, self.checkpoint(cx)));
    }
    pub(super) fn finish_panel_drag(&mut self, cx: &mut Context<Self>) {
        let Some((id, node, ix, _)) = &self.drag_checkpoint else {
            return;
        };
        if !self
            .pane_tabs(*node, cx)
            .is_some_and(|(panels, _)| panels.get(*ix) == Some(id))
            && let Some((_, _, _, before)) = self.drag_checkpoint.take()
        {
            let intent = crate::editing::begin(cx);
            self.finish_layout("Move Panel", (intent, before), cx);
        }
    }

    pub(super) fn record_resize(&self, resize: &DockResize, cx: &mut Context<Self>) {
        let dock = self.dock.downgrade();
        match resize.clone() {
            DockResize::Sidebar {
                side,
                before,
                after,
            } => {
                crate::editing::record(cx, "Resize Sidebar", move |dir, w, cx| {
                    let (_, target) = dir.values(&before, &after);
                    dock.update(cx, |d, cx| {
                        anyhow::ensure!(d.has_dock(side), "The sidebar is unavailable.");
                        d.set_dock_size(side, target.0, w, cx);
                        if d.is_dock_open(side) != target.1 {
                            d.toggle_dock(side, w, cx);
                        }
                        Ok(())
                    })?
                });
            }
            DockResize::Split {
                region,
                node,
                before,
                after,
            } => {
                // Node IDs belong to one layout tree. A structural undo can rebuild
                // the same split, so remember its address in the stable region.
                let Some(tree) = self.tree(region, cx) else {
                    return;
                };
                let mut path = Vec::new();
                if !node_path(tree.root(), node, &mut path) {
                    return;
                }
                let Some(split) = tree.find_node(node).cloned() else {
                    return;
                };
                crate::editing::record(cx, "Resize Split", move |dir, w, cx| {
                    let (_, target) = dir.values(&before, &after);
                    dock.update(cx, |dock, cx| {
                        let tree = dock.layout(region);
                        let current = tree.and_then(|tree| {
                            path.iter()
                                .try_fold(tree.root(), |node, &index| match node.kind() {
                                    PaneRef::Split { children, .. } => children.get(index),
                                    PaneRef::Tabs { .. } => None,
                                })
                        });
                        let node = current
                            .filter(|node| same_node(node, &split, false))
                            .ok_or_else(|| anyhow::anyhow!("The resized split has changed."))?
                            .id();
                        dock.set_split_sizes(node, target.clone(), w, cx);
                        Ok(())
                    })?
                });
            }
        }
    }
    pub(super) fn finish_player_resize(&mut self, cx: &mut Context<Self>) {
        let Some((_, before)) = self.player_resize.take() else {
            return;
        };
        let after = self.overview_height;
        if before == after {
            return;
        }
        self.schedule_save(cx);
        let shell = cx.weak_entity();
        crate::editing::record(cx, "Resize Player", move |dir, _, cx| {
            shell.update(cx, |s, cx| {
                s.overview_height = *dir.values(&before, &after).1;
                s.schedule_save(cx);
                cx.notify();
            })?;
            Ok(())
        });
    }
}
fn node_path(root: &PaneNode, wanted: NodeId, path: &mut Vec<usize>) -> bool {
    if root.id() == wanted {
        return true;
    }
    if let PaneRef::Split { children, .. } = root.kind() {
        for (i, child) in children.iter().enumerate() {
            path.push(i);
            if node_path(child, wanted, path) {
                return true;
            }
            path.pop();
        }
    }
    false
}
