//! Lightweight evidence for the displayed portion of a track table.
use super::*;
use crate::musical_analysis::{AnalysisHost, PinnedStream, PreviewPolicy};
use analysis_core::{Coordinator, Lease, Output};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use waveform::thumbnail::Thumbnail;

const WINDOW: usize = 128;
const RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Restore,
    Prepare,
}

enum RowPreview {
    Ready(Arc<Thumbnail>),
    Unanalyzed,
    Unavailable,
}

#[derive(Default)]
struct PreviewBatch {
    source: Option<PinnedStream>,
    leases: HashMap<RowKey, Lease>,
}

#[derive(Default)]
pub(super) struct WindowDemand {
    presented: bool,
    tracks: bool,
    revision: (u64, u64),
    wanted: Vec<Arc<Track>>,
    results: HashMap<RowKey, RowPreview>,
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
        if !visible && self.thumbnails.wanted.is_empty() && self.thumbnails.results.is_empty() {
            return;
        }
        let revision = (self.view, self.media_revision);
        let track_at = |index| {
            let track = self.rows.track(index)?;
            (self.rows.row(index).is_none_or(|row| row.available)
                && !self.unreadable.contains(&track.source))
            .then_some(track)
        };
        let start = self.visible.start;
        let count = if visible {
            self.visible.len().min(WINDOW)
        } else {
            0
        };
        let end = start + count;
        let rows = (start..end).filter_map(track_at);
        let demand = &mut self.thumbnails;
        if revision == demand.revision
            && (visible || demand.results.is_empty())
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
            // Keep already verified previews near the viewport. Only visible
            // rows generate work. Revisiting a more distant row verifies its
            // source again, and a view or media revision clears the window.
            let margin = (WINDOW - count) / 2;
            let nearby: HashSet<_> = if visible && !demand.results.is_empty() {
                let first = start.saturating_sub(margin);
                let last = end.saturating_add(margin).min(self.rows.len());
                (first..last)
                    .filter_map(track_at)
                    .map(|t| super::key(t))
                    .collect()
            } else {
                HashSet::new()
            };
            demand.results.retain(|key, result| {
                wanted.contains(key)
                    || matches!(result, RowPreview::Ready(_)) && nearby.contains(key)
            });
        }
        demand.revision = revision;
        demand.wanted.clone_from(&rows);
        let ticket = demand.ticket.clone();
        let generation = ticket.next();
        demand.task.take();
        let mut unique = HashSet::new();
        rows.retain(|track| {
            let key = super::key(track);
            matches!(
                demand.results.get(&key),
                None | Some(RowPreview::Unanalyzed)
            ) && unique.insert(key)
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
                let mut batch = PreviewBatch::default();
                let mut fresh = VecDeque::from(rows);
                let mut prepare = VecDeque::new();
                let mut retries: VecDeque<(Instant, Arc<Track>, Pass)> = VecDeque::new();
                let mut unanalyzed = VecDeque::new();
                let runtime = host.as_ref().and_then(|host| host.runtime().ok());
                let mut observed = runtime.map_or(0, |(coordinator, _)| coordinator.sequence());
                while current() {
                    // Rehydrate visible products before waiting for a cold row.
                    // A scroll can supersede this generation while analysis is running.
                    let (track, pass, retried) = if let Some(track) = fresh.pop_front() {
                        (track, Pass::Restore, false)
                    } else if retries
                        .front()
                        .is_some_and(|(at, _, _)| *at <= Instant::now())
                    {
                        let (_, track, pass) = retries.pop_front().unwrap();
                        (track, pass, true)
                    } else if let Some(track) = prepare.pop_front() {
                        (track, Pass::Prepare, false)
                    } else if let Some((at, _, _)) = retries.front() {
                        executor
                            .timer(at.saturating_duration_since(Instant::now()))
                            .await;
                        continue;
                    } else if !unanalyzed.is_empty() {
                        batch = PreviewBatch::default();
                        executor.timer(RETRY_DELAY).await;
                        if let Some((coordinator, _)) =
                            host.as_ref().and_then(|host| host.runtime().ok())
                        {
                            let now = coordinator.sequence();
                            if now != observed {
                                observed = now;
                                fresh.append(&mut unanalyzed);
                            }
                        }
                        continue;
                    } else {
                        break;
                    };
                    let key = super::key(&track);
                    let result = host
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("Analysis storage is unavailable"))
                        .and_then(|host| {
                            let (coordinator, policy) = host.runtime()?;
                            let ahead = (pass == Pass::Prepare).then_some(&prepare);
                            preview(coordinator, *policy, &mut batch, &track, ahead, &current)
                                .map(|result| (*policy, result))
                        });
                    if !current() {
                        break;
                    }
                    if result.is_err() {
                        batch = PreviewBatch::default();

                        if !retried {
                            crate::diagnostics::stage(
                                crate::diagnostics::begin_stage(),
                                "thumbnail_retry",
                                0,
                                0,
                            );
                            retries.push_back((Instant::now() + RETRY_DELAY, track, pass));
                            continue;
                        }
                    }
                    let result = match result {
                        Ok((_, Some(preview))) => RowPreview::Ready(Arc::new(preview)),
                        Ok((PreviewPolicy::OnDemand, None)) if pass == Pass::Restore => {
                            prepare.push_back(track);
                            continue;
                        }
                        Ok((_, None)) => {
                            unanalyzed.push_back(track);
                            RowPreview::Unanalyzed
                        }
                        Err(_) => RowPreview::Unavailable,
                    };
                    if send.send((key, result)).await.is_err() {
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
            (false, _) | (_, Some(RowPreview::Unavailable)) => "Waveform unavailable",
            (_, Some(RowPreview::Unanalyzed)) => "Waveform not analyzed",
            (_, Some(RowPreview::Ready(_))) => "Waveform ready",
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
        if let Some(RowPreview::Ready(thumbnail)) = result.filter(|_| available) {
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

// The first pass reads committed products. The second rechecks storage
// before admitting work that can share a decoder pass.
fn preview(
    coordinator: &Coordinator,
    policy: PreviewPolicy,
    batch: &mut PreviewBatch,
    track: &Track,
    ahead: Option<&VecDeque<Arc<Track>>>,
    current: &dyn Fn() -> bool,
) -> anyhow::Result<Option<Thumbnail>> {
    if policy == PreviewPolicy::AnalyzedOnly
        && !coordinator.has_candidate(&track.source, Output::SpectralPreview)?
    {
        return Ok(None);
    }
    if batch
        .source
        .as_ref()
        .is_some_and(|pin| pin.source.path() != track.source)
    {
        batch.leases.clear();
    }
    let source = PinnedStream::for_path(&mut batch.source, &track.source, current)?;
    let target = source.track(track)?;
    let frames = target.interval().end - target.interval().start;
    let pending = batch.leases.remove(&super::key(track));
    let (result, stage) = match coordinator.preview(&target)? {
        Some(record) => (record, "thumbnail_cached"),
        None => {
            let Some(ahead) = ahead.filter(|_| policy == PreviewPolicy::OnDemand) else {
                return Ok(None);
            };
            let lease = match pending {
                Some(lease) => lease,
                None => {
                    let mut keys = vec![super::key(track)];
                    let mut targets = vec![target];
                    for row in ahead
                        .iter()
                        .take(coordinator.chapter_window() - 1)
                        .take_while(|r| r.source == track.source)
                    {
                        let key = super::key(row);
                        if !batch.leases.contains_key(&key)
                            && let Ok(next) = source.track(row)
                        {
                            targets.push(next);
                            keys.push(key);
                        }
                    }
                    let mut leases = coordinator
                        .lease_group(&targets, Output::SpectralPreview)?
                        .into_iter();
                    let first = leases
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("No presentation capacity"))?;
                    batch.leases.extend(keys.into_iter().skip(1).zip(leases));
                    first
                }
            };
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
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::{Coordinator, PreviewBatch, PreviewPolicy, Track, preview};
    use crate::library::DiscTrack;
    use std::{collections::VecDeque, fs, sync::Arc};

    #[test]
    fn neighboring_chapters_enter_the_scheduler_in_one_group() {
        let profile = tempfile::tempdir().unwrap();
        let coordinator = Coordinator::open(profile.path(), Default::default()).unwrap();
        let media = profile.path().join("disc.mp3");
        fs::write(
            &media,
            include_bytes!("../../crates/media_core/tests/fixtures/lowrate.mp3"),
        )
        .unwrap();
        let chapter = |number: u8| {
            let mut track = Track::file(media.clone());
            track.disc = Some(DiscTrack {
                sheet: media.with_extension("cue"),
                number,
                start: u64::from(number - 1) * 4,
                end: Some(u64::from(number) * 4),
            });
            Arc::new(track)
        };
        let first = chapter(1);
        let following = VecDeque::from([chapter(2), chapter(3)]);
        let mut batch = PreviewBatch::default();
        assert!(
            preview(
                &coordinator,
                PreviewPolicy::OnDemand,
                &mut batch,
                &first,
                Some(&following),
                &|| true
            )
            .unwrap()
            .is_some()
        );
        assert_eq!(batch.leases.len(), 2);
        for track in following {
            assert!(
                preview(
                    &coordinator,
                    PreviewPolicy::OnDemand,
                    &mut batch,
                    &track,
                    Some(&VecDeque::new()),
                    &|| true
                )
                .unwrap()
                .is_some()
            );
        }
        assert!(batch.leases.is_empty());
    }

    #[test]
    fn analyzed_only_browsing_skips_unprepared_media() {
        let profile = tempfile::tempdir().unwrap();
        let coordinator = Coordinator::open(profile.path(), Default::default()).unwrap();
        let track = Track::file(profile.path().join("unopened.wav"));
        let mut batch = PreviewBatch::default();
        assert!(
            preview(
                &coordinator,
                PreviewPolicy::AnalyzedOnly,
                &mut batch,
                &track,
                None,
                &|| true
            )
            .unwrap()
            .is_none()
        );
        assert!(batch.source.is_none());
    }
}
