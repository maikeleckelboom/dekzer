// Dekzer change: distinguish measured slot extents from preferred resize proportions.
use std::ops::Range;

use gpui::{Along, Axis, Bounds, Context, ElementId, EventEmitter, IsZero, Pixels, Window, px};

mod panel;
mod resize_handle;
pub use panel::*;
pub use resize_handle::{
    HandleEdge, ResizeHandle, ResizeHandleContext, ResizeHandleRenderer, ResizeHandleState,
    resize_handle,
};

#[doc(hidden)]
pub const PANEL_MIN_SIZE: Pixels = px(100.);

/// Create a [`ResizablePanelGroup`] with horizontal resizing
pub fn h_resizable(id: impl Into<ElementId>) -> ResizablePanelGroup {
    ResizablePanelGroup::new(id).axis(Axis::Horizontal)
}

/// Create a [`ResizablePanelGroup`] with vertical resizing
pub fn v_resizable(id: impl Into<ElementId>) -> ResizablePanelGroup {
    ResizablePanelGroup::new(id).axis(Axis::Vertical)
}

/// Create a [`ResizablePanel`].
pub fn resizable_panel() -> ResizablePanel {
    ResizablePanel::new()
}

/// State for a [`ResizablePanel`]
#[derive(Debug, Clone)]
pub struct ResizableState {
    /// The `axis` will sync to actual axis of the ResizablePanelGroup in use.
    axis: Axis,
    panels: Vec<ResizablePanelState>,
    sizes: Vec<Pixels>,
    drag: Option<DividerDrag>,
    pub(crate) resize_origin: Option<Vec<Pixels>>,
    /// Dock preferences are flex weights; layout applies them at the current group size.
    proportional: bool,
    bounds: Bounds<Pixels>,
}

impl Default for ResizableState {
    fn default() -> Self {
        Self {
            axis: Axis::Horizontal,
            panels: vec![],
            sizes: vec![],
            drag: None,
            resize_origin: None,
            proportional: false,
            bounds: Bounds::default(),
        }
    }
}

impl ResizableState {
    /// Get the size of the panels.
    pub fn sizes(&self) -> &Vec<Pixels> {
        &self.sizes
    }

    pub(crate) fn dock_split() -> Self {
        Self {
            proportional: true,
            ..Self::default()
        }
    }

    /// Preferred slot sizes as one complete set. These weights survive
    /// constraint, visibility and viewport changes without renormalizing on save.
    pub(crate) fn preferred_sizes(&self) -> Vec<Pixels> {
        self.panels
            .iter()
            .zip(&self.sizes)
            .map(|(panel, measured)| panel.size.unwrap_or(*measured))
            .collect()
    }

    /// Programmatically resize the panel at `ix` to `size`, redistributing
    /// space among siblings using the same logic as a drag.
    ///
    /// Sizes are clamped to the panel's `size_range` and to the container.
    /// Emits `ResizablePanelEvent::Resized` so subscribers (e.g. preference
    /// persistence) see the change just as if the user had dragged a handle.
    ///
    /// Out-of-range indices are a no-op. For the last panel, space is taken
    /// from the previous sibling (the last panel has no handle of its own).
    pub fn resize_panel(
        &mut self,
        ix: usize,
        size: Pixels,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.panels.get(ix).filter(|p| !p.hidden) else {
            return;
        };
        let delta = size - panel.bounds.size.along(self.axis);
        let (left, travel) = if self.panels[ix + 1..].iter().any(|p| !p.hidden) {
            (ix, delta)
        } else if let Some(left) = self.panels[..ix].iter().rposition(|p| !p.hidden) {
            (left, -delta)
        } else {
            return;
        };
        self.begin_resize(left, px(0.));
        self.move_divider(travel, cx);
        self.done_resizing(cx);
    }

    /// Insert a panel state at `ix`, or append it when no index is supplied.
    ///
    /// Existing panel sizes are redistributed so their total remains equal to
    /// the current container size.
    pub fn insert_panel(
        &mut self,
        size: Option<Pixels>,
        ix: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.drag = None;
        let panel_state = ResizablePanelState {
            size,
            ..Default::default()
        };

        let size = size.unwrap_or(PANEL_MIN_SIZE);

        // We make sure that the size always sums up to the container size
        // by reducing the size of all other panels first.
        let container_size = self.container_size().max(px(1.));
        let total_leftover_size = (container_size - size).max(px(1.));

        for (i, panel) in self.panels.iter_mut().enumerate() {
            let ratio = self.sizes[i] / container_size;
            self.sizes[i] = total_leftover_size * ratio;
            panel.size = Some(self.sizes[i]);
        }

        if let Some(ix) = ix {
            self.panels.insert(ix, panel_state);
            self.sizes.insert(ix, size);
        } else {
            self.panels.push(panel_state);
            self.sizes.push(size);
        };

        cx.notify();
    }

