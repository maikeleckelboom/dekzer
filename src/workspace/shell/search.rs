//! A transient library search session. Its only effects on the workspace
//! come from an explicit open or play action.
use super::*;
use crate::catalog::Location;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use library_core::store::{
    Ticket,
    search::{Hit, Kind, Matches, Target},
};

const PREVIEW: usize = 6;
const PAGE: usize = 20;

/// A playlist's or collection's identity in a result, and the column every
/// result's glyph is centered in.
const HIT_ART: f32 = 32.;

/// Keyboard gestures follow the order presented by the last frame. An async
/// result can change the model before its replacement frame is displayed.
#[derive(Default)]
struct PresentedResults {
    targets: Vec<Target>,
    selected: usize,
}

impl PresentedResults {
    fn new(rows: &[Hit], selected: usize) -> Self {
        Self {
            targets: rows.iter().map(|h| h.target.clone()).collect(),
            selected,
        }
    }

    fn selection(&self) -> Option<Target> {
        self.targets.get(self.selected).cloned()
    }

    fn step(&mut self, down: bool) -> Option<Target> {
        self.selected = if down {
            (self.selected + 1).min(self.targets.len().saturating_sub(1))
        } else {
            self.selected.saturating_sub(1)
        };
        self.selection()
    }
}

fn current_hit<'a>(rows: &'a [Hit], target: &Target) -> Option<(usize, &'a Hit)> {
    rows.iter().enumerate().find(|(_, h)| &h.target == target)
}

fn result_element(target: &Target) -> ElementId {
    match target {
        Target::Track(id) => ElementId::NamedInteger("search-track".into(), id.get() as u64),
        Target::Artist(id) => ElementId::NamedInteger("search-artist".into(), id.0 as u64),
        Target::Playlist(id) => ElementId::NamedInteger("search-playlist".into(), *id as u64),
        Target::Collection(id) => ElementId::NamedInteger("search-collection".into(), *id as u64),
        Target::Disc(root, id) => SharedString::from(format!("search-disc-{root}-{id}")).into(),
        Target::Release(root, id) => {
            SharedString::from(format!("search-release-{root}-{id}")).into()
        }
    }
}

pub(super) struct LibrarySearch {
    workspace: WeakEntity<Shell>,
    catalog: Entity<Catalog>,
    player: Entity<crate::playback::player::Player>,
    input: Entity<InputState>,
    ticket: Ticket,
    reader: Option<library_core::store::Handle>,
    filter: Option<Kind>,
    restore: Option<FocusHandle>,
    displayed: String,
    trace: Rc<diagnostics::SearchTrace>,
    complete: bool,
    returning: Option<Target>,
    rows: Matches,
    presented: Rc<std::cell::RefCell<PresentedResults>>,
    selected: usize,
    page: Option<usize>,
    status: String,
    scroll: ScrollHandle,
    bounds: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
}

impl Drop for LibrarySearch {
    fn drop(&mut self) {
        self.ticket.next();
    }
}

