//! One release surface for a release and for each of its discs. A wide page
//! keeps the identity in a column beside one virtualized list of disc dividers
//! and recordings, led by the content origin it shares with the artwork and
//! any disc navigator; a narrow page leads that list with the identity
//! instead. Either lead is the list's item zero, so it scrolls with the
//! tracks, and it is presentation only. Selection, targets and
//! playback always use the music table's row indices and stable keys.
use super::*;
use crate::browse::browser::Browser;
use gpui_kit::base::actions::{
    Cancel, SelectDown, SelectFirst, SelectLast, SelectPageDown, SelectPageUp, SelectUp,
};
use gpui_kit::component::{scroll::Scrollbar, table::TableEvent, v_virtual_list};
use std::rc::Rc;

const EMPTY_HEIGHT: f32 = 80.;
use crate::browse::collection::ReleaseLayout as Preference;

/// The identity column's bounds at the standard type size: the narrowest
/// a listener can make it, the narrowest the default keeps before the page
/// becomes one column, and the widest.
const SIDE_MIN: f32 = 240.;
const SIDE_DEFAULT_MIN: f32 = 256.;
/// The listing already stacks artist credits below this width. Reserve room
/// for its number, title, action and time in that composition.
const TRACK_MIN: f32 = 384.;
const SIDE_MAX: f32 = 560.;
/// The identity's width until the listener chooses one. It does not follow
/// the page, so resizing the window gives and takes from the tracks alone.
const SIDE_DEFAULT: f32 = 320.;

/// Negotiate the identity's width after reserving a readable track row.
/// `chosen` is the width the listener gave it, at the standard type size;
/// it holds while the page has room, and the tracks take any more. Without
/// one, it keeps a fixed default. Automatic changes layout at
/// one width for every release, so moving between releases in a pane never
/// flips it; a long title wraps instead.
fn side_width(width: f32, preference: Preference, chosen: Option<f32>, scale: f32) -> Option<f32> {
    if preference == Preference::Single {
        return None;
    }
    let tracks = TRACK_MIN * scale;
    let floor = chosen.map_or(SIDE_DEFAULT_MIN, |c| c.clamp(SIDE_MIN, SIDE_DEFAULT_MIN)) * scale;
    let wanted = chosen.unwrap_or(SIDE_DEFAULT) * scale;
    (width >= floor + tracks)
        .then(|| wanted.clamp(floor, (width - tracks).min(SIDE_MAX * scale).max(floor)))
}

/// The widths a pointer can give the identity on a page `width` wide.
fn side_range(width: f32, scale: f32) -> (f32, f32) {
    let min = SIDE_MIN * scale;
    (
        min,
        (width - TRACK_MIN * scale).min(SIDE_MAX * scale).max(min),
    )
}

/// Where the identity column beside the tracks is scrolled, owned by the
/// browser rather than by the column's element. A disc of the release opens
/// with the column where it was, although the page has no discs to show for
/// the frames before the disc's tracks arrive. Another release, or leaving
/// the release page, starts the column at the top.
#[derive(Default)]
pub(crate) struct IdentityScroll {
    release: Option<DiscRef>,
    handle: ScrollHandle,
}

impl IdentityScroll {
    /// The column's handle for the page of `release`, at the top for a
    /// release other than the last one shown.
    fn for_release(&mut self, release: DiscRef) -> ScrollHandle {
        if self.release.as_ref() != Some(&release) {
            self.handle.set_offset(point(px(0.), px(0.)));
            self.release = Some(release);
        }
        self.handle.clone()
    }
    /// The browser shows something other than a release page.
    pub(crate) fn leave(&mut self) {
        self.release = None;
    }
}

/// A press on the identity's edge, from the button going down until it
/// ends: where it began, the width shown there, and the widths the page it
/// was pressed on allows.
pub(crate) struct EdgePress {
    origin: Pixels,
    start: f32,
    range: (f32, f32),
    scale: f32,
    /// The width the pointer gives the identity, at the standard type size.
    current: f32,
    #[cfg(windows)]
    _capture: Option<crate::ui::pointer_capture::PointerCapture>,
}

impl EdgePress {
    /// The identity's width with the pointer at `x`, at the standard type
    /// size. It is measured from the press, so the edge stays under the
    /// pointer through a limit and back.
    fn width_at(&self, x: Pixels) -> f32 {
        (self.start + f32::from(x - self.origin)).clamp(self.range.0, self.range.1) / self.scale
    }