    /// Adopt slot sizes decided by an owner that keeps its own record of the
    /// layout — the dock's pane tree does.
    ///
    /// Unlike [`Self::insert_panel`], nothing is redistributed: the caller has
    /// already decided how the space divides, and re-normalizing here would
    /// undo exactly that decision. Slots the caller left unconstrained keep
    /// whatever they had.
    pub(crate) fn adopt_sizes(&mut self, sizes: &[Option<Pixels>], cx: &mut Context<Self>) {
        self.drag = None;
        let mut changed = false;
        for (ix, size) in sizes.iter().enumerate() {
            // The preference is mirrored exactly, `None` included. That is the
            // load-bearing half: `insert_panel` resolves every existing
            // panel's `None` into a concrete value as a side effect of
            // redistributing, so after inserting one slot the caller's "these
            // two are equally unconstrained" has quietly become "that one is
            // pinned, this one is the only flexible slot" — and the flexible
            // one then swallows whatever the pinned ones leave over.
            if let Some(panel) = self.panels.get_mut(ix) {
                if panel.size != *size {
                    panel.size = *size;
                    changed = true;
                }
            }

            // The measurement only moves when the tree names a size; an
            // unconstrained slot keeps whatever it was last laid out at until
            // the next pass recomputes it.
            let Some(size) = size else { continue };
            if let Some(slot) = self.sizes.get_mut(ix) {
                if *slot != *size {
                    *slot = *size;
                    changed = true;
                }
            }
        }

        if changed {
            cx.notify();
        }
    }

    pub(crate) fn sync_panels_count(
        &mut self,
        axis: Axis,
        panels_count: usize,
        cx: &mut Context<Self>,
    ) {
        let mut changed = self.axis != axis;
        self.axis = axis;

        if panels_count > self.panels.len() {
            let diff = panels_count - self.panels.len();
            self.panels
                .extend(vec![ResizablePanelState::default(); diff]);
            self.sizes.extend(vec![PANEL_MIN_SIZE; diff]);
            changed = true;
        }

        if panels_count < self.panels.len() {
            self.panels.truncate(panels_count);
            self.sizes.truncate(panels_count);
            changed = true;
        }

        if changed {
            self.drag = None;
            // We need to make sure the total size is in line with the container size.
            self.adjust_to_container_size(cx);
        }
    }

    /// Whether [`Self::update_panel_size`] with these arguments would change
    /// anything. A panel reports its bounds as it prepaints, every frame it
    /// is drawn; updating the state for the same bounds would mark it, and
    /// every view that reads it, changed on every frame.
    pub(crate) fn panel_size_changes(
        &self,
        panel_ix: usize,
        bounds: Bounds<Pixels>,
        size_range: &Range<Pixels>,
        fixed: bool,
    ) -> bool {
        let Some(panel) = self.panels.get(panel_ix) else {
            return true;
        };
        self.sizes.get(panel_ix).copied() != Some(bounds.size.along(self.axis))
            || panel.bounds != bounds
            || panel.size_range != *size_range
            || panel.fixed != fixed
    }

    pub(crate) fn update_panel_size(
        &mut self,
        panel_ix: usize,
        bounds: Bounds<Pixels>,
        size_range: Range<Pixels>,
        fixed: bool,
        cx: &mut Context<Self>,
    ) {
        self.panels[panel_ix].fixed = fixed;
        let size = bounds.size.along(self.axis);
        // Initialize an unsized slot from its first layout. Keep the flex
        // basis separate from the measured extent: a sibling at its floor
        // can make the latter smaller on resize or restore.
        if self.panels[panel_ix].size.is_none() && size > Pixels::ZERO {
            self.panels[panel_ix].size = Some(size);
        }
        self.sizes[panel_ix] = size;
        self.panels[panel_ix].bounds = bounds;
        self.panels[panel_ix].size_range = size_range;
        cx.notify();
    }

    /// Remove the panel at `panel_ix` and redistribute the remaining space.
    pub fn remove_panel(&mut self, panel_ix: usize, cx: &mut Context<Self>) {
        self.panels.remove(panel_ix);
        self.sizes.remove(panel_ix);
        self.drag = None;
        self.adjust_to_container_size(cx);
    }

    /// Reset the panel at `panel_ix` while preserving its current size.
    pub fn reset_panel(&mut self, panel_ix: usize, cx: &mut Context<Self>) {
        self.drag = None;
        let old_size = self.sizes[panel_ix];

        self.panels[panel_ix] = ResizablePanelState::default();
        self.sizes[panel_ix] = old_size;
        self.adjust_to_container_size(cx);
    }

    /// Remove all panel state.
    pub fn clear(&mut self) {
        self.drag = None;
        self.panels.clear();
        self.sizes.clear();
    }

    #[inline]
    /// Return the measured size of the group along its resize axis.
    pub fn container_size(&self) -> Pixels {
        self.bounds.size.along(self.axis)
    }

