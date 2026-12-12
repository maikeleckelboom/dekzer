//! A viewport owns one metadata subscription. The open inspector belongs to
//! the occurrence that opened it, even when a playlist repeats a Track.
use super::*;

/// The analysis state is still being read.
const READING: &str = "Reading…";
use crate::{
    analysis::controls::action,
    analysis::host::{
        observation::{Observer, Query, RequestAction, Snapshot, State},
        presentation::{self, Preparation, TrackState, product},
    },
    browse::router::RouterEvent,
    ui::theme::{Materials, size},
};
use analysis_core::{CatalogPreview, RequestId, TrackKey, TrackRequest, TrackSummary};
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
    products: Entity<Observer>,
    summary: Entity<Observer>,
    _subscriptions: [Subscription; 2],
    router: Option<Entity<crate::browse::router::Router>>,
    notice: Option<String>,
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

impl MusicTable {
    pub(super) fn observes_analysis(&self) -> bool {
        [Field::Analysis, Field::Bpm, Field::Key]
            .iter()
            .any(|&f| self.layout().has(f))
    }

    pub(super) fn musical_label(&self, row: usize, field: Field, cx: &App) -> String {
        let Some(m) = self
            .analysis_summary(row, cx)
            .and_then(|s| s.music.as_ref())
        else {
            return "–".into();
        };
        if field == Field::Bpm {
            m.bpm
                .map_or_else(|| "Unknown".into(), |v| format!("{v:.2}"))
        } else {
            key_label(m.authored_key, m.harmony)
        }
    }
    pub(crate) fn filtered_preparation(&self) -> Option<Preparation> {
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
        Some(Preparation::catalog(
            p.catalog?,
            analysis_core::Scope::Selection(ids),
            format!("{count} filtered {}", noun.to_lowercase()),
            &format!("{count} Filtered {noun}"),
        ))
    }

    pub(super) fn analysis_selection(&self, row: usize, title: &str) -> Option<Preparation> {
        if self
            .catalog_row(row)
            .is_some_and(|r| r.registered_id().is_none())
        {
            return None;
        }
        let mut ids: Vec<_> = self
            .target_indices(Some(row), None)
            .into_iter()
            .map(|i| match &self.rows.data {
                Contents::Library(p) if p.scope.keys_are_entries() => {
                    p.playlist_tracks.get(i).copied()
                }
                Contents::Library(p) => p.keys.get(i).copied(),
                Contents::Folder { .. } => self
                    .folder_row(i)
                    .and_then(store::Row::registered_id)
                    .map(store::TrackId::get),
            })
            .collect::<Option<_>>()?;
        ids.sort_unstable();
        ids.dedup();
        let catalog = self.analysis_catalog()?;
        match ids.as_slice() {
            [id] => Some(Preparation::catalog(
                catalog,
                analysis_core::Scope::Track(*id),
                title.to_owned(),
                "Track",
            )),
            _ if (2..=analysis_core::SELECTION_LIMIT).contains(&ids.len()) => {
                let count = ids.len();
                Some(Preparation::catalog(
                    catalog,
                    analysis_core::Scope::Selection(ids),
                    format!("{count} selected tracks"),
                    &format!("{count} Tracks"),
                ))
            }
            _ => None,
        }
    }

    fn track_analysis_key(&self, row: usize) -> Option<TrackKey> {
        Some(TrackKey {
            catalog: self.analysis_catalog()?,
            track: self.catalog_row(row)?.registered_id()?.get(),
        })
    }