    /// Follow the pointer to `x`; whether the width changed.
    fn follow(&mut self, x: Pixels) -> bool {
        let width = self.width_at(x);
        width != std::mem::replace(&mut self.current, width)
    }

    /// The width a release keeps: none when it ends where it began.
    fn kept(&self) -> Option<f32> {
        (self.current != self.start / self.scale).then_some(self.current)
    }
}

/// How a press on the identity's edge ends. Each ends exactly once.
#[derive(Clone, Copy, Debug, PartialEq)]
enum EdgeEnd {
    /// The button came up here.
    Release(Pixels),
    /// The press was taken away: the width stays where it is.
    Interrupt,
    /// Escape or a right click: the width the press began with.
    Cancel,
}

/// The drag a press on the identity's edge becomes; it draws nothing, as
/// the edge itself follows the pointer.
#[derive(Clone)]
struct IdentityEdge;
impl Render for IdentityEdge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The smallest artwork the identity column keeps on a short page.
const SIDE_ART_MIN: f32 = 96.;

/// The artwork of an identity column `side` wide on a page `height` tall,
/// whose names, actions and discs take `rest`: as wide as the column, but
/// never pushing the discs below the page.
pub(crate) fn side_art(side: f32, height: f32, rest: f32) -> f32 {
    (side - 2. * crate::ui::theme::size::INSET)
        .min(height - rest - crate::ui::theme::size::INSET)
        .max(SIDE_ART_MIN)
        .floor()
}

#[derive(Default)]
pub(super) struct ReleaseLayout {
    intro: Option<Introduction>,
    rows: Option<ItemSizes>,
    // Resolve the saved logical row after measuring the introduction.
    restore: Option<Viewport>,
}

struct Introduction {
    width: Pixels,
    side: Option<Pixels>,
    font: Font,
    scale: f32,
    density: crate::ui::theme::Density,
    /// The introduction leading the list, or nothing beside a column.
    height: Pixels,
    /// The identity column without its artwork and its discs. The artwork
    /// takes what remains; the discs follow it, and the column scrolls.
    side_rest: Pixels,
    discs: Arc<[Arc<Disc>]>,
    membership: Option<Arc<crate::catalog::discs::Membership>>,
    /// The disc navigator's choices, which is current and which have
    /// authored titles.
    scope: Vec<(Option<u32>, bool, bool)>,
}

struct ItemSizes {
    sections: Sections,
    pitch: f32,
    count: usize,
    sizes: Rc<Vec<Size<Pixels>>>,
}

impl MusicTable {
    fn release_row_height(&self, row: usize) -> f32 {
        if self.header(row).is_some() {
            divider_height(row)
        } else {
            self.row_height
        }
    }

    pub(crate) fn reset_release_layout(&mut self) {
        self.release_layout = Default::default();
    }

    fn intro_height(&self) -> f32 {
        self.release_layout
            .intro
            .as_ref()
            .map_or(0., |i| f32::from(i.height))
    }

    fn release_sizes(&mut self, height: Pixels) -> Rc<Vec<Size<Pixels>>> {
        let count = self.len();
        if let Some(layout) = &self.release_layout.rows
            && layout.sizes[0].height == height
            && layout.count == count
            && layout.pitch == self.row_height
            && Arc::ptr_eq(&layout.sections.0, &self.rows.sections.0)
        {
            return layout.sizes.clone();
        }
        let mut sizes = vec![size(px(0.), px(self.row_height)); count + 1];
        sizes[0].height = height;
        for section in self.rows.sections.0.iter() {
            sizes[section.header + 1].height = px(divider_height(section.header));
        }
        if count == 0 {
            sizes.push(size(px(0.), px(EMPTY_HEIGHT)));
        }
        let sizes = Rc::new(sizes);
        self.release_layout.rows = Some(ItemSizes {
            sections: self.rows.sections.clone(),
            pitch: self.row_height,
            count,
            sizes: sizes.clone(),
        });
        sizes
    }

