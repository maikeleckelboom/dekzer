//! One virtualized scroll surface for the introduction, CD dividers and recordings.
//! List item zero is presentation only. Selection, targets and playback always use
//! the music table's row indices and stable keys.
use super::*;
use crate::{browser::Browser, theme::size};
use gpui_kit::base::actions::{
    Cancel, SelectDown, SelectFirst, SelectLast, SelectPageDown, SelectPageUp, SelectUp,
};
use gpui_kit::component::{scroll::Scrollbar, table::TableEvent, v_virtual_list};
use std::rc::Rc;

const INTRO_HEIGHT: f32 = 144.;
const EMPTY_HEIGHT: f32 = 80.;

pub(super) struct ItemSizes {
    sections: Sections,
    pitch: f32,
    count: usize,
    sizes: Rc<Vec<Size<Pixels>>>,
}

impl MusicTable {
    fn release_row_height(&self, row: usize) -> f32 {
        if self.header(row).is_some() {
            size::HEADING
        } else {
            self.row_height
        }
    }

    fn release_sizes(&mut self) -> Rc<Vec<Size<Pixels>>> {
        let count = self.len();
        if let Some(layout) = &self.release_sizes
            && layout.count == count
            && layout.pitch == self.row_height
            && Arc::ptr_eq(&layout.sections.0, &self.rows.sections.0)
        {
            return layout.sizes.clone();
        }
        let mut sizes = vec![size(px(0.), px(self.row_height)); count + 1];
        sizes[0].height = px(INTRO_HEIGHT);
        for section in self.rows.sections.0.iter() {
            sizes[section.header + 1].height = px(size::HEADING);
        }
        if count == 0 {
            sizes.push(size(px(0.), px(EMPTY_HEIGHT)));
        }
        let sizes = Rc::new(sizes);
        self.release_sizes = Some(ItemSizes {
            sections: self.rows.sections.clone(),
            pitch: self.row_height,
            count,
            sizes: sizes.clone(),
        });
        sizes
    }

    fn release_row_top(&self, row: usize) -> f32 {
        let dividers = self.rows.sections.preceding(row);
        INTRO_HEIGHT + (row - dividers) as f32 * self.row_height + dividers as f32 * size::HEADING
    }
}

pub(super) fn bookmark(table: &TableState<MusicTable>) -> Viewport {
    let d = table.delegate();
    let y = -f32::from(
        table
            .vertical_scroll_handle
            .0
            .borrow()
            .base_handle
            .offset()
            .y,
    );
    let mut view = Viewport {
        scroll: y,
        ..Default::default()
    };
    if y >= INTRO_HEIGHT && !d.is_empty() {
        let mut rows = 0..d.len();
        while rows.start < rows.end {
            let mid = rows.start + (rows.end - rows.start) / 2;
            if d.release_row_top(mid + 1) <= y {
                rows.start = mid + 1;
            } else {
                rows.end = mid;
            }
        }
        view.anchor = d.selected_key(rows.start);
        view.within_row = y - d.release_row_top(rows.start);
    }
    view
}

pub(super) fn restore(table: &TableState<MusicTable>, view: &Viewport) {
    let d = table.delegate();
    let y = view
        .anchor
        .as_ref()
        .and_then(|k| d.position(k))
        .map_or(view.scroll, |row| {
            d.release_row_top(row) + view.within_row.clamp(0., d.release_row_height(row) - 0.01)
        });
    let mut scroll = table.vertical_scroll_handle.0.borrow_mut();
    scroll.deferred_scroll_to_item = None;
    scroll.base_handle.set_offset(point(px(0.), px(-y)));
}