    pub(crate) fn done_resizing(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        cx.emit(ResizablePanelEvent::Resized);
    }

    fn begin_resize(&mut self, left: usize, pointer: Pixels) {
        if self.proportional && self.drag.is_none() {
            self.resize_origin = Some(self.preferred_sizes());
        }
        self.drag = DividerDrag::new(left, pointer, self);
    }

    fn move_divider(&mut self, pointer: Pixels, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        if drag.container != self.container_size() {
            // A window or enclosing split resized during the press. Re-anchor
            // to the newly laid-out edge, retaining the original contact offset.
            let seam =
                (self.panels[drag.right].bounds.origin - self.bounds.origin).along(self.axis);
            self.begin_resize(drag.left, seam + drag.grip);
        }
        let Some(drag) = &self.drag else { return };
        let (sizes, bases) = drag.fit(pointer - drag.pointer, self.proportional);
        let mut changed = false;
        for (ix, basis) in bases.into_iter().enumerate() {
            if self.panels[ix].size != basis {
                self.panels[ix].size = basis;
                changed = true;
            }
        }
        if changed {
            self.sizes = sizes;
            cx.notify();
        }
    }

    /// Adjust panel sizes according to the container size.
    ///
    /// When the container size changes, the panels should take up the same percentage as they did before.
    fn adjust_to_container_size(&mut self, cx: &mut Context<Self>) {
        if self.proportional || self.container_size().is_zero() {
            return;
        }

        // A panel with no size preference is laid out by flex, and its entry
        // in `sizes` is a placeholder until something measures it. Rescaling
        // by a ratio computed from that placeholder drags the panels that
        // *do* have a preference along with it: a 200px sidebar beside one
        // flexible panel comes back 587px wide on the frame after the first,
        // which reads as the layout jumping once for no reason. Flex already
        // fits the container, so there is nothing here to adjust.
        if self.panels.iter().any(|panel| panel.size.is_none()) {
            return;
        }

        // Fixed panels keep their size; the other panels share what is left
        // in the same proportions as before. A container too small for the
        // fixed panels leaves every size alone, so the proportions survive
        // until it grows again.
        let sum = |fixed: bool| {
            self.panels
                .iter()
                .filter(|panel| panel.fixed == fixed)
                .filter_map(|panel| panel.size)
                .map(|size| size.as_f32())
                .sum::<f32>()
        };
        let (fixed_size, total) = (px(sum(true)), sum(false));
        if !total.is_finite() || total <= 0. {
            return;
        }
        let total_size = px(total);
        let available = self.container_size() - fixed_size;
        if available <= px(0.) {
            return;
        }

        // Scale the preferred bases. Measured bounds include temporary
        // clamping and the growth slot's leftover from the first resize
        // frame. Feeding that back here would move dividers on a round trip.
        for (panel, measured) in self.panels.iter_mut().zip(&mut self.sizes) {
            if let Some(basis) = panel.size {
                let next = if panel.fixed {
                    basis
                } else {
                    available * (basis / total_size)
                };
                panel.size = Some(next);
                *measured = next;
            }
        }
        cx.notify();
    }
}

impl EventEmitter<ResizablePanelEvent> for ResizableState {}

#[derive(Debug, Clone, Default)]
pub(crate) struct ResizablePanelState {
    pub size: Option<Pixels>,
    pub size_range: Range<Pixels>,
    bounds: Bounds<Pixels>,
    /// See [`ResizablePanel::fixed`].
    pub(crate) fixed: bool,
    hidden: bool,
}

/// One pointer press owns one immutable layout. Reversing direction solves
/// from the same geometry even if several input events arrive between paints.
#[derive(Debug, Clone)]
struct DividerDrag {
    left: usize,
    right: usize,
    pointer: Pixels,
    grip: Pixels,
    container: Pixels,
    slots: Vec<DragSlot>,
}

#[derive(Debug, Clone)]
struct DragSlot {
    extent: Pixels,
    basis: Option<Pixels>,
    range: Range<Pixels>,
    hidden: bool,
    fixed: bool,
}

impl DividerDrag {
    fn new(left: usize, pointer: Pixels, group: &ResizableState) -> Option<Self> {
        let panels = &group.panels;
        let axis = group.axis;
        let right = (left + 1..panels.len()).find(|&i| !panels[i].hidden)?;
        let seam = (panels[right].bounds.origin - group.bounds.origin).along(axis);
        let slots = panels
            .iter()
            .map(|p| DragSlot {
                extent: if p.hidden {
                    px(0.)
                } else {
                    p.bounds.size.along(axis)
                },
                basis: p.size,
                range: p.size_range.clone(),
                fixed: p.fixed,
                hidden: p.hidden,
            })
            .collect();
        Some(Self {
            left,
            right,
            pointer,
            grip: pointer - seam,
            container: group.container_size(),
            slots,
        })
    }