    fn release_row_top(&self, row: usize) -> f32 {
        let dividers = self.rows.sections.preceding(row);
        let first = if dividers > 0 && self.header(0).is_some() {
            LISTING_DIVIDER - LISTING_FIRST_DIVIDER
        } else {
            0.
        };
        self.intro_height()
            + (row - dividers) as f32 * self.row_height
            + dividers as f32 * LISTING_DIVIDER
            - first
    }
}

/// A disc divider's height at `row`: the first leaves its section break to
/// what leads the list.
fn divider_height(row: usize) -> f32 {
    if row == 0 {
        LISTING_FIRST_DIVIDER
    } else {
        LISTING_DIVIDER
    }
}

pub(super) fn bookmark(table: &TableState<MusicTable>) -> Viewport {
    let d = table.delegate();
    if let Some(view) = &d.release_layout.restore {
        return view.clone();
    }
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
    if d.release_layout.intro.is_some() && y > 0. && y >= d.intro_height() && !d.is_empty() {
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

pub(super) fn restore(table: &mut TableState<MusicTable>, view: &Viewport) {
    table.delegate_mut().release_layout.restore = Some(view.clone());
    table
        .vertical_scroll_handle
        .0
        .borrow_mut()
        .deferred_scroll_to_item = None;
}

fn apply_viewport(table: &TableState<MusicTable>, view: &Viewport) {
    let d = table.delegate();
    let y = view
        .anchor
        .as_ref()
        .and_then(|k| d.position(k))
        .map_or(view.scroll, |row| {
            d.release_row_top(row) + view.within_row.clamp(0., d.release_row_height(row) - 0.01)
        });
    table
        .vertical_scroll_handle
        .0
        .borrow()
        .base_handle
        .set_offset(point(px(0.), px(-y)));
}

pub(crate) fn surface(cx: &Context<Browser>) -> AnyElement {
    let browser = cx.entity();
    div()
        .id("tracks-viewport")
        .flex_1()
        .min_h_0()
        .mx(px(4.))
        .key_context("MusicTracks")
        .child(
            container_query(move |bounds, w, cx| {
                browser.update(cx, |b, cx| surface_at(b, bounds, w, cx))
            })
            .size_full(),
        )
        .into_any_element()
}

fn surface_at(
    browser: &mut Browser,
    page: Size<Pixels>,
    window: &mut Window,
    cx: &mut Context<Browser>,
) -> AnyElement {
    // The release the page shows, named by its first disc; a disc outside a
    // release names itself. A page waiting for its discs names none and
    // keeps the column's position.
    let release = {
        let d = browser.table.read(cx).delegate();
        d.page_discs.first().map(|first| {
            first
                .release
                .as_ref()
                .or(browser.membership.as_ref())
                .map_or_else(|| first.id.clone(), |m| m.key.clone())
        })
    };
    let identity_scroll = release.map(|release| browser.identity_scroll.for_release(release));
    let browser: &Browser = browser;
    let scale = crate::ui::theme::size::type_scale();
    let font = window.text_style().font();
    let density = crate::ui::theme::density();
    let chosen = browser
        .identity_edge
        .as_ref()
        .map(|press| press.current)
        .or(browser.prefs.identity_width);
    let side = side_width(
        f32::from(page.width),
        browser.prefs.release_layout,
        chosen,
        scale,
    )
    .map(px);
    let width = (page.width - side.unwrap_or_default()).max(px(1.));
    let table = &browser.table;
    let scope: Vec<_> = browser
        .disc_choices()
        .iter()
        .map(|c| (c.number, c.current, !c.subtitle.is_empty()))
        .collect();
    let d = table.read(cx).delegate();
    let scroll = d.scroll.clone();
    let measured = d
        .release_layout
        .intro
        .as_ref()
        .filter(|s| {
            s.width == page.width
                && s.side == side
                && s.scale == scale
                && s.density == density
                && s.font == font
                && Arc::ptr_eq(&s.discs, &d.page_discs)
                && s.membership == browser.membership
                && s.scope == scope
        })
        .map(|s| (s.height, s.side_rest));
    let measure = |width: Pixels,
                   art: Option<f32>,
                   navigator: bool,
                   window: &mut Window,
                   cx: &mut Context<Browser>| {
        browser
            .release_identity(width, art, navigator, window, cx)
            .map_or(px(1.), |mut intro| {
                intro
                    .layout_as_root(
                        size(AvailableSpace::Definite(width), AvailableSpace::MaxContent),
                        window,
                        cx,
                    )
                    .height
            })
    };
    // Beside the tracks the identity is its own column, ending with the
    // discs, and the list starts with the shared content origin. Above the
    // tracks the discs come just before them.
    let (height, side_rest) = measured.unwrap_or_else(|| match side {
        Some(side) => {
            let mut lead = browser.tracks_lead();
            let lead = lead
                .layout_as_root(
                    size(AvailableSpace::Definite(width), AvailableSpace::MaxContent),
                    window,
                    cx,
                )
                .height;
            (lead, measure(side, Some(0.), false, window, cx))
        }
        None => (measure(width, None, true, window, cx), px(0.)),
    });
    let measured = measured.map(|(height, _)| height);
    let (sizes, count) = table.update(cx, |t, _| {
        let pitch_changed = t.delegate().listing_pitch_changes(f32::from(width));
        // Keep the same logical row in view when the introduction or the
        // row pitch changes beneath it.
        let viewport = t
            .delegate_mut()
            .release_layout
            .restore
            .take()
            .or_else(|| (measured.is_none() || pitch_changed).then(|| bookmark(t)));
        let d = t.delegate_mut();
        d.set_listing_width(f32::from(width));
        if measured.is_none() {
            d.release_layout.intro = Some(Introduction {
                width: page.width,
                side,
                scale,
                density,
                font,
                height,
                side_rest,
                discs: d.page_discs.clone(),
                membership: browser.membership.clone(),
                scope,
            });
        }
        let sizes = d.release_sizes(height);
        if let Some(viewport) = viewport {
            apply_viewport(t, &viewport);
        }
        let mut shared = t.vertical_scroll_handle.0.borrow_mut();
        if let Some(request) = shared.deferred_scroll_to_item.take() {
            scroll.scroll_to_item(request.item_index + 1, request.strategy);
        }
        (sizes, t.delegate().len())
    });
    let focus = table.read(cx).focus_handle(cx);
    let focused = focus.is_focused(window) && window.last_input_was_keyboard();
    let outline = materials(cx).focus_line();
    let stacked = side.is_none();
    let list = v_virtual_list(
        cx.entity(),
        "release-contents",
        sizes,
        move |b, items, w, cx| {
            let mut children = Vec::with_capacity(items.len());
            if items.contains(&0) {
                children.push(if stacked {
                    b.release_identity(width, None, true, w, cx)
                        .unwrap_or_else(|| div().into_any_element())
                } else {
                    b.tracks_lead()
                });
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
                    let at = d.cursor_row(t.selected_row()).map_or(
                        if delta == isize::MAX { last } else { 0 },
                        |i| {
                            i.saturating_add_signed(delta.saturating_mul(step))
                                .min(last)
                        },
                    );
                    t.set_selected_row(at, cx);
                    t.vertical_scroll_handle
                        .scroll_to_item(at, gpui_kit::ScrollStrategy::Nearest);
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
    let tracks = div()
        .id("release-recordings")
        .flex_1()
        .min_h_0()
        .w_full()
        .relative()
        .key_context("DataTable")
        .track_focus(&focus)
        .role(Role::Grid)
        .aria_label("Track list")
        .aria_row_count(count)
        .aria_column_count(1)
        .on_action(move |_: &SelectUp, w, cx| up(w, cx))
        .on_action(move |_: &SelectDown, w, cx| down(w, cx))
        .on_action(move |_: &SelectFirst, w, cx| first(w, cx))
        .on_action(move |_: &SelectLast, w, cx| last(w, cx))
        .on_action(move |_: &SelectPageUp, w, cx| prev(w, cx))
        .on_action(move |_: &SelectPageDown, w, cx| next(w, cx))
        .on_action(cx.listener(|b, _: &Cancel, _, cx| b.cancel_track_selection(cx)))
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
        });
    let listener = identity_edge_listener(browser.identity_edge.is_some(), cx.weak_entity());
    let Some(side) = side else {
        return gpui_kit::component::v_flex()
            .h_full()
            .w(width)
            .flex_shrink_0()
            .child(tracks)
            .child(listener)
            .into_any_element();
    };
    let recordings = gpui_kit::component::v_flex()
        .h_full()
        .w(width)
        .flex_shrink_0()
        .child(tracks);
    let art = side_art(
        f32::from(side),
        f32::from(page.height),
        f32::from(side_rest),
    );
    // Without discs the column has nothing to scroll, and a scroll container
    // laid out empty would clamp the browser's position to the top.
    let column = match (
        browser.release_identity(side, Some(art), true, window, cx),
        identity_scroll,
    ) {
        (Some(identity), Some(scroll)) => div()
            .id("release-identity")
            .w(side)
            .h_full()
            .flex_shrink_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(identity)
            .into_any_element(),
        _ => div().w(side).h_full().flex_shrink_0().into_any_element(),
    };
    // The edge is painted after the tracks, so no row, heading or hover
    // ever interrupts its line.
    gpui_kit::component::h_flex()
        .size_full()
        .relative()
        .items_start()
        .child(column)
        .child(recordings)
        .child(identity_edge(page.width, side, scale, cx))
        .child(listener)
        .into_any_element()
}

/// The edge between the identity and the tracks. The pointer moves it from
/// where it pressed, so a press alone never moves it; releasing keeps the
/// width where the button came up as the listener's own, Escape or a right
/// click restores the width the press began with, and a double click
/// restores the default.
fn identity_edge(
    page: Pixels,
    side: Pixels,
    scale: f32,
    cx: &mut Context<Browser>,
) -> impl IntoElement {
    let (min, max) = side_range(f32::from(page), scale);
    let kit = gpui_kit::component::resize_handle_appearance();
    // At rest the edge is the gap between the columns; the pointer finds
    // it, and it answers as every divider does.
    let appearance: gpui_kit::base::ResizeHandleRenderer = Rc::new(move |handle, w, cx| {
        let line = kit(handle, w, cx);
        if handle.state() == gpui_kit::base::ResizeHandleState::Idle {
            Some(div().w(px(1.)).h_full().into_any_element())
        } else {
            line
        }
    });
    div()
        .absolute()
        .top_0()
        .left(side)
        .h_full()
        .w(px(0.))
        .child(
            gpui_kit::base::resize_handle::<IdentityEdge, IdentityEdge>(
                "release-identity-edge",
                Axis::Horizontal,
            )
            .with_appearance(appearance)
            .on_drag(IdentityEdge, |edge, _, _, cx| cx.new(|_| edge.clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |b, e: &MouseDownEvent, window, cx| {
                    // A press whose release never arrived keeps its width.
                    b.end_identity_edge(EdgeEnd::Interrupt, cx);
                    if e.click_count > 1 {
                        b.set_identity_width(None, cx);
                        return;
                    }
                    b.identity_edge = Some(EdgePress {
                        origin: e.position.x,
                        start: f32::from(side),
                        range: (min, max),
                        scale,
                        current: f32::from(side) / scale,
                        #[cfg(windows)]
                        _capture: crate::ui::pointer_capture::PointerCapture::acquire(
                            window,
                            cx,
                            |b: &mut Browser, _, cx| {
                                b.end_identity_edge(EdgeEnd::Interrupt, cx);
                            },
                        ),
                    });
                    #[cfg(not(windows))]
                    let _ = window;
                    cx.notify();
                }),
            ),
        )
}

/// The window-wide listeners that carry a press on the identity's edge to
/// its end. They are installed whether or not a press is under way, and
/// whichever composition the page shows, so a release that arrives before
/// the next paint, or after the page turns to one column, still ends it.
fn identity_edge_listener(pressed: bool, browser: WeakEntity<Browser>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            if pressed {
                window.set_window_cursor_style(CursorStyle::ResizeLeftRight);
            }
            let moves = browser.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let _ = moves.update(cx, |b, cx| {
                    if e.pressed_button != Some(MouseButton::Left) {
                        // The release went elsewhere: keep the width shown.
                        b.end_identity_edge(EdgeEnd::Interrupt, cx);
                    } else if let Some(press) = b.identity_edge.as_mut()
                        && press.follow(e.position.x)
                    {
                        cx.notify();
                    }
                });
            });
            let ups = browser.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                    let _ = ups.update(cx, |b, cx| {
                        b.end_identity_edge(EdgeEnd::Release(e.position.x), cx)
                    });
                }
            });
            let cancels = browser.clone();
            window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture
                    && e.button == MouseButton::Right
                    && cancels
                        .update(cx, |b, cx| b.end_identity_edge(EdgeEnd::Cancel, cx))
                        .unwrap_or(false)
                {
                    cx.stop_propagation();
                }
            });
            let escapes = browser.clone();
            window.on_key_event(move |e: &KeyDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && e.keystroke.key == "escape"
                    && escapes
                        .update(cx, |b, cx| b.end_identity_edge(EdgeEnd::Cancel, cx))
                        .unwrap_or(false)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .size_full()
}

