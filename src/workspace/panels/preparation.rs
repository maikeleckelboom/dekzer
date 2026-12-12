//! The Analysis panel: what is being analyzed now, what needs the listener,
//! and the one whole-library command. Finished work is history and leaves
//! the panel; each track row keeps its own result. Closing the pane drops
//! only its observation.
use super::{Content, Instances, Panel, PanelContent, PanelSpec, Router, Services};
use crate::analysis::controls::{ActivateAnalysisControl, action, leading_action};
use crate::analysis::pace::{Pace, remaining};
use crate::ui::facts::count;
use crate::ui::header;
use crate::{
    analysis::host::{
        observation::{
            self as observe, Observer, Query, RequestAction, Snapshot, State, WorkloadAction,
        },
        presentation::{self, Preparation},
    },
    catalog::{Catalog, CatalogEvent},
    ui::theme::{Materials, materials, size},
};
use analysis_core::{
    FocusedWorkload, ProblemTrack, RequestId, Scope, WorkloadObservation, WorkloadPage,
    WorkloadQuery, WorkloadsObservation,
};
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable, Icon, Selectable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        menu::{DropdownMenu, PopupMenu, PopupMenuItem},
        v_flex,
    },
    prelude::*,
    *,
};
use std::{collections::HashMap, rc::Rc, time::Instant};

pub(super) static SPEC: PanelSpec = PanelSpec {
    key: "dekzer.analysis",
    title: "Activity",
    instances: Instances::Single,
    minimum_content: |_| size(252., 130.),
    comfortable_width: None,
    build: |services, _, _, cx| Content::Preparation(cx.new(|cx| AnalysisPanel::new(services, cx))),
};

pub(crate) fn show(pane: &Entity<Panel>, workload: Option<([u8; 16], RequestId)>, cx: &mut App) {
    let panel = match pane.read(cx).content.as_ref() {
        Content::Preparation(panel) => panel.clone(),
        _ => return,
    };
    panel.update(cx, |p, cx| p.focus_workload(workload, cx));
}

/// Measured retained payload per analyzed track: a constant-size waveform
/// overview dominates. Used only for the Library estimate.
const BYTES_PER_TRACK: u64 = 448 << 10;
const STORAGE_CHOICES: [u64; 6] = [2, 5, 10, 25, 50, 100];
#[derive(Clone, Copy)]
enum WorkloadGroup {
    Open,
    Attention,
}

impl WorkloadGroup {
    fn label(self) -> &'static str {
        match self {
            Self::Open => "work in progress",
            Self::Attention => "work needing attention",
        }
    }

    fn heading(self) -> &'static str {
        match self {
            Self::Open => "In progress",
            Self::Attention => "Needs attention",
        }
    }
}

pub(crate) struct AnalysisPanel {
    catalog: Entity<Catalog>,
    router: Entity<Router>,
    focus: FocusHandle,
    workloads: Option<(Entity<Observer>, Subscription)>,
    problems: Option<(Entity<Observer>, Subscription)>,
    /// Overview pages and the workload selected for detail.
    query: WorkloadQuery,
    problems_after: Option<i64>,
    pending: bool,
    notice: Option<String>,
    presented: bool,
    titles: HashMap<i64, String>,
    titled: Vec<i64>,
    lookup: Option<Task<()>>,
    library_tracks: Option<u64>,
    counting: Option<Task<()>>,
    /// Counts the library again when its tracks change.
    library_changes: Option<Subscription>,
    artwork: Option<(
        Entity<crate::artwork::activity::ThumbnailActivity>,
        Subscription,
    )>,
    pace: Pace,
    rate_expiry: Option<Task<()>>,
}

