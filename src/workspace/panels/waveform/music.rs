//! The visible deck owns presentation demand only. The catalog serializes
//! edits and Analysis Core owns all preparation, including progress and retry.
use super::*;
use crate::{
    analysis::host::{
        AnalysisHost,
        observation::{self, passive_music_read},
        presentation::Preparation,
    },
    markers::{Chapter, Grid, GridStyle, Overlay},
    playback::player::markers::Position,
    ui::drag_value::{Change, DragValue, Scale},
};
use analysis_core::{
    ArtifactState, MusicPhase, Output, Scope, TrackKey,
    musical::{Corrections, Edit, Frame, Harmony, Key, Mode, Timeline},
};
use gpui_kit::component::{Selectable, menu::PopupMenu};
use library_core::store::{
    Ticket,
    markers::{ProgramMarkers, music::Interpretation},
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Inspection {
    generation: u64,
    segment: usize,
    track: TrackKey,
    binding: [u8; 32],
}

struct Demand {
    key: (TrackKey, [u8; 32]),
    phases: async_channel::Receiver<MusicPhase>,
    _subscription: Task<()>,
}

#[derive(Default)]
pub(super) struct State {
    subject: Option<(u64, usize, Arc<ProgramMarkers>)>,
    ticket: Ticket,
    current: Option<Arc<Interpretation>>,
    grid: Option<Arc<Grid>>,
    reference: Option<([u8; 32], Frame)>,
    failures: Vec<(usize, String)>,
    status: String,
    tempo: Option<f64>,
    preview: Option<f64>,
    worker: Option<Task<()>>,
    saving: bool,
    demand: Option<Demand>,
    phase: Option<MusicPhase>,
    canceled: Option<Inspection>,
}
impl State {
    pub(super) fn reset(&mut self) {
        let reference = self.reference;
        let canceled = self.canceled;
        *self = Self::default();
        self.reference = reference;
        self.canceled = canceled;
    }

    fn reference_frame(&self) -> Option<Frame> {
        let (binding, frame) = self.reference?;
        self.grid
            .as_ref()?
            .tracks
            .values()
            .any(|c| c.data.binding() == binding)
            .then_some(frame)
    }
    fn select(&mut self, index: usize, cx: &mut Context<Waveform>) {
        let chapter = self.grid.as_ref().and_then(|g| g.tracks.get(&index));
        self.current = chapter.map(|c| c.data.clone());
        self.tempo = chapter.and_then(|c| c.tempo);
        self.status = self
            .current
            .as_deref()
            .map_or_else(|| "Grid unavailable".into(), label);
        if let Some(bpm) = chapter.and_then(|c| c.alternate) {
            self.status.push_str(&format!(" · Also ~{bpm:.1} BPM"));
        }
        self.preview = None;
        self.prepare(false, cx);
    }

    fn inspection(&self, (track, binding): (TrackKey, [u8; 32])) -> Option<Inspection> {
        let &(generation, segment, _) = self.subject.as_ref()?;
        Some(Inspection {
            generation,
            segment,
            track,
            binding,
        })
    }

    fn prepare(&mut self, retry: bool, cx: &mut Context<Waveform>) {
        let Some(data) = self.current.as_ref() else {
            self.demand = None;
            self.phase = self
                .failures
                .iter()
                .find(|(i, _)| Some(*i) == self.subject.as_ref().map(|s| s.1))
                .map(|(_, e)| MusicPhase::Failed(e.clone()));
            return;
        };
        let Some(track) = data.preparation() else {
            self.phase = None;
            if data.automatic.is_none()
                || self
                    .demand
                    .as_ref()
                    .is_some_and(|d| d.key.1 != data.binding())
            {
                self.demand = None;
            }
            if data.automatic.is_none()
                && (data.timeline().is_none() || data.corrections.key.is_none())
            {
                if !self.status.is_empty() {
                    self.status.push_str(" · ");
                }
                self.status.push_str("Add folder to Library for analysis");
            }
            return;
        };
        let key = (track, data.binding());
        if !retry && self.demand.as_ref().is_some_and(|d| d.key == key) {
            return;
        }
        // Visibility and marker refreshes do not override a listener's
        // cancellation for this occurrence. The inline Retry is explicit.
        if !retry && self.canceled.is_some() && self.canceled == self.inspection(key) {
            self.phase = Some(MusicPhase::Canceled);
            self.demand = None;
            return;
        }
        self.canceled = None;
        let previous = self.demand.take().map(|d| d.phases);
        let phases = observation::inspect_music(
            cx.global::<AnalysisHost>().clone(),
            track,
            data.target.clone(),
            retry,
            previous,
            cx,
        );
        self.phase = Some(MusicPhase::Queued);
        let events = phases.clone();
        let subscription = cx.spawn(async move |panel, cx| {
            while let Ok(phase) = events.recv().await {
                if panel
                    .update(cx, |p, cx| {
                        if p.music
                            .demand
                            .as_ref()
                            .is_some_and(|d| d.phases.same_channel(&events))
                        {
                            if phase == MusicPhase::Canceled {
                                p.music.canceled = p.music.inspection(key);
                            }
                            p.music.phase = p
                                .music
                                .current
                                .as_ref()
                                .and_then(|d| d.preparation())
                                .map(|_| phase);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        self.demand = Some(Demand {
            key,
            phases,
            _subscription: subscription,
        });
    }
    fn contains(&self, data: &Arc<Interpretation>) -> bool {
        self.grid
            .as_ref()
            .is_some_and(|g| g.tracks.values().any(|c| Arc::ptr_eq(&c.data, data)))
    }

    pub(super) fn summary(&self, tempo_control: bool) -> String {
        let mut parts = Vec::new();
        if !tempo_control && let Some(bpm) = self.tempo {
            parts.push(format!("{bpm:.2} BPM"));
        }
        if !self.status.is_empty()
            && !(matches!(self.phase, Some(MusicPhase::Failed(_))) && self.current.is_none())
        {
            parts.push(self.status.clone());
        }
        if !self.saving
            && let Some(phase) = &self.phase
        {
            parts.push(
                match phase {
                    MusicPhase::Ready => "Preparing…",
                    MusicPhase::Queued => "Queued",
                    MusicPhase::Waiting => "Waiting for resources",
                    MusicPhase::Running(_) => "Analyzing…",
                    MusicPhase::Paused => "Analysis paused",
                    MusicPhase::Canceled => "Canceled",
                    MusicPhase::Failed(_) => "Analysis failed",
                }
                .to_owned(),
            );
        }
        parts.join(" · ")
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.ticket.next();
    }
}

fn label(data: &Interpretation) -> String {
    let mut parts = Vec::new();
    if let Some(key) = data.corrections.key {
        parts.push(format!("{} · {}", key.name(true), key.camelot()));
    } else if let Some(x) = &data.automatic {
        parts.push(match x.harmony {
            Harmony::Estimated { key, .. } => format!("{} · {}", key.name(true), key.camelot()),
            Harmony::Ambiguous(a, b) => format!("{} or {}", a.name(true), b.name(true)),
            Harmony::Unknown => "Key unknown".to_string(),
        });
    }
    match (
        data.corrections.grid.is_some(),
        data.corrections.key.is_some(),
    ) {
        (true, true) => parts.push("Edited grid and key".into()),
        (true, false) => parts.push("Edited grid".into()),
        (false, true) => parts.push("Edited key".into()),
        (false, false) => {}
    }
    if let Some(t) = data.timeline() {
        if t.sections().is_empty() {
            parts.push("No clear beat".into());
        } else if data.corrections.grid.is_none()
            && data.automatic.as_ref().is_some_and(|x| x.coverage() < 0.8)
        {
            parts.push("Partial grid".into());
        } else if t.sections().iter().all(|s| s.meter().is_none()) {
            parts.push("Bar starts uncertain".into());
        } else if t.sections().iter().any(|s| s.meter().is_none()) {
            parts.push("Partial bar grid".into());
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
    fn music_read_failed(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.music.demand = None;
        self.music.phase = Some(MusicPhase::Failed(error.to_string()));
        if self.music.current.is_none() {
            self.music.status.clear();
        }
        self.music.saving = false;
        cx.notify();
    }

    pub(super) fn observe_music(&mut self, cx: &mut Context<Self>) {
        let active = self.presented && self.window_visible;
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
                self.music.reset();
                self.tempo_control.update(cx, |v, cx| v.discard_entry(cx));
            }
            return;
        };
        let Some(run) = player.contiguous_segments(&program) else {
            return;
        };
        if let Some((g, i, s)) = self.music.subject.as_ref()
            && Arc::ptr_eq(s, &snapshot)
            && run.contains(i)
        {
            if *i != index || *g != generation {
                self.music.subject = Some((generation, index, snapshot));
                if self.music.grid.is_some() {
                    self.music.select(index, cx);
                }
                self.tempo_control.update(cx, |v, cx| v.discard_entry(cx));
            }
            return;
        }
        // An update to personal markers replaces the snapshot, even for
        // the same occurrence. Recheck the binding before switching demand.
        let retained = self
            .music
            .subject
            .as_ref()
            .is_some_and(|(g, i, _)| *g == generation && *i == index)
            .then(|| (self.music.demand.take(), self.music.phase.take()));
        self.music.reset();
        if let Some((demand, phase)) = retained {
            self.music.demand = demand;
            self.music.phase = phase;
        }
        self.tempo_control.update(cx, |v, cx| v.discard_entry(cx));
        self.music.subject = Some((generation, index, snapshot.clone()));
        self.music.status = "Preparing…".into();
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
                        if c.foreground_busy() {
                            return anyhow::Ok((last, checks, false));
                        }
                        let stamp = (c.sequence(), edits);
                        let mut reload = last.is_none_or(|(_, old)| old != edits);
                        if !reload && last != Some(stamp) {
                            for (target, ready) in &checks {
                                reload |= (c.availability(target, Output::Music)?.artifact
                                    == ArtifactState::Committed)
                                    != *ready;
                            }
                        }
                        anyhow::Ok((Some(stamp), checks, reload))
                    })
                    .await;
                let (stamp, checks, reload) = match check {
                    Ok(result) => result,
                    Err(error) => {
                        let _ = panel.update(cx, |p, cx| p.music_read_failed(error, cx));
                        break;
                    }
                };
                watched = checks;
                last = stamp;
                if reload {
                    let (h, segments, program, run, alive) = (
                        host.clone(),
                        snapshot.clone(),
                        program.clone(),
                        run.clone(),
                        ticket.clone(),
                    );
                    let result = store
                        .query(&ticket, epoch, move |store| {
                            let c = h.coordinator()?;
                            passive_music_read(c, &alive, epoch, |valid| {
                                let mut reader = store.music_reader(c);
                                let mut tracks = std::collections::BTreeMap::new();
                                let mut watch = vec![];
                                let mut failures = Vec::new();
                                for i in run.clone() {
                                    let Some(b) = segments.segments.get(i).and_then(Option::as_ref)
                                    else {
                                        continue;
                                    };
                                    anyhow::ensure!(valid(), "Musical view changed");
                                    match reader.chapter(&program.segments[i], b, valid) {
                                        Ok(d) => {
                                            watch.push((d.target.clone(), d.automatic.is_some()));
                                            tracks.insert(i, Chapter::new(d));
                                        }
                                        Err(e) => failures.push((i, e.to_string())),
                                    }
                                }
                                Ok((Arc::new(Grid::new(run, tracks)), watch, failures))
                            })
                        })
                        .await;
                    if !ticket.is_current(epoch) {
                        break;
                    }
                    match result {
                        Ok(None) => last = None,
                        Ok(Some((grid, watch, failures))) => {
                            watched = watch;
                            if panel
                                .update(cx, |p, cx| {
                                    let Some((_, active, _)) = p.music.subject.as_ref() else {
                                        return;
                                    };
                                    let active = *active;
                                    p.music.grid = Some(grid);
                                    p.music.failures = failures;
                                    p.music.select(active, cx);
                                    p.music.saving = false;
                                    cx.notify();
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(e) => {
                            let _ = panel.update(cx, |p, cx| p.music_read_failed(e, cx));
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
                    program: player.disc_view().then(|| player.marker_scope()).flatten(),
                    ink: m.text.into(),
                    background: m.canvas.into(),
                    reference: self.music.reference_frame(),
                }),
        )
    }

    fn toggle_grid(&mut self, cx: &mut Context<Self>) {
        let before = self.settings.grid;
        let owner = cx.weak_entity();
        crate::editing::record(cx, "Show Beatgrid", move |dir, _, cx| {
            owner.update(cx, |panel, cx| {
                panel.settings.grid = *dir.values(&before, &!before).1;
                panel.observe_music(cx);
                cx.emit(SettingsChanged);
                cx.notify();
            })?;
            Ok(())
        });
        self.settings.grid = !before;
        self.observe_music(cx);
        cx.emit(SettingsChanged);
        cx.notify();
    }

    pub(super) fn music_action(&self, cx: &mut Context<Self>) -> Option<Button> {
        let (label, tooltip) = match self.music.phase.as_ref()? {
            MusicPhase::Paused => (
                "Allow Grid",
                "Allow interactive preparation and keep background analysis paused".to_owned(),
            ),
            MusicPhase::Failed(reason) => ("Retry", reason.clone()),
            MusicPhase::Canceled => ("Retry", "Prepare the current Track".to_owned()),
            _ => return None,
        };
        Some(
            Button::new("grid-retry")
                .ghost()
                .xsmall()
                .label(label)
                .accessibility_label(label)
                .tooltip(tooltip)
                .on_click(cx.listener(|p, _, _, cx| p.retry_music(cx))),
        )
    }

    fn retry_music(&mut self, cx: &mut Context<Self>) {
        if matches!(self.music.phase, Some(MusicPhase::Paused)) {
            let task = observation::workload(observation::WorkloadAction::PauseBackground, cx);
            cx.spawn(async move |panel, cx| {
                if let Err(e) = task.await {
                    let _ = panel.update(cx, |p, cx| {
                        if matches!(p.music.phase, Some(MusicPhase::Paused)) {
                            p.music.status = e.to_string();
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        } else if self.music.demand.is_some()
            || self.music.canceled.is_some()
                && matches!(self.music.phase, Some(MusicPhase::Canceled))
        {
            self.music.prepare(true, cx);
        } else {
            self.music.reset();
            self.observe_music(cx);
        }
        cx.notify();
    }

    pub(super) fn grid_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        Button::new("show-beatgrid")
            .ghost()
            .xsmall()
            .label("Grid")
            .selected(self.settings.grid)
            .accessibility_label("Grid")
            .tooltip("Show beats and key")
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
                        && p.music
                            .subject
                            .as_ref()
                            .is_some_and(|(_, i, _)| *i == pos.segment)
                        && p.music
                            .current
                            .as_ref()
                            .is_some_and(|current| Arc::ptr_eq(current, &data))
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
        if self.music.saving || !crate::editing::accepting(cx) || !self.music.contains(data) {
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
                    next.grid = Some(data.timeline().unwrap_or(&empty).edited(
                        data.extent(),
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
                    if !saving.upgrade().is_some_and(|x| p.music.contains(&x)) {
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

/// Only anchors owned by this chapter are eligible. Clipped timelines also
/// contain exterior knots for interpolation which must never become seek targets.
fn next_in_chapter(
    timeline: &Timeline,
    bounds: std::ops::Range<Frame>,
    at: Option<Frame>,
    forward: bool,
    bars: bool,
) -> Option<Frame> {
    let edge = match at {
        Some(frame) => frame,
        None if !forward => bounds.end,
        None if bounds.start.0 > 0 => Frame(bounds.start.0 - 1),
        None => {
            if let Some(pos) = timeline.position(Frame(0))
                && (!bars
                    || timeline.sections()[pos.section]
                        .bar(pos.beat)
                        .is_some_and(|b| b.pulse == 1))
            {
                return Some(Frame(0));
            }
            Frame(0)
        }
    };
    timeline
        .neighbor(edge, forward, bars)
        .filter(|x| bounds.contains(x))
}

fn destination(
    data: &Interpretation,
    segment: usize,
    here: Position,
    forward: bool,
    bars: bool,
) -> Option<Position> {
    let at = (segment == here.segment).then_some(Frame(here.frame as u64));
    let frame = next_in_chapter(data.timeline()?, data.extent(), at, forward, bars)?;
    Some(Position {
        segment,
        frame: usize::try_from(frame.0).ok()?,
    })
}

fn search_order(scope: std::ops::Range<usize>, forward: bool) -> impl Iterator<Item = usize> {
    let (start, end) = (scope.start, scope.end);
    scope.map(move |i| if forward { i } else { end - 1 - (i - start) })
}

impl Waveform {
    // Defer opening another physical source until an explicit program jump.
    // No weak menu or previous playback occurrence may seek a replacement.
    fn seek_across_sources(
        &self,
        tail: std::ops::Range<usize>,
        here: Position,
        forward: bool,
        bars: bool,
        cx: &mut Context<Self>,
    ) {
        let p = self.player.read(cx);
        let (Some(program), Some(snapshot), Some(store), Some(guard), Some(scope)) = (
            p.program.clone(),
            p.program_markers().cloned(),
            p.musical_store(),
            p.marker_context(),
            p.marker_scope(),
        ) else {
            return;
        };
        let host = cx.global::<AnalysisHost>().clone();
        let edits = host.music_generation();
        let h = host.clone();
        let check = guard.clone();
        let work = store.query(&guard.ticket, guard.generation, move |store| {
            let alive = || check.current() && h.music_generation() == edits;
            let mut reader = store.music_reader(h.coordinator()?);
            for i in search_order(tail, forward) {
                anyhow::ensure!(alive(), "Musical navigation interrupted");
                let Some(b) = snapshot.segments.get(i).and_then(Option::as_ref) else {
                    continue;
                };
                let data = reader.chapter(&program.segments[i], b, &alive)?;
                if let Some(pos) = destination(&data, i, here, forward, bars) {
                    return Ok(Some(pos));
                }
            }
            Ok(None)
        });
        let player = self.player.downgrade();
        cx.spawn(async move |_, cx| {
            let result = work.await;
            let _ = player.update(cx, |p, cx| {
                if !guard.current()
                    || p.marker_scope() != Some(scope)
                    || edits != host.music_generation()
                {
                    return;
                }
                match result {
                    Ok(Some(pos)) => p.navigate_music(pos, cx),
                    Ok(None) => cx.emit(PlayerEvent::Notice(
                        "No further prepared musical boundary".into(),
                    )),
                    Err(e) => cx.emit(PlayerEvent::Notice(e.to_string())),
                }
            });
        })
        .detach();
    }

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
        let (Some(context), Some(scope), Some(snapshot)) =
            (p.marker_context(), p.marker_scope(), p.program_markers())
        else {
            return menu;
        };
        let state = &panel.read(cx).music;
        let prepared = state.grid.as_ref().filter(|_| {
            show && state.subject.as_ref().is_some_and(|(_, i, s)| {
                Some(*i) == p.musical_segment() && Arc::ptr_eq(s, snapshot)
            })
        });
        if let Some(g) = prepared
            && let Some(here) = p.marker_playhead().filter(|h| scope.contains(&h.segment))
        {
            for (name, forward, bars) in [
                ("Previous Beat", false, false),
                ("Next Beat", true, false),
                ("Previous Bar", false, true),
                ("Next Bar", true, true),
            ] {
                let scan = if forward {
                    here.segment..scope.end.min(g.run.end)
                } else {
                    scope.start.max(g.run.start)..here.segment + 1
                };
                let pos = search_order(scan, forward)
                    .find_map(|i| destination(&g.tracks.get(&i)?.data, i, here, forward, bars));
                let tail = if forward {
                    g.run.end..scope.end
                } else {
                    scope.start..g.run.start
                };
                let (weak, guard, old_scope, old_grid) =
                    (panel.downgrade(), context.clone(), scope.clone(), g.clone());
                menu = menu.item(
                    PopupMenuItem::new(name)
                        .disabled(pos.is_none() && tail.is_empty())
                        .on_click(move |_, _, cx| {
                            if !guard.current() {
                                return;
                            }
                            let _ = weak.update(cx, |w, cx| {
                                if w.player.read(cx).marker_scope() != Some(old_scope.clone())
                                    || !w
                                        .music
                                        .grid
                                        .as_ref()
                                        .is_some_and(|g| Arc::ptr_eq(g, &old_grid))
                                {
                                    return;
                                }
                                if let Some(pos) = pos {
                                    w.player.update(cx, |p, cx| p.navigate_music(pos, cx));
                                } else if !tail.is_empty() {
                                    w.seek_across_sources(tail.clone(), here, forward, bars, cx);
                                }
                            });
                        }),
                );
            }
        }
        // An unavailable or out-of-scope pointer is not a request to edit the playhead.
        let Some(&Position {
            segment: index,
            frame,
        }) = selected.filter(|pos| scope.contains(&pos.segment))
        else {
            return menu;
        };
        let Some(binding) = snapshot.segments.get(index).and_then(Option::as_ref) else {
            return menu;
        };
        let Some(id) = binding.track_id else {
            return menu;
        };
        let target = Preparation::catalog(
            binding.catalog(),
            Scope::Track(id.get()),
            p.program
                .as_ref()
                .and_then(|program| program.segments.get(index))
                .map(|s| s.track.title.clone())
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| "Track".to_owned()),
            "Track",
        );
        let weak = panel.downgrade();
        let at = context.clone();
        menu = menu.item(
            PopupMenuItem::new("Analyze Beats and Key").on_click(move |_, w, cx| {
                if !at.current() {
                    return;
                }
                if matches!(
                    weak.update(cx, |p, cx| {
                        if p.player.read(cx).musical_segment() == Some(index) {
                            if !p.settings.grid {
                                p.toggle_grid(cx);
                            }
                            if matches!(
                                p.music.phase,
                                Some(MusicPhase::Failed(_) | MusicPhase::Canceled)
                            ) {
                                p.retry_music(cx);
                            }
                            true
                        } else {
                            false
                        }
                    }),
                    Ok(false)
                ) {
                    target.prepare(Some(Output::Music), false, w, cx);
                }
            }),
        );
        let Some(data) = prepared
            .and_then(|grid| grid.tracks.get(&index))
            .map(|c| c.data.clone())
        else {
            return menu;
        };
        let base = Frame(frame as u64);
        if !data.extent().contains(&base) {
            return menu;
        }
        let rate = data.target.sample_rate();
        let grid = data.timeline();
        let weak = panel.downgrade();
        let relative = state.reference_frame().is_some();
        let can_count = grid
            .and_then(|g| {
                let p = g.position(base)?;
                let s = &g.sections()[p.section];
                let bar = s.bar(p.beat)?;
                (bar.number > 0).then_some(bar)
            })
            .is_some();
        let reference_data = data.clone();
        let at_context = context.clone();
        menu = menu.item(
            PopupMenuItem::new("Count This Bar as 1")
                .disabled(!can_count)
                .on_click(move |_, _, cx| {
                    if !at_context.current() {
                        return;
                    }
                    let _ = weak.update(cx, |p, cx| {
                        if p.music.contains(&reference_data) {
                            p.music.reference = Some((reference_data.binding(), base));
                            cx.notify();
                        }
                    });
                }),
        );
        if relative {
            let weak = panel.downgrade();
            let guard = context.clone();
            menu = menu.item(PopupMenuItem::new("Use Absolute Bar Numbers").on_click(
                move |_, _, cx| {
                    if guard.current() {
                        let _ = weak.update(cx, |p, cx| {
                            p.music.reference = None;
                            cx.notify();
                        });
                    }
                },
            ));
        }
        let embedded = data.embedded_key.clone();
        let authored = data.corrections.key;
        let local = grid.and_then(|t| t.local_bpm(base));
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
                ("Set 120 BPM", Edit::Tempo(120000)),
            ] {
                menu = menu.item(timing(name.into(), Action::Timing(base, edit)));
            }
            if let Some(bpm) = local {
                for (name, factor, edit) in [
                    ("Half Tempo", 0.5, Edit::Half),
                    ("Double Tempo", 2., Edit::Double),
                ] {
                    let rate = bpm * factor;
                    menu = menu.item(
                        timing(
                            format!("{name} · {rate:.1} BPM"),
                            Action::Timing(base, edit),
                        )
                        .disabled(!(20.0..=400.).contains(&rate)),
                    );
                }
            }
            menu
        });
        menu = menu.item(PopupMenuItem::submenu("Correct Beatgrid", sub));
        let keys = item.clone();
        let sub = PopupMenu::build(window, cx, move |mut menu, w, cx| {
            if let Some(key) = authored {
                menu = menu.label(format!("Your key · {} · {}", key.name(true), key.camelot()));
            }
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

#[cfg(test)]
mod tests {
    use super::{Edit, Frame, Timeline, next_in_chapter, search_order};
    #[test]
    fn navigation_clips_interpolation_knots_and_includes_frame_zero_on_entry() {
        let range = Frame(0)..Frame(240000);
        let grid = Timeline::empty(48000)
            .unwrap()
            .edited(range.clone(), Frame(0), Edit::Tempo(120000))
            .unwrap()
            .edited(range.clone(), Frame(0), Edit::Downbeat(4))
            .unwrap();
        for bars in [false, true] {
            assert_eq!(
                next_in_chapter(&grid, range.clone(), None, true, bars),
                Some(Frame(0))
            );
            let chapter = Frame(96000)..Frame(192000);
            assert_eq!(
                next_in_chapter(&grid, chapter.clone(), None, true, bars),
                Some(Frame(96000))
            );
            assert_eq!(
                next_in_chapter(&grid, chapter.clone(), Some(Frame(168000)), true, bars),
                None
            );
            assert_eq!(
                next_in_chapter(&grid, chapter.clone(), Some(Frame(96000)), false, bars),
                None
            );
            let last = if bars { 96000 } else { 168000 };
            assert_eq!(
                next_in_chapter(&grid, chapter, None, false, bars),
                Some(Frame(last))
            );
        }
        assert_eq!(search_order(1..4, false).collect::<Vec<_>>(), [3, 2, 1]);
        assert_eq!(search_order(2..3, true).collect::<Vec<_>>(), [2]);
    }
}
