//! Bounded presentation demand. Committed catalog products are delivered before media work.
use super::{AnalysisHost, PinnedStream, PreviewPolicy};
use crate::{
    diagnostics,
    library::Track,
    store::{PreviewBindingIssue, PreviewBindings, Row},
};
use analysis_core::{Coordinator, Lease, Output, Target};
use gpui::BackgroundExecutor;
use std::{collections::VecDeque, sync::Arc, time::Duration};
use waveform::thumbnail::Thumbnail;

const RETRY_DELAY: Duration = Duration::from_secs(1);

pub(crate) struct Demand {
    pub track: Arc<Track>,
    pub row: Option<Row>,
    pub allow_preparation: bool,
}

pub(crate) enum Preview {
    Preparing(analysis_core::PreviewLeaseId),
    Stopped,
    Ready(Arc<Thumbnail>),
    Unanalyzed,
    Outdated,
    Unavailable,
}

pub(crate) async fn deliver(
    host: &AnalysisHost,
    tracks: &mut [Demand],
    executor: &BackgroundExecutor,
    send: &async_channel::Sender<(usize, Preview)>,
    alive: &(dyn Fn() -> bool + Sync),
) -> anyhow::Result<()> {
    let (coordinator, policy) = host.runtime()?;
    let mut pending = Vec::new();
    for (index, demand) in tracks.iter().enumerate() {
        if demand.row.as_ref().is_some_and(|row| !row.available) {
            send.send((index, Preview::Unavailable)).await?;
        } else {
            pending.push(index);
        }
    }
    while alive() && !pending.is_empty() {
        let sequence = coordinator.sequence();
        let on_demand = *policy == PreviewPolicy::OnDemand && !coordinator.paused();
        let mut keys = Vec::new();
        let mut by_key = Vec::new();
        for &index in &pending {
            if let Some(key) = tracks[index].row.as_ref().and_then(Row::catalog_preview) {
                keys.push(key);
                by_key.push(index);
            }
        }
        let started = diagnostics::begin_stage();
        let (previews, reads) = coordinator.catalog_previews(&keys, alive)?;
        if !keys.is_empty() {
            diagnostics::stage(started, "thumbnail_store", reads.products, reads.bytes);
            diagnostics::stage(
                started,
                "thumbnail_resident",
                reads.resident_hits,
                keys.len() as u64,
            );
            diagnostics::stage(
                started,
                "thumbnail_residency",
                reads.resident_entries as u64,
                reads.resident_bytes as u64,
            );
        }
        let mut restored = [false; analysis_core::PREVIEW_WINDOW];
        for (index, preview) in by_key.into_iter().zip(previews) {
            if let Some(preview) = preview {
                restored[index] = true;
                send.send((index, Preview::Ready(preview))).await?;
            }
        }
        pending.retain(|&index| !restored[index]);
        let mut misses = Vec::new();

        let mut loose = VecDeque::new();
        let mut cold = VecDeque::new();
        for index in pending.drain(..) {
            let demand = &tracks[index];
            if demand.row.as_ref().and_then(Row::catalog_preview).is_none()
                && coordinator.has_candidate(&demand.track.source, Output::SpectralPreview)?
            {
                loose.push_back(index);
            } else if on_demand && demand.allow_preparation {
                cold.push_back(index);
            } else {
                send.send((index, Preview::Unanalyzed)).await?;
                misses.push(index);
            }
        }
        let mut retry = VecDeque::new();
        while let Some(group) = next_group(&mut loose, tracks, coordinator.chapter_window()) {
            let permit = host.preview_binding().acquire().await;
            if !alive() {
                return Ok(());
            }
            let inspected = resolve_group(coordinator, tracks, &group, alive);
            drop(permit);
            for (index, result) in inspected {
                match result {
                    Ok(Binding::Stored(preview)) => {
                        send.send((index, Preview::Ready(preview))).await?
                    }
                    Ok(Binding::Cold(_)) if on_demand && tracks[index].allow_preparation => {
                        cold.push_back(index)
                    }
                    Ok(Binding::Cold(_)) => {
                        send.send((index, Preview::Unanalyzed)).await?;
                        misses.push(index);
                    }
                    Err(_) => retry.push_back(index),
                }
            }
        }
        for attempt in 0..=1 {
            if attempt == 1 {
                if retry.is_empty() {
                    break;
                }
                diagnostics::stage(
                    diagnostics::begin_stage(),
                    "thumbnail_retry",
                    retry.len() as u64,
                    0,
                );
                executor.timer(RETRY_DELAY).await;
                std::mem::swap(&mut cold, &mut retry);
            }
            while let Some(group) = next_group(&mut cold, tracks, coordinator.chapter_window()) {
                let permit = host.preview_binding().acquire().await;
                if !alive() {
                    return Ok(());
                }
                let inspected = resolve_group(coordinator, tracks, &group, alive);
                drop(permit);
                let mut targets = Vec::new();
                let mut indices = Vec::new();
                for (index, result) in inspected {
                    match result {
                        Ok(Binding::Stored(preview)) => {
                            send.send((index, Preview::Ready(preview))).await?
                        }
                        Ok(Binding::Cold(target))
                            if on_demand
                                && tracks[index].allow_preparation
                                && !coordinator.paused() =>
                        {
                            targets.push(target);
                            indices.push(index);
                        }
                        Ok(Binding::Cold(_)) => {
                            send.send((index, Preview::Unanalyzed)).await?;
                            misses.push(index);
                        }
                        Err(error)
                            if matches!(
                                error.downcast_ref(),
                                Some(PreviewBindingIssue::Outdated(_))
                            ) =>
                        {
                            send.send((index, Preview::Outdated)).await?;
                        }
                        Err(_) => retry.push_back(index),
                    }
                }
                if targets.is_empty() || !alive() {
                    continue;
                }
                let leases = coordinator
                    .lease_group(&targets, Output::SpectralPreview)
                    .unwrap_or_default();
                let admitted = leases.len();
                retry.extend(indices.iter().skip(admitted).copied());
                for target in targets.iter().take(admitted) {
                    let frames = target.interval();
                    diagnostics::stage(
                        diagnostics::begin_stage(),
                        "thumbnail_requested",
                        frames.end - frames.start,
                        0,
                    );
                }
                let mut active = Vec::new();
                for ((index, target), lease) in indices.into_iter().zip(targets).zip(leases) {
                    let interest = lease.preview_interest().expect("spectral preview lease");
                    send.send((index, Preview::Preparing(interest))).await?;
                    active.push(Preparation {
                        index,
                        frames: target.interval().end - target.interval().start,
                        known: tracks[index].row.as_ref().and_then(Row::catalog_preview),
                        lease,
                    });
                }
                for stopped in
                    finish(coordinator, executor, active, send, &mut retry, alive).await?
                {
                    tracks[stopped].allow_preparation = false;
                    misses.push(stopped);
                }
            }
        }
        for index in retry {
            send.send((index, Preview::Unavailable)).await?;
        }
        if misses.is_empty() {
            break;
        }
        // The same coordinator publishes and observes all products. Recheck
        // absent products when availability changes, without a media poll.
        while alive() && sequence == coordinator.sequence() {
            executor.timer(RETRY_DELAY).await;
        }
        pending = misses;
    }
    Ok(())
}

