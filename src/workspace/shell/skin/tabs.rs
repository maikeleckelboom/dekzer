use super::*;

/// The room each tab reserves for its close button beside its label.
pub(super) fn close_room(snap: impl Fn(f32) -> Pixels) -> Pixels {
    snap(TAB_CLOSE) + snap(TAB_GAP)
}

pub(super) fn tab_width(text: Pixels, snap: impl Fn(f32) -> Pixels) -> Pixels {
    let end = snap(TAB_CLOSE) + snap(TAB_GAP) + snap(TAB_END);
    (text + snap(1.) * 2. + snap(TAB_X) + end).clamp(snap(40.), snap(220.))
}

/// Natural width includes both focus edges and the reserved close button.
pub(super) fn label_width(group: &TabGroupContext, ix: usize, window: &Window, cx: &App) -> Pixels {
    let panel = &group.panels()[ix];
    let text = crate::ui::theme::label_width_weighted(
        tab_label(panel, cx),
        px(crate::ui::theme::size::text()),
        FontWeight::MEDIUM,
        window,
    );
    let natural = tab_width(text, |width| window.pixel_snap(px(width)));
    device_ceil(natural, window.scale_factor())
}

/// The smallest whole number of device pixels that holds `width`. Layout
/// snaps a half device pixel toward zero, which would take it from the label.
fn device_ceil(width: Pixels, scale: f32) -> Pixels {
    px((f32::from(width) * scale - 1e-3).ceil() / scale)
}

pub(super) fn keyboard_tab(
    tab: Stateful<Div>,
    group: &TabGroupContext,
    ix: usize,
    selected: bool,
    cx: &App,
) -> Stateful<Div> {
    let Some(pane) = panel_of(&group.panels()[ix]) else {
        return tab;
    };
    let group = group.clone();
    tab.track_focus(&pane.read(cx).tab_focus)
        .tab_index(0)
        .tab_stop(selected)
        .focus_visible(|d| {
            d.border_color(materials(cx).focus_line())
                .rounded(px(crate::ui::theme::size::radius()))
        })
        .on_key_down(move |event, window, cx| {
            if event.keystroke.modifiers.modified() {
                return;
            }
            let count = group.panels().len();
            let direction = match event.keystroke.key.as_str() {
                "left" => count - 1,
                "right" => 1,
                _ => return,
            };
            if let Some(next) = (1..=count)
                .map(|n| (ix + direction * n) % count)
                .find(|&i| group.panels()[i].visible(cx))
                && let Some(target) = panel_of(&group.panels()[next])
            {
                group.select_tab(next, window, cx);
                target.read(cx).tab_focus.clone().focus(window, cx);
                cx.stop_propagation();
            }
        })
}

/// The switcher has the same width in the fit calculation and the rendered strip.
pub(super) const SWITCHER: f32 = 26.;
pub(super) const SPACING: f32 = 2.;
/// The narrowest a tab becomes before the strip shows one tab and a
/// switcher: room for a few letters of its label beside the close button.
pub(super) const COMPACT_TAB: f32 = 76.;
/// The room a strip below a corner cluster needs beyond its labels before it
/// moves back beside the cluster.
pub(super) const RETURN_ROOM: f32 = 12.;

pub(super) struct TabLabels {
    widths: Vec<Pixels>,
    gaps: Pixels,
    all: Pixels,
    single: Pixels,
    several: bool,
}

pub(super) struct StripWidths {
    pub tabs: Pixels,
    pub overflow: bool,
    pub switcher: Pixels,
    /// The widest any tab may be while the strip compresses its tabs to
    /// keep every one of them in view.
    pub cap: Option<Pixels>,
    /// What every tab gives up of its reserved close slot, its label whole.
    pub cut: Option<Pixels>,
}

impl StripWidths {
    /// The width of a tab whose label needs `natural`.
    pub fn tab(&self, natural: Pixels) -> Pixels {
        match (self.overflow, self.cap, self.cut) {
            (true, ..) => self.tabs,
            (false, Some(cap), _) => natural.min(cap),
            (false, None, Some(cut)) => natural - cut,
            (false, None, None) => natural,
        }
    }
}

