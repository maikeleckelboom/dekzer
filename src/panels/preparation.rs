//! Dockable request management. Closing the pane drops only its observation.
use super::{Home, Instances, Pane, PaneContent, PanelType, Router, Services};
use crate::{
    analysis_observation::{
        self as observe, Observer, Query, RequestAction, Snapshot, State, WorkloadAction,
    },
    catalog::Catalog,
    musical_analysis::presentation::{product, scope_name, state_name},
    theme::{materials, size},
};
use analysis_core::{GlobalObservation, RequestId, RequestInfo, RequestObservation, Status};
use gpui_kit::{
    component::{
        Disableable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use std::rc::Rc;

pub(crate) static TYPE: PanelType = PanelType {
    key: "dekzer.analysis",
    title: "Analysis",
    home: Home::Trailing,
    instances: Instances::Single,
    minimum_content: size(252., 130.),
    build: |services, _, _, cx| Rc::new(cx.new(|cx| Panel::new(services, cx))),
};

gpui_kit::actions!(analysis_panel, [ActivateAnalysisControl]);
pub(crate) fn bind_keys(cx: &mut App) {
    for key in ["enter", "space"] {
        cx.bind_keys([KeyBinding::new(
            key,
            ActivateAnalysisControl,
            Some("AnalysisControl"),
        )]);
    }
}

pub(crate) fn action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    disabled: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let run = Rc::new(run);
    let click = run.clone();
    h_flex()
        .min_w_0()
        .key_context("AnalysisControl")
        .on_action(move |_: &ActivateAnalysisControl, w, cx| {
            cx.stop_propagation();
            if !disabled {
                run(w, cx);
            }
        })
        .child(
            Button::new(id)
                .ghost()
                .xsmall()
                .key_context("PanelIconButton")
                .label(label)
                .accessibility_label(description)
                .disabled(disabled)
                .on_click(move |_, w, cx| {
                    cx.stop_propagation();
                    click(w, cx);
                }),
        )
}

pub(crate) fn show(pane: &Entity<Pane>, request: Option<([u8; 16], RequestId)>, cx: &mut App) {
    let panel = pane
        .read(cx)
        .content
        .as_any()
        .downcast_ref::<Entity<Panel>>()
        .cloned();
    if let Some(panel) = panel {
        panel.update(cx, |p, cx| p.navigate(request, None, cx));
    }
}

struct Panel {
    catalog: Entity<Catalog>,
    router: Entity<Router>,
    focus: FocusHandle,
    observer: Option<(Entity<Observer>, Subscription)>,
    request: Option<([u8; 16], RequestId)>,
    after: Option<i64>,
    pending: bool,
    notice: Option<String>,
    presented: bool,
    titles: std::collections::HashMap<i64, String>,
    tracks: Vec<i64>,
    lookup: Option<Task<()>>,
}

impl Panel {
    fn new(services: &Services, cx: &mut Context<Self>) -> Self {
        Self {
            catalog: services.catalog.clone(),
            router: services.router.clone(),
            focus: cx.focus_handle(),
            observer: None,
            request: None,
            after: None,
            pending: false,
            notice: None,
            presented: false,
            titles: Default::default(),
            tracks: Vec::new(),
            lookup: None,
        }
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.lookup.take();
        self.tracks.clear();
        self.titles.clear();
        if !self.presented {
            self.observer.take();
            return;
        }
        let query = match self.request {
            Some((catalog, id)) => Query::Request {
                catalog,
                id,
                after: self.after,
            },
            None => Query::Recent {
                before: self.after.map(RequestId),
            },
        };
        if let Some((o, _)) = &self.observer {
            o.update(cx, |o, cx| o.replace(query, cx));
        } else {
            let o = Observer::open(query, cx);
            let sub = cx.observe(&o, |panel, o, cx| {
                panel.read_titles(o, cx);
                cx.notify();
            });
            self.observer = Some((o, sub));
        }
        cx.notify();
    }
    fn read_titles(&mut self, observer: Entity<Observer>, cx: &mut Context<Self>) {
        let Some((catalog, id)) = self.request else {
            return;
        };
        let State::Ready(s) = observer.read(cx).state() else {
            return;
        };
        let Snapshot::Request(r) = &s.data else {
            return;
        };
        if r.request.id != id || self.catalog.read(cx).instance != Some(catalog) {
            return;
        }
        let ids: Vec<_> = r.members.iter().map(|m| m.activity.recording).collect();
        if ids == self.tracks {
            return;
        }
        let Some(store) = self.catalog.read(cx).handle() else {
            return;
        };
        self.tracks = ids.clone();
        let names = store.call(move |s| s.analysis_titles(catalog, &ids));
        self.lookup = Some(cx.spawn(async move |panel, cx| {
            let result = names.await;
            let _ = panel.update(cx, |p, cx| {
                if let Ok(names) = result {
                    p.titles = names;
                    cx.notify();
                }
            });
        }));
    }

    fn navigate(
        &mut self,
        request: Option<([u8; 16], RequestId)>,
        after: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        self.request = request;
        self.after = after;
        self.notice = None;
        self.refresh(cx);
    }
    fn control(&mut self, task: Task<anyhow::Result<()>>, cx: &mut Context<Self>) {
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
                p.refresh(cx);
            });
        })
        .detach();
    }

    fn pager(&self, next: Option<i64>, cx: &Context<Self>) -> Div {
        let request = self.request;
        let mut row = h_flex().flex_wrap().gap(px(4.));
        for (label, page) in [
            ("First page", self.after.map(|_| None)),
            ("Next page", next.map(Some)),
        ] {
            if let Some(after) = page {
                let panel = cx.weak_entity();
                row = row.child(action(label, label, label, false, move |_, cx| {
                    let _ = panel.update(cx, |p, cx| p.navigate(request, after, cx));
                }));
            }
        }
        row
    }

    fn global(&self, s: &GlobalObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        let panel = cx.weak_entity();
        let paused = s.paused;
        let parallel = s.parallel;
        let change = move |mode, cx: &mut App| {
            let _ = panel.update(cx, |p, cx| {
                if !p.pending {
                    let t = observe::workload(mode, cx);
                    p.control(t, cx);
                }
            });
        };
        let pause = change.clone();
        let mode = if parallel {
            "Prepare one at a time"
        } else {
            "Prepare in parallel"
        };
        let pause_label = if paused {
            "Resume analysis"
        } else {
            "Pause analysis"
        };
        let toggles = h_flex()
            .flex_wrap()
            .gap(px(4.))
            .child(action(
                "pause-analysis",
                pause_label,
                pause_label,
                self.pending,
                move |_, cx| pause(WorkloadAction::Pause(!paused), cx),
            ))
            .when(s.lane_limit > 1, |d| {
                d.child(action(
                    "analysis-effort",
                    mode,
                    mode,
                    self.pending,
                    move |_, cx| change(WorkloadAction::Parallel(!parallel), cx),
                ))
            });
        let mut counts = Vec::new();
        for (label, states) in [
            ("running", &["running"][..]),
            ("queued", &["queued", "resolving"]),
            ("paused", &["paused"]),
            ("need attention", &["failed", "outdated", "unavailable"]),
            ("completed", &["fulfilled"]),
        ] {
            let n: u64 = s
                .member_counts
                .iter()
                .filter(|c| states.contains(&c.state.as_str()))
                .map(|c| c.members)
                .sum();
            if n > 0 {
                counts.push(format!("{n} {label}"));
            }
        }
        let heading = if paused {
            "Background analysis paused"
        } else if s.foreground_busy {
            "Waiting for playback"
        } else if s.requests.is_empty() {
            "No preparation requests"
        } else {
            "Preparation requests"
        };
        let mut body = v_flex()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(size::TITLE))
                    .text_color(m.text)
                    .child(heading),
            )
            .when(!counts.is_empty(), |d| {
                d.child(format!("Request tracks · {}", counts.join(" · ")))
            })
            .child(toggles);
        for (info, (label, status)) in s.requests.iter().zip(&s.request_details) {
            let key = (info.catalog, info.id);
            let panel = cx.weak_entity();
            let title = label.clone().unwrap_or_else(|| scope_name(&info.scope));
            let request = product_request(info);
            let state = request_state(info, status);
            body = body.child(
                v_flex()
                    .border_t_1()
                    .border_color(m.line)
                    .pt(px(6.))
                    .child(action(
                        ("inspect-request", info.id.0 as u64),
                        title.clone(),
                        format!("Open {request} for {title}"),
                        false,
                        move |_, cx| {
                            let _ = panel.update(cx, |p, cx| p.navigate(Some(key), None, cx));
                        },
                    ))
                    .child(format!(
                        "{request} · {state}{}",
                        if s.priority == Some(info.batch.unwrap_or(info.id))
                            && (!info.sealed || status.fulfilled < status.total)
                        {
                            " · Next"
                        } else {
                            ""
                        }
                    )),
            );
        }
        let running_jobs: u64 = s
            .work_counts
            .iter()
            .filter(|w| w.state == "running")
            .map(|w| w.jobs)
            .sum();
        if running_jobs > 0 {
            body = body.child(format!("Active computations · {running_jobs}"));
        }
        if s.requests.is_empty() {
            body = body.child("Choose Prepare from a track or Music Browser menu.");
        }
        body.child(self.pager(s.next_after.map(|id| id.0), cx))
            .child(
                div()
                    .border_t_1()
                    .border_color(m.line)
                    .pt(px(7.))
                    .child(format!(
                        "{} retained · {} reclaimable\n{} logical payload budget",
                        bytes(s.payload_bytes),
                        bytes(s.reclaimable_bytes),
                        bytes(s.storage_budget)
                    )),
            )
    }

    fn detail(&self, s: &RequestObservation, cx: &Context<Self>) -> Div {
        let m = *materials(cx);
        let info = &s.request;
        let local = self.catalog.read(cx).instance == Some(info.catalog);
        let panel = cx.weak_entity();
        let mut body = v_flex()
            .gap(px(7.))
            .child(action(
                "all-requests",
                "All requests",
                "Show all preparation requests",
                false,
                move |_, cx| {
                    let _ = panel.update(cx, |p, cx| p.navigate(None, None, cx));
                },
            ))
            .child(
                div()
                    .text_size(px(size::TITLE))
                    .text_color(m.text)
                    .child(s.label.clone().unwrap_or_else(|| scope_name(&info.scope))),
            )
            .child(product_request(info))
            .when_some(s.batch_progress, |d, (completed, total)| {
                d.child(format!("{completed} of {total} products completed"))
            })
            .when(info.batch.is_some(), |d| {
                d.child("Controls apply to all products in this batch.")
            })
            .child(if info.sealed {
                format!(
                    "{} · {} of {} tracks completed",
                    request_state(info, &s.status),
                    s.status.fulfilled,
                    s.status.total
                )
            } else {
                format!(
                    "{} · {} tracks found",
                    request_state(info, &s.status),
                    s.status.total
                )
            })
            .when(s.paused, |d| d.child("Background analysis paused"));
        if let Some(reason) = &info.resolution_error {
            body = body.child(div().text_color(m.warning).child(reason.clone()));
        }
        let mut controls = h_flex().flex_wrap().gap(px(4.));
        let active = info.control == "active";
        let unfinished = info.retry_pending
            || s.batch_unfinished
            || !info.sealed
            || s.status.queued + s.status.running + s.status.paused + s.status.resolving > 0;
        let attention = info.resolution_error.is_some()
            || s.status.failed + s.status.unavailable + s.status.outdated > 0;
        if s.prioritized && active && unfinished {
            body = body.child("Prioritized for preparation");
        }
        let choices = [
            (
                "Prepare next",
                RequestAction::Prioritize,
                active && unfinished && !s.prioritized,
            ),
            ("Pause", RequestAction::Pause, active && unfinished),
            ("Resume", RequestAction::Resume, info.control == "paused"),
            (
                "Retry",
                RequestAction::Retry,
                (attention && (!info.retry_pending || info.resolution_error.is_some()))
                    || info.control == "canceled",
            ),
            (
                "Cancel",
                RequestAction::Cancel,
                info.control != "canceled" && unfinished,
            ),
            (
                "Release request",
                RequestAction::Release,
                !unfinished || info.control == "canceled",
            ),
        ];
        for (label, cmd, shown) in choices {
            if !shown {
                continue;
            }
            let panel = cx.weak_entity();
            let info = info.clone();
            controls = controls.child(action(
                label,
                label,
                format!("{label} for request {}", info.id.0),
                self.pending || !local,
                move |_, cx| {
                    let _ = panel.update(cx, |p, cx| {
                        if p.pending {
                            return;
                        }
                        let t = observe::control_request(&info, cmd, cx);
                        if matches!(cmd, RequestAction::Release) {
                            p.request = None;
                            p.after = None;
                        }
                        p.control(t, cx);
                    });
                },
            ));
        }
        body = body.child(controls);
        if !local {
            body = body.child("This request belongs to another library.");
        }
        for member in &s.members {
            let activity = &member.activity;
            let track = activity.recording;
            let catalog = info.catalog;
            let router = self.router.clone();
            let name = self
                .titles
                .get(&track)
                .cloned()
                .unwrap_or_else(|| format!("Track {track}"));
            body = body.child(
                h_flex()
                    .gap(px(6.))
                    .flex_wrap()
                    .border_t_1()
                    .border_color(m.line)
                    .child(action(
                        ("reveal-analysis", track as u64),
                        name.clone(),
                        format!("Show {name} in Music Browser"),
                        !local,
                        move |w, cx| {
                            if let Some(browser) = router.read(cx).active() {
                                browser.update(cx, |b, cx| {
                                    b.reveal_track(track, Some(catalog), &router, w, cx)
                                });
                            } else {
                                w.push_notification("Open a Music Browser to show this track.", cx);
                            }
                        },
                    ))
                    .child(state_name(&activity.state)),
            );
            if let Some(detail) = &activity.detail {
                body = body.child(detail.clone());
            }
        }
        body.child(self.pager(s.next_after, cx))
    }
}