    pub(super) fn sync_analysis(&mut self, presented: bool, cx: &mut Context<TableState<Self>>) {
        let mut tracks: Vec<(i64, Option<CatalogPreview>)> = Vec::new();
        let mut seen = HashSet::new();
        let mut anchored = false;
        let catalog = self.analysis_catalog();
        if presented
            && self.context != ContextKind::Release
            && self.observes_analysis()
            && catalog.is_some()
        {
            for i in self
                .visible
                .clone()
                .take(analysis_core::TRACK_OBSERVATION_WINDOW)
            {
                if let Some(row) = self.catalog_row(i).filter(|r| r.registered_id().is_some()) {
                    if seen.insert(row.id) {
                        tracks.push((row.id.get(), row.catalog_preview()));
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

    fn analysis_state(&self, row: usize, cx: &App) -> Result<TrackState, &'static str> {
        if self
            .analysis
            .watch
            .as_ref()
            .is_some_and(|(o, _)| matches!(o.read(cx).state(), State::Unavailable(_)))
        {
            return Err("Status unavailable");
        }
        if self.track_analysis_key(row).is_none() {
            if self.folder_lookup_failed() {
                return Err("Status unavailable");
            }
            if self.catalog_row(row).is_some() || self.folder_lookup_done(row) {
                return Err("Register to analyze");
            }
            return Err(READING);
        }
        self.analysis_summary(row, cx)
            .map(TrackState::of)
            .ok_or(READING)
    }

    pub(super) fn analysis_label(&self, row: usize, cx: &App) -> String {
        self.analysis_state(row, cx)
            .map_or_else(str::to_owned, TrackState::label)
    }

    pub(super) fn analysis_cell(
        &self,
        row: usize,
        t: &Arc<Track>,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        let m = *materials(cx);
        let state = self.analysis_state(row, cx);
        let label = self.analysis_label(row, cx);
        let muted = div()
            .text_size(px(crate::ui::theme::size::text_small()))
            .text_color(m.text_faint);
        let Some(key) = self.track_analysis_key(row) else {
            return state_mark(state, &label, &m, ("analysis-state", self.cell_id(row)))
                .into_any_element();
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
        let desc = format!("Analysis for {title}");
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
            // Center the trigger on the row's text line.
            .h_full()
            .flex()
            .items_center()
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
                    .px(px(4.))
                    .text_size(px(crate::ui::theme::size::text_small()))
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
                    .child(state_mark(state, &label, &m, ("analysis-state", id)))
                    .into_any_element()
            })
            .content(move |_, _, _| div().children(inspector.clone()).into_any_element())
            .into_any_element()
    }
}

/// The resting cell stays quiet: a dash for nothing yet, a check for a
/// fully analyzed track, words only while something is happening or wrong.
fn state_mark(
    state: Result<TrackState, &'static str>,
    label: &str,
    m: &Materials,
    id: impl Into<ElementId>,
) -> Div {
    let line = || h_flex().min_w_0().gap(px(5.)).items_center();
    let words = |text: &str, color: Hsla| {
        line().child(div().truncate().text_color(color).child(text.to_owned()))
    };
    let icon = |name: IconName, color: Hsla| {
        Icon::new(name)
            .size(px(crate::ui::theme::size::ICON_SMALL))
            .text_color(color)
    };
    match state {
        Err(text @ (READING | "Preparing waveform preview" | "Preparing playback waveform")) => {
            line().child(crate::ui::activity::Activity::running(
                id,
                text.trim_end_matches('…'),
            ))
        }
        Err(text) => words(text, m.text_faint),
        Ok(TrackState::NotAnalyzed) => words("–", m.text_faint),
        Ok(TrackState::Analyzed) => line().child(icon(IconName::Check, m.text_faint)),
        Ok(TrackState::Partial | TrackState::Paused) => words(label, m.text_faint),
        Ok(TrackState::Waiting) => words(label, m.text_muted),
        Ok(TrackState::Problem(reason)) => line()
            .child(icon(IconName::TriangleAlert, m.warning))
            .child(div().truncate().text_color(m.text_muted).child(reason)),
        Ok(TrackState::Analyzing(fraction)) => v_flex()
            .min_w_0()
            .gap(px(3.))
            .child(div().truncate().text_color(m.text).child(label.to_owned()))
            .children(fraction.map(|f| {
                div()
                    .h(px(2.))
                    .w_full()
                    .rounded(px(1.))
                    .bg(m.control)
                    .child(div().h_full().w(relative(f.clamp(0., 1.))).bg(m.accent))
            })),
    }
}

impl Inspector {
    fn new(
        key: TrackKey,
        title: String,
        summary: Entity<Observer>,
        router: Option<Entity<crate::browse::router::Router>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let products = Observer::open(
            Query::Tracks {
                catalog: key.catalog,
                tracks: vec![key.track],
                before: None,
                page_size: 1,
            },
            cx,
        );
        let subs = [
            cx.observe(&products, |_, _, cx| cx.notify()),
            cx.observe(&summary, |_, _, cx| cx.notify()),
        ];
        Self {
            key,
            title,
            products,
            summary,
            _subscriptions: subs,
            router,
            notice: None,
        }
    }

    fn show_workload(&self, id: RequestId, cx: &mut App) {
        if let Some(router) = &self.router {
            router.update(cx, |_, cx| {
                cx.emit(RouterEvent::Analysis(Some((self.key.catalog, id))))
            });
        }
    }

    fn retry(&mut self, id: RequestId, cx: &mut Context<Self>) {
        let task = crate::analysis::host::observation::control_request(
            self.key.catalog,
            id,
            RequestAction::Retry,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.notice = result.err().map(|e| format!("{e:#}"));
                cx.notify();
            });
        })
        .detach();
    }
}

