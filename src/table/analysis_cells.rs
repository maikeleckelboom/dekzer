//! A viewport owns one metadata subscription. The open inspector belongs to
//! the occurrence that opened it, even when a playlist repeats a Track.
use super::*;
use crate::{
    analysis_observation::{Observer, Query, Snapshot, State},
    musical_analysis::presentation::{self, Preparation, TargetScope, product},
    panels::{RouterEvent, preparation::action},
};
use analysis_core::{ArtifactState, CatalogPreview, RequestId, TrackKey, TrackSummary};
use gpui_kit::{base::Popover, component::v_flex};

#[derive(Default)]
pub(super) struct AnalysisCells {
    query: Option<Query>,
    watch: Option<(Entity<Observer>, Subscription)>,
    inspector: Option<(RowKey, Entity<Inspector>)>,
}

struct Inspector {
    key: TrackKey,
    title: String,
    history: Entity<Observer>,
    summary: Entity<Observer>,
    _subscriptions: [Subscription; 2],
    router: Option<Entity<crate::panels::Router>>,
}

fn summary(observer: &Observer, key: TrackKey) -> Option<&TrackSummary> {
    if let State::Ready(s) = observer.state()
        && let Snapshot::Summary(rows) = &s.data
    {
        rows.iter().find(|r| r.key == key)
    } else {
        None
    }
}

fn short_product(output: analysis_core::Output) -> &'static str {
    use analysis_core::Output;
    match output {
        Output::SpectralPreview => "Preview",
        Output::WaveformOverview => "Overview",
        Output::SpectralSummary => "Summary",
        Output::RegionalStems => "Regional audio",
    }
}

fn caption(row: &TrackSummary) -> String {
    if let Some(r) = &row.lead {
        let state = presentation::state(r, row.paused);
        if state == "fulfilled" && row.retained.is_empty() {
            return "Previously completed".into();
        }
        if state != "fulfilled" {
            let status = presentation::progress(r, row.paused).map_or_else(
                || presentation::state_name(state).to_owned(),
                |(done, total, _)| format!("{}%", done.saturating_mul(100) / total),
            );
            return format!("{status} · {}", short_product(r.output));
        }
    }
    match row.retained.as_slice() {
        [] => "No request".into(),
        [one] => format!("{} ready", short_product(*one)),
        many => format!("{} products retained", many.len()),
    }
}

impl MusicTable {
    pub(crate) fn filtered_preparation(&self) -> Option<(Preparation, String)> {
        let Contents::Library(p) = &self.rows.data else {
            return None;
        };
        if !p.loaded || p.search.trim().is_empty() {
            return None;
        }
        let keys = if p.scope.keys_are_entries() {
            &p.playlist_tracks[..]
        } else {
            &p.keys
        };
        if keys.is_empty() || keys.len() > analysis_core::SELECTION_LIMIT {
            return None;
        }
        let mut ids = keys.to_vec();
        ids.sort_unstable();
        ids.dedup();
        let count = ids.len();
        let noun = if count == 1 { "Track" } else { "Tracks" };
        Some((
            Preparation {
                catalog: p.catalog?,
                target: TargetScope::Catalog(analysis_core::Scope::Selection(ids)),
                name: format!("{count} filtered {}", noun.to_lowercase()),
            },
            format!("Prepare {count} Filtered {noun}"),
        ))
    }

    pub(super) fn analysis_selection(
        &self,
        row: usize,
        title: &str,
    ) -> Option<(Preparation, String)> {
        let mut ids: Vec<_> = self
            .target_indices(Some(row), None)
            .into_iter()
            .map(|i| match &self.rows.data {
                Contents::Library(p) if p.scope.keys_are_entries() => {
                    p.playlist_tracks.get(i).copied()
                }
                Contents::Library(p) => p.keys.get(i).copied(),
                Contents::Folder { .. } => self.folder_row(i).map(|row| row.id),
            })
            .collect::<Option<_>>()?;
        ids.sort_unstable();
        ids.dedup();
        let (target, name, label) = match ids.as_slice() {
            [id] => (
                analysis_core::Scope::Track(*id),
                title.to_owned(),
                "Prepare Track".into(),
            ),
            _ if (2..=analysis_core::SELECTION_LIMIT).contains(&ids.len()) => {
                let name = format!("{} selected tracks", ids.len());
                let label = format!("Prepare {} Selected Tracks", ids.len());
                (analysis_core::Scope::Selection(ids), name, label)
            }
            _ => return None,
        };
        Some((
            Preparation {
                catalog: self.analysis_catalog()?,
                target: TargetScope::Catalog(target),
                name,
            },
            label,
        ))
    }