impl Shell {
    pub(super) fn open_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.close_settings(w, cx);
        self.search_open = true;
        self.search_visible = true;
        self.search.update(cx, |s, cx| {
            s.page = None;
            s.filter = None;
            if let Some(handle) = w
                .focused(cx)
                .filter(|h| *h != s.input.read(cx).focus_handle(cx))
            {
                s.restore = Some(handle);
            }
            s.input.update(cx, |i, cx| {
                i.focus(w, cx);
                i.select_all(w, cx);
            });
            s.query(true, cx);
        });
        cx.notify();
    }
    pub(super) fn restore_search(
        &mut self,
        visit: &crate::browse::router::SearchVisit,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_open = true;
        self.search_visible = true;
        let origin = self.browser(cx).map(|b| b.read(cx).list_focus(cx));
        self.search.update(cx, |s, cx| {
            s.restore = origin;
            s.input.update(cx, |i, cx| {
                i.set_value(visit.query.clone(), w, cx);
                i.focus(w, cx);
            });
            s.page = visit.page;
            s.filter = visit.filter;
            s.returning = Some(visit.selection.clone());
            s.query(false, cx);
        });
        cx.notify();
    }
    pub(super) fn open_filter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let browser = self.ensure_browser(w, cx);
        self.reveal_active_browser(w, cx);
        self.hide_suggestions(cx);
        browser.update(cx, |b, cx| {
            b.begin_navigation(cx);
            b.set_filter_open(true, w, cx)
        });
        cx.notify();
    }
    /// Closes the field and its suggestions, and returns to the browser.
    pub(super) fn close_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let origin = self.search.read(cx).restore.clone();
        self.hide_suggestions(cx);
        self.finish_search(origin, w, cx);
    }

    fn finish_search(
        &mut self,
        origin: Option<FocusHandle>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_open = false;
        self.search_visible = false;
        self.focus.focus(w, cx);
        let shell = cx.weak_entity();
        // Full results replace the dock. Its controls rejoin the dispatch tree on render.
        w.on_next_frame(move |w, cx| {
            let _ = shell.update(cx, |s, cx| {
                if s.search_open || !s.focus.is_focused(w) {
                    return;
                }
                let browser = s.browser(cx).map(|b| b.read(cx).list_focus(cx));
                if let Some(handle) = origin.into_iter().chain(browser).find(|h| h.is_rendered(w)) {
                    handle.focus(w, cx);
                }
            });
        });
        cx.notify();
    }
    pub(super) fn hide_suggestions(&mut self, cx: &mut Context<Self>) {
        self.search_visible = false;
        self.search.update(cx, |s, _| {
            s.ticket.next();
            s.page = None;
        });
        cx.notify();
    }
    /// Library search: always the whole library, so the field never changes
    /// meaning. Each browser filters its own rows in its own bar. The field
    /// opens centered over the window's top row, and closes when the
    /// listener leaves it.
    pub(super) fn search_field(&self, w: &Window, cx: &Context<Self>) -> AnyElement {
        let m = *materials(cx);
        let room = w.viewport_size().width
            - px(chrome::leading_width()
                + chrome::trailing_width()
                + 2. * crate::ui::theme::size::GAP);
        let full = self.search.read(cx).full_results();
        let width = if full {
            room.clamp(px(160.), px(520.))
        } else {
            (w.viewport_size().width - px(32.)).clamp(px(160.), px(560.))
        };
        let input = self.search.read(cx).input.clone();
        let focused = input.read(cx).focus_handle(cx).is_focused(w);
        let empty = input.read(cx).value().is_empty();
        let popup = self.search_visible && !self.search.read(cx).full_results() && !empty;
        let field = h_flex()
            .id("shell-search")
            .occlude()
            .relative()
            .flex_shrink_0()
            .w(width)
            .h(px(if full {
                crate::ui::theme::metrics().control
            } else {
                42.
            }))
            .pl(px(10.))
            .pr(px(6.))
            .gap(px(8.))
            .items_center()
            .rounded(px(crate::ui::theme::size::radius()))
            .border_1()
            .bg(m.overlay)
            .shadow_md()
            .border_color(if focused {
                m.accent.opacity(0.6)
            } else {
                m.control_line
            })
            .child(
                Icon::new(IconName::Search)
                    .size(px(14.))
                    .flex_shrink_0()
                    .text_color(m.text_faint),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&input)
                        .small()
                        .appearance(false)
                        .cleanable(true)
                        .aria_label("Search library"),
                ),
            )
            .when(empty && !focused, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .pr(px(4.))
                        .text_size(px(crate::ui::theme::size::label()))
                        .text_color(m.text_faint)
                        .child("Ctrl+K"),
                )
            })
            .capture_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "escape" => s.close_search(w, cx),
                    key @ ("up" | "down") if s.search_visible => {
                        s.search.update(cx, |search, cx| {
                            search.trace.key();
                            let target = search.presented.borrow_mut().step(key == "down");
                            if let Some((index, _)) = target
                                .as_ref()
                                .and_then(|t| current_hit(&search.rows.hits, t))
                            {
                                search.selected = index;
                            }
                            search.scroll.scroll_to_item(search.selected);
                            cx.notify();
                        })
                    }
                    _ => return,
                }
                w.prevent_default();
                cx.stop_propagation();
            }))
            .when(popup, |d| {
                d.child(
                    deferred(
                        div()
                            .absolute()
                            .top(px(42.))
                            .right(px(-1.))
                            .w(width)
                            .child(self.search.clone()),
                    )
                    .with_priority(2),
                )
            })
            .on_mouse_down_out(cx.listener(|s, e: &MouseDownEvent, w, cx| {
                let in_suggestions = s
                    .search
                    .read(cx)
                    .bounds
                    .get()
                    .is_some_and(|b| s.search_visible && b.contains(&e.position));
                if !in_suggestions && !s.search.read(cx).full_results() {
                    s.close_search(w, cx);
                }
            }));
        div()
            .absolute()
            .top(if full {
                px(0.)
            } else {
                px(crate::ui::theme::metrics().header + 12.)
            })
            .left_0()
            .right_0()
            .h(px(crate::ui::theme::metrics().header))
            .flex()
            .items_center()
            .justify_center()
            .child(field)
            .into_any_element()
    }
}
impl LibrarySearch {
    pub(super) fn stop(&mut self) -> Option<impl Future<Output = anyhow::Result<()>> + use<>> {
        self.ticket.next();
        self.reader.take().map(|reader| reader.drain())
    }

