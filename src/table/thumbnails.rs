//! Lightweight evidence for the displayed portion of a track table.
use super::*;
use crate::musical_analysis::{AnalysisHost, PinnedStream};
use analysis_core::{Coordinator, Output};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use waveform::thumbnail::Thumbnail;

const WINDOW: usize = 128;
const RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct WindowDemand {
    presented: bool,
    tracks: bool,
    revision: (u64, u64),
    wanted: Vec<Arc<Track>>,
    results: HashMap<RowKey, Option<Arc<Thumbnail>>>,
    ticket: Ticket,
    task: Option<Task<()>>,
}

impl Drop for WindowDemand {
    fn drop(&mut self) {
        self.ticket.next();
    }
}

impl MusicTable {
    pub(crate) fn present_thumbnails(
        &mut self,
        presented: bool,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.thumbnails.presented = presented;
        self.sync_thumbnails(cx);
    }

    pub(crate) fn show_track_thumbnails(
        &mut self,
        tracks: bool,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.thumbnails.tracks = tracks;
        self.sync_thumbnails(cx);
    }

    pub(super) fn sync_thumbnails(&mut self, cx: &mut Context<TableState<Self>>) {
        let visible = self.thumbnails.presented
            && self.thumbnails.tracks
            && self.layout().has(Field::Waveform);
        if !visible && self.thumbnails.wanted.is_empty() {
            return;
        }
        let revision = (self.view, self.artwork_revision);
        let rows = self
            .visible
            .clone()
            .take(if visible { WINDOW } else { 0 })
            .filter_map(|index| {
                let track = self.rows.track(index)?;
                (self.rows.row(index).is_none_or(|row| row.available)
                    && !self.unreadable.contains(&track.source))
                .then_some(track)
            });
        let demand = &mut self.thumbnails;
        if revision == demand.revision
            && rows
                .clone()
                .map(Arc::as_ptr)
                .eq(demand.wanted.iter().map(Arc::as_ptr))
        {
            return;
        }
        let mut rows: Vec<_> = rows.cloned().collect();
        let wanted: HashSet<_> = rows.iter().map(|track| super::key(track)).collect();
        if demand.revision != revision {
            demand.results.clear();
        } else {
            demand.results.retain(|key, _| wanted.contains(key));
        }
        demand.revision = revision;
        demand.wanted.clone_from(&rows);
        let ticket = demand.ticket.clone();
        let generation = ticket.next();
        demand.task.take();
        let mut unique = HashSet::new();
        rows.retain(|track| {
            let key = super::key(track);
            !demand.results.contains_key(&key) && unique.insert(key)
        });
        if rows.is_empty() {
            return;
        }
        let host = cx.try_global::<AnalysisHost>().cloned();
        let (send, receive) = async_channel::bounded(4);
        demand.task = Some(cx.spawn(async move |table, cx| {
            let worker_ticket = ticket.clone();
            let executor = cx.background_executor().clone();
            let _worker = cx.background_spawn(async move {
                let current = || worker_ticket.is_current(generation);
                if !current() {
                    return;
                }
                let mut source = None;
                let mut fresh = rows.into_iter();
                let mut retries: VecDeque<(Instant, Arc<Track>)> = VecDeque::new();
                while current() {
                    let (track, retried) =
                        if retries.front().is_some_and(|(at, _)| *at <= Instant::now()) {
                            (retries.pop_front().unwrap().1, true)
                        } else if let Some(track) = fresh.next() {
                            (track, false)
                        } else if let Some((at, _)) = retries.front() {
                            executor
                                .timer(at.saturating_duration_since(Instant::now()))
                                .await;
                            continue;
                        } else {
                            break;
                        };
                    let key = super::key(&track);
                    let result = host
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("Analysis storage is unavailable"))
                        .and_then(|host| {
                            preview(host.coordinator()?, &mut source, &track, &current)
                        });
                    if !current() {
                        break;
                    }
                    if result.is_err() {
                        source = None;

                        if !retried {
                            crate::diagnostics::stage(
                                crate::diagnostics::begin_stage(),
                                "thumbnail_retry",
                                0,
                                0,
                            );
                            retries.push_back((Instant::now() + RETRY_DELAY, track));
                            continue;
                        }
                    }
                    if send.send((key, result.ok().map(Arc::new))).await.is_err() {
                        break;
                    }
                }
            });
            while let Ok((key, result)) = receive.recv().await {
                if !ticket.is_current(generation) {
                    break;
                }
                if table
                    .update(cx, |t, cx| {
                        let results = &mut t.delegate_mut().thumbnails.results;
                        results.insert(key, result);
                        while let Ok((key, result)) = receive.try_recv() {
                            results.insert(key, result);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
}

impl WindowDemand {
    pub(super) fn label(&self, track: &Track, available: bool) -> &'static str {
        match (available, self.results.get(&super::key(track))) {
            (false, _) | (_, Some(None)) => "Waveform unavailable",
            (_, Some(Some(_))) => "Waveform ready",
            _ => "Waveform pending",
        }
    }

    pub(super) fn cell(
        &self,
        track: &Track,
        available: bool,
        playing: bool,
        cx: &App,
    ) -> AnyElement {
        let result = self.results.get(&super::key(track));
        let m = materials(cx);
        let color = if playing { m.accent } else { m.text_muted };
        let mut cell = h_flex().size_full().min_w_0().items_center();
        if let Some(Some(thumbnail)) = result.filter(|_| available) {
            let thumbnail = thumbnail.clone();
            cell = cell.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        waveform::gpui::paint_thumbnail(window, bounds, &thumbnail, color.into());
                    },
                )
                .w_full()
                .h(px(20.)),
            );
        }
        cell.into_any_element()
    }
}

fn preview(
    coordinator: &Coordinator,
    source: &mut Option<PinnedStream>,
    track: &Track,
    current: &dyn Fn() -> bool,
) -> anyhow::Result<Thumbnail> {
    let source = PinnedStream::for_path(source, &track.source, current)?;
    let target = source.track(track)?;
    let frames = target.interval().end - target.interval().start;
    let (result, stage) = match coordinator.preview(&target)? {
        Some(record) => (record, "thumbnail_cached"),
        None => {
            let lease = coordinator.lease(&target, Output::SpectralPreview)?;
            crate::diagnostics::stage(
                crate::diagnostics::begin_stage(),
                "thumbnail_requested",
                frames,
                0,
            );
            (lease.wait_preview(current)?, "thumbnail_ready")
        }
    };
    source.source.revalidate_while(current)?;
    crate::diagnostics::stage(crate::diagnostics::begin_stage(), stage, frames, 0);
    Ok(result)
}