    fn track_analysis_key(&self, row: usize) -> Option<TrackKey> {
        Some(TrackKey {
            catalog: self.analysis_catalog()?,
            track: self.catalog_row(row)?.id,
        })
    }

    pub(super) fn sync_analysis(&mut self, presented: bool, cx: &mut Context<TableState<Self>>) {
        let mut tracks: Vec<(i64, Option<CatalogPreview>)> = Vec::new();
        let mut seen = HashSet::new();
        let mut anchored = false;
        let catalog = self.analysis_catalog();
        if presented
            && self.context != ContextKind::Release
            && self.layout().has(Field::Analysis)
            && catalog.is_some()
        {
            for i in self
                .visible
                .clone()
                .take(analysis_core::TRACK_OBSERVATION_WINDOW)
            {
                if let Some(row) = self.catalog_row(i) {
                    if seen.insert(row.id) {
                        tracks.push((row.id, row.catalog_preview()));
                    }
                    if let Some((key, inspector)) = &self.analysis.inspector {
                        anchored |= self.rows.key(i).as_ref() == Some(key)
                            && Some(inspector.read(cx).key) == self.track_analysis_key(i);
                    }
                }
            }
        }
        if !anchored {
            self.analysis.inspector.take();
        }
        let query = catalog
            .filter(|_| !tracks.is_empty())
            .map(|catalog| Query::Summary { catalog, tracks });
        if self.analysis.query == query {
            return;
        }
        self.analysis.query = query.clone();
        let Some(query) = query else {
            self.analysis.watch.take();
            return;
        };
        if let Some((watch, _)) = &self.analysis.watch {
            watch.update(cx, |o, cx| o.replace(query, cx));
        } else {
            let watch = Observer::open(query, cx);
            let sub = cx.observe(&watch, |_, _, cx| cx.notify());
            self.analysis.watch = Some((watch, sub));
        }
    }

    fn analysis_summary<'a>(&'a self, row: usize, cx: &'a App) -> Option<&'a TrackSummary> {
        let (observer, _) = self.analysis.watch.as_ref()?;
        summary(observer.read(cx), self.track_analysis_key(row)?)
    }

    pub(super) fn analysis_label(&self, row: usize, cx: &App) -> String {
        if self.track_analysis_key(row).is_none() {
            return if matches!(self.rows.data, Contents::Folder { .. })
                && self.folder_lookup_done(row)
            {
                "Outside catalog"
            } else if self.folder_lookup_failed() {
                "Catalog lookup unavailable"
            } else {
                "Reading…"
            }
            .into();
        }
        if self
            .analysis
            .watch
            .as_ref()
            .is_some_and(|(o, _)| matches!(o.read(cx).state(), State::Unavailable(_)))
        {
            return "Status unavailable".into();
        }
        self.analysis_summary(row, cx)
            .map_or_else(|| "Reading…".into(), caption)
    }