    pub(super) fn new(
        workspace: WeakEntity<Shell>,
        catalog: Entity<Catalog>,
        player: Entity<crate::playback::player::Player>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("Search library"));
        cx.subscribe_in(&input, w, |s: &mut Self, _, event, w, cx| match event {
            InputEvent::Focus | InputEvent::Change => {
                let _ = s.workspace.update(cx, |ws, cx| {
                    ws.search_visible = true;
                    cx.notify();
                });
                if matches!(event, InputEvent::Change)
                    && s.displayed != s.input.read(cx).value().trim()
                {
                    s.returning = None;
                    s.page = s.page.map(|_| 0);
                }
                s.query(true, cx);
            }
            InputEvent::PressEnter {
                secondary: true, ..
            } => {
                s.page = Some(0);
                s.query(false, cx);
            }
            InputEvent::PressEnter { shift, .. } => {
                let target = s.presented.borrow().selection();
                if let Some(target) = target {
                    if *shift {
                        s.play(&target, cx);
                    } else {
                        s.open(&target, w, cx);
                    }
                }
            }
            _ => {}
        })
        .detach();
        cx.subscribe(&catalog, |s: &mut Self, _, event, cx| {
            if matches!(
                event,
                CatalogEvent::Changed
                    | CatalogEvent::Published(_)
                    | CatalogEvent::Content
                    | CatalogEvent::PlaylistChanged { .. }
            ) && s
                .workspace
                .upgrade()
                .is_some_and(|w| w.read(cx).search_visible)
            {
                s.query(true, cx);
            }
        })
        .detach();
        Self {
            workspace,
            catalog,
            player,
            input,
            ticket: Ticket::default(),
            reader: None,
            filter: None,
            restore: None,
            displayed: String::new(),
            trace: Default::default(),
            complete: false,
            returning: None,
            rows: Matches::default(),
            presented: Default::default(),
            selected: 0,
            page: None,
            status: String::new(),
            scroll: ScrollHandle::new(),
            bounds: Default::default(),
        }
    }
    pub(super) fn query(&mut self, preserve: bool, cx: &mut Context<Self>) {
        if !crate::editing::accepting(cx) {
            return;
        }
        let generation = self.ticket.next();
        let text = self.input.read(cx).value().trim().to_owned();
        let selection = self
            .rows
            .hits
            .get(self.selected)
            .filter(|_| preserve && self.displayed == text)
            .map(|h| h.target.clone());
        if self.displayed != text {
            self.trace.query();
        }
        self.complete = false;
        if self.displayed != text || !preserve {
            *self.presented.borrow_mut() = PresentedResults::default();
            self.rows = Matches::default();
            self.selected = 0;
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        self.displayed = text.clone();
        self.status.clear();
        cx.notify();
        if text.is_empty() {
            return;
        }
        let Some(handle) = self.catalog.read(cx).handle() else {
            self.status = "Library unavailable".into();
            return;
        };
        let store = self
            .reader
            .get_or_insert_with(|| handle.independent())
            .clone();
        let limit = self.page.map_or(PREVIEW, |_| PAGE);
        let offset = self.page.unwrap_or(0) * limit;
        let filter = self.page.and(self.filter);
        let ticket = self.ticket.clone();
        let preview = self.page.is_none() && (!preserve || self.rows.hits.is_empty());
        cx.spawn(async move |this, cx| {
            for complete in [false, true] {
                if !complete && !preview {
                    continue;
                }
                if !ticket.is_current(generation) {
                    return;
                }
                let query = text.clone();
                let result = store
                    .query(&ticket, generation, move |s| {
                        if complete {
                            s.search_page(&query, limit, offset, filter, true)
                        } else {
                            s.search_starts(&query, limit)
                        }
                    })
                    .await;
                let failed = result.is_err();
                let _ = this.update(cx, |s, cx| {
                    if !ticket.is_current(generation) {
                        return;
                    }
                    match result {
                        Ok(rows) => {
                            if !rows.hits.is_empty() || complete {
                                let active = s.returning.as_ref().or_else(|| {
                                    s.rows
                                        .hits
                                        .get(s.selected)
                                        .filter(|_| s.selected > 0)
                                        .map(|h| &h.target)
                                        .or(selection.as_ref())
                                });
                                s.selected = rows
                                    .hits
                                    .iter()
                                    .position(|h| Some(&h.target) == active)
                                    .unwrap_or(0);
                                s.status = if rows.hits.is_empty() {
                                    "No results".into()
                                } else {
                                    String::new()
                                };
                                if complete
                                    || rows
                                        .hits
                                        .iter()
                                        .any(|h| Some(&h.target) == s.returning.as_ref())
                                {
                                    s.returning = None;
                                }
                                s.complete = complete;
                                s.rows = rows;
                                s.scroll.scroll_to_item(s.selected);
                            }
                        }
                        Err(e) => s.status = format!("Library search failed · {e}"),
                    }
                    cx.notify();
                });
                if failed {
                    break;
                }
            }
        })
        .detach();
    }
    fn play(&self, target: &Target, cx: &mut Context<Self>) {
        if let Some((
            _,
            Hit {
                target: Target::Track(id),
                ..
            },
        )) = current_hit(&self.rows.hits, target)
        {
            crate::browse::table::play_library(
                &self.catalog,
                &self.player,
                crate::catalog::ListeningList::Search(self.displayed.clone()),
                Some(id.get()),
                Command::Play,
                cx,
            );
        }
    }
    pub(super) fn full_results(&self) -> bool {
        self.page.is_some()
    }
    fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.page = None;
        self.ticket.next();
        let _ = self.workspace.update(cx, |ws, cx| {
            ws.finish_search(self.restore.clone(), w, cx);
        });
    }
    fn open(&mut self, target: &Target, w: &mut Window, cx: &mut Context<Self>) {
        let Some((_, hit)) = current_hit(&self.rows.hits, target) else {
            return;
        };
        let (target, title) = (target.clone(), hit.title.clone());
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let browser = workspace.update(cx, |ws, cx| ws.ensure_browser(w, cx));
        self.ticket.next();
        workspace.update(cx, |ws, cx| {
            ws.search_visible = false;
            ws.search_open = false;
            ws.reveal_active_browser(w, cx);
            cx.notify();
        });
        let visit = crate::browse::router::SearchVisit {
            query: self.displayed.clone(),
            page: self.page,
            filter: self.filter,
            selection: target.clone(),
        };
        browser.update(cx, |b, cx| b.remember_search(visit, cx));
        browser.update(cx, |b, cx| match target {
            Target::Track(id) => b.show_search_track(id, w, cx),
            Target::Artist(id) => b.show(Location::Artist { id, name: title }, w, cx),
            Target::Disc(root, id) => b.show(
                Location::Disc {
                    root: Some(root),
                    id,
                    title,
                },
                w,
                cx,
            ),
            Target::Release(root, id) => b.show(
                Location::Release {
                    root: Some(root),
                    id,
                    title,
                },
                w,
                cx,
            ),
            Target::Collection(id) => b.show(Location::Library(Some(id)), w, cx),
            Target::Playlist(id) => b.show(Location::Playlist(id), w, cx),
        });
        browser.read(cx).list_focus(cx).focus(w, cx);
    }
    fn row(
        &self,
        index: usize,
        hit: &Hit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::artwork::identity;
        use library_core::store::Subject;
        let m = *materials(cx);
        let group = hit.target.group();
        let glyph = |icon: IconName| {
            div()
                .w(px(HIT_ART))
                .flex_shrink_0()
                .flex()
                .justify_center()
                .child(Icon::new(icon).size(px(15.)).text_color(m.text_muted))
        };
        let leading = match hit.target {
            Target::Track(_) => glyph(IconName::Music),
            Target::Artist(_) => glyph(IconName::UserRound),
            Target::Disc(..) | Target::Release(..) => glyph(IconName::DiscAlbum),
            Target::Playlist(id) => identity::tile(Subject::Playlist(id), HIT_ART, window, cx),
            Target::Collection(id) => {
                if self
                    .catalog
                    .read(cx)
                    .collection(id)
                    .is_none_or(|c| c.online)
                {
                    identity::tile(Subject::Collection(id), HIT_ART, window, cx)
                } else {
                    identity::unavailable(HIT_ART, cx)
                }
            }
        };
        let leading = hit
            .artwork
            .and_then(|(root, disc)| {
                use crate::artwork::cover::{CoverQuery, Subject, View};
                CoverQuery {
                    subject: Subject::CatalogAlbum(disc),
                    view: View::Release,
                    revision: self.catalog.read(cx).cover_revision(Some(root), 0),
                }
                .image(None, HIT_ART, window, cx)
            })
            .map_or(leading, |(_, image)| {
                div()
                    .size(px(HIT_ART))
                    .flex_shrink_0()
                    .rounded(px(3.))
                    .overflow_hidden()
                    .child(img(image).size_full().object_fit(ObjectFit::Cover))
            });
        let target = hit.target.clone();
        v_flex()
            .id(result_element(&target))
            .flex_shrink_0()
            .child(
                h_flex()
                    .rounded(px(4.))
                    .items_center()
                    .when(self.selected == index, |d| d.bg(m.selected))
                    .child(
                        h_flex()
                            .id("search-hit")
                            .role(Role::ListBoxOption)
                            .aria_label(hit.title.clone())
                            .aria_description(hit.detail.clone())
                            .aria_selected(self.selected == index)
                            .flex_1()
                            .min_w_0()
                            .px(px(8.))
                            .py(px(4.))
                            .gap(px(8.))
                            .cursor_pointer()
                            .hover(|d| d.bg(m.hover))
                            .on_click(cx.listener(move |s, _, w, cx| s.open(&target, w, cx)))
                            .items_center()
                            .child(leading)
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(crate::ui::theme::size::text()))
                                            .child(hit.title.clone()),
                                    )
                                    .when(hit.context.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .text_size(px(crate::ui::theme::size::label()))
                                                .text_color(m.text_muted)
                                                .child(group),
                                        )
                                    })
                                    .when(!hit.context.is_empty(), |d| {
                                        d.child(
                                            crate::ui::facts::Facts::new(hit.context.clone())
                                                .separated(crate::ui::theme::size::label())
                                                .run()
                                                .text_size(px(crate::ui::theme::size::label()))
                                                .text_color(m.text_muted),
                                        )
                                    }),
                            ),
                    )
                    .when_some(
                        match hit.target {
                            Target::Track(id) => Some(id),
                            _ => None,
                        },
                        |d, id| {
                            d.child(
                                Button::new("play-search-hit")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Play)
                                    .accessibility_label(format!("Play {}", hit.title))
                                    .tooltip("Play Track (Shift+Enter)")
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.play(&Target::Track(id), cx)
                                    })),
                            )
                        },
                    ),
            )
            .into_any_element()
    }
}
impl Render for LibrarySearch {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let size = w.viewport_size();
        let rows = &self.rows.hits;
        let full = self.full_results();