/// One product's state for the inspector, with the stored diagnostic.
fn product_state(
    lead: Option<&TrackRequest>,
    retained: bool,
    paused: bool,
) -> (String, Option<String>) {
    if retained {
        return ("Ready".into(), None);
    }
    let Some(lead) = lead else {
        return ("Not analyzed".into(), None);
    };
    let detail = lead
        .resolution_error
        .clone()
        .or_else(|| lead.member.as_ref()?.activity.detail.clone());
    let text = match presentation::request_state(lead) {
        "running" | "queued" | "resolving" if paused => "Paused".into(),
        "running" => match presentation::fraction(lead) {
            Some(f) => format!("Analyzing {}%", (f * 100.).floor() as u32),
            None => "Analyzing".into(),
        },
        "queued" | "resolving" => "Waiting".into(),
        "paused" => "Paused".into(),
        "fulfilled" => "Not retained".into(),
        state @ ("unavailable" | "failed" | "outdated" | "canceled") => {
            return (
                presentation::problem(state, detail.as_deref()).into(),
                detail,
            );
        }
        _ => "Not analyzed".into(),
    };
    (text, None)
}

fn key_label(
    authored: Option<analysis_core::musical::Key>,
    harmony: analysis_core::musical::Harmony,
) -> String {
    use analysis_core::musical::Harmony;
    if let Some(key) = authored.or_else(|| harmony.key()) {
        format!("{} · {}", key.name(true), key.camelot())
    } else if matches!(harmony, Harmony::Ambiguous(..)) {
        "Ambiguous".into()
    } else {
        "Unknown".into()
    }
}