    fn fit(&self, travel: Pixels, proportional: bool) -> (Vec<Pixels>, Vec<Option<Pixels>>) {
        let mut sizes: Vec<_> = self.slots.iter().map(|s| s.extent).collect();
        let mut bases: Vec<_> = self.slots.iter().map(|s| s.basis).collect();
        let expanding = travel >= px(0.);
        let (receiver, donor) = if expanding {
            (self.left, self.right)
        } else {
            (self.right, self.left)
        };
        let capacity = (self.slots[receiver].range.end - sizes[receiver]).max(px(0.));
        let mut remaining = travel.abs().min(capacity);
        let count = if expanding {
            sizes.len() - donor
        } else {
            donor + 1
        };
        for distance in 0..count {
            if remaining <= px(0.) {
                break;
            }
            let ix = if expanding {
                donor + distance
            } else {
                donor - distance
            };
            let slot = &self.slots[ix];
            if slot.hidden || (slot.fixed && ix != donor) {
                continue;
            }
            let amount = remaining.min((slot.extent - slot.range.start).max(px(0.)));
            sizes[ix] -= amount;
            sizes[receiver] += amount;
            remaining -= amount;
        }
        if sizes[receiver] == self.slots[receiver].extent {
            return (sizes, bases);
        }

        // Flex fits free slots in proportion to their weights. A minimum
        // gives a slot extra pixels, so its weight per pixel is lower. Use
        // the free-slot scale to translate only the edited extents back to
        // weights, preserving every untouched slot's latent preference.
        let unit = self
            .slots
            .iter()
            .filter(|slot| !slot.hidden && slot.extent > px(0.))
            .map(|slot| slot.basis.unwrap_or(slot.extent) / slot.extent)
            .fold(0.0_f32, f32::max);
        let mut old_total = px(0.);
        let mut new_total = px(0.);
        for (ix, slot) in self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| !slot.hidden)
        {
            let old = slot.basis.unwrap_or(slot.extent);
            let weight = if !proportional {
                sizes[ix]
            } else if sizes[ix] == slot.extent {
                old
            } else {
                sizes[ix] * unit
            };
            old_total += old;
            new_total += weight;
            bases[ix] = Some(weight);
        }
        // Keep the visible slots' combined share relative to hidden siblings.
        if proportional && new_total > px(0.) {
            for (basis, slot) in bases.iter_mut().zip(&self.slots) {
                if !slot.hidden {
                    *basis = basis.map(|weight| weight * (old_total / new_total));
                }
            }
        }
        (sizes, bases)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    use gpui::{
        App, AppContext as _, Context, InputEvent as _, InteractiveElement as _, IntoElement,
        Modifiers, MouseButton, ParentElement as _, Pixels, Render, Styled as _, TestAppContext,
        VisualTestContext, Window, div, point, prelude::FluentBuilder as _, px, size,
    };

    use super::{
        ResizableState, ResizeHandleContext, ResizeHandleState, h_resizable, resizable_panel,
    };

    #[test]
    fn repeated_travel_uses_the_press_layout_and_keeps_latent_weights() {
        let mut group = ResizableState::dock_split();
        // The hidden slot lies at the handle. The next visible neighbor is
        // already held at its minimum; the far sibling supplies the space.
        for (extent, basis, min, hidden) in [
            (200., 200., 168., false),
            (250., 250., 100., true),
            (364., 100., 364., false),
            (436., 436., 176., false),
        ] {
            group.panels.push(super::ResizablePanelState {
                size: Some(px(basis)),
                size_range: px(min)..Pixels::MAX,
                bounds: gpui::Bounds::new(point(px(0.), px(0.)), size(px(extent), px(200.))),
                hidden,
                fixed: false,
            });
        }
        let drag = super::DividerDrag::new(0, px(198.), &group).unwrap();
        let (expected, bases) = drag.fit(px(100.), true);
        assert_eq!(expected, [px(300.), px(0.), px(364.), px(336.)]);
        assert_eq!(bases, [300., 250., 100., 336.].map(|w| Some(px(w))));
        let (limited, _) = drag.fit(px(-500.), true);
        assert_eq!(limited, [px(168.), px(0.), px(396.), px(436.)]);
        assert_eq!(drag.fit(px(100.), true), (expected, bases));
        let (_, restored) = drag.fit(px(0.), true);
        assert_eq!(restored, [200., 250., 100., 436.].map(|w| Some(px(w))));
    }

    struct MixedSizingHarness {
        width: Pixels,
    }

