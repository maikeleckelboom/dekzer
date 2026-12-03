//! The playing program's marker observation and captured native actions.
use super::{Player, PlayerEvent};
use crate::{
    audio::{Commands, PlaybackIdentity},
    catalog::{Catalog, CatalogEvent},
    store::{
        Canceled, Handle, Ticket,
        markers::{MarkerEdit, ProgramMarkers, ProjectedMarker},
    },
    timeline::Program,
};
use gpui_kit::{
    component::{
        Disableable,
        menu::{PopupMenu, PopupMenuItem},
    },
    prelude::*,
    *,
};
use std::{cell::Cell, collections::BTreeMap, ops::Range, sync::Arc, time::Instant};

mod editor;
mod layer;
mod locator;
pub(crate) use layer::CueLayer;
use locator::paint_cue;
pub(crate) use locator::{CueHover, cue_at};
mod panel;
pub(crate) use editor::bind_keys;
pub(crate) use panel::{TYPE, edit_in_panel};

pub(super) struct Markers {
    store: Option<Handle>,
    preparer: Option<Handle>,
    readiness: Ticket,
    ready: hashlink::LinkedHashMap<(usize, i64), PreparedCue>,
    priority: Option<(usize, usize)>,
    reads: Ticket,
    actions: Ticket,
    navigation: Ticket,
    snapshot: Option<Arc<ProgramMarkers>>,
    error: Option<String>,
    edits_closed: bool,
    edit_sequence: u64,
    pending_edits: BTreeMap<u64, async_channel::Receiver<Option<String>>>,
}

struct PreparedCue {
    row: crate::store::markers::SavedMarker,
    seek: Box<crate::audio::ProgramSeek>,
    region: Arc<crate::audio::prepared::Region>,
}

impl Markers {
    pub(super) fn new(catalog: &Entity<Catalog>, cx: &mut Context<Player>) -> Self {
        cx.subscribe(catalog, |player, _, event, cx| {
            if matches!(
                event,
                CatalogEvent::Content | CatalogEvent::SourcesMoved(_) | CatalogEvent::Removed(_)
            ) {
                player.refresh_markers(cx);
            }
        })
        .detach();
        Self {
            // Media verification can read a complete source. Keep catalog commands
            // responsive on their own connection while this serial worker runs.
            store: catalog
                .read(cx)
                .handle()
                .map(|h| Handle::spawn(h.path().into())),
            preparer: catalog
                .read(cx)
                .handle()
                .map(|h| Handle::spawn(h.path().into())),
            readiness: Default::default(),
            ready: Default::default(),
            priority: None,
            reads: Default::default(),
            actions: Default::default(),
            navigation: Default::default(),
            snapshot: None,
            error: None,
            edits_closed: false,
            edit_sequence: 0,
            pending_edits: BTreeMap::new(),
        }
    }

    pub(super) fn invalidate_actions(&self) {
        self.actions.next();
        self.navigation.next();
    }

    fn retain_cue(&mut self, segment: usize, cue: PreparedCue) {
        let key = (segment, cue.row.id);
        if self.ready.len() == crate::audio::prepared::MAX_REGIONS
            && !self.ready.contains_key(&key)
            && let Some((_, oldest)) = self.ready.pop_front()
        {
            oldest.region.revoke();
        }
        if let Some(old) = self.ready.insert(key, cue) {
            old.region.revoke();
        }
    }

    fn invalidate_ready(&mut self) {
        self.readiness.next();
        self.ready.clear();
    }

    pub(super) fn reset(&mut self) {
        self.invalidate_ready();
        self.priority = None;
        self.reads.next();
        self.invalidate_actions();
        self.snapshot = None;
        self.error = None;
    }
}

impl Drop for Markers {
    fn drop(&mut self) {
        self.reset();
    }
}