impl AnalysisPanel {
    fn new(services: &Services, cx: &mut Context<Self>) -> Self {
        Self {
            catalog: services.catalog.clone(),
            router: services.router.clone(),
            focus: cx.focus_handle(),
            workloads: None,
            problems: None,
            query: WorkloadQuery::default(),
            problems_after: None,
            pending: false,
            notice: None,
            presented: false,
            titles: HashMap::new(),
            titled: Vec::new(),
            lookup: None,
            library_tracks: None,
            counting: None,
            library_changes: None,
            artwork: None,
            pace: Pace::default(),
            rate_expiry: None,
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.presented {
            self.rate_expiry.take();
            self.pace = Pace::default();
            self.workloads.take();
            self.problems.take();
            self.lookup.take();
            self.counting.take();
            self.library_changes.take();
            self.artwork.take();
            return;
        }
        let query = Query::Workloads(self.query);
        if let Some((o, _)) = &self.workloads {
            if o.read(cx).query() != Some(&query) {
                o.update(cx, |o, cx| o.replace(query, cx));
            }
        } else {
            let activity = crate::artwork::activity::observe(cx);
            let subscription = cx.observe(&activity, |_, _, cx| cx.notify());
            self.artwork = Some((activity, subscription));
            let o = Observer::open(query, cx);
            let sub = cx.observe(&o, |panel, _, cx| {
                panel.observed(cx);
                cx.notify();
            });
            self.workloads = Some((o, sub));
            self.library_changes = Some(cx.subscribe(
                &self.catalog.clone(),
                |panel, _, event: &CatalogEvent, cx| {
                    if matches!(event, CatalogEvent::ScanActivity) {
                        cx.notify();
                    }
                    if matches!(
                        event,
                        CatalogEvent::Content | CatalogEvent::Changed | CatalogEvent::Structure(_)
                    ) {
                        panel.count_library(cx);
                    }
                },
            ));
            self.count_library(cx);
        }
        match self.query.focused {
            Some((_, workload)) => {
                let query = Query::Problems {
                    workload,
                    after: self.problems_after,
                };
                if let Some((o, _)) = &self.problems {
                    o.update(cx, |o, cx| o.replace(query, cx));
                } else {
                    let o = Observer::open(query, cx);
                    let sub = cx.observe(&o, |panel, _, cx| {
                        panel.read_titles(cx);
                        cx.notify();
                    });
                    self.problems = Some((o, sub));
                }
            }
            None => {
                self.problems.take();
            }
        }
        cx.notify();
    }

    fn focus_workload(&mut self, workload: Option<([u8; 16], RequestId)>, cx: &mut Context<Self>) {
        self.query.focused = workload;
        self.problems_after = None;
        self.notice = None;
        self.refresh(cx);
    }

    fn snapshot<'a>(&'a self, cx: &'a App) -> Option<&'a WorkloadsObservation> {
        let (o, _) = self.workloads.as_ref()?;
        match o.read(cx).state() {
            State::Ready(s) => match &s.data {
                Snapshot::Workloads(w) => Some(w),
                _ => None,
            },
            _ => None,
        }
    }

    fn problem_page<'a>(&'a self, cx: &'a App) -> Option<(&'a [ProblemTrack], Option<i64>)> {
        let (o, _) = self.problems.as_ref()?;
        match o.read(cx).state() {
            State::Ready(s) => match &s.data {
                Snapshot::Problems(rows, next) => Some((rows, *next)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Sample throughput for running workloads and look up titles.
    fn observed(&mut self, cx: &mut Context<Self>) {
        if let Some((o, _)) = &self.workloads
            && let State::Ready(ready) = o.read(cx).state()
            && let Snapshot::Workloads(s) = &ready.data
        {
            self.pace.observe(s);
        }
        if let Some(s) = self.snapshot(cx)
            && (self.query.open_page, self.query.attention_page)
                != (s.open_page.index, s.attention_page.index)
        {
            (self.query.open_page, self.query.attention_page) =
                (s.open_page.index, s.attention_page.index);
            self.refresh(cx);
        }
        self.expire_rates(cx);
        self.read_titles(cx);
    }

    fn expire_rates(&mut self, cx: &mut Context<Self>) {
        // One deadline for the panel, including when worker events cease.
        self.rate_expiry = self.pace.next_expiry().map(|deadline| {
            cx.spawn(async move |panel, cx| {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now()))
                    .await;
                let _ = panel.update(cx, |panel, cx| {
                    panel.expire_rates(cx);
                    cx.notify();
                });
            })
        });
    }

    fn read_titles(&mut self, cx: &mut Context<Self>) {
        let Some(catalog) = self.catalog.read(cx).instance else {
            return;
        };
        let mut ids: Vec<i64> = self
            .snapshot(cx)
            .map(|s| {
                s.music
                    .iter()
                    .map(|w| w.key)
                    .chain(s.running.iter().map(|r| r.key))
                    .filter(|key| key.catalog == catalog)
                    .map(|key| key.track)
                    .chain(s.open.iter().chain(&s.attention).filter_map(|w| {
                        (w.request.catalog == catalog)
                            .then(|| presentation::individual(&w.request.scope))
                            .flatten()
                    }))
                    .collect()
            })
            .unwrap_or_default();
        if let Some((rows, _)) = self.problem_page(cx) {
            ids.extend(rows.iter().map(|p| p.key.track));
        }
        ids.sort_unstable();
        ids.dedup();
        ids.truncate(analysis_core::REQUEST_OBSERVATION_PAGE);
        if ids == self.titled || ids.iter().all(|id| self.titles.contains_key(id)) {
            return;
        }
        let Some(store) = self.catalog.read(cx).handle() else {
            return;
        };
        self.titled = ids.clone();
        let names = store.call(move |s| s.analysis_titles(catalog, &ids));
        self.lookup = Some(cx.spawn(async move |panel, cx| {
            let result = names.await;
            let _ = panel.update(cx, |p, cx| {
                if let Ok(names) = result {
                    // Keep a small working set: running and shown tracks.
                    if p.titles.len() > 256 {
                        p.titles.clear();
                    }
                    p.titles.extend(names);
                    cx.notify();
                }
            });
        }));
    }

    fn count_library(&mut self, cx: &mut Context<Self>) {
        let (Some(catalog), Some(store)) = (
            self.catalog.read(cx).instance,
            self.catalog.read(cx).handle(),
        ) else {
            return;
        };
        let count = store.call(move |s| s.analysis_library_tracks(catalog));
        self.counting = Some(cx.spawn(async move |panel, cx| {
            let result = count.await;
            let _ = panel.update(cx, |p, cx| {
                p.library_tracks = result.ok();
                cx.notify();
            });
        }));
    }

    fn run(&mut self, task: Task<anyhow::Result<()>>, cx: &mut Context<Self>) {
        self.pending = true;
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |p, cx| {
                p.pending = false;
                if let Err(error) = result {
                    p.notice = Some(format!("{error:#}"));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn workload_setting(&mut self, action: WorkloadAction, cx: &mut Context<Self>) {
        if !self.pending {
            let task = observe::workload(action, cx);
            self.run(task, cx);
        }
    }

    fn set_limit(&mut self, bytes: u64, cx: &mut Context<Self>) {
        self.workload_setting(WorkloadAction::StorageLimit(bytes), cx);
    }

    fn analyze_library(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(catalog) = self.catalog.read(cx).instance {
            Preparation::catalog(catalog, Scope::Library, "Library".into(), "Library")
                .analyze(false, w, cx);
        }
    }

    fn reveal(&self, track: i64, catalog: [u8; 16], w: &mut Window, cx: &mut App) {
        let router = self.router.clone();
        if let Some(browser) = router.read(cx).active() {
            browser.update(cx, |b, cx| {
                b.reveal_track(
                    library_core::store::TrackId::from_key(track),
                    Some(catalog),
                    &router,
                    w,
                    cx,
                )
            });
        } else {
            w.push_notification("Open a Music Browser to show this track.", cx);
        }
    }
}

fn tracks(n: u64) -> String {
    if n == 1 {
        "1 track".into()
    } else {
        format!("{} tracks", count(n))
    }
}

/// Sizes in the binary units Windows Explorer labels GB and MB.
fn gigabytes(bytes: u64) -> String {
    let gb = bytes as f64 / (1u64 << 30) as f64;
    if gb >= 10. {
        format!("{gb:.0} GB")
    } else if gb >= 0.1 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", bytes as f64 / (1u64 << 20) as f64)
    }
}

/// The workload's phase, in the listener's terms.
fn phase(w: &WorkloadObservation, s: &WorkloadsObservation) -> String {
    let p = &w.progress;
    let r = &w.request;
    let pause = if r.control == "paused" {
        Some("Workload paused")
    } else {
        s.paused.then_some(if s.all_paused {
            "All analysis paused"
        } else {
            "Background paused"
        })
    };
    if presentation::individual(&r.scope).is_some() {
        return if let Some(reason) = pause {
            reason
        } else if r.retry_pending || !r.sealed {
            "Checking file…"
        } else if s.storage_blocked && p.running == 0 {
            "Waiting for storage"
        } else if s.foreground_busy || s.admitted_lanes == 0 {
            "Waiting for resources"
        } else if p.running > 0 {
            "Analyzing"
        } else {
            "Queued"
        }
        .into();
    }
    if !r.sealed {
        if let Some(reason) = pause {
            return format!("{reason} · {} found", count(p.bound));
        }
        return match p.discovered {
            Some(total) => format!("Finding tracks · {} of {}", count(p.bound), count(total)),
            None if p.bound > 0 => format!("Finding tracks · {} found", count(p.bound)),
            None => "Finding tracks…".into(),
        };
    }
    let done = format!("{} of {} tracks ready", count(p.complete), count(p.tracks));
    if let Some(reason) = pause {
        format!("{reason} · {done}")
    } else if r.retry_pending {
        "Checking files again…".into()
    } else if p.running > 0 {
        format!("Analyzing · {done}")
    } else if s.storage_blocked {
        format!("Waiting for storage · {done}")
    } else if s.foreground_busy {
        format!("Waiting for playback · {done}")
    } else if p.waiting > 0 {
        format!("Waiting · {done}")
    } else {
        done
    }
}

/// Storage limits to offer; `above` keeps only those that add room.
fn limit_menu(
    panel: WeakEntity<AnalysisPanel>,
    budget: u64,
    above: bool,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |mut menu, _, _| {
        let owner = panel.clone();
        menu = menu.item(
            PopupMenuItem::new("No limit")
                .checked(budget == analysis_core::UNLIMITED_STORAGE)
                .on_click(move |_, _, cx| {
                    let _ = owner.update(cx, |p, cx| {
                        p.set_limit(analysis_core::UNLIMITED_STORAGE, cx)
                    });
                }),
        );
        for gb in STORAGE_CHOICES {
            let bytes = gb << 30;
            if above && bytes <= budget {
                continue;
            }
            let panel = panel.clone();
            menu = menu.item(
                PopupMenuItem::new(format!("{gb} GB"))
                    .checked(budget == bytes)
                    .on_click(move |_, _, cx| {
                        let _ = panel.update(cx, |p, cx| p.set_limit(bytes, cx));
                    }),
            );
        }
        menu
    }
}

/// Text that opens something, reachable by Tab and activated by click,
/// Enter or Space. The transparent border becomes the focus line without
/// shifting the text.
fn link(
    d: Stateful<Div>,
    label: String,
    m: &Materials,
    run: impl Fn(&mut App) + 'static,
) -> Stateful<Div> {
    let run = Rc::new(run);
    let click = run.clone();
    let line = m.focus_line();
    d.role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .key_context("AnalysisControl")
        .on_action(move |_: &ActivateAnalysisControl, _, cx| {
            cx.stop_propagation();
            run(cx);
        })
        .on_click(move |_, _, cx| click(cx))
        .cursor_pointer()
        .mx(px(-3.))
        .px(px(2.))
        .rounded(px(4.))
        .border_1()
        .border_color(transparent_black())
        .focus_visible(|d| d.border_color(line))
}

fn pause_icon(paused: bool) -> Icon {
    Icon::default().path(if paused {
        crate::ui::assets::PLAYBACK_PLAY
    } else {
        crate::ui::assets::PLAYBACK_PAUSE
    })
}

fn icon_action(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    disabled: bool,
    m: &Materials,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    let label = label.into();
    Button::new(id)
        .ghost()
        .size(px(26.))
        .key_context("PanelIconButton")
        .icon(
            Icon::new(icon)
                .size(px(size::ICON_SMALL))
                .text_color(m.text_muted),
        )
        .accessibility_label(label.clone())
        .tooltip(label)
        .disabled(disabled)
        .on_click(move |_, w, cx| {
            cx.stop_propagation();
            run(w, cx)
        })
}

impl AnalysisPanel {
    /// One unfinished workload: its name, phase, progress and controls.
    fn workload(
        &self,
        w: &WorkloadObservation,
        s: &WorkloadsObservation,
        expanded: bool,
        cx: &Context<Self>,
    ) -> Div {
        let m = *materials(cx);
        let p = &w.progress;
        let r = &w.request;
        let id = r.id.0 as u64;
        let single = presentation::individual(&r.scope);
        let title = single.and_then(|id| self.titles.get(&id));
        let name = presentation::workload_name(r, title.map(String::as_str).or(w.label.as_deref()));
        let paused = r.control == "paused";
        let library = r.scope == Scope::Library;
        let panel = cx.weak_entity();
        let control = |action: RequestAction| {
            let panel = panel.clone();
            let (catalog, id) = (r.catalog, r.id);
            move |_: &mut Window, cx: &mut App| {
                let _ = panel.update(cx, |p, cx| {
                    if !p.pending {
                        let task = observe::control_request(catalog, id, action, cx);
                        p.run(task, cx);
                    }
                });
            }
        };
        let mut controls = h_flex().flex_shrink_0().gap(px(2.));
        if !library && !w.prioritized && !paused {
            controls = controls.child(icon_action(
                ("analysis-next", id),
                IconName::ArrowUpToLine,
                format!("Analyze {name} Next"),
                self.pending,
                &m,
                control(RequestAction::Prioritize),
            ));
        }
        // Global resume leaves individually paused requests on hold.
        if s.open_page.total > 1 || paused {
            let (verb, action) = if paused {
                ("Resume", RequestAction::Resume)
            } else {
                ("Pause", RequestAction::Pause)
            };
            controls = controls.child(icon_action(
                ("analysis-workload-pause", id),
                pause_icon(paused),
                format!("{verb} {name}"),
                self.pending,
                &m,
                control(action),
            ));
        }
        controls = controls.child(icon_action(
            ("analysis-cancel", id),
            IconName::X,
            format!("Stop analyzing {name}"),
            self.pending,
            &m,
            control(RequestAction::Cancel),
        ));
        let focus = (r.catalog, r.id);
        let open = panel.clone();
        let title = div()
            .id(("analysis-workload", id))
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(px(size::text()))
            .text_color(m.text)
            .when(!expanded, |d| {
                link(d, format!("Show {name}"), &m, move |cx| {
                    let _ = open.update(cx, |p, cx| p.focus_workload(Some(focus), cx));
                })
                .hover(|d| d.text_color(m.accent))
            })
            .child(name.clone());
        let held = paused || s.paused;
        // The row's numbers: how far along, and, while the work moves at a
        // credible rate, how long it has left. A word appears only when the
        // work is held up.
        let state = if held {
            Some("Paused")
        } else if r.retry_pending {
            Some("Checking")
        } else if s.storage_blocked {
            Some("Storage full")
        } else if p.running == 0 && s.foreground_busy {
            Some("Waiting for playback")
        } else {
            None
        };
        let mut facts = crate::ui::facts::Facts::default();
        if single.is_some() {
            facts.push(phase(w, s));
        } else if let Some(state) = state {
            facts.push(state);
        }
        if single.is_some() {
            if w.products.len() > 1 && p.results_total != 0 {
                facts.push(format!(
                    "{} of {} products ready",
                    count(p.results),
                    count(p.results_total)
                ));
            }
        } else if r.sealed {
            facts.push(format!(
                "{} of {} tracks ready",
                count(p.complete),
                count(p.tracks)
            ));
        } else {
            facts.push(format!("{} found", count(p.bound)));
        }
        if let Some(seconds) = self.pace.seconds_left(w, s) {
            facts.push(remaining(seconds));
        }
        let progress = if single.is_some() {
            if w.products.len() > 1 {
                (p.results_total > 0).then(|| p.results as f32 / p.results_total as f32)
            } else {
                s.running.iter().find(|t| t.workload == r.id).and_then(|t| {
                    let total = t.total.filter(|&n| n > 0)?;
                    Some(t.completed.min(total) as f32 / total as f32)
                })
            }
        } else {
            (r.sealed && p.tracks > 0).then(|| p.complete as f32 / p.tracks as f32)
        };
        let percent = progress.map(|fraction| format!("{}%", (fraction * 100.).floor() as u32));
        // Products of one track run side by side; the track shows once.
        let mut tracks_now = Vec::new();
        for t in s.running.iter().filter(|t| t.workload == r.id) {
            if !tracks_now.contains(&t.key.track) {
                tracks_now.push(t.key.track);
            }
        }
        let now: Vec<String> = tracks_now
            .iter()
            .filter_map(|track| self.titles.get(track).cloned())
            .take(4)
            .collect();
        let row = v_flex()
            .id(("analysis-row", id))
            .role(Role::Group)
            .aria_label(name.clone())
            .aria_description(phase(w, s))
            .gap(px(6.))
            .py(px(size::GAP))
            .child(
                h_flex()
                    .gap(px(size::GAP))
                    .items_center()
                    // A paused request keeps its last measured extent.
                    .child(crate::ui::activity::Activity::new(
                        ("analysis-progress", id),
                        phase(w, s),
                        if let Some(done) = progress {
                            crate::ui::activity::Phase::Progress(done)
                        } else if held || s.storage_blocked || (single.is_some() && p.running == 0)
                        {
                            crate::ui::activity::Phase::Queued
                        } else {
                            crate::ui::activity::Phase::Running
                        },
                    ))
                    .child(title)
                    .when(w.prioritized, |d| {
                        d.child(
                            Icon::new(IconName::ArrowUpToLine)
                                .size(px(size::ICON_SMALL))
                                .text_color(m.accent),
                        )
                    })
                    .children(percent.map(|percent| {
                        div()
                            .flex_shrink_0()
                            .font_features(crate::ui::theme::tabular_figures())
                            .text_color(m.text_muted)
                            .child(percent)
                    }))
                    .child(controls),
            )
            .child(
                facts
                    .run()
                    // The facts align with the name, past the indicator.
                    .pl(px(crate::ui::activity::SIZE + size::GAP))
                    .text_size(px(size::label()))
                    .text_color(m.text_faint),
            )
            .when(expanded && !now.is_empty() && !held, |d| {
                d.child(
                    v_flex()
                        .pl(px(crate::ui::activity::SIZE + size::GAP))
                        .text_size(px(size::label()))
                        .text_color(m.text_faint)
                        .children(now.into_iter().map(|title| div().truncate().child(title))),
                )
            })
            .when_some(r.resolution_error.clone(), |d, reason| {
                d.child(
                    h_flex()
                        .id(("analysis-resolution", id))
                        .gap(px(6.))
                        .items_center()
                        .text_color(m.warning)
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(px(size::ICON_SMALL))
                                .text_color(m.warning),
                        )
                        .child("Unreadable")
                        .tooltip(crate::ui::tooltips::text(reason)),
                )
            });
        div().child(row)
    }

    /// Shown on work that is losing results to the storage limit, with the
    /// command that fixes it.
    fn storage_warning(&self, s: &WorkloadsObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        let (reason, description) = if s.drive_space_low {
            ("Drive full", "Free space on the analysis drive to resume.")
        } else {
            ("Storage full", "Raise the storage limit to resume.")
        };
        h_flex()
            .gap(px(size::GAP))
            .items_center()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(size::ICON_SMALL))
                    .text_color(m.warning),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .id("analysis-storage-warning")
                    .role(Role::Status)
                    .aria_label(reason)
                    .aria_description(description)
                    .truncate()
                    .text_color(m.text)
                    .child(reason),
            )
            .when(!s.drive_space_low, |row| {
                row.child(
                    Button::new("analysis-raise-limit")
                        .ghost()
                        .xsmall()
                        .key_context("PanelIconButton")
                        .label("Raise Limit")
                        .accessibility_label("Raise the storage limit and retry")
                        .disabled(self.pending)
                        .dropdown_menu_with_anchor(
                            Anchor::TopRight,
                            limit_menu(cx.weak_entity(), s.storage_budget, true),
                        ),
                )
            })
    }

    /// A settled workload with tracks that could not be analyzed.
    fn attention(&self, w: &WorkloadObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        let r = &w.request;
        let id = r.id.0 as u64;
        let title = presentation::individual(&r.scope).and_then(|id| self.titles.get(&id));
        let name = presentation::workload_name(r, title.map(String::as_str).or(w.label.as_deref()));
        let n = if r.resolution_error.is_some() {
            "The music could not be read".to_owned()
        } else {
            format!("{} could not be analyzed", tracks(w.progress.attention))
        };
        let (catalog, request) = (r.catalog, r.id);
        let panel = cx.weak_entity();
        let control = move |action: RequestAction| {
            let panel = panel.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = panel.update(cx, |p, cx| {
                    if !p.pending {
                        let task = observe::control_request(catalog, request, action, cx);
                        p.run(task, cx);
                    }
                });
            }
        };
        let open = cx.weak_entity();
        h_flex()
            .gap(px(size::GAP))
            .py(px(size::GAP))
            .items_center()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(size::ICON_SMALL))
                    .text_color(m.warning),
            )
            .child(
                link(
                    v_flex().id(("analysis-problems", id)).flex_1().min_w_0(),
                    format!("Show problems in {name}"),
                    &m,
                    move |cx| {
                        let _ =
                            open.update(cx, |p, cx| p.focus_workload(Some((catalog, request)), cx));
                    },
                )
                .aria_description(n.clone())
                .child(
                    div()
                        .truncate()
                        .text_size(px(size::text()))
                        .text_color(m.text)
                        .child(name.clone()),
                ),
            )
            .when(r.resolution_error.is_none(), |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .font_features(crate::ui::theme::tabular_figures())
                        .text_color(m.warning)
                        .child(tracks(w.progress.attention)),
                )
            })
            .child(icon_action(
                ("analysis-retry", id),
                IconName::RotateCcw,
                format!("Retry {name}"),
                self.pending,
                &m,
                control(RequestAction::Retry),
            ))
            .child(icon_action(
                ("analysis-dismiss", id),
                IconName::X,
                format!("Dismiss problems in {name}"),
                self.pending,
                &m,
                control(RequestAction::Cancel),
            ))
    }

    /// The whole-library command, or the library workload while it runs.
    fn library(&self, s: &WorkloadsObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        if let Some(w) = &s.library {
            return self.workload(w, s, false, cx);
        }
        let panel = cx.weak_entity();
        let catalog = self.catalog.read(cx);
        let scanning = catalog
            .collections
            .iter()
            .any(|c| catalog.is_scanning(c.root.id));
        let known = self.library_tracks.filter(|_| !scanning);
        let estimate = known.map(|n| n * BYTES_PER_TRACK);
        let over = estimate.filter(|e| *e > s.storage_budget).map(|e| {
            format!(
                "Needs about {}; the storage limit is {}",
                gigabytes(e),
                gigabytes(s.storage_budget)
            )
        });
        // Every row leads with a glyph the size of the work indicator, so
        // the names share one edge.
        h_flex()
            .gap(px(size::GAP))
            .py(px(size::GAP))
            .items_center()
            .child(
                Icon::new(IconName::AudioWaveform)
                    .size(px(crate::ui::activity::SIZE))
                    .text_color(m.text_faint),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(size::text()))
                    .text_color(m.text)
                    .child("Library"),
            )
            .children(known.map(|n| {
                div()
                    .id("library-tracks")
                    .role(Role::Label)
                    .aria_label("Library tracks")
                    .aria_value(tracks(n))
                    .flex_shrink_0()
                    .font_features(crate::ui::theme::tabular_figures())
                    .text_color(m.text_faint)
                    .child(tracks(n))
            }))
            .children(over.map(|reason| {
                div()
                    .id("library-over-limit")
                    .flex_shrink_0()
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size(px(size::ICON_SMALL))
                            .text_color(m.warning),
                    )
                    .tooltip(crate::ui::tooltips::text(reason))
            }))
            .child(
                Button::new("analyze-library")
                    .small()
                    .flex_shrink_0()
                    .key_context("PanelIconButton")
                    .label("Analyze")
                    .accessibility_label("Analyze Library")
                    .tooltip("Analyze every track in your collections")
                    .disabled(self.pending || self.catalog.read(cx).instance.is_none())
                    .on_click(move |_, w, cx| {
                        let _ = panel.update(cx, |p, cx| p.analyze_library(w, cx));
                    }),
            )
    }

    /// Pause and resume, and the options: processor use and the storage
    /// analysis may keep. The panel's rows show the state; the header adds
    /// no words.
    fn header(
        &self,
        s: Option<&WorkloadsObservation>,
        context: header::HeaderContext,
        cx: &Context<Self>,
    ) -> Div {
        let m = *materials(cx);
        let paused = s.is_some_and(|s| s.paused);
        let profile = s.map(|s| {
            (
                s.performance,
                s.admitted_lanes,
                s.worker_ceiling,
                s.lane_limit,
            )
        });
        let storage = s.map(|s| (s.payload_bytes, s.storage_budget));
        let panel = cx.weak_entity();
        let toggle = panel.clone();
        let all_paused = s.is_some_and(|s| s.all_paused);
        let pause_label = if paused && !all_paused {
            "Resume Background Analysis"
        } else if paused {
            "Resume All Analysis"
        } else {
            "Pause All Analysis"
        };
        header::controls()
            .child(context.space())
            .child(
                header::icon_button("analysis-pause-all")
                    .icon(
                        pause_icon(paused)
                            .size(px(size::ICON))
                            .text_color(m.text_muted),
                    )
                    .accessibility_label(pause_label)
                    .tooltip(pause_label)
                    .selected(paused)
                    .disabled(s.is_none() || self.pending)
                    .on_click(move |_, _, cx| {
                        let _ = toggle.update(cx, |p, cx| {
                            p.workload_setting(WorkloadAction::Pause(!paused), cx)
                        });
                    }),
            )
            .child(
                header::icon_button("analysis-menu")
                    .icon(
                        Icon::new(IconName::Ellipsis)
                            .size(px(size::ICON))
                            .text_color(m.text_muted),
                    )
                    .accessibility_label("Analysis options")
                    .tooltip("Analysis options")
                    .disabled(s.is_none())
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
                        let owner = panel.clone();
                        let label = if all_paused {
                            "Allow Interactive Preparation"
                        } else if paused {
                            "Pause All Analysis"
                        } else {
                            "Pause Background Analysis"
                        };
                        let mut menu = menu
                            .item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                                let _ = owner.update(cx, |p, cx| {
                                    let action = if paused && !all_paused {
                                        WorkloadAction::Pause(true)
                                    } else {
                                        WorkloadAction::PauseBackground
                                    };
                                    p.workload_setting(action, cx);
                                });
                            }))
                            .separator();
                        if let Some((selected, count, ceiling, capacity)) = profile {
                            use analysis_core::Performance;
                            menu = if count == 0 {
                                menu.label("Analysis · waiting for memory")
                            } else {
                                menu.label(format!(
                                    "Analysis · up to {count} {}",
                                    if count == 1 { "worker" } else { "workers" }
                                ))
                            };
                            for (name, value) in [
                                ("Quiet", Performance::Quiet),
                                ("Balanced", Performance::Balanced),
                                ("Maximum Performance", Performance::Maximum),
                            ] {
                                let panel = panel.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(name)
                                        .checked(selected == value)
                                        .on_click(move |_, _, cx| {
                                            let _ = panel.update(cx, |p, cx| {
                                                p.workload_setting(
                                                    WorkloadAction::Performance(value),
                                                    cx,
                                                )
                                            });
                                        }),
                                );
                            }
                            let owner = panel.clone();
                            let limits = PopupMenu::build(window, cx, move |mut menu, _, _| {
                                let mut choices = vec![analysis_core::AUTOMATIC_WORKERS];
                                choices.extend((1..=capacity).filter(|n| {
                                    *n <= 8
                                        || n.is_power_of_two()
                                        || *n == capacity
                                        || *n == ceiling
                                }));
                                if ceiling > capacity && ceiling != analysis_core::AUTOMATIC_WORKERS
                                {
                                    choices.push(ceiling);
                                }
                                for n in choices {
                                    let owner = owner.clone();
                                    let label = if n == analysis_core::AUTOMATIC_WORKERS {
                                        "Automatic".to_string()
                                    } else {
                                        n.to_string()
                                    };
                                    menu = menu.item(
                                        PopupMenuItem::new(label).checked(n == ceiling).on_click(
                                            move |_, _, cx| {
                                                let _ = owner.update(cx, |p, cx| {
                                                    p.workload_setting(
                                                        WorkloadAction::WorkerLimit(n),
                                                        cx,
                                                    )
                                                });
                                            },
                                        ),
                                    );
                                }
                                menu
                            });
                            menu = menu
                                .item(PopupMenuItem::submenu("Worker Limit", limits))
                                .separator();
                        }
                        match storage {
                            Some((used, budget)) => {
                                let used = if budget == analysis_core::UNLIMITED_STORAGE {
                                    format!("Storage · {} used", gigabytes(used))
                                } else {
                                    format!(
                                        "Storage · {} of {}",
                                        gigabytes(used),
                                        gigabytes(budget)
                                    )
                                };
                                limit_menu(panel.clone(), budget, false)(
                                    menu.label(used),
                                    window,
                                    cx,
                                )
                            }
                            None => menu,
                        }
                    }),
            )
    }

    /// A group that spans pages: its name and total, since most of it is
    /// out of view, and the way through its pages.
    fn page_controls(&self, page: WorkloadPage, group: WorkloadGroup, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        let label = group.label();
        let change = |index| {
            let panel = cx.weak_entity();
            move |_: &mut Window, cx: &mut App| {
                let _ = panel.update(cx, |p, cx| {
                    match group {
                        WorkloadGroup::Open => p.query.open_page = index,
                        WorkloadGroup::Attention => p.query.attention_page = index,
                    }
                    p.refresh(cx);
                });
            }
        };
        h_flex()
            .gap(px(2.))
            .pt(px(size::GAP))
            .items_center()
            .text_size(px(size::label()))
            .text_color(m.text_faint)
            .child({
                let heading = format!("{} · {}", group.heading(), count(page.total as u64));
                div()
                    .id(SharedString::from(format!("workload-group-{label}")))
                    .role(Role::Heading)
                    .aria_label(heading.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(heading)
            })
            .child(leading_action(
                (label, 0usize),
                Some(IconName::ChevronLeft),
                "",
                format!("Previous page of {label}"),
                page.index == 0,
                change(page.index.saturating_sub(1)),
            ))
            .child(
                div()
                    .flex_shrink_0()
                    .font_features(crate::ui::theme::tabular_figures())
                    .child(format!("{} / {}", page.index + 1, page.pages)),
            )
            .child(leading_action(
                (label, 1usize),
                Some(IconName::ChevronRight),
                "",
                format!("Next page of {label}"),
                page.index + 1 >= page.pages,
                change(page.index + 1),
            ))
    }

    fn overview(&self, s: &WorkloadsObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        let others: Vec<_> = s
            .open
            .iter()
            .filter(|w| {
                s.library
                    .as_ref()
                    .is_none_or(|library| library.request.id != w.request.id)
            })
            .collect();
        // One list: the library, the work under way, then the work that needs
        // the listener. Rules part the rows; nothing else announces them.
        let rule = || div().h(px(1.)).bg(m.line);
        let mut body = v_flex().child(self.library(s, cx));
        for (i, work) in s.music.iter().enumerate() {
            use analysis_core::MusicPhase;
            let name = self
                .titles
                .get(&work.key.track)
                .map_or("Track", String::as_str);
            let name = format!("{name} · Grid");
            let mut phase = match &work.phase {
                MusicPhase::Queued => "Queued".into(),
                MusicPhase::Paused => "Analysis paused".into(),
                MusicPhase::Running(Some(n)) => format!("Analyzing · {n}%"),
                MusicPhase::Running(None) => "Analyzing".into(),
                MusicPhase::Waiting => "Waiting for resources".into(),
                MusicPhase::Failed(_) => "Analysis failed".into(),
                MusicPhase::Ready | MusicPhase::Canceled => continue,
            };
            if work.physical_pass {
                phase.push_str(" · Full recording");
            }
            let owner = cx.weak_entity();
            let cancel = work.clone();
            body = body.child(rule()).child(
                v_flex()
                    .py(px(size::GAP))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(size::GAP))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(m.text)
                                    .child(name.clone()),
                            )
                            .child(icon_action(
                                ("cancel-grid", i),
                                IconName::X,
                                format!("Cancel {name}"),
                                self.pending,
                                &m,
                                move |_, cx| {
                                    let _ = owner.update(cx, |p, cx| {
                                        p.workload_setting(
                                            WorkloadAction::CancelGrid(cancel.clone()),
                                            cx,
                                        )
                                    });
                                },
                            )),
                    )
                    .child(
                        div()
                            .id(("grid-phase", i))
                            .text_size(px(size::label()))
                            .child(phase)
                            .when_some(
                                match &work.phase {
                                    MusicPhase::Failed(reason) => Some(reason.clone()),
                                    _ => None,
                                },
                                |d, reason| d.tooltip(crate::ui::tooltips::text(reason)),
                            ),
                    ),
            );
        }
        if s.storage_blocked {
            body = body.child(rule()).child(self.storage_warning(s, cx));
        }
        // A group that spans pages opens with its heading; the rule falls
        // above the heading, so the heading belongs to its rows.
        let paged = s.open_page.pages > 1;
        if paged {
            body =
                body.child(rule())
                    .child(self.page_controls(s.open_page, WorkloadGroup::Open, cx));
        }
        for (i, w) in others.into_iter().enumerate() {
            if !(paged && i == 0) {
                body = body.child(rule());
            }
            body = body.child(self.workload(w, s, false, cx));
        }
        let paged = s.attention_page.pages > 1;
        if paged {
            body = body.child(rule()).child(self.page_controls(
                s.attention_page,
                WorkloadGroup::Attention,
                cx,
            ));
        }
        for (i, w) in s.attention.iter().enumerate() {
            if !(paged && i == 0) {
                body = body.child(rule());
            }
            body = body.child(self.attention(w, cx));
        }
        body
    }

    /// One workload on its own: its progress and the tracks that need the
    /// listener, with their reasons.
    fn detail(&self, s: &WorkloadsObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        let panel = cx.weak_entity();
        let back = leading_action(
            "analysis-back",
            Some(IconName::ChevronLeft),
            "All Analysis",
            "Show all analysis",
            false,
            move |_, cx| {
                let _ = panel.update(cx, |p, cx| p.focus_workload(None, cx));
            },
        );
        let mut body = v_flex().gap(px(4.)).child(h_flex().child(back));
        let w = match &s.focused {
            Some(FocusedWorkload::Open(w)) => {
                body = body.child(self.workload(w, s, true, cx));
                w
            }
            Some(FocusedWorkload::Attention(w)) => {
                body = body.child(self.attention(w, cx));
                w
            }
            state => {
                let message = if state.is_some() {
                    "This work is finished."
                } else {
                    "This workload is unavailable."
                };
                return body.child(
                    div()
                        .id("analysis-detail-status")
                        .role(Role::Status)
                        .aria_label(message)
                        .child(message),
                );
            }
        };
        // Products finish in passes, so a track count alone can stand still
        // while waveforms or summaries advance.
        if w.request.sealed {
            // Under the workload's name, as its other details are.
            body = body.child(
                w.products.iter().fold(
                    v_flex()
                        .gap(px(2.))
                        .pl(px(crate::ui::activity::SIZE + size::GAP))
                        .pb(px(size::GAP)),
                    |list, p| {
                        list.child(
                            h_flex()
                                .gap(px(size::GAP))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(presentation::product(p.output)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .font_features(crate::ui::theme::tabular_figures())
                                        .text_color(m.text_faint)
                                        .child(format!("{} of {}", count(p.ready), count(p.total))),
                                ),
                        )
                    },
                ),
            );
        }
        let Some((rows, next)) = self.problem_page(cx) else {
            return body;
        };
        if rows.is_empty() {
            return body;
        }
        body = body.child(
            div()
                .pt(px(size::GAP))
                .text_size(px(size::label()))
                .text_color(m.text_faint)
                .child("Could not be analyzed"),
        );
        let local = self.catalog.read(cx).instance == Some(w.request.catalog);
        for problem in rows {
            let track = problem.key.track;
            let catalog = problem.key.catalog;
            let name = self
                .titles
                .get(&track)
                .cloned()
                .unwrap_or_else(|| "Reading…".into());
            let reason = presentation::problem(&problem.state, problem.detail.as_deref());
            let detail = problem.detail.clone().unwrap_or_default();
            let panel = cx.weak_entity();
            body = body.child(
                h_flex()
                    .id(("analysis-problem", track as u64))
                    .gap(px(size::GAP))
                    .items_center()
                    .border_t_1()
                    .border_color(m.line)
                    .py(px(2.))
                    .child(div().flex_1().min_w_0().child(action(
                        ("reveal-analysis", track as u64),
                        name.clone(),
                        format!("Show {name} in the Music Browser"),
                        !local,
                        move |w, cx| {
                            let _ = panel.update(cx, |p, cx| p.reveal(track, catalog, w, cx));
                        },
                    )))
                    .child(
                        div()
                            .id(("analysis-reason", track as u64))
                            .flex_shrink_0()
                            .text_size(px(size::label()))
                            .text_color(m.text_faint)
                            .child(reason)
                            .when(!detail.is_empty(), |d| {
                                d.tooltip(crate::ui::tooltips::text(detail))
                            }),
                    ),
            );
        }
        if let Some(after) = next {
            let panel = cx.weak_entity();
            body = body.child(h_flex().child(action(
                "analysis-more-problems",
                "More",
                "Show more tracks that could not be analyzed",
                false,
                move |_, cx| {
                    let _ = panel.update(cx, |p, cx| {
                        p.problems_after = Some(after);
                        p.refresh(cx);
                    });
                },
            )));
        }
        body
    }
}