impl TabLabels {
    pub fn new(tabs: &[(usize, Pixels)], gap: Pixels) -> Self {
        let (total, widest) = tabs
            .iter()
            .fold((px(0.), px(0.)), |(total, widest), &(_, width)| {
                (total + width, widest.max(width))
            });
        let gaps = gap * tabs.len().saturating_sub(1) as f32;
        Self {
            widths: tabs.iter().map(|&(_, width)| width).collect(),
            gaps,
            all: total + gaps,
            single: widest,
            several: tabs.len() > 1,
        }
    }

    /// The widest a tab may be so that every tab fits in `budget`, the
    /// widest labels giving way first.
    fn cap(&self, budget: Pixels) -> Pixels {
        let mut widths = self.widths.clone();
        widths.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut room = budget - self.gaps;
        for (i, &width) in widths.iter().enumerate() {
            let rest = (widths.len() - i) as f32;
            if width * rest > room {
                return room / rest;
            }
            room -= width;
        }
        self.single
    }

    /// Whether every label fits `budget` whole: each tab may give up the
    /// close slot it reserves, as its close button can rise over its end,
    /// but never a letter of its label. A strip that has moved below a
    /// corner cluster needs [`RETURN_ROOM`] more before it returns.
    pub fn fits_whole(&self, budget: Pixels, below: bool, snap: impl Fn(f32) -> Pixels) -> bool {
        let spare = if below { snap(RETURN_ROOM) } else { px(0.) };
        let labels = self.all - close_room(&snap) * self.widths.len() as f32;
        snap(f32::from(labels)) + spare <= snap(f32::from(budget))
    }

    /// The budget excludes the strip's controls. When tabs no longer fit,
    /// the widest labels shorten; when even compact tabs do not fit,
    /// the strip shows the current tab and a switcher, which stays in place as
    /// the visible tab changes.
    pub fn fit(&self, budget: Pixels, snap: impl Fn(f32) -> Pixels) -> StripWidths {
        let all = snap(f32::from(self.all));
        if !self.several || all <= snap(f32::from(budget)) {
            return StripWidths {
                tabs: all.min(budget),
                overflow: false,
                switcher: px(0.),
                cap: None,
                cut: None,
            };
        }
        // First every tab gives up the same part of its reserved close slot,
        // keeping its label whole; its close button then rises over its end.
        let room = close_room(&snap);
        let count = self.widths.len() as f32;
        if self.all - room * count <= budget {
            let cut = snap(f32::from((self.all - budget) / count).ceil()).min(room);
            return StripWidths {
                tabs: (self.all - cut * count).min(budget),
                overflow: false,
                switcher: px(0.),
                cap: None,
                cut: Some(cut),
            };
        }
        let cap = snap(f32::from(self.cap(budget)).floor());
        if cap >= snap(COMPACT_TAB) {
            let tabs = self.widths.iter().map(|&w| w.min(cap)).sum::<Pixels>() + self.gaps;
            return StripWidths {
                tabs: tabs.min(budget),
                overflow: false,
                switcher: px(0.),
                cap: Some(cap),
                cut: None,
            };
        }
        let switcher = snap(SWITCHER);
        StripWidths {
            tabs: self.single.min((budget - switcher).max(px(0.))),
            overflow: true,
            switcher,
            cap: None,
            cut: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct InsertionSlot {
    ix: usize,
    x: Pixels,
}

pub(super) type TabBounds = Vec<(usize, Bounds<Pixels>)>;

/// Tab midpoints divide the drop area. Both halves bordering a gap and the
/// gap itself resolve to one slot, including when visible indices skip panels.
fn insertion_slot(
    tabs: &[(usize, Bounds<Pixels>)],
    count: usize,
    switcher: Pixels,
    x: Pixels,
) -> InsertionSlot {
    let mut previous_right = None;
    for &(ix, bounds) in tabs {
        if x < bounds.center().x {
            return InsertionSlot {
                ix,
                x: previous_right.map_or(bounds.left(), |right| (right + bounds.left()) * 0.5),
            };
        }
        previous_right = Some(bounds.right());
    }
    if let Some(&(ix, bounds)) = tabs.last()
        && x < bounds.right()
    {
        return InsertionSlot {
            ix: ix + 1,
            x: bounds.right(),
        };
    }
    InsertionSlot {
        ix: count,
        x: previous_right.unwrap_or_default() + switcher,
    }
}

pub(super) fn drop_targets(
    group: &TabGroupContext,
    bounds: Rc<RefCell<TabBounds>>,
    switcher: Pixels,
    cx: &App,
) -> Stateful<Div> {
    let group = group.clone();
    let count = group.panels().len();
    let ids: Rc<[_]> = group
        .panels()
        .iter()
        .map(|panel| panel.panel_id(cx))
        .collect();
    let slot =
        move |w: &Window| insertion_slot(&bounds.borrow(), count, switcher, w.mouse_position().x);
    let marker = Rc::new(Cell::new(None));
    let position = marker.clone();
    let color = materials(cx).accent;
    // This hitbox sits above the tab hitboxes and covers the entire strip.
    // It only handles dock payloads, leaving ordinary tab interactions intact.
    let targets = div().id("tab-insertion-target").absolute().inset_0().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                if let Some(x) = position.take() {
                    let width = w.pixel_snap(px(SPACING)).min(bounds.size.width);
                    let left = w
                        .pixel_snap(x - width * 0.5)
                        .clamp(bounds.left(), bounds.right() - width);
                    let inset = w.pixel_snap(px(3.));
                    w.paint_quad(fill(
                        Bounds::new(
                            point(left, bounds.top() + inset),
                            size(width, bounds.size.height - inset * 2.),
                        ),
                        color,
                    ));
                }
            },
        )
        .absolute()
        .inset_0(),
    );