impl Browser {
    /// End a press on the identity's edge, if one is under way. Every way a
    /// press ends comes through here: a release keeps the width where the
    /// button came up, an interruption keeps the width shown, and a cancel
    /// restores the one it began with. Returns whether a press ended.
    fn end_identity_edge(&mut self, end: EdgeEnd, cx: &mut Context<Self>) -> bool {
        let Some(mut press) = self.identity_edge.take() else {
            return false;
        };
        let kept = match end {
            EdgeEnd::Release(x) => {
                press.follow(x);
                press.kept()
            }
            EdgeEnd::Interrupt => press.kept(),
            EdgeEnd::Cancel => None,
        };
        if let Some(width) = kept {
            self.set_identity_width(Some(width), cx);
        }
        cx.notify();
        true
    }

    /// The listener's width for the identity, as an edit they can undo.
    fn set_identity_width(&mut self, after: Option<f32>, cx: &mut Context<Self>) {
        let before = self.prefs.identity_width;
        if before == after {
            return;
        }
        self.prefs.identity_width = after;
        let browser = cx.weak_entity();
        crate::editing::record(cx, "Resize Release Identity", move |dir, _, cx| {
            browser.update(cx, |b, cx| {
                b.prefs.identity_width = *dir.values(&before, &after).1;
                cx.emit(crate::browse::browser::ViewChanged);
                cx.notify();
            })?;
            Ok(())
        });
        cx.emit(crate::browse::browser::ViewChanged);
        cx.notify();
    }
}