enum EditOutcome {
    Saved,
    Canceled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Position {
    pub segment: usize,
    pub frame: usize,
}

#[derive(Clone)]
pub(crate) struct MarkerContext {
    generation: u64,
    ticket: Ticket,
    transport: Commands,
    preparation: u64,
    identity: PlaybackIdentity,
}

impl MarkerContext {
    fn current(&self) -> bool {
        self.ticket.is_current(self.generation)
            && self
                .transport
                .position_is_current(self.identity, self.preparation)
    }
}

fn row_range(snapshot: &ProgramMarkers, segments: Range<usize>) -> Range<usize> {
    snapshot
        .markers
        .partition_point(|m| m.segment < segments.start)
        ..snapshot
            .markers
            .partition_point(|m| m.segment < segments.end)
}

impl Player {
    pub(crate) fn program_markers(&self) -> Option<&Arc<ProgramMarkers>> {
        self.markers.snapshot.as_ref()
    }
    /// Append the same native commands to either waveform menu or Now Playing.
    /// A right-click captures the registered viewport before a following deck moves.
    pub(crate) fn marker_menu(
        player: &Entity<Self>,
        mut menu: PopupMenu,
        selected: Option<Position>,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let p = player.read(cx);
        let weak = player.downgrade();
        menu = menu
            .separator()
            .item(
                PopupMenuItem::new("Show Cue Points").on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |_, cx| cx.emit(PlayerEvent::ShowCuePoints));
                }),
            );
        let Some(at) = p.marker_context() else {
            return menu;
        };
        let Some(snapshot) = p.program_markers() else {
            return menu.separator().label(match &p.markers.error {
                Some(e) => format!("Cue points unavailable · {e}"),
                None if p.markers.store.is_some() => "Loading cue points…".into(),
                None => "Cue point storage unavailable".into(),
            });
        };
        let Some(scope) = p.marker_scope() else {
            return menu;
        };
        let here = p.marker_playhead();
        let weak = player.downgrade();
        menu = menu.separator();
        for (label, position, at_playhead) in [
            ("Add Cue Point at Playhead", here, true),
            ("Add Cue Point Here", selected, false),
        ] {
            let Some(position) = position else { continue };
            let (weak, at) = (weak.clone(), at.clone());
            menu = menu.item(
                PopupMenuItem::new(label)
                    .disabled(snapshot.segments[position.segment].is_none())
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |p, cx| {
                            if !at.current() {
                                return;
                            }
                            let point = if at_playhead {
                                p.marker_playhead()
                            } else {
                                Some(position)
                            };
                            if let Some(point) = point {
                                p.add_cue_point(at.clone(), point, cx);
                            }
                        });
                    }),
            );
        }
        for (label, next) in [("Previous Cue Point", false), ("Next Cue Point", true)] {
            let enabled = p.adjacent_marker(scope.clone(), next).is_some();
            let (weak, at, scope) = (weak.clone(), at.clone(), scope.clone());
            menu = menu.item(PopupMenuItem::new(label).disabled(!enabled).on_click(
                move |_, _, cx| {
                    let _ = weak.update(cx, |p, cx| {
                        if at.ticket.is_current(at.generation)
                            && let Some(marker) = p.adjacent_marker(scope.clone(), next).cloned()
                        {
                            p.go_to_marker(at.clone(), &marker, cx);
                        }
                    });
                },
            ));
        }
        if let Some((_, reason)) = snapshot.unavailable.iter().find(|(i, _)| scope.contains(i)) {
            menu = menu.label(format!("Some cue points unavailable · {reason}"));
        }
        menu
    }

    pub(crate) fn cue_context_menu(
        player: &Entity<Self>,
        menu: PopupMenu,
        row: &ProjectedMarker,
        cx: &App,
    ) -> PopupMenu {
        let p = player.read(cx);
        let Some(at) = p.marker_context() else {
            return menu;
        };
        let weak = player.downgrade();
        let edit_row = row.clone();
        let edit_at = at.clone();
        let sample_row = row.clone();
        let can_sample = p
            .marker_playhead()
            .is_some_and(|point| point.segment == row.segment && point.frame != row.marker.frame);
        let sample = weak.clone();
        menu.label(p.cue_label(row))
            .item(
                PopupMenuItem::new("Edit Cue Point…").on_click(move |_, _, cx| {
                    if edit_at.current() {
                        let _ = weak.update(cx, |_, cx| {
                            cx.emit(PlayerEvent::EditCuePoint(Box::new((
                                edit_at.clone(),
                                edit_row.clone(),
                            ))))
                        });
                    }
                }),
            )
            .item(
                PopupMenuItem::new("Move Cue to Playhead")
                    .disabled(!can_sample)
                    .on_click(move |_, _, cx| {
                        let _ = sample.update(cx, |p, cx| {
                            if at.current()
                                && let Some(point) = p
                                    .marker_playhead()
                                    .filter(|point| point.segment == sample_row.segment)
                            {
                                let marker = &sample_row.marker;
                                p.submit_marker_edit(
                                    at.clone(),
                                    point.segment,
                                    MarkerEdit::Update {
                                        expected: marker.clone(),
                                        name: marker.name.clone(),
                                        color: marker.color,
                                        frame: point.frame,
                                    },
                                    |result, cx| {
                                        if let Err(message) = result {
                                            cx.emit(PlayerEvent::Notice(message));
                                        }
                                    },
                                    cx,
                                );
                            }
                        });
                    }),
            )
            .separator()
    }

    pub(crate) fn cue_label(&self, row: &ProjectedMarker) -> String {
        let start = if self.disc_view() {
            0
        } else {
            self.program
                .as_ref()
                .map_or(0, |p| p.segments[row.segment].time.start)
        };
        format!(
            "{} · {}",
            row.marker.name,
            editor::timestamp(row.time - start)
        )
    }

    pub(super) fn strip_cue(&self, position: Point<Pixels>) -> Option<&ProjectedMarker> {
        let program = self.program.as_ref()?;
        let scope = self.marker_scope()?;
        let bounds = self.seek_bounds.get();
        let snapshot = self.program_markers()?;
        let interval = if self.disc_view() {
            0..program.duration
        } else {
            program.segments[scope.start].time.clone()
        };
        let rows = &snapshot.markers[row_range(snapshot, scope)];
        cue_at(rows, bounds, waveform::TimeAxis::Right, position, |m| {
            let at = (m.time - interval.start) as f64 / (interval.end - interval.start) as f64;
            self.camera.screen(at)
        })
    }

    fn marker_scope(&self) -> Option<Range<usize>> {
        let i = self.segment?;
        Some(if self.disc_view() {
            0..self.program.as_ref()?.segments.len()
        } else {
            i..i + 1
        })
    }

    fn add_cue_point(&mut self, at: MarkerContext, position: Position, cx: &mut Context<Self>) {
        self.submit_marker_edit(
            at,
            position.segment,
            MarkerEdit::Create {
                frame: position.frame,
                label: None,
            },
            |result, cx| {
                if let Err(message) = result {
                    cx.emit(PlayerEvent::Notice(message));
                }
            },
            cx,
        );
    }

    pub(super) fn refresh_markers(&mut self, cx: &mut Context<Self>) {
        self.markers.reset();
        self.read_markers(cx);
    }

    fn read_markers(&mut self, cx: &mut Context<Self>) {
        let Some(program) = self.program.clone() else {
            return;
        };
        let Some(store) = self.markers.store.as_ref() else {
            return;
        };
        let ticket = self.markers.reads.clone();
        let generation = ticket.next();
        let active = ticket.clone();
        let query = store.query(&ticket, generation, move |store| {
            store.program_markers(&program, &|| active.is_current(generation))
        });
        cx.emit(PlayerEvent::MarkersChanged);
        cx.notify();
        cx.spawn(async move |player, cx| {
            let result = query.await;
            let _ = player.update(cx, |p, cx| {
                if ticket.is_current(generation) {
                    match result {
                        Ok(markers) => {
                            p.markers.snapshot = Some(Arc::new(markers));
                            p.markers.error = None;
                            p.prepare_cues(cx);
                        }
                        Err(error) => {
                            p.markers.snapshot = None;
                            p.markers.error = Some(error.to_string());
                        }
                    }
                    cx.emit(PlayerEvent::MarkersChanged);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn prepare_cues(&mut self, cx: &mut Context<Self>) {
        use crate::audio::prepared::{MAX_REGIONS, Region};
        // The Windows lease pins the opened audio and sheet against writes
        // and replacement. Other platforms retain the verified cold path.
        if !cfg!(windows) || !self.markers.pending_edits.is_empty() {
            return;
        }
        let Some((program, snapshot)) = self.program.clone().zip(self.markers.snapshot.clone())
        else {
            return;
        };
        let Some(worker) = self.markers.preparer.clone() else {
            return;
        };
        let context = self.markers.readiness.clone();
        let epoch = context.current();
        let ticket = self.markers.reads.clone();
        let generation = ticket.current();
        let priority = self.markers.priority.take();
        let current = self.segment;
        let urgent = |row: &ProjectedMarker| Some((row.segment, row.marker.frame)) == priority;
        let rows = &snapshot.markers;
        let jobs: Vec<_> = rows
            .iter()
            .filter(|r| urgent(r))
            .chain(
                rows.iter()
                    .filter(|r| !urgent(r) && Some(r.segment) == current),
            )
            .chain(
                rows.iter()
                    .filter(|r| !urgent(r) && Some(r.segment) != current),
            )
            .filter(|r| !self.markers.ready.contains_key(&(r.segment, r.marker.id)))
            .take((MAX_REGIONS - self.markers.ready.len()).max(usize::from(priority.is_some())))
            .filter_map(|row| {
                let binding = snapshot.segments[row.segment].clone()?;
                let seek = self.cue_destination(&program, row).ok()?;
                Some((row.clone(), binding, seek))
            })
            .collect();
        cx.spawn(async move |player, cx| {
            for (row, binding, seek) in jobs {
                if !ticket.is_current(generation) {
                    break;
                }
                let active = ticket.clone();
                let program = program.clone();
                let marker = row.marker.clone();
                let index = row.segment;
                let context = context.clone();
                let result = worker
                    .query(&ticket, generation, move |store| {
                        let started = crate::diagnostics::begin_stage();
                        let alive = || active.is_current(generation);
                        let segment = &program.segments[index];
                        let (lease, decoder) =
                            store.marker_reader(segment, &binding, &marker, &alive)?;
                        let region = Region::prepare(
                            segment.source.clone(),
                            marker.frame,
                            lease,
                            decoder,
                            context,
                            epoch,
                            &alive,
                        )?;
                        crate::diagnostics::stage(
                            started,
                            "cue_prepared",
                            marker.id as u64,
                            region.bytes() as u64,
                        );
                        Ok(region)
                    })
                    .await;
                if !ticket.is_current(generation) {
                    break;
                }
                if let Ok(region) = result {
                    let _ = player.update(cx, |p, _| {
                        if ticket.is_current(generation)
                            && !p.markers.ready.contains_key(&(index, row.marker.id))
                        {
                            p.markers.retain_cue(
                                index,
                                PreparedCue {
                                    row: row.marker,
                                    seek,
                                    region,
                                },
                            );
                        }
                    });
                }
            }
        })
        .detach();
    }

    fn cue_destination(
        &self,
        program: &Program,
        row: &ProjectedMarker,
    ) -> Result<Box<crate::audio::ProgramSeek>, &'static str> {
        let mut seek = self.target_frame(program, row.segment, row.marker.frame)?;
        let destination = &mut Arc::make_mut(&mut seek.program)[row.segment];
        Arc::make_mut(destination).library_id = Some(row.marker.track_id);
        Ok(seek)
    }

    pub(crate) fn marker_context(&self) -> Option<MarkerContext> {
        let identity = self.status.playback_identity()?;
        let transport = self.sender();
        let preparation = transport.preparation_revision();
        (!self.waveform_grabbed() && self.scrub.is_none()).then(|| MarkerContext {
            generation: self.markers.actions.current(),
            ticket: self.markers.actions.clone(),
            identity,
            transport,
            preparation,
        })
    }

    pub(crate) fn marker_playhead(&self) -> Option<Position> {
        let segment = self.segment?;
        let track = self.wave_track()?;
        let frame = track.presented_frame(Instant::now(), None).frame.round() as usize;
        // A live voice can have crossed a CUE boundary ahead of the latest status.
        // Resolve its owner in the contiguous source run.
        self.marker_source_position(frame).or_else(|| {
            (!track.playing && frame == track.range.end && !track.range.is_empty()).then(|| {
                Position {
                    segment,
                    frame: frame - 1,
                }
            })
        })
    }

    fn adjacent_marker(&self, scope: Range<usize>, next: bool) -> Option<&ProjectedMarker> {
        let here = self.marker_playhead()?;
        let at = self.program.as_ref()?.segments[here.segment].at(here.frame);
        let snapshot = self.program_markers()?;
        let rows = &snapshot.markers[row_range(snapshot, scope)];
        let index = if next {
            rows.partition_point(|m| m.time <= at)
        } else {
            rows.partition_point(|m| m.time < at).checked_sub(1)?
        };
        rows.get(index)
    }

    fn contiguous_segments(&self, program: &Program) -> Option<Range<usize>> {
        let current = self.segment?;
        let adjacent = |i: usize, j: usize| {
            let (a, b) = (&program.segments[i], &program.segments[j]);
            Arc::ptr_eq(&a.source, &b.source) && a.frames.end == b.frames.start
        };
        let mut start = current;
        let mut end = current + 1;
        while start > 0 && adjacent(start - 1, start) {
            start -= 1;
        }
        while end < program.segments.len() && adjacent(end - 1, end) {
            end += 1;
        }
        Some(start..end)
    }

    pub(crate) fn marker_source_position(&self, frame: usize) -> Option<Position> {
        let program = self.program.as_ref()?;
        let segment = self
            .contiguous_segments(program)?
            .find(|&i| program.segments[i].frames.contains(&frame))?;
        Some(Position { segment, frame })
    }

    pub(crate) fn marker_overlay(&self, segment: Option<usize>) -> Option<Overlay> {
        let snapshot = self.markers.snapshot.clone()?;
        if snapshot.markers.is_empty() {
            return None;
        }
        let segments = match segment {
            Some(i) => i..i + 1,
            None => self.contiguous_segments(self.program.as_ref()?)?,
        };
        let range = row_range(&snapshot, segments);
        (!range.is_empty()).then_some(Overlay { snapshot, range })
    }

    pub(crate) fn submit_marker_edit(
        &mut self,
        at: MarkerContext,
        segment: usize,
        edit: MarkerEdit,
        done: impl FnOnce(Result<(), String>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.markers.edits_closed {
            done(Err("Dekzer is saving changes before quitting.".into()), cx);
            return;
        }
        let binding = self
            .markers
            .snapshot
            .as_ref()
            .and_then(|s| s.segments.get(segment))
            .and_then(Option::as_ref)
            .cloned();
        let (Some(program), Some(store), Some(binding)) =
            (self.program.clone(), self.markers.store.as_ref(), binding)
        else {
            done(
                Err("Refresh the track before editing this cue point.".into()),
                cx,
            );
            return;
        };
        let store = store.clone();
        self.markers.reads.next();
        self.markers.navigation.next();
        if let MarkerEdit::Update { expected, .. } | MarkerEdit::Remove { expected } = &edit
            && let Some(old) = self.markers.ready.remove(&(segment, expected.id))
        {
            old.region.revoke();
        }
        self.markers.priority = match &edit {
            MarkerEdit::Create { frame, .. } | MarkerEdit::Update { frame, .. } => {
                Some((segment, *frame))
            }
            MarkerEdit::Remove { .. } => None,
        };
        let edit = store.call(move |store| {
            // Media verification can wrap an interrupted read in a source
            // error. Record whether it actually observed a superseded context.
            let canceled = Cell::new(false);
            let alive = || {
                let current = !canceled.get() && at.current();
                canceled.set(!current);
                current
            };
            if !alive() {
                return Ok(EditOutcome::Canceled);
            }
            match store.edit_marker(&program.segments[segment], &binding, edit, &alive) {
                Ok(()) => Ok(EditOutcome::Saved),
                Err(_) if canceled.get() => Ok(EditOutcome::Canceled),
                Err(error) => Err(error),
            }
        });
        let (saved, receipt) = async_channel::bounded(1);
        self.markers.edit_sequence += 1;
        let sequence = self.markers.edit_sequence;
        self.markers.pending_edits.insert(sequence, receipt);
        cx.spawn(async move |player, cx| {
            let (result, save_error) = match edit.await {
                Ok(EditOutcome::Saved) => (Ok(()), None),
                Ok(EditOutcome::Canceled) => (Err(Canceled.to_string()), None),
                Err(error) => {
                    let error = error.to_string();
                    (Err(error.clone()), Some(error))
                }
            };
            let _ = saved.try_send(save_error);
            let _ = player.update(cx, |player, cx| {
                player.markers.pending_edits.remove(&sequence);
                if player.markers.pending_edits.is_empty() {
                    player.read_markers(cx);
                }
                done(result, cx);
            });
        })
        .detach();
    }

    pub(crate) fn finish_marker_edits(
        &mut self,
    ) -> impl Future<Output = anyhow::Result<()>> + use<> {
        self.markers.edits_closed = true;
        // Move the outstanding receipts into the Quit attempt. Each receipt
        // settles independently of the editor and the player's UI callback.
        let pending = std::mem::take(&mut self.markers.pending_edits);
        async move {
            let mut first_error = None;
            for receipt in pending.into_values() {
                let error = receipt
                    .recv()
                    .await
                    .unwrap_or_else(|_| Some("The cue point worker stopped before saving.".into()));
                if let Some(error) = error {
                    first_error.get_or_insert(error);
                }
            }
            first_error.map_or(Ok(()), |error| {
                Err(anyhow::anyhow!("Cue point save failed: {error}"))
            })
        }
    }

    pub(crate) fn resume_marker_edits(&mut self) {
        self.markers.edits_closed = false;
    }

    pub(crate) fn go_to_marker(
        &mut self,
        at: MarkerContext,
        marker: &ProjectedMarker,
        cx: &mut Context<Self>,
    ) {
        let segment = marker.segment;
        let row = &marker.marker;
        let trigger = crate::diagnostics::begin_stage();
        crate::diagnostics::stage(trigger, "cue_input", row.id as u64, row.frame as u64);
        if !at.ticket.is_current(at.generation) {
            return;
        }
        let navigation = self.markers.navigation.clone();
        let request = navigation.next();
        if let Some(prepared) = self.markers.ready.to_back(&(segment, row.id))
            && prepared.row == *row
            && prepared.region.current()
        {
            let mut seek = prepared.seek.clone();
            seek.origin = at.identity.entry_id();
            seek.marker = Some(crate::audio::MarkerSeek {
                identity: at.identity,
                preparation: at.preparation,
                audio: crate::audio::CueAudio::Prepared(prepared.region.clone()),
            });
            match self.transport.send_marker(seek) {
                Ok(true) => crate::diagnostics::stage(trigger, "cue_admit", row.id as u64, 1),
                Ok(false) => {}
                Err(error) => cx.emit(PlayerEvent::Notice(error.to_string())),
            }
            return;
        }
        if !at.current() {
            return;
        }
        let Some((program, store)) = self.program.clone().zip(self.markers.store.as_ref()) else {
            return;
        };
        let Some(binding) = self
            .markers
            .snapshot
            .as_ref()
            .and_then(|s| s.segments.get(segment))
            .cloned()
            .flatten()
        else {
            return;
        };
        let row = row.clone();
        let checked = at.clone();
        let Ok(mut seek) = self.cue_destination(&program, marker) else {
            cx.emit(PlayerEvent::Notice("This cue point is unavailable.".into()));
            return;
        };
        let active = navigation.clone();
        let marker_id = row.id as u64;
        let readiness = self.markers.readiness.clone();
        let generation = readiness.current();
        let verify = store.query(&navigation, request, move |store| {
            crate::diagnostics::stage(trigger, "cue_worker_wait", row.id as u64, row.frame as u64);
            anyhow::ensure!(checked.current(), Canceled);
            let alive = || {
                readiness.is_current(generation) && active.is_current(request) && checked.current()
            };
            let segment = &program.segments[segment];
            let (lease, reader) = store.marker_reader(segment, &binding, &row, &alive)?;
            let audio = if cfg!(windows) {
                crate::audio::CueAudio::Prepared(crate::audio::prepared::Region::prepare(
                    segment.source.clone(),
                    row.frame,
                    lease,
                    reader,
                    readiness.clone(),
                    generation,
                    &alive,
                )?)
            } else {
                crate::audio::CueAudio::Verified(lease)
            };
            Ok((row, audio))
        });
        cx.spawn(async move |player, cx| {
            let result = verify.await;
            let _ = player.update(cx, |p, cx| {
                if !navigation.is_current(request) || !at.current() {
                    return;
                }
                match result {
                    Ok((row, audio)) => {
                        if let crate::audio::CueAudio::Prepared(region) = &audio {
                            if !region.current() {
                                return;
                            }
                            p.markers.retain_cue(
                                segment,
                                PreparedCue {
                                    row,
                                    seek: seek.clone(),
                                    region: region.clone(),
                                },
                            );
                        }
                        seek.marker = Some(crate::audio::MarkerSeek {
                            identity: at.identity,
                            preparation: at.preparation,
                            audio,
                        });
                        match p.transport.send_marker(seek) {
                            Ok(true) => {
                                crate::diagnostics::stage(trigger, "cue_admit", marker_id, 0)
                            }
                            Ok(false) => {}
                            Err(error) => cx.emit(PlayerEvent::Notice(error.to_string())),
                        }
                    }
                    Err(e) => cx.emit(PlayerEvent::Notice(e.to_string())),
                }
            });
        })
        .detach();
    }
}

/// A slice of one program in increasing physical frame order. Adjacent deck
/// segments must continue in the same file. A new use of a file starts a new run.
#[derive(Clone)]
pub(crate) struct Overlay {
    snapshot: Arc<ProgramMarkers>,
    range: Range<usize>,
}

impl Overlay {
    pub(crate) fn rows(&self) -> &[ProjectedMarker] {
        &self.snapshot.markers[self.range.clone()]
    }

    pub(crate) fn visible(&self, view: waveform::OrientedView, first: f64) -> &[ProjectedMarker] {
        let bounds = waveform::inspection::visible_frames(&view.view, first);
        let rows = &self.snapshot.markers[self.range.clone()];
        let lo = rows.partition_point(|m| (m.marker.frame as u64) < bounds.start);
        let hi = rows.partition_point(|m| (m.marker.frame as u64) < bounds.end);
        &rows[lo..hi]
    }

    pub(crate) fn paint(
        &self,
        view: waveform::OrientedView,
        first: f64,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) {
        let scale = window.scale_factor();
        let axis = view.axis;
        window.with_content_mask(Some(ContentMask { bounds }), |w| {
            for marker in self.visible(view, first) {
                let [x, y] = view.marker_point(first, marker.marker.frame as u64, 0.);
                let stem = if axis.vertical() {
                    bounds.top() + px(y as f32 / scale)
                } else {
                    bounds.left() + px(x as f32 / scale)
                };
                paint_cue(bounds, stem, axis, rgb(marker.marker.color), w);
            }
        });
    }
}