pub(crate) fn surface(browser: &Browser, window: &Window, cx: &mut Context<Browser>) -> AnyElement {
    let table = &browser.table;
    let scroll = browser.release_scroll.clone();
    let (sizes, count) = table.update(cx, |t, _| {
        let sizes = t.delegate_mut().release_sizes();
        let mut shared = t.vertical_scroll_handle.0.borrow_mut();
        if let Some(request) = shared.deferred_scroll_to_item.take() {
            scroll.scroll_to_item(request.item_index + 1, request.strategy);
        }
        (sizes, t.delegate().len())
    });
    let focus = table.read(cx).focus_handle(cx);
    let focused = focus.is_focused(window) && window.last_input_was_keyboard();
    let outline = materials(cx).focus_line();
    let list = v_virtual_list(
        cx.entity(),
        "release-contents",
        sizes,
        move |b, items, w, cx| {
            let mut children = Vec::with_capacity(items.len());
            if items.contains(&0) {
                let browser = cx.weak_entity();
                children.push(
                    container_query(move |bounds, w, cx| {
                        browser
                            .update(cx, |b, cx| b.release_introduction(bounds.width, w, cx))
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| div().into_any_element())
                    })
                    .size_full()
                    .into_any_element(),
                );
            }
            // Kit measures the first item separately along the cross axis.
            if items.end <= 1 {
                return children;
            }
            b.table.update(cx, |t, cx| {
                let rows = items.start.saturating_sub(1)
                    ..items.end.saturating_sub(1).min(t.delegate().len());
                t.delegate_mut().visible_rows_changed(rows.clone(), w, cx);
                for row in rows {
                    children.push(release_row(t, row, w, cx));
                }
                if items.contains(&1) && t.delegate().is_empty() {
                    children.push(t.delegate_mut().render_empty(w, cx).into_any_element());
                }
            });
            children
        },
    )
    .track_scroll(&scroll)
    .with_sizing_behavior(ListSizingBehavior::Auto);
    let navigate = |delta: isize, page: bool| {
        let table = table.downgrade();
        move |_: &mut Window, cx: &mut App| {
            let _ = table.update(cx, |t, cx| {
                let d = t.delegate();
                if let Some(last) = d.len().checked_sub(1) {
                    let step = if page {
                        d.visible.len().saturating_sub(1).max(1) as isize
                    } else {
                        1
                    };
                    let at =
                        t.selected_row()
                            .map_or(if delta == isize::MAX { last } else { 0 }, |i| {
                                i.saturating_add_signed(delta.saturating_mul(step))
                                    .min(last)
                            });
                    t.set_selected_row(at, cx);
                }
            });
        }
    };
    let (up, down, first, last, prev, next) = (
        navigate(-1, false),
        navigate(1, false),
        navigate(isize::MIN, false),
        navigate(isize::MAX, false),
        navigate(-1, true),
        navigate(1, true),
    );
    div()
        .id("tracks-viewport")
        .flex_1()
        .min_h_0()
        .mx(px(4.))
        .key_context("MusicTracks")
        .child(
            div()
                .id("release-recordings")
                .size_full()
                .relative()
                .key_context("DataTable")
                .track_focus(&focus)
                .role(Role::Grid)
                .aria_label("Recordings")
                .aria_row_count(count)
                .aria_column_count(1)
                .on_action(move |_: &SelectUp, w, cx| up(w, cx))
                .on_action(move |_: &SelectDown, w, cx| down(w, cx))
                .on_action(move |_: &SelectFirst, w, cx| first(w, cx))
                .on_action(move |_: &SelectLast, w, cx| last(w, cx))
                .on_action(move |_: &SelectPageUp, w, cx| prev(w, cx))
                .on_action(move |_: &SelectPageDown, w, cx| next(w, cx))
                .on_action(cx.listener(|b, _: &Cancel, _, cx| {
                    b.table.update(cx, |t, cx| t.clear_selection(cx))
                }))
                .child(list)
                .child(Scrollbar::vertical(&scroll))
                .when(focused, |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(5.))
                            .border_1()
                            .border_color(outline),
                    )
                }),
        )
        .into_any_element()
}

fn release_row(
    table: &mut TableState<MusicTable>,
    row: usize,
    window: &mut Window,
    cx: &mut Context<TableState<MusicTable>>,
) -> AnyElement {
    let selected = table.selected_row() == Some(row);
    let focused = table.focus_handle(cx).is_focused(window);
    let view = cx.weak_entity();
    let m = *materials(cx);
    let d = table.delegate_mut();
    let height = d.release_row_height(row);
    let label = d.cell_label(row, 0, cx);
    let content = d
        .header(row)
        .is_none()
        .then(|| d.render_td(row, 0, window, cx).into_any_element());
    d.render_tr(row, window, cx)
        .role(Role::Row)
        .aria_row_index(row)
        .aria_selected(selected)
        .when_some(label, |r, label| r.aria_label(label))
        .when(selected && focused, |r| r.aria_active_descendant())
        .w_full()
        .h(px(height))
        .relative()
        .when(!selected, |d| d.hover(|d| d.bg(m.hover)))
        .when(selected, |d| d.bg(m.selected))
        .children(content)
        .on_click(cx.listener(move |t, e: &ClickEvent, w, cx| {
            cx.stop_propagation();
            t.focus_handle(cx).focus(w, cx);
            if !(e.modifiers().secondary(cx) || e.modifiers().shift) {
                t.set_selected_row(row, cx);
            }
            if e.click_count() == 2 {
                cx.emit(TableEvent::DoubleClickedRow(row));
            }
        }))
        .context_menu(move |menu, w, cx| {
            let Some(table) = view.upgrade() else {
                return menu;
            };
            table.update(cx, |t, cx| t.delegate_mut().context_menu(row, menu, w, cx))
        })
        .into_any_element()
}
