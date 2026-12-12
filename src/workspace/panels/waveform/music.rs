//! The visible deck owns presentation demand only. The catalog serializes
//! edits and Analysis Core owns all preparation, including progress and retry.
use super::*;
use crate::{
    analysis::host::{AnalysisHost, presentation::Preparation},
    markers::{Grid, GridStyle, Overlay},
    playback::player::markers::Position,
    ui::drag_value::{Change, DragValue, Scale},
};
use analysis_core::{
    ArtifactState, Output, Scope,
    musical::{Corrections, Edit, Frame, Harmony, Key, Mode, Timeline},
};
use gpui_kit::component::{Selectable, menu::PopupMenu};
use library_core::store::{
    Ticket,
    markers::{ProgramMarkers, music::Interpretation},
};

#[derive(Default)]
pub(super) struct State {
    subject: Option<(u64, usize, Arc<ProgramMarkers>)>,
    ticket: Ticket,
    current: Option<Arc<Interpretation>>,
    grid: Option<Arc<Grid>>,
    reference: Option<Frame>,
    status: String,
    tempo: Option<f64>,
    preview: Option<f64>,
    worker: Option<Task<()>>,
    saving: bool,
}
impl State {
    pub(super) fn summary(&self, tempo_control: bool) -> String {
        if !tempo_control && let Some(bpm) = self.tempo {
            return format!("{bpm:.2} BPM · {}", self.status);
        }
        self.status.clone()
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.ticket.next();
    }
}

fn effective(data: &Interpretation) -> Option<&Timeline> {
    data.corrections
        .grid
        .as_ref()
        .or_else(|| data.automatic.as_ref().map(|a| &a.timeline))
}
fn extent(data: &Interpretation) -> std::ops::Range<Frame> {
    let range = data.target.interval();
    Frame(range.start)..Frame(range.end)
}
fn label(data: &Interpretation) -> String {
    let mut parts = Vec::new();
    if data.corrections.grid.is_some() {
        parts.push("Edited grid".to_string());
    }
    if let Some(key) = data.corrections.key {
        parts.push(format!("Your key · {} · {}", key.name(true), key.camelot()));
    } else if let Some(x) = &data.automatic {
        parts.push(match x.harmony {
            Harmony::Estimated { key, .. } => format!("{} · {}", key.name(true), key.camelot()),
            Harmony::Ambiguous(a, b) => format!("{} or {}", a.name(true), b.name(true)),
            Harmony::Unknown => "Key unknown".to_string(),
        });
    }
    if effective(data).is_none() {
        parts.push("Choose Analyze Beats and Key".into());
    } else if let Some(t) = effective(data) {
        if t.sections().is_empty() {
            parts.push("No clear beat".into());
        } else if data.corrections.grid.is_none()
            && data.automatic.as_ref().is_some_and(|x| x.coverage() < 0.8)
        {
            parts.push("Partial grid".into());
        } else if t.sections().iter().all(|s| s.meter().is_none()) {
            parts.push("Bar starts uncertain".into());
        }
    }
    if data.suspended {
        parts.push("Earlier corrections on hold".into());
    }
    parts.join(" · ")
}

#[derive(Clone, Copy)]
enum Action {
    Timing(Frame, Edit),
    Key(Option<Key>),
    Restore,
}