    pub(super) fn analysis_cell(
        &self,
        row: usize,
        t: &Track,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        let m = *materials(cx);
        let label = self.analysis_label(row, cx);
        let muted = div()
            .text_size(px(crate::theme::size::TEXT_SMALL))
            .text_color(m.text_faint);
        let Some(key) = self.track_analysis_key(row) else {
            return muted.child(label).into_any_element();
        };
        let Some(anchor) = self.rows.key(row) else {
            return muted.into_any_element();
        };
        let id = self.cell_id(row);
        let open = self
            .analysis
            .inspector
            .as_ref()
            .is_some_and(|(a, _)| *a == anchor);
        let title = t.title.clone();
        let desc = format!("Inspect analysis for {title}");
        let fraction = self
            .analysis_summary(row, cx)
            .and_then(|s| presentation::progress(s.lead.as_ref()?, s.paused))
            .map(|(done, total, _)| done as f32 / total as f32);
        let weak = cx.weak_entity();
        let open_anchor = anchor.clone();
        let change = move |opening: bool, _: &mut Window, cx: &mut App| {
            let _ = weak.update(cx, |table, cx| {
                let d = table.delegate_mut();
                if !opening {
                    if d.analysis
                        .inspector
                        .as_ref()
                        .is_some_and(|(a, _)| a == &open_anchor)
                    {
                        d.analysis.inspector.take();
                    }
                } else if let Some((watch, _)) = &d.analysis.watch
                    && d.rows
                        .position(&open_anchor)
                        .and_then(|i| d.track_analysis_key(i))
                        == Some(key)
                {
                    let watch = watch.clone();
                    let router = d.browser.upgrade().and_then(|b| b.read(cx).router.clone());
                    let inspector =
                        cx.new(|cx| Inspector::new(key, title.clone(), watch, router, cx));
                    d.analysis.inspector = Some((open_anchor.clone(), inspector));
                }
                cx.notify();
            });
        };
        let inspector = self
            .analysis
            .inspector
            .as_ref()
            .filter(|(a, _)| *a == anchor)
            .map(|(_, i)| i.clone());
        let focus = window
            .use_keyed_state(("analysis-trigger-focus", id), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let click = change.clone();
        Popover::new(("track-analysis-popup", id))
            .w_full()
            .offset(px(3.))
            .open(open)
            .on_open_change(move |open, w, cx| change(*open, w, cx))
            .trigger_with(move |expanded, _, _| {
                let target = focus.clone();
                let a11y = click.clone();
                v_flex()
                    .id(("track-analysis", id))
                    .role(Role::Button)
                    .track_focus(&focus)
                    .key_context("PanelIconButton")
                    .aria_label(desc.clone())
                    .aria_description(label.clone())
                    .aria_expanded(expanded)
                    .min_w_0()
                    .w_full()
                    .justify_center()
                    .h(px(26.))
                    .text_size(px(crate::theme::size::TEXT_SMALL))
                    .text_color(m.text_muted)
                    .cursor_pointer()
                    .rounded(px(3.))
                    .border_1()
                    .border_color(transparent_black())
                    .hover(|d| d.bg(m.hover))
                    .focus_visible(|d| d.border_color(m.focus_line()))
                    .on_mouse_down(MouseButton::Left, move |_, w, cx| target.focus(w, cx))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .on_a11y_action(AccessibleAction::Click, move |_, w, cx| {
                        a11y(!expanded, w, cx)
                    })
                    .child(div().truncate().child(label.clone()))
                    .when_some(fraction, |d, f| {
                        d.child(
                            div()
                                .h(px(2.))
                                .w_full()
                                .bg(m.control)
                                .child(div().h_full().w(relative(f.clamp(0., 1.))).bg(m.accent)),
                        )
                    })
                    .into_any_element()
            })
            .content(move |_, _, _| div().children(inspector.clone()).into_any_element())
            .into_any_element()
    }
}

impl Inspector {
    fn new(
        key: TrackKey,
        title: String,
        summary: Entity<Observer>,
        router: Option<Entity<crate::panels::Router>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let history = Observer::open(
            Query::Tracks {
                catalog: key.catalog,
                tracks: vec![key.track],
                before: None,
                page_size: 4,
            },
            cx,
        );
        let subs = [
            cx.observe(&history, |_, _, cx| cx.notify()),
            cx.observe(&summary, |_, _, cx| cx.notify()),
        ];
        Self {
            key,
            title,
            history,
            summary,
            _subscriptions: subs,
            router,
        }
    }