fn product_request(info: &RequestInfo) -> String {
    match info.batch {
        Some(id) => format!("Analyze All {} · {}", id.0, product(info.output)),
        None => format!("Request {} · {}", info.id.0, product(info.output)),
    }
}

fn bytes(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KiB", n as f64 / 1024.)
    } else if n < 1024 * 1024 * 1024 {
        format!("{:.1} MiB", n as f64 / (1024. * 1024.))
    } else {
        format!("{:.1} GiB", n as f64 / (1024. * 1024. * 1024.))
    }
}

fn request_state(r: &RequestInfo, s: &Status) -> String {
    if r.control == "canceled" {
        return "Canceled".into();
    }
    if r.resolution_error.is_some() {
        return "Resolution failed".into();
    }
    if r.control == "paused" {
        return "Paused".into();
    }
    if r.retry_pending {
        return "Reconciling".into();
    }
    if !r.sealed {
        return "Resolving".into();
    }
    if s.failed + s.unavailable + s.outdated > 0 {
        return "Needs attention".into();
    }
    if s.total == 0 {
        return "Empty scope".into();
    }
    if s.fulfilled == s.total {
        return "Completed".into();
    }
    if s.running > 0 {
        return "Preparing".into();
    }
    "Queued".into()
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let state = self.observer.as_ref().map(|(o, _)| o.read(cx).state());
        let content = match state {
            Some(State::Ready(s)) => match &s.data {
                Snapshot::Global(g) => self.global(g, cx),
                Snapshot::Request(r) => self.detail(r, cx),
                _ => v_flex(),
            },
            Some(State::Unavailable(error)) => {
                let panel = cx.weak_entity();
                v_flex().child(error.clone()).child(action(
                    "refresh-analysis",
                    "Refresh",
                    "Refresh analysis status",
                    false,
                    move |_, cx| {
                        let _ = panel.update(cx, |p, cx| p.refresh(cx));
                    },
                ))
            }
            _ => v_flex().child("Reading preparation requests…"),
        };
        v_flex()
            .id("analysis-content")
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .bg(m.canvas)
            .p(px(size::INSET))
            .text_size(px(size::TEXT_SMALL))
            .text_color(m.text_muted)
            .children(self.notice.clone())
            .child(content)
    }
}

impl PaneContent for Entity<Panel> {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus.clone()
    }
    fn title(&self, _: &App) -> SharedString {
        TYPE.title.into()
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