impl Render for Inspector {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let weak = cx.weak_entity();
        let summary = summary(self.summary.read(cx), self.key);
        let paused = summary.is_some_and(|s| s.paused);
        let state = summary.map(TrackState::of);
        let target = Preparation::catalog(
            self.key.catalog,
            analysis_core::Scope::Track(self.key.track),
            self.title.clone(),
            "Track",
        );
        let mut body = v_flex()
            .id("track-analysis-inspector")
            .role(Role::Group)
            .aria_label(format!("Analysis for {}", self.title))
            .w(px(300.).min(w.viewport_size().width - px(16.)))
            .max_h(w.viewport_size().height - px(32.))
            .overflow_y_scroll()
            .p(px(size::INSET))
            .gap(px(size::GAP))
            .bg(m.overlay)
            .rounded(px(size::radius()))
            .border_1()
            .border_color(m.control_line)
            .text_color(m.text_muted)
            .text_size(px(size::text_small()))
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(size::text()))
                            .text_color(m.text)
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.title.clone()),
                    )
                    .child(match state {
                        Some(state) => div().child(state.label()),
                        None => div().child(crate::ui::activity::Activity::running(
                            "inspector-reading",
                            "Reading",
                        )),
                    }),
            );
        if let Some(music) = summary.and_then(|s| s.music.as_ref()) {
            let tempo = music.bpm.map_or_else(
                || "No clear tempo".to_string(),
                |bpm| format!("{bpm:.2} BPM"),
            );
            let interpretation =
                format!("{tempo} · {}", key_label(music.authored_key, music.harmony));
            body = body.child(
                div()
                    .id("musical-interpretation")
                    .role(Role::Label)
                    .aria_value(interpretation.clone())
                    .text_color(m.text)
                    .child(interpretation),
            );
            if let Some(alternate) = music.alternate_bpm {
                body = body.child(format!("Also supports about {alternate:.1} BPM"));
            }
            if music.bpm.is_some() && !music.authored_timing && music.automatic_coverage < 0.98 {
                body = body.child(format!(
                    "Beats cover {:.0}% of this Track",
                    music.automatic_coverage * 100.
                ));
            }
            if music.authored_key.is_some() || music.authored_timing {
                body = body.child("With your corrections");
            }
            if let analysis_core::musical::Harmony::Ambiguous(a, b) = music.harmony {
                body = body.child(format!("Detected · {} or {}", a.name(true), b.name(true)));
            } else if music.authored_key.is_some()
                && summary.is_some_and(|s| s.retained.contains(&analysis_core::Output::Music))
            {
                body = body.child(format!("Detected · {}", key_label(None, music.harmony)));
            }
        }
        let observed = match self.products.read(cx).state() {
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
        let mut rows = v_flex()
            .gap(px(2.))
            .py(px(4.))
            .border_t_1()
            .border_color(m.line);
        for output in analysis_core::track_products() {
            let lead = observed.and_then(|row| row.products.iter().find(|r| r.output == output));
            let retained = summary.is_some_and(|s| s.retained.contains(&output));
            let (status, detail) = if observed.is_some() && summary.is_some() {
                product_state(lead, retained, paused)
            } else {
                (READING.into(), None)
            };
            // Marks match the Analysis column, so a quiet track reads quietly;
            // the accessible label keeps the words.
            let mark = if retained {
                div().child(
                    Icon::new(IconName::Check)
                        .size(px(size::ICON_SMALL))
                        .text_color(m.text_faint),
                )
            } else if status == "Not analyzed" {
                div().text_color(m.text_faint).child("–")
            } else if status == READING {
                div().child(crate::ui::activity::Activity::running(
                    ("product-reading", output as usize),
                    "Reading",
                ))
            } else {
                div().text_color(m.text_muted).child(status.clone())
            };
            rows = rows.child(
                h_flex()
                    .id(("product-status", output as usize))
                    .role(Role::Label)
                    // AccessKit exposes a Label's value as its Windows UIA name.
                    .aria_value(format!("{} · {status}", product(output)))
                    .when_some(detail.clone(), |d, detail| d.aria_description(detail))
                    .h(px(24.))
                    .gap(px(size::GAP))
                    .child(div().flex_1().min_w_0().truncate().child(product(output)))
                    .child(mark.flex_shrink_0()),
            );
        }
        // The workload that owns the track's current activity, if any.
        let lead = summary.and_then(|s| s.lead.as_ref());
        let active = lead.filter(|r| {
            matches!(
                presentation::request_state(r),
                "running" | "queued" | "resolving" | "paused"
            )
        });
        let failed = lead.filter(|_| matches!(state, Some(TrackState::Problem(_))));
        let mut actions = h_flex().flex_wrap().gap(px(4.));
        // A finished track offers nothing, so the list ends without a rule.
        let mut any = true;
        match state {
            Some(TrackState::Problem(_)) => {
                if let Some(r) = failed {
                    let id = r.request;
                    let this = weak.clone();
                    actions = actions.child(action(
                        "retry-track",
                        "Retry",
                        format!("Retry analysis for {}", self.title),
                        false,
                        move |_, cx| {
                            let _ = this.update(cx, |i, cx| i.retry(id, cx));
                        },
                    ));
                } else {
                    any = false;
                }
            }
            Some(s) if s.can_analyze() => {
                let (now, next) = (target.clone(), target.clone());
                actions = actions
                    .child(action(
                        "analyze-track",
                        "Analyze",
                        format!("Analyze {}", self.title),
                        false,
                        move |w, cx| now.analyze(false, w, cx),
                    ))
                    .child(action(
                        "analyze-track-next",
                        "Analyze Next",
                        format!("Analyze {} next", self.title),
                        false,
                        move |w, cx| next.analyze(true, w, cx),
                    ));
            }
            Some(TrackState::Waiting | TrackState::Paused) => {
                actions = actions.child(action(
                    "analyze-track-next",
                    "Analyze Next",
                    format!("Analyze {} next", self.title),
                    false,
                    move |w, cx| target.analyze(true, w, cx),
                ));
            }
            _ => any = false,
        }
        if let Some(r) = active.or(failed) {
            any = true;
            let id = r.request;
            let this = weak.clone();
            actions = actions.child(action(
                "show-analysis-workload",
                "Show in Activity",
                "Show this work in the Activity panel",
                self.router.is_none(),
                move |_, cx| {
                    let _ = this.update(cx, |i, cx| i.show_workload(id, cx));
                },
            ));
        }
        body.child(rows.when(any, |rows| rows.border_b_1()))
            .when(any, |body| body.child(actions))
            .children(
                self.notice
                    .clone()
                    .map(|n| div().text_color(m.warning).child(n)),
            )
    }
}