fn next_group(work: &mut VecDeque<usize>, tracks: &[Demand], limit: usize) -> Option<Vec<usize>> {
    let first = work.pop_front()?;
    let source = &tracks[first].track.source;
    let mut group = vec![first];
    while group.len() < limit {
        let Some(next) = work.iter().position(|&i| tracks[i].track.source == *source) else {
            break;
        };
        group.push(work.remove(next).unwrap());
    }
    Some(group)
}

enum Binding {
    Stored(Arc<Thumbnail>),
    Cold(Target),
}

fn resolve_group(
    coordinator: &Coordinator,
    tracks: &[Demand],
    group: &[usize],
    alive: &(dyn Fn() -> bool + Sync),
) -> Vec<(usize, anyhow::Result<Binding>)> {
    let mut catalog = PreviewBindings::default();
    let mut loose = None;
    group
        .iter()
        .map(|&index| {
            let started = diagnostics::begin_stage();
            let demand = &tracks[index];
            let target = match &demand.row {
                Some(row) => catalog.preview_target(row, alive),
                None => PinnedStream::for_path(&mut loose, &demand.track.source, alive)
                    .and_then(|pin| pin.track(&demand.track)),
            };
            diagnostics::stage(started, "thumbnail_bind", u64::from(target.is_ok()), 0);
            let result = target.and_then(|target| {
                let known = demand.row.as_ref().and_then(Row::catalog_preview);
                let data = coordinator.verified_preview(&target, known.as_ref())?;
                let Some(data) = data else {
                    return Ok(Binding::Cold(target));
                };
                if let Some(pin) = &loose {
                    pin.source.revalidate_while(alive)?;
                }
                let frames = target.interval();
                diagnostics::stage(started, "thumbnail_cached", frames.end - frames.start, 0);
                Ok(Binding::Stored(data))
            });
            (index, result)
        })
        .collect()
}

struct Preparation {
    index: usize,
    frames: u64,
    known: Option<analysis_core::CatalogPreview>,
    lease: Lease,
}

async fn finish(
    coordinator: &Coordinator,
    executor: &BackgroundExecutor,
    mut active: Vec<Preparation>,
    send: &async_channel::Sender<(usize, Preview)>,
    retry: &mut VecDeque<usize>,
    alive: &(dyn Fn() -> bool + Sync),
) -> anyhow::Result<Vec<usize>> {
    let mut stopped = Vec::new();
    let mut observed = None;
    while alive() && !active.is_empty() {
        let sequence = coordinator.sequence();
        if observed == Some(sequence) {
            executor.timer(Duration::from_millis(32)).await;
            continue;
        }
        let mut updates = Vec::new();
        active.retain(|p| {
            let result = if matches!(p.lease.withdrawn(), Ok(true)) {
                stopped.push(p.index);
                Preview::Stopped
            } else {
                match p.lease.poll_preview(p.known.as_ref()) {
                    Ok(Some(preview)) => {
                        diagnostics::stage(
                            diagnostics::begin_stage(),
                            "thumbnail_ready",
                            p.frames,
                            0,
                        );
                        Preview::Ready(preview)
                    }
                    Ok(None) => return true,
                    Err(_) => {
                        retry.push_back(p.index);
                        return false;
                    }
                }
            };
            updates.push((p.index, result));
            false
        });
        for update in updates {
            send.send(update).await?;
        }
        observed = Some(sequence);
    }
    Ok(stopped)
}