    if group.is_droppable() {
        let preview = slot.clone();
        targets
            .drag_over::<DragPanel>(move |style, _, w, _| {
                marker.set(Some(preview(w).x));
                style
            })
            .on_drop(move |drag: &DragPanel, w, cx| {
                let mut ix = slot(w).ix;
                // The dock API indexes the group after removing the source tab.
                if drag.source() == group.node() && ids[..ix].contains(&drag.panel()) {
                    ix -= 1;
                }
                group.drop_panel(drag.clone(), Some(ix), true, w, cx);
            })
    } else {
        targets
    }
}

#[cfg(test)]
mod tests {
    use super::{
        InsertionSlot, RETURN_ROOM, SPACING, SWITCHER, TabLabels, device_ceil, insertion_slot,
        tab_width,
    };
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn music_tab_fits_its_name_and_close_slot_at_the_last_inline_pixel() {
        let music = tab_width(px(35.), px);
        // Text plus focus edges, insets, one gap and the close target.
        assert_eq!(music, px(85.));
        let library = tab_width(px(45.), px);
        let labels = TabLabels::new(&[(0, music), (2, library)], px(SPACING));
        let needed = music + library + px(SPACING);
        let natural = labels.fit(needed, px);
        assert!(!natural.overflow && natural.cap.is_none());
        // One pixel less takes from both reserved close slots, not a label
        // and never a tab.
        let compressed = labels.fit(needed - px(1.), px);
        assert!(!compressed.overflow && compressed.cap.is_none());
        assert_eq!(compressed.tab(library), library - px(1.));
        assert_eq!(compressed.tab(music), music - px(1.));
        // Once both close slots are spent, a label must give way.
        let spent = labels.fit(needed - super::close_room(px) * 2., px);
        assert_eq!(spent.cut, Some(super::close_room(px)));
        assert!(
            labels
                .fit(needed - super::close_room(px) * 2. - px(1.), px)
                .cut
                .is_none()
        );
    }