impl Render for AnalysisPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let state = self.workloads.as_ref().map(|(o, _)| o.read(cx).state());
        let snapshot = self.snapshot(cx);
        let content = match (state, snapshot) {
            (_, Some(s)) => match self.query.focused {
                Some(_) => self.detail(s, cx),
                None => self.overview(s, cx),
            },
            (Some(State::Unavailable(error)), _) => {
                let panel = cx.weak_entity();
                let error = error.clone();
                v_flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("analysis-unavailable")
                            .child("Analysis is unavailable.")
                            .tooltip(crate::ui::tooltips::text(error)),
                    )
                    .child(h_flex().child(action(
                        "refresh-analysis",
                        "Try Again",
                        "Read analysis status again",
                        false,
                        move |_, cx| {
                            let _ = panel.update(cx, |p, cx| {
                                p.workloads.take();
                                p.refresh(cx);
                            });
                        },
                    )))
            }
            _ => v_flex().child(
                crate::ui::activity::Activity::running("preparation-loading", "Reading").large(),
            ),
        };
        v_flex()
            .id("analysis-panel")
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .bg(m.canvas)
            .text_size(px(size::text_small()))
            .text_color(m.text_muted)
            .child(
                v_flex()
                    .id("analysis-content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(size::INSET))
                    .pb(px(size::INSET))
                    .child(
                        // A wide panel keeps each row's name and numbers
                        // within one reading distance.
                        v_flex()
                            .w_full()
                            .max_w(px(560.))
                            .mx_auto()
                            .children(
                                self.notice
                                    .clone()
                                    .map(|n| div().py(px(4.)).text_color(m.warning).child(n)),
                            )
                            // A collection shows while it is scanned, and
                            // afterwards only if its scan fell short.
                            .children(self.catalog.read(cx).collections.iter().filter_map(
                                |collection| {
                                    let status = collection.status?;
                                    let activity = status
                                        .activity(("collection-scan", collection.root.id as usize));
                                    if activity.is_none() && !status.troubled() {
                                        return None;
                                    }
                                    Some(
                                        h_flex()
                                            .id((
                                                "collection-operation",
                                                collection.root.id as usize,
                                            ))
                                            .role(Role::Status)
                                            .aria_label(status.label())
                                            .gap(px(size::GAP))
                                            .py(px(size::GAP))
                                            .items_center()
                                            .border_b_1()
                                            .border_color(m.line)
                                            .children(activity)
                                            .when(status.troubled(), |row| {
                                                row.child(
                                                    Icon::new(IconName::TriangleAlert)
                                                        .size(px(crate::ui::activity::SIZE))
                                                        .text_color(m.warning),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(px(size::text()))
                                                    .text_color(m.text)
                                                    .child(format!(
                                                        "Indexing {}",
                                                        collection.root.name
                                                    )),
                                            )
                                            .children(status.count().map(|count| {
                                                div()
                                                    .flex_shrink_0()
                                                    .font_features(
                                                        crate::ui::theme::tabular_figures(),
                                                    )
                                                    .text_color(m.text_faint)
                                                    .child(count)
                                            }))
                                            .when(status.troubled(), |row| {
                                                row.tooltip(crate::ui::tooltips::text(
                                                    status.label(),
                                                ))
                                            }),
                                    )
                                },
                            ))
                            .when(
                                self.artwork.as_ref().is_some_and(|(a, _)| a.read(cx).busy),
                                |body| {
                                    body.child(
                                        h_flex()
                                            .gap(px(size::GAP))
                                            .py(px(size::GAP))
                                            .items_center()
                                            .border_b_1()
                                            .border_color(m.line)
                                            .child(crate::ui::activity::Activity::running(
                                                "artwork-thumbnails",
                                                "Preparing artwork thumbnails",
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(size::text()))
                                                    .text_color(m.text)
                                                    .child("Preparing artwork"),
                                            ),
                                    )
                                },
                            )
                            .child(content),
                    ),
            )
    }
}

impl PanelContent for Entity<AnalysisPanel> {
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus.clone()
    }
    fn title(&self, _: &App) -> SharedString {
        SPEC.title.into()
    }
    fn header(
        &self,
        context: header::HeaderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        Some(self.update(cx, |p, cx| {
            let snapshot = p.snapshot(cx);
            p.header(snapshot, context, cx).into_any_element()
        }))
    }
    fn set_presented(&self, value: bool, cx: &mut App) {
        self.update(cx, |p, cx| {
            if p.presented != value {
                p.presented = value;
                p.refresh(cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{count, gigabytes, tracks};

    #[test]
    fn numbers_and_estimates_read_plainly() {
        assert_eq!(count(1234567), "1,234,567");
        assert_eq!(tracks(1), "1 track");
        assert_eq!(gigabytes(2 << 30), "2.0 GB");
        assert_eq!(gigabytes(22 << 30), "22 GB");
    }
}