impl Waveform {
    pub(super) fn observe_music(&mut self, active: bool, cx: &mut Context<Self>) {
        let player = self.player.read(cx);
        let source = || {
            Some((
                player.wave_track()?.generation,
                player.musical_segment()?,
                player.program_markers()?.clone(),
                player.program.clone()?,
                player.musical_store()?,
                cx.try_global::<AnalysisHost>()?.clone(),
            ))
        };
        let Some((generation, index, snapshot, program, store, host)) =
            source().filter(|_| active && self.settings.grid)
        else {
            if self.music.subject.is_some() {
                self.music = State::default();
                self.tempo_control.update(cx, |v, cx| v.discard_entry(cx));
            }
            return;
        };
        if self
            .music
            .subject
            .as_ref()
            .is_some_and(|(g, i, s)| *g == generation && *i == index && Arc::ptr_eq(s, &snapshot))
        {
            return;
        }
        self.music = State::default();
        self.tempo_control.update(cx, |v, cx| v.discard_entry(cx));
        self.music.subject = Some((generation, index, snapshot.clone()));
        let Some(binding) = snapshot
            .segments
            .get(index)
            .cloned()
            .flatten()
            .filter(|b| b.track_id.is_some())
        else {
            self.music.status = "Register this Track to prepare beats".into();
            return;
        };
        self.music.status = "Reading beats…".into();
        let ticket = self.music.ticket.clone();
        let epoch = ticket.next();
        self.music.worker = Some(cx.spawn(async move |panel, cx| {
            let mut last = None;
            let mut watched = Vec::new();
            while ticket.is_current(epoch) {
                let edits = host.music_generation();
                let (h, checks) = (host.clone(), std::mem::take(&mut watched));
                let check = cx
                    .background_spawn(async move {
                        let c = h.coordinator()?;
                        let stamp = (c.sequence(), edits);
                        let mut reload = last.is_none_or(|(_, old)| old != edits);
                        if !reload && last != Some(stamp) {
                            for (target, ready) in &checks {
                                reload |= (c.availability(target, Output::Music)?.artifact
                                    == ArtifactState::Committed)
                                    != *ready;
                            }
                        }
                        anyhow::Ok((stamp, checks, reload))
                    })
                    .await;
                let Ok((stamp, checks, reload)) = check else {
                    break;
                };
                watched = checks;
                last = Some(stamp);
                if reload {
                    let (h, segments, program, binding, alive) = (
                        host.clone(),
                        snapshot.clone(),
                        program.clone(),
                        binding.clone(),
                        ticket.clone(),
                    );
                    let result = store
                        .query(&ticket, epoch, move |store| {
                            let c = h.coordinator()?;
                            let current = &program.segments[index];
                            let valid = || alive.is_current(epoch);
                            let data =
                                Arc::new(store.interpretation(c, current, &binding, &valid)?);
                            let mut tracks = Vec::new();
                            let mut watch = vec![];
                            // Immediate neighbors in the same source keep chapter edges continuous.
                            let mut add = |d: &Interpretation| {
                                watch.push((d.target.clone(), d.automatic.is_some()));
                                if let Some(t) = effective(d) {
                                    tracks.push((extent(d), t.clone()));
                                }
                            };
                            for i in index.saturating_sub(1)
                                ..=(index + 1).min(program.segments.len() - 1)
                            {
                                let s = &program.segments[i];
                                if i == index {
                                    add(&data);
                                } else if Arc::ptr_eq(&s.source, &current.source)
                                    && (s.frames.end == current.frames.start
                                        || s.frames.start == current.frames.end)
                                    && let Some(b) = &segments.segments[i]
                                    && let Ok(neighbor) = store.interpretation(c, s, b, &valid)
                                {
                                    add(&neighbor);
                                }
                            }
                            let bpm = effective(&data).and_then(Timeline::tempo);
                            Ok((data, Arc::new(Grid { tracks }), watch, bpm))
                        })
                        .await;
                    if !ticket.is_current(epoch) {
                        break;
                    }
                    match result {
                        Ok((data, grid, watch, bpm)) => {
                            watched = watch;
                            if panel
                                .update(cx, |p, cx| {
                                    p.music.status = label(&data);
                                    p.music.tempo = bpm;
                                    p.music.current = Some(data);
                                    p.music.grid = Some(grid);
                                    p.music.preview = None;
                                    p.music.saving = false;
                                    cx.notify();
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(e) => {
                            let _ = panel.update(cx, |p, cx| {
                                p.music.grid = None;
                                p.music.current = None;
                                p.music.status = format!("Grid unavailable · {e}");
                                cx.notify();
                            });
                            break;
                        }
                    }
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(450))
                    .await;
            }
        }));
    }

    pub(super) fn musical_overlay(&self, cx: &App) -> Option<Overlay> {
        let player = self.player.read(cx);
        let markers = player.marker_overlay(None);
        let Some((generation, i, snapshot)) = &self.music.subject else {
            return markers;
        };
        let Some(grid) = self.music.grid.clone().filter(|_| {
            self.settings.grid
                && player.musical_segment() == Some(*i)
                && player
                    .wave_track()
                    .is_some_and(|t| t.generation == *generation)
                && player
                    .program_markers()
                    .is_some_and(|s| Arc::ptr_eq(s, snapshot))
        }) else {
            return markers;
        };
        let m = materials(cx);
        Some(
            markers
                .unwrap_or_else(|| Overlay::new(snapshot.clone(), 0..0))
                .with_grid(GridStyle {
                    grid,
                    ink: m.text.into(),
                    background: m.canvas.into(),
                    reference: self.music.reference,
                }),
        )
    }

    fn toggle_grid(&mut self, cx: &mut Context<Self>) {
        let before = self.settings.grid;
        let owner = cx.weak_entity();
        crate::editing::record(cx, "Show Beatgrid", move |dir, _, cx| {
            owner.update(cx, |panel, cx| {
                panel.settings.grid = *dir.values(&before, &!before).1;
                cx.emit(SettingsChanged);
                cx.notify();
            })?;
            Ok(())
        });
        self.settings.grid = !before;
        cx.emit(SettingsChanged);
        cx.notify();
    }

    pub(super) fn grid_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        Button::new("show-beatgrid")
            .ghost()
            .xsmall()
            .label("Grid")
            .selected(self.settings.grid)
            .tooltip("Show beats and key · Right-click the waveform to prepare or correct")
            .on_click(cx.listener(|p, _, _, cx| p.toggle_grid(cx)))
    }

    pub(super) fn tempo_control(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let data = self.music.current.clone()?;
        let bpm = self.music.preview.or(self.music.tempo)?;
        let panel = cx.weak_entity();
        Some(
            DragValue::new(
                "grid-tempo",
                "Beatgrid tempo",
                bpm,
                (20., 400.),
                Scale {
                    per_pixel: 0.0005,
                    step: 1.001,
                },
            )
            .state(&self.tempo_control)
            .label(format!("{bpm:.2} BPM"), format!("{bpm:.3}"))
            .reserve(["888.88 BPM"], px(22.))
            .on_change(move |v, change, cx| {
                let _ = panel.update(cx, |p, cx| {
                    p.music.preview = (change == Change::Preview).then_some(v);
                    if change == Change::Commit
                        && let Some(pos) = p.player.read(cx).marker_playhead()
                    {
                        p.save(
                            &data,
                            Action::Timing(
                                Frame(pos.frame as u64),
                                Edit::Tempo((1000. * v).round() as u32),
                            ),
                            cx,
                        );
                    }
                    cx.notify();
                });
            })
            .into_any_element(),
        )
    }

    fn save(&mut self, data: &Arc<Interpretation>, action: Action, cx: &mut Context<Self>) {
        if self.music.saving
            || !crate::editing::accepting(cx)
            || !self
                .music
                .current
                .as_ref()
                .is_some_and(|d| Arc::ptr_eq(d, data))
        {
            return;
        }
        let player = self.player.read(cx);
        let Some((_, index, snapshot)) = &self.music.subject else {
            return;
        };
        if player.musical_segment() != Some(*index)
            || !player
                .program_markers()
                .is_some_and(|s| Arc::ptr_eq(s, snapshot))
        {
            return;
        }
        let Some(store) = player.musical_store() else {
            return;
        };
        let host = cx.global::<AnalysisHost>().clone();
        let saving = Arc::downgrade(data);
        let data = data.clone();
        self.music.saving = true;
        self.music.status = "Saving correction…".into();
        let intent = crate::editing::begin(cx);
        let edit = store.call(move |s| {
            let mut next = data.corrections.clone();
            match action {
                Action::Restore => next = Corrections::default(),
                Action::Key(key) => next.key = key,
                Action::Timing(at, edit) => {
                    let empty = Timeline::empty(data.target.sample_rate())?;
                    next.grid = Some(effective(&data).unwrap_or(&empty).edited(
                        extent(&data),
                        at,
                        edit,
                    )?);
                }
            }
            s.edit_music(&data, next)
        });
        cx.spawn(async move |panel, cx| match edit.await {
            Ok(change) => {
                host.music_changed();
                let change = Arc::new(change);
                intent.commit(
                    "Correct Beats and Key",
                    change.bytes,
                    move |dir, w, cx, replay| {
                        let delta = change.clone();
                        let work = store.call(move |s| delta.replay(s, dir));
                        let host = host.clone();
                        w.spawn(cx, async move |cx| match work.await {
                            Ok(()) => {
                                replay.complete();
                                host.music_changed();
                            }
                            Err(e) => {
                                let _ =
                                    cx.update(|w, cx| crate::editing::notify(w, e.to_string(), cx));
                            }
                        })
                        .detach();
                    },
                );
            }
            Err(e) => {
                let _ = panel.update(cx, |p, cx| {
                    if !p
                        .music
                        .current
                        .as_ref()
                        .is_some_and(|x| saving.ptr_eq(&Arc::downgrade(x)))
                    {
                        return;
                    }
                    p.music.saving = false;
                    p.music.status = e.to_string();
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}

impl Waveform {
    pub(super) fn musical_menu(
        panel: &Entity<Self>,
        mut menu: PopupMenu,
        selected: Option<&Position>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let weak = panel.downgrade();
        let show = panel.read(cx).settings.grid;
        menu = menu.item(PopupMenuItem::new("Show Beatgrid").checked(show).on_click(
            move |_, _, cx| {
                let _ = weak.update(cx, |p, cx| p.toggle_grid(cx));
            },
        ));
        let p = panel.read(cx).player.read(cx);
        let Some(index) = p.musical_segment() else {
            return menu;
        };
        let Some(binding) = p
            .program_markers()
            .and_then(|m| m.segments.get(index)?.as_ref())
        else {
            return menu;
        };
        let Some(id) = binding.track_id else {
            return menu;
        };
        let Some(context) = p.marker_context() else {
            return menu;
        };
        let target = Preparation::catalog(
            binding.catalog(),
            Scope::Track(id.get()),
            "this Track".into(),
            "Track",
        );
        let weak = panel.downgrade();
        let at = context.clone();
        menu = menu.item(
            PopupMenuItem::new("Analyze Beats and Key").on_click(move |_, w, cx| {
                if !at.current() {
                    return;
                }
                let _ = weak.update(cx, |p, cx| {
                    if !p.settings.grid {
                        p.toggle_grid(cx);
                    }
                });
                target.prepare(Some(Output::Music), false, w, cx);
            }),
        );
        let Some(data) = panel.read(cx).music.current.clone().filter(|_| show) else {
            return menu;
        };
        let Some(here) = p.marker_playhead().filter(|p| p.segment == index) else {
            return menu;
        };
        let at = Frame(here.frame as u64);
        let pointer = selected
            .filter(|p| p.segment == index)
            .map(|p| Frame(p.frame as u64));
        let base = pointer.unwrap_or(at);
        let Some(rate) = p.wave_track().map(|t| t.source.rate) else {
            return menu;
        };
        let grid = effective(&data);
        for (name, forward, bars) in [
            ("Previous Beat", false, false),
            ("Next Beat", true, false),
            ("Previous Bar", false, true),
            ("Next Bar", true, true),
        ] {
            let frame = grid
                .and_then(|g| g.neighbor(at, forward, bars))
                .filter(|&f| extent(&data).contains(&f));
            let (player, context) = (panel.read(cx).player.downgrade(), context.clone());
            menu = menu.item(PopupMenuItem::new(name).disabled(frame.is_none()).on_click(
                move |_, _, cx| {
                    if let Some(frame) = frame
                        && context.current()
                    {
                        let _ = player.update(cx, |p, cx| p.navigate_music(frame.0 as usize, cx));
                    }
                },
            ));
        }
        let weak = panel.downgrade();
        let relative = panel.read(cx).music.reference.is_some();
        let can_count = grid
            .and_then(|g| {
                g.position(base)
                    .and_then(|p| g.sections()[p.section].bar(p.beat))
            })
            .is_some();
        let at_context = context.clone();
        menu = menu.item(
            PopupMenuItem::new("Count Bars from Here")
                .disabled(!relative && !can_count)
                .checked(relative)
                .on_click(move |_, _, cx| {
                    if !at_context.current() {
                        return;
                    }
                    let _ = weak.update(cx, |p, cx| {
                        p.music.reference = (!relative).then_some(base);
                        cx.notify();
                    });
                }),
        );
        let embedded = data.embedded_key.clone();
        let detected = data.automatic.as_ref().map(|a| match a.harmony {
            Harmony::Estimated {
                key,
                alternative,
                margin,
            } => format!(
                "Detected · {} · {} next · gap {:.3}",
                key.name(true),
                alternative.name(true),
                f32::from(margin) / 1000.
            ),
            Harmony::Ambiguous(a, b) => format!("Uncertain · {} or {}", a.name(true), b.name(true)),
            Harmony::Unknown => "No clear key".to_string(),
        });
        let weak = panel.downgrade();
        let item = move |name: String, action: Action| {
            let (weak, data, guard) = (weak.clone(), data.clone(), context.clone());
            PopupMenuItem::new(name).on_click(move |_, _, cx| {
                if !guard.current() {
                    return;
                }
                let _ = weak.update(cx, |p, cx| p.save(&data, action, cx));
            })
        };
        let timing = item.clone();
        let sub = PopupMenu::build(window, cx, move |mut menu, _, _| {
            let step = (i64::from(rate) + 100) / 200;
            for (name, edit) in [
                ("Set Beat Here", Edit::Anchor),
                ("Shift 5 ms Earlier", Edit::Shift(-step)),
                ("Shift 5 ms Later", Edit::Shift(step)),
                ("Make Nearest Beat One · 4 Beats", Edit::Downbeat(4)),
                ("Make Nearest Beat One · 3 Beats", Edit::Downbeat(3)),
                ("Half Tempo", Edit::Half),
                ("Double Tempo", Edit::Double),
                ("Set 120 BPM", Edit::Tempo(120000)),
            ] {
                menu = menu.item(timing(name.into(), Action::Timing(base, edit)));
            }
            menu
        });
        menu = menu.item(PopupMenuItem::submenu("Correct Beatgrid", sub));
        let keys = item.clone();
        let sub = PopupMenu::build(window, cx, move |mut menu, w, cx| {
            if let Some(h) = &detected {
                menu = menu.label(h.clone());
            }
            if let Some(key) = &embedded {
                menu = menu.label(format!("File tag · {key}"));
            }
            for (label, mode) in [("Major", Mode::Major), ("Minor", Mode::Minor)] {
                let keys = keys.clone();
                let notes = PopupMenu::build(w, cx, move |mut m, _, _| {
                    for tonic in 0..12 {
                        let key = Key::new(tonic, mode).unwrap();
                        m = m.item(keys(
                            format!("{} · {}", key.name(true), key.camelot()),
                            Action::Key(Some(key)),
                        ));
                    }
                    m
                });
                menu = menu.item(PopupMenuItem::submenu(label, notes));
            }
            menu.item(keys("Use Detected Key".into(), Action::Key(None)))
        });
        menu.item(PopupMenuItem::submenu("Correct Key", sub))
            .item(item(
                "Restore Automatic Beats and Key".into(),
                Action::Restore,
            ))
    }
}