fn release_row(
    table: &mut TableState<MusicTable>,
    row: usize,
    window: &mut Window,
    cx: &mut Context<TableState<MusicTable>>,
) -> AnyElement {
    let primary = table.selected_row() == Some(row);
    let focused = table.focus_handle(cx).is_focused(window);
    let view = cx.weak_entity();
    let m = *materials(cx);
    let d = table.delegate_mut();
    let key = d.rows.key(row);
    let selected = primary || key.as_ref().is_some_and(|k| d.selection.marked.contains(k));
    let active = d
        .selection
        .cursor
        .as_ref()
        .map_or(primary, |k| Some(k) == key.as_ref());
    let height = d.release_row_height(row);
    let heading = d.header(row).is_some();
    // A disc heading answers the pointer only in its band, so its hover never
    // touches the tracks on either side.
    let band = if heading { LISTING_HEADING } else { height };
    let label = d.cell_label(row, 0, cx);
    let content = (!heading).then(|| d.render_td(row, 0, window, cx).into_any_element());
    let cell = d
        .render_tr(row, window, cx)
        .role(Role::GridCell)
        .aria_column_index(0)
        .aria_selected(selected)
        .when_some(label, |r, label| r.aria_label(label))
        .when(active && focused, |r| r.aria_active_descendant())
        .w_full()
        .h(px(band))
        .relative()
        .when(!selected, |d| d.hover(|d| d.bg(m.hover)))
        .when(primary, |d| d.bg(m.selected))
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
        });
    div()
        .id(("release-row", stable_element_key(key)))
        .role(Role::Row)
        .aria_row_index(row)
        .aria_selected(selected)
        .w_full()
        .h(px(height))
        .when(heading, |d| {
            d.flex()
                .flex_col()
                .justify_end()
                .pb(px(LISTING_HEADING_BELOW))
        })
        .child(cell)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{EdgePress, IdentityScroll, Preference, side_width};
    use gpui_kit::{point, px};
    use library_core::library::DiscRef;
    use std::path::PathBuf;

    #[test]
    fn the_identity_column_keeps_its_place_within_a_release() {
        let release = || DiscRef::Cue(PathBuf::from("Live Set (CD1).cue"));
        let mut scroll = IdentityScroll::default();
        scroll
            .for_release(release())
            .set_offset(point(px(0.), px(-94.)));
        // Disc 2 of the same release, after frames without discs.
        assert_eq!(scroll.for_release(release()).offset().y, px(-94.));
        let other = DiscRef::Cue(PathBuf::from("Long Form.cue"));
        assert_eq!(scroll.for_release(other).offset().y, px(0.));
        scroll
            .for_release(release())
            .set_offset(point(px(0.), px(-94.)));
        scroll.leave();
        assert_eq!(scroll.for_release(release()).offset().y, px(0.));
    }

    fn press(start: f32, scale: f32) -> EdgePress {
        EdgePress {
            origin: px(500.),
            start,
            range: (240. * scale, 560. * scale),
            scale,
            current: start / scale,
            #[cfg(windows)]
            _capture: None,
        }
    }

    #[test]
    fn the_identity_edge_follows_the_pointer_through_its_limits() {
        for scale in [1., 1.14] {
            let mut edge = press(320. * scale, scale);
            // A press alone, or a release where it began, keeps nothing.
            assert!(!edge.follow(px(500.)));
            assert_eq!(edge.kept(), None);
            // Past the widest limit it holds there.
            assert!(edge.follow(px(1_400.)));
            assert!((edge.current - 560.).abs() < 1e-3);
            assert!(!edge.follow(px(900.)));
            // Reversing measures from the press, so the edge meets the
            // pointer again exactly where it left it.
            assert!(edge.follow(px(500. - 40. * scale)));
            assert!((edge.current - 280.).abs() < 1e-3);
            assert!(edge.follow(px(-400.)));
            assert!((edge.current - 240.).abs() < 1e-3);
            // A release is measured where the button came up, not at the
            // last movement before it.
            edge.follow(px(500. + 10. * scale));
            assert!((edge.width_at(px(500. + 60. * scale)) - 380.).abs() < 1e-3);
        }
    }
    #[test]
    fn columns_yield_to_the_track_measure_and_restore_the_requested_layout() {
        for scale in [0.92, 1., 1.14] {
            assert!(side_width(560., Preference::Automatic, None, scale).is_none());
            let side = side_width(1200., Preference::Automatic, None, scale).unwrap();
            assert!(1200. - side >= super::TRACK_MIN * scale);
        }
        // Automatic keeps one breakpoint, whatever the release is called.
        let breakpoint = super::SIDE_DEFAULT_MIN + super::TRACK_MIN;
        assert!(side_width(breakpoint - 1., Preference::Automatic, None, 1.).is_none());
        assert!(side_width(breakpoint, Preference::Automatic, None, 1.).is_some());
        // The default does not follow the page, so a wider window widens
        // only the tracks.
        assert_eq!(
            side_width(1200., Preference::Automatic, None, 1.),
            Some(320.)
        );
        assert_eq!(
            side_width(2400., Preference::Automatic, None, 1.),
            Some(320.)
        );
        assert!(side_width(2000., Preference::Single, Some(400.), 1.).is_none());
    }
    #[test]
    fn a_chosen_width_holds_and_the_tracks_take_the_rest() {
        let side =
            |page: f32, chosen: f32| side_width(page, Preference::Automatic, Some(chosen), 1.);
        // Wider pages give the tracks the room; the identity keeps its width.
        assert_eq!(side(1200., 400.), Some(400.));
        assert_eq!(side(2400., 400.), Some(400.));
        // A narrower page takes from the identity down to the default's
        // floor, then becomes one column at the same width as before.
        assert_eq!(side(900., 400.), Some(400.));
        assert_eq!(side(640., 400.), Some(256.));
        assert_eq!(side(639., 400.), None);
        // A narrow choice keeps two columns on narrower pages.
        assert_eq!(side(800., 240.), Some(240.));
        assert_eq!(side(623., 240.), None);
        // Restoring room restores the choice.
        assert_eq!(side(1200., 240.), Some(240.));
    }
    #[test]
    fn the_artwork_gives_way_so_the_cds_stay_on_a_short_page() {
        use super::side_art;
        // A tall page shows the artwork as wide as the column.
        assert_eq!(side_art(320., 900., 300.), 296.);
        // A short page keeps the names, actions and discs in view.
        assert_eq!(side_art(320., 420., 300.), 108.);
        assert!(side_art(320., 420., 300.) + 300. + 12. <= 420.);
        // A tiny page keeps a recognizable cover and scrolls the column.
        assert_eq!(side_art(320., 200., 300.), 96.);
    }
}