    impl Render for MixedSizingHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(self.width).h(px(100.)).child(
                h_resizable("mixed-sizing")
                    .child(
                        resizable_panel()
                            .size(px(240.))
                            .child(div().size_full().debug_selector(|| "fixed-sidebar".into())),
                    )
                    .child(
                        resizable_panel().child(
                            div()
                                .size_full()
                                .debug_selector(|| "flexible-content".into()),
                        ),
                    ),
            )
        }
    }

    #[gpui::test]
    fn mixed_sizing_is_stable_between_resize_and_followup_frame(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| MixedSizingHarness { width: px(800.) });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let before = cx.debug_bounds("fixed-sidebar").unwrap().size.width;

        view.update(cx, |view, cx| {
            view.width = px(1200.);
            cx.notify();
        });
        cx.run_until_parked();
        let settled_frame = cx.debug_bounds("fixed-sidebar").unwrap().size.width;
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let followup_frame = cx.debug_bounds("fixed-sidebar").unwrap().size.width;

        // Resizable panels preserve their proportional sizing across a
        // container resize; the important invariant is that applying the
        // state on the follow-up frame does not move the divider again.
        assert_ne!(settled_frame, before);
        assert_eq!(followup_frame, settled_frame);
    }

    struct FixedPanelHarness {
        width: Pixels,
        fixed: bool,
        state: gpui::Entity<ResizableState>,
    }

    impl Render for FixedPanelHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(self.width).h(px(100.)).child(
                h_resizable("fixed-panel")
                    .with_state(&self.state)
                    .child(
                        resizable_panel()
                            .size(px(240.))
                            .size_range(px(100.)..px(480.))
                            .when(self.fixed, |panel| panel.fixed())
                            .child(div().size_full().debug_selector(|| "fp-sidebar".into())),
                    )
                    .child(
                        resizable_panel()
                            .size(px(400.))
                            .child(div().size_full().debug_selector(|| "fp-main".into())),
                    )
                    .child(
                        resizable_panel()
                            .child(div().size_full().debug_selector(|| "fp-aside".into())),
                    ),
            )
        }
    }

    /// A fixed panel keeps its size when the container resizes, the other
    /// panels share the rest in their proportions, and a container briefly
    /// too small for the fixed panel does not lose those proportions. A drag
    /// on another handle does not take space from it either.
    #[gpui::test]
    fn fixed_panel_keeps_its_size_across_a_container_resize(cx: &mut TestAppContext) {
        let state = cx.update(|cx| cx.new(|_| ResizableState::default()));
        let (view, cx) = cx.add_window_view({
            let state = state.clone();
            move |_, _| FixedPanelHarness {
                width: px(840.),
                fixed: true,
                state,
            }
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let widths = |cx: &mut VisualTestContext| {
            ["fp-sidebar", "fp-main", "fp-aside"].map(|selector| {
                cx.debug_bounds(selector)
                    .expect("every panel must lay out")
                    .size
                    .width
            })
        };
        assert_eq!(widths(cx), [px(240.), px(400.), px(200.)]);

        for (width, expected) in [
            (px(1140.), Some([px(240.), px(600.), px(300.)])),
            (px(200.), None),
            (px(600.), Some([px(240.), px(240.), px(120.)])),
        ] {
            view.update(cx, |view, cx| {
                view.width = width;
                cx.notify();
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            assert_eq!(widths(cx)[0], px(240.), "{width:?}");
            if let Some(expected) = expected {
                assert_eq!(widths(cx), expected, "{width:?}");
            }
        }

        // Dragging the main panel below its minimum takes the rest from the
        // panel after it, not from the fixed sidebar before it.
        cx.update(|window, cx| {
            state.update(cx, |state, cx| state.resize_panel(1, px(50.), window, cx));
            window.draw(cx).clear(cx);
        });
        assert_eq!(widths(cx), [px(240.), px(100.), px(260.)]);

        // Its own handle still resizes the fixed sidebar, and it keeps the
        // new width when the container resizes again.
        cx.update(|window, cx| {
            state.update(cx, |state, cx| state.resize_panel(0, px(300.), window, cx));
            window.draw(cx).clear(cx);
        });
        assert_eq!(widths(cx), [px(300.), px(100.), px(200.)]);
        view.update(cx, |view, cx| {
            view.width = px(900.);
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(widths(cx)[0], px(300.));
    }

    /// A panel made fixed after its first frame, while its bounds stay the
    /// same, keeps its size on the next container resize.
    #[gpui::test]
    fn panel_made_fixed_in_place_keeps_its_size_across_a_container_resize(cx: &mut TestAppContext) {
        let state = cx.update(|cx| cx.new(|_| ResizableState::default()));
        let (view, cx) = cx.add_window_view(move |_, _| FixedPanelHarness {
            width: px(840.),
            fixed: false,
            state,
        });
        let draw = |cx: &mut VisualTestContext, update: fn(&mut FixedPanelHarness)| {
            view.update(cx, |view, cx| {
                update(view);
                cx.notify();
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        };
        draw(cx, |_| {});
        draw(cx, |view| view.fixed = true);
        draw(cx, |view| view.width = px(1140.));

        let sidebar = cx
            .debug_bounds("fp-sidebar")
            .expect("the sidebar must lay out");
        assert_eq!(sidebar.size.width, px(240.));
    }

    struct CallerStateHarness {
        width: Pixels,
        state: gpui::Entity<ResizableState>,
    }

    impl Render for CallerStateHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(self.width).h(px(100.)).child(
                h_resizable("caller-state")
                    .with_state(&self.state)
                    .child(
                        resizable_panel()
                            .size(px(240.))
                            .child(div().size_full().debug_selector(|| "cs-sidebar".into())),
                    )
                    .child(resizable_panel().child(div().size_full())),
            )
        }
    }

    /// A group whose state the caller owns (`with_state`, as the dock does)
    /// has no `use_keyed_state` observer behind it, so the settling frame has
    /// to be scheduled by the deferred notify rather than by that observer.
    #[gpui::test]
    fn caller_owned_state_settles_on_the_same_frame(cx: &mut TestAppContext) {
        let state = cx.update(|cx| cx.new(|_| ResizableState::default()));
        let (view, cx) = cx.add_window_view(move |_, _| CallerStateHarness {
            width: px(800.),
            state,
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });

        view.update(cx, |view, cx| {
            view.width = px(1200.);
            cx.notify();
        });
        cx.run_until_parked();
        let settled = cx.debug_bounds("cs-sidebar").unwrap().size.width;
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let followup = cx.debug_bounds("cs-sidebar").unwrap().size.width;

        assert_eq!(followup, settled, "settling frame must not be pending");
    }

    struct ResizableHarness {
        state: gpui::Entity<ResizableState>,
        resizes: Rc<Cell<usize>>,
    }

    impl Render for ResizableHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(400.)).h(px(100.)).child(
                h_resizable("resizable")
                    .with_state(&self.state)
                    .on_resize({
                        let resizes = self.resizes.clone();
                        move |_, _, _| resizes.set(resizes.get() + 1)
                    })
                    .child(
                        resizable_panel()
                            .size(px(150.))
                            .child(div().size_full().debug_selector(|| "first-panel".into())),
                    )
                    .child(
                        resizable_panel()
                            .size(px(250.))
                            .child(div().size_full().debug_selector(|| "second-panel".into())),
                    ),
            )
        }
    }

    fn harness(
        cx: &mut TestAppContext,
    ) -> (
        &mut VisualTestContext,
        gpui::Entity<ResizableState>,
        Rc<Cell<usize>>,
    ) {
        let state = cx.update(|cx| cx.new(|_| ResizableState::default()));
        let resizes = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view({
            let state = state.clone();
            let resizes = resizes.clone();
            move |_, _| ResizableHarness { state, resizes }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        (cx, state, resizes)
    }

    /// A view reading a [`ResizableState`], counting its renders.
    #[cfg(feature = "gpui-fast")]
    struct StateReader {
        state: gpui::Entity<ResizableState>,
        renders: Rc<Cell<usize>>,
    }

    #[cfg(feature = "gpui-fast")]
    impl Render for StateReader {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            let _ = self.state.read(cx).sizes.len();
            div()
        }
    }

    /// Panels beside a [`StateReader`] of their state.
    #[cfg(feature = "gpui-fast")]
    struct ReaderBesidePanels {
        state: gpui::Entity<ResizableState>,
        reader: gpui::Entity<StateReader>,
    }

    #[cfg(feature = "gpui-fast")]
    impl Render for ReaderBesidePanels {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(800.))
                .h(px(100.))
                .child(self.reader.clone())
                .child(
                    h_resizable("reader-panels")
                        .with_state(&self.state)
                        .child(resizable_panel().size(px(240.)).child(div().size_full()))
                        .child(resizable_panel().child(div().size_full())),
                )
        }
    }

    /// Drawing panels again at the bounds they had changes nothing in their
    /// state: a view reading it, beside them in a view drawn again, is not
    /// built again for it.
    #[cfg(feature = "gpui-fast")]
    #[gpui::test]
    fn redrawing_panels_where_they_were_leaves_their_readers_retained(cx: &mut TestAppContext) {
        let renders = Rc::new(Cell::new(0));
        let state = cx.update(|cx| cx.new(|_| ResizableState::default()));
        let (view, cx) = cx.add_window_view({
            let state = state.clone();
            let renders = renders.clone();
            move |_, cx| ReaderBesidePanels {
                state: state.clone(),
                reader: cx.new(|_| StateReader { state, renders }),
            }
        });
        for _ in 0..3 {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
        let before = renders.get();
        for _ in 0..3 {
            view.update(cx, |_, cx| cx.notify());
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
        assert_eq!(renders.get(), before, "the reader rendered again");
    }

    #[gpui::test]
    fn dynamic_panel_lifecycle_is_owned_by_resizable_state(cx: &mut TestAppContext) {
        let state = cx.update(|cx| cx.new(|_| ResizableState::default()));

        cx.update(|cx| {
            state.update(cx, |state, cx| {
                state.bounds.size = size(px(400.), px(100.));
                state.panels.push(Default::default());
                state.sizes.push(px(400.));
                state.insert_panel(Some(px(200.)), None, cx);
                assert_eq!(state.sizes(), &vec![px(200.), px(200.)]);

                state.reset_panel(0, cx);
                assert_eq!(state.sizes(), &vec![px(200.), px(200.)]);

                state.remove_panel(0, cx);
                assert_eq!(state.sizes(), &vec![px(400.)]);

                state.clear();
                assert!(state.sizes().is_empty());
            });
        });
    }

    #[gpui::test]
    fn group_measures_panels_and_programmatic_resize_uses_drag_rules(cx: &mut TestAppContext) {
        let (cx, state, _) = harness(cx);
        let first = cx.debug_bounds("first-panel").unwrap();
        let second = cx.debug_bounds("second-panel").unwrap();
        assert_eq!(first.size.width + second.size.width, px(400.));

        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.resize_panel(0, px(220.), window, cx);
            });
            window.draw(cx).clear(cx);
        });

        state.read_with(cx, |state, _| {
            assert_eq!(state.sizes(), &vec![px(220.), px(180.)]);
        });
    }

    #[gpui::test]
    fn dragging_the_handle_resizes_and_emits_once(cx: &mut TestAppContext) {
        let (cx, state, resizes) = harness(cx);
        let boundary = cx.debug_bounds("second-panel").unwrap().left();

        cx.simulate_mouse_down(
            point(boundary - px(2.), px(50.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.simulate_mouse_move(
            point(boundary + px(10.), px(50.)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        cx.simulate_mouse_move(
            point(px(220.), px(50.)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        cx.simulate_mouse_up(
            point(px(220.), px(50.)),
            MouseButton::Left,
            Modifiers::default(),
        );

        state.read_with(cx, |state, _| {
            assert_eq!(state.sizes(), &vec![px(222.), px(178.)]);
        });
        assert_eq!(resizes.get(), 1);
    }

    #[gpui::test]
    fn dragging_before_the_next_paint_resizes_and_emits_once(cx: &mut TestAppContext) {
        let (cx, state, resizes) = harness(cx);
        let boundary = cx.debug_bounds("second-panel").unwrap().left();

        // Dispatch the whole gesture in one update. The simulation helpers
        // allow a paint between events and hide stale listener state.
        cx.update(|window, cx| {
            window.dispatch_event(
                gpui::MouseDownEvent {
                    position: point(boundary - px(2.), px(50.)),
                    button: MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
            for x in [boundary + px(10.), px(220.)] {
                window.dispatch_event(
                    gpui::MouseMoveEvent {
                        position: point(x, px(50.)),
                        pressed_button: Some(MouseButton::Left),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
            }
            assert_eq!(state.read(cx).drag.as_ref().map(|d| d.left), Some(0));
            assert_eq!(state.read(cx).sizes(), &vec![px(222.), px(178.)]);
            assert_eq!(resizes.get(), 0);

            // Repeated release and subsequent movement must not reuse the
            // active index from the gesture that just finished.
            for _ in 0..2 {
                window.dispatch_event(
                    gpui::MouseUpEvent {
                        position: point(px(220.), px(50.)),
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
            }
            window.dispatch_event(
                gpui::MouseMoveEvent {
                    position: point(px(260.), px(50.)),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
            assert_eq!(state.read(cx).drag.as_ref().map(|d| d.left), None);
            assert_eq!(state.read(cx).sizes(), &vec![px(222.), px(178.)]);
            assert_eq!(resizes.get(), 1);
        });
    }

    #[gpui::test]
    fn cancelled_drag_does_not_reuse_the_painted_index(cx: &mut TestAppContext) {
        let (cx, state, resizes) = harness(cx);
        let boundary = cx.debug_bounds("second-panel").unwrap().left();
        cx.simulate_mouse_down(
            point(boundary - px(2.), px(50.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.simulate_mouse_move(
            point(boundary + px(10.), px(50.)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        cx.update(|window, cx| {
            assert_eq!(state.read(cx).drag.as_ref().map(|d| d.left), Some(0));
            window.draw(cx).clear(cx);
            state.update(cx, |state, cx| state.resize_panel(0, px(210.), window, cx));
            cx.stop_active_drag(window);
            assert_eq!(state.read(cx).drag.as_ref().map(|d| d.left), None);

            // Cancel after painting the active index, then deliver queued
            // events without replacing that frame's listeners.
            window.dispatch_event(
                gpui::MouseMoveEvent {
                    position: point(px(260.), px(50.)),
                    pressed_button: Some(MouseButton::Left),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
            window.dispatch_event(
                gpui::MouseUpEvent {
                    position: point(px(260.), px(50.)),
                    button: MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
            assert_eq!(state.read(cx).sizes(), &vec![px(210.), px(190.)]);
            assert_eq!(state.read(cx).drag.as_ref().map(|d| d.left), None);
            assert_eq!(resizes.get(), 0);
        });
    }

    /// Reports every state its divider is rendered in, so a drag can be watched
    /// from outside the handle.
    ///
    /// `covered` lays an occluding overlay over the whole group after it, the
    /// way a sheet's backdrop or a toast would sit over a dock.
    struct HandleStateHarness {
        seen: Rc<RefCell<Vec<ResizeHandleState>>>,
        covered: bool,
    }

    impl Render for HandleStateHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let seen = self.seen.clone();
            div()
                .relative()
                .w(px(400.))
                .h(px(100.))
                .child(
                    h_resizable("handle-state")
                        .with_handle_appearance(Rc::new(
                            move |handle: &ResizeHandleContext, _: &mut Window, _: &mut App| {
                                let mut seen = seen.borrow_mut();
                                if seen.last() != Some(&handle.state()) {
                                    seen.push(handle.state());
                                }
                                // Nothing painted: this renderer is here to watch.
                                None
                            },
                        ))
                        .child(resizable_panel().size(px(150.)).child(div().size_full()))
                        .child(
                            resizable_panel()
                                .size(px(250.))
                                .child(div().size_full().debug_selector(|| "hs-second".into())),
                        ),
                )
                .when(self.covered, |this| {
                    this.child(div().absolute().inset_0().occlude())
                })
        }
    }

    /// A handle under something else does not answer the pointer.
    ///
    /// The listeners used to test the pointer against the handle's bounds,
    /// which read true through anything painted over it: a divider under a
    /// sheet's backdrop lit up as the pointer crossed where it lay, and a
    /// press there counted as a press on the handle. They ask the hitbox now,
    /// and an occluding element in front of it answers for it.
    #[gpui::test]
    fn a_covered_handle_stays_idle(cx: &mut TestAppContext) {
        let seen: Rc<RefCell<Vec<ResizeHandleState>>> = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view({
            let seen = seen.clone();
            move |_, _| HandleStateHarness {
                seen,
                covered: true,
            }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));

        let boundary = cx.debug_bounds("hs-second").unwrap().left();
        let on_handle = point(boundary - px(2.), px(50.));
        let draw = |cx: &mut VisualTestContext| cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.simulate_mouse_move(on_handle, None, Modifiers::default());
        draw(cx);
        cx.simulate_mouse_down(on_handle, MouseButton::Left, Modifiers::default());
        draw(cx);
        cx.simulate_mouse_up(on_handle, MouseButton::Left, Modifiers::default());
        draw(cx);

        assert_eq!(*seen.borrow(), vec![ResizeHandleState::Idle]);
    }

    #[gpui::test]
    fn a_handle_reports_the_press_and_the_drag_to_its_renderer(cx: &mut TestAppContext) {
        let seen: Rc<RefCell<Vec<ResizeHandleState>>> = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view({
            let seen = seen.clone();
            move |_, _| HandleStateHarness {
                seen,
                covered: false,
            }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));

        let boundary = cx.debug_bounds("hs-second").unwrap().left();
        let on_handle = point(boundary - px(2.), px(50.));
        let draw = |cx: &mut VisualTestContext| cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.simulate_mouse_move(on_handle, None, Modifiers::default());
        draw(cx);
        cx.simulate_mouse_down(on_handle, MouseButton::Left, Modifiers::default());
        draw(cx);
        cx.simulate_mouse_move(
            point(px(260.), px(50.)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        draw(cx);
        cx.simulate_mouse_up(
            point(px(390.), px(90.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        draw(cx);

        // Every one of these frames used to render `Idle`: the listeners wrote
        // their progress into a copy of the handle's state, so no renderer ever
        // saw a press, and `is_active` never once read true.
        assert_eq!(
            *seen.borrow(),
            vec![
                ResizeHandleState::Idle,
                ResizeHandleState::Hovered,
                ResizeHandleState::Pressed,
                ResizeHandleState::Dragging,
                ResizeHandleState::Idle,
            ]
        );
    }

    struct SizedGroupHarness;

    impl Render for SizedGroupHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(400.))
                .h(px(100.))
                .child(
                    h_resizable("sized-resizable").size(px(40.)).child(
                        resizable_panel()
                            .child(div().size_full().debug_selector(|| "sized-panel".into())),
                    ),
                )
        }
    }

    #[gpui::test]
    fn a_group_size_binds_the_cross_axis(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| SizedGroupHarness);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));

        let panel = cx.debug_bounds("sized-panel").unwrap();
        assert_eq!(panel.size.width, px(400.));
        assert_eq!(panel.size.height, px(40.));
    }
}