    fn manage(&self, id: Option<RequestId>, cx: &mut App) {
        if let Some(router) = &self.router {
            router.update(cx, |_, cx| {
                cx.emit(RouterEvent::Analysis(id.map(|id| (self.key.catalog, id))))
            });
        }
    }
}

impl Render for Inspector {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let weak = cx.weak_entity();
        let summary = summary(self.summary.read(cx), self.key);
        let target = Preparation {
            catalog: self.key.catalog,
            target: presentation::TargetScope::Catalog(analysis_core::Scope::Track(self.key.track)),
            name: self.title.clone(),
        };
        let mut body = v_flex()
            .id("track-analysis-inspector")
            .role(Role::Group)
            .aria_label(format!("Analysis for {}", self.title))
            .w(px(332.).min(w.viewport_size().width - px(16.)))
            .max_h(w.viewport_size().height - px(32.))
            .overflow_y_scroll()
            .p(px(12.))
            .gap(px(7.))
            .bg(m.overlay)
            .rounded(px(6.))
            .border_1()
            .border_color(m.control_line)
            .text_color(m.text_muted)
            .text_size(px(crate::theme::size::TEXT_SMALL))
            .child(
                div()
                    .text_size(px(crate::theme::size::TITLE))
                    .text_color(m.text)
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.title.clone()),
            );
        if let Some(r) = summary.and_then(|s| s.lead.as_ref()) {
            let paused = summary.is_some_and(|s| s.paused);
            let status = presentation::state_name(presentation::state(r, paused));
            let detail = presentation::progress(r, paused)
                .map(|(n, total, unit)| format!(" · {n} / {total} {unit}"))
                .unwrap_or_default();
            body = body.child(format!("{status} · {}{detail}", product(r.output)));
            if let Some(reason) = r
                .resolution_error
                .as_ref()
                .or_else(|| r.member.as_ref()?.activity.detail.as_ref())
            {
                body = body.child(div().text_color(m.warning).child(reason.clone()));
            }
            if r.member
                .as_ref()
                .is_some_and(|m| m.artifact == ArtifactState::Partial)
            {
                body = body.child("A regional audio checkpoint is retained.");
            }
        }
        let observed = match self.history.read(cx).state() {
            State::Ready(s) => match &s.data {
                Snapshot::Tracks(rows) => rows.first(),
                _ => None,
            },
            State::Unavailable(detail) => {
                body = body.child(detail.clone());
                None
            }
            _ => None,
        };
        let mut ids = Vec::new();
        let mut missing = false;
        for output in analysis_core::TRACK_PRODUCTS {
            let lead = observed.and_then(|row| row.products.iter().find(|r| r.output == output));
            let state = lead.map(|r| presentation::state(r, summary.is_some_and(|s| s.paused)));
            let retained = summary.is_some_and(|s| s.retained.contains(&output));
            let busy = matches!(state, Some("resolving" | "running" | "paused" | "queued"));
            let ready_to_request = observed.is_some() && summary.is_some() && !busy && !retained;
            missing |= ready_to_request;
            if let Some(r) = lead {
                ids.push((r.request, r.output));
            }
            let target = target.clone();
            let status = match (state, retained) {
                (Some("fulfilled") | None, true) => "Retained".to_owned(),
                (Some(s), true) => format!("{} · Retained", presentation::state_name(s)),
                (Some("fulfilled"), false) => "Previously completed".into(),
                (Some(s), false) => presentation::state_name(s).into(),
                (None, false) if ready_to_request => String::new(),
                _ => "Reading…".into(),
            };
            body = body.child(
                h_flex()
                    .min_h(px(26.))
                    .gap(px(6.))
                    .child(div().flex_1().child(product(output)))
                    .when(!status.is_empty(), |d| {
                        d.child(
                            div()
                                .id(("product-status", output as usize))
                                .role(Role::Label)
                                .aria_value(format!("{} · {status}", product(output)))
                                .child(status),
                        )
                    })
                    .when(ready_to_request, |d| {
                        d.child(action(
                            ("prepare-product", output as usize),
                            "Prepare",
                            format!("Prepare {}", product(output)),
                            false,
                            move |w, cx| target.submit(output, false, w, cx),
                        ))
                    }),
            );
        }
        if missing {
            body = body.child(action(
                "analyze-all-track",
                "Analyze All",
                format!("Analyze all products for {}", self.title),
                false,
                move |w, cx| target.analyze_all(w, cx),
            ));
        }
        if let Some(row) = observed {
            for r in &row.requests {
                if !ids.iter().any(|(id, _)| *id == r.request) {
                    ids.push((r.request, r.output));
                }
            }
        }
        for (request, output) in ids {
            let panel = weak.clone();
            body = body.child(action(
                ("analysis-request", request.0 as u64),
                format!("Request {} · {}", request.0, product(output)),
                format!("Open request {} for {}", request.0, product(output)),
                false,
                move |_, cx| {
                    let _ = panel.update(cx, |p, cx| p.manage(Some(request), cx));
                },
            ));
        }
        body.child(action(
            "manage-analysis",
            "Manage analysis",
            "Manage analysis",
            false,
            move |_, cx| {
                let _ = weak.update(cx, |p, cx| p.manage(None, cx));
            },
        ))
    }
}