    #[test]
    fn a_strip_beside_the_caption_cluster_never_shortens_a_label() {
        // Queue, History and Activity in a sidebar under the caption buttons.
        let tabs = [
            (0, tab_width(px(42.), px)),
            (1, tab_width(px(46.), px)),
            (2, tab_width(px(52.), px)),
        ];
        let labels = TabLabels::new(&tabs, px(SPACING));
        let natural = tabs.iter().map(|&(_, w)| w).sum::<gpui_kit::Pixels>() + px(2. * SPACING);
        // Tabs may give up their reserved close slots, never their labels.
        let whole = natural - super::close_room(px) * 3.;
        assert!(labels.fits_whole(natural, false, px));
        assert!(labels.fits_whole(whole, false, px));
        // The strip shows every tab rather than a switcher.
        let snug = labels.fit(whole, px);
        assert!(!snug.overflow);
        for &(_, width) in &tabs {
            assert!(snug.tab(width) + super::close_room(px) >= width);
        }
        // One pixel short, a label would shorten: beside the cluster the
        // strip moves below instead.
        assert!(!labels.fits_whole(whole - px(1.), false, px));
        // Below the cluster it returns only with room to spare.
        assert!(!labels.fits_whole(whole, true, px));
        assert!(labels.fits_whole(whole + px(RETURN_ROOM), true, px));
    }

    #[test]
    fn natural_tab_widths_never_lose_a_device_pixel_to_layout_snapping() {
        // At 150 % the Library tab needed 60⅓ logical pixels: 90.5 device
        // pixels, which layout rounded down to 90 and truncated the label.
        assert_eq!(device_ceil(px(60. + 1. / 3.), 1.5), px(91. / 1.5));
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for width in [57., 60.5, 61., 95., 120.25] {
                let snapped = device_ceil(px(width), scale);
                let device = f32::from(snapped) * scale;
                assert!(snapped >= px(width - 1e-3));
                assert!((device - device.round()).abs() < 1e-3);
                assert!(f32::from(snapped) - width < 1. / scale);
            }
        }
    }

    #[test]
    fn tab_overflow_uses_the_space_left_by_strip_controls() {
        let labels = TabLabels::new(&[(0, px(120.)), (1, px(58.))], px(SPACING));
        // Two tabs at their natural widths occupy 180; without their close
        // slots 124; compact tabs need 136.
        let slots = f32::from(super::close_room(px)) * 2.;
        assert_eq!(180. - slots, 124.);
        for width in [100., 123., 124., 135., 136., 179., 180., 720.] {
            let strip = labels.fit(px(width), px);
            assert_eq!(strip.overflow, width < 124.);
            assert_eq!(strip.cut.is_some(), (124.0..180.0).contains(&width));
            assert!(strip.cap.is_none());
            let switcher = if strip.overflow { px(SWITCHER) } else { px(0.) };
            assert!(strip.tabs + switcher <= px(width));
            if strip.cut.is_none() && !strip.overflow {
                assert_eq!(strip.tabs, labels.all);
            }
        }
    }

    #[test]
    fn only_visible_tabs_contribute_gaps() {
        for (widths, total) in [
            (&[(2, px(60.))][..], 60.),
            (&[(0, px(60.)), (2, px(40.)), (5, px(50.))][..], 154.),
        ] {
            let labels = TabLabels::new(widths, px(SPACING));
            assert_eq!(labels.fit(px(200.), px).tabs, px(total));
        }
    }

    #[test]
    fn gap_and_adjacent_halves_share_one_drop_slot() {
        let rect = |x, w| Bounds::new(point(px(x), px(0.)), size(px(w), px(28.)));
        let tabs = [
            (0, rect(20., 60.)),
            (2, rect(82., 40.)),
            (3, rect(124., 50.)),
        ];
        for (x, ix, marker) in [
            (20., 0, 20.),
            (60., 2, 81.),
            (81., 2, 81.),
            (83., 2, 81.),
            (123., 3, 123.),
            (150., 4, 174.),
            (200., 4, 174.),
        ] {
            assert_eq!(
                insertion_slot(&tabs, 4, px(0.), px(x)),
                InsertionSlot { ix, x: px(marker) }
            );
        }
    }

    #[test]
    fn overflow_distinguishes_the_visible_tabs_trailing_half_from_append() {
        let bounds = Bounds::new(point(px(20.), px(0.)), size(px(60.), px(28.)));
        let tabs = [(1, bounds)];
        assert_eq!(
            insertion_slot(&tabs, 4, px(SWITCHER), px(60.)),
            InsertionSlot { ix: 2, x: px(80.) }
        );
        assert_eq!(
            insertion_slot(&tabs, 4, px(SWITCHER), px(112.)),
            InsertionSlot { ix: 4, x: px(106.) }
        );
    }
}