        let bounds = self.bounds.clone();
        let presented = self.presented.clone();
        let frame = PresentedResults::new(rows, self.selected);
        let (trace, has_rows, complete) = (self.trace.clone(), !rows.is_empty(), self.complete);
        v_flex()
            .id("library-results")
            .on_prepaint(move |b, _, _| {
                *presented.borrow_mut() = frame;
                bounds.set(Some(b));
                trace.painted(has_rows, complete);
            })
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                    s.close(w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .occlude()
            .when(full, |d| {
                d.size_full()
                    .max_w(px(900.))
                    .mx_auto()
                    .px(px(18.))
                    .pt(px(10.))
                    .child(
                        h_flex()
                            .h(px(crate::ui::theme::metrics().header + 8.))
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Search results"),
                            )
                            .child(
                                Button::new("close-results")
                                    .ghost()
                                    .small()
                                    .label("Done")
                                    .on_click(cx.listener(|s, _, w, cx| s.close(w, cx))),
                            ),
                    )
            })
            .when(!full, |d| {
                d.w_full()
                    .max_h((size.height - px(118.)).max(px(80.)).min(px(385.)))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(m.control_line)
                    .bg(m.overlay)
                    .p(px(4.))
            })
            .when(!self.status.is_empty(), |d| {
                d.child(
                    div()
                        .px(px(8.))
                        .py(px(10.))
                        .text_size(px(crate::ui::theme::size::label()))
                        .text_color(m.text_muted)
                        .child(self.status.clone()),
                )
            })
            .when(full, |d| {
                d.child(
                    h_flex().flex_wrap().gap(px(4.)).pb(px(10.)).children(
                        [
                            ("All", None),
                            ("Tracks", Some(Kind::Track)),
                            ("Artists", Some(Kind::Artist)),
                            ("Releases", Some(Kind::Release)),
                            ("Playlists", Some(Kind::Playlist)),
                            ("Collections", Some(Kind::Collection)),
                        ]
                        .into_iter()
                        .map(|(label, filter)| {
                            Button::new(label)
                                .small()
                                .ghost()
                                .toggled(self.filter == filter)
                                .label(label)
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.filter = filter;
                                    s.page = Some(0);
                                    s.query(false, cx);
                                    s.input.read(cx).focus_handle(cx).focus(w, cx);
                                }))
                        }),
                    ),
                )
            })
            .child(
                v_flex()
                    .id("search-results")
                    .role(Role::ListBox)
                    .aria_label("Library results")
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(
                        rows.iter()
                            .enumerate()
                            .map(|(i, h)| self.row(i, h, w, cx))
                            .collect::<Vec<_>>(),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(px(6.))
                    // The way to every result is a footer, apart from the suggestions.
                    .when(!full && self.rows.more, |d| {
                        d.mt(px(4.)).pt(px(4.)).border_t_1().border_color(m.line)
                    })
                    .when(full, |d| d.py(px(8.)))
                    .when(self.page.is_some_and(|p| p > 0), |d| {
                        d.child(
                            Button::new("search-prev")
                                .small()
                                .ghost()
                                .label("Previous results")
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.page = s.page.map(|p| p.saturating_sub(1));
                                    s.query(false, cx);
                                })),
                        )
                    })
                    .when(self.rows.more || (!full && rows.len() > 1), |d| {
                        d.child(
                            Button::new("search-more")
                                .small()
                                .ghost()
                                .label(if self.page.is_none() {
                                    "View all results"
                                } else {
                                    "Next results"
                                })
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.page = Some(s.page.map_or(0, |p| p + 1));
                                    s.query(false, cx);
                                })),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Hit, PresentedResults, Target, current_hit, result_element};
    use library_core::store::{ArtistId, TrackId};

    fn hit(target: Target) -> Hit {
        Hit {
            target,
            title: "Same title".into(),
            detail: String::new(),
            context: Vec::new(),
            artwork: None,
        }
    }

    #[test]
    fn search_actions_follow_the_presented_entity_through_reranking() {
        let a = Target::Track(TrackId::from_key(41));
        let b = Target::Track(TrackId::from_key(42));
        let artist = Target::Artist(ArtistId(41));
        let first = vec![hit(a.clone()), hit(b.clone()), hit(artist.clone())];
        let mut frame = PresentedResults::new(&first, 0);
        let pressed = first[0].target.clone();
        let refined = vec![hit(artist.clone()), hit(b.clone()), hit(a.clone())];
        assert_eq!(current_hit(&refined, &pressed).unwrap().0, 2);
        assert_eq!(frame.selection(), Some(pressed.clone()));
        assert_eq!(frame.step(true), Some(b));
        assert!(current_hit(&refined[..2], &pressed).is_none());
        assert_ne!(result_element(&pressed), result_element(&artist));
        assert_ne!(
            result_element(&Target::Disc(1, 41)),
            result_element(&Target::Release(1, 41))
        );
        assert_ne!(
            result_element(&Target::Disc(1, 41)),
            result_element(&Target::Disc(2, 41))
        );
    }
}
