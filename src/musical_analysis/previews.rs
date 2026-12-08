//! Bounded presentation demand. Committed catalog products are delivered before media work.
use super::{AnalysisHost, PinnedStream};
use analysis_core::Output;
use gpui::BackgroundExecutor;
use library_core::library::Track;
use library_core::store::Row;
use std::{sync::Arc, time::Duration};
use waveform::thumbnail::Thumbnail;

const RETRY_DELAY: Duration = Duration::from_secs(1);

pub(crate) struct Demand {
    pub track: Arc<Track>,
    pub row: Option<Row>,
}

pub(crate) enum Preview {
    Ready(Arc<Thumbnail>),
    Unanalyzed,
    Unavailable,
}

pub(crate) async fn deliver(
    host: &AnalysisHost,
    tracks: &[Demand],
    executor: &BackgroundExecutor,
    send: &async_channel::Sender<(usize, Preview)>,
    alive: &(dyn Fn() -> bool + Sync),
) -> anyhow::Result<()> {
    let coordinator = host.coordinator()?;
    let mut loose = Vec::new();
    let mut pending = Vec::new();
    for (index, demand) in tracks.iter().enumerate() {
        if demand.row.as_ref().is_some_and(|row| !row.available) {
            send.send((index, Preview::Unavailable)).await?;
        } else if demand
            .row
            .as_ref()
            .filter(|row| row.registered_id().is_some())
            .and_then(Row::catalog_preview)
            .is_some()
        {
            pending.push(index);
        } else {
            loose.push(index);
        }
    }
    while alive() && (!pending.is_empty() || !loose.is_empty()) {
        let sequence = coordinator.sequence();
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
        for &index in &pending {
            send.send((index, Preview::Unanalyzed)).await?;
        }
        // A loose locator can read only a retained, verified product. Restore
        // indexed cells first, then verify candidates once per viewport.
        if !loose.is_empty() {
            let _permit = host.preview_binding().acquire().await;
            let mut pin = None;
            for index in loose.drain(..) {
                if !alive() {
                    return Ok(());
                }
                let track = &tracks[index].track;
                let result = if coordinator.has_candidate(&track.source, Output::SpectralPreview)? {
                    let mut read = || -> anyhow::Result<_> {
                        let Some(stream) =
                            PinnedStream::retained(&mut pin, coordinator, &track.source, alive)?
                        else {
                            return Ok(None);
                        };
                        let thumbnail =
                            coordinator.verified_preview(&stream.track(track)?, None)?;
                        stream.source.revalidate_while(alive)?;
                        Ok(thumbnail)
                    };
                    match read() {
                        Ok(Some(preview)) => Preview::Ready(preview),
                        Ok(None) => Preview::Unanalyzed,
                        Err(_) => Preview::Unavailable,
                    }
                } else {
                    Preview::Unanalyzed
                };
                send.send((index, result)).await?;
            }
        }
        if pending.is_empty() {
            break;
        }
        // The same coordinator publishes and observes all products. Recheck
        // absent products when availability changes, without a media poll.
        while alive() && sequence == coordinator.sequence() {
            executor.timer(RETRY_DELAY).await;
        }
    }
    Ok(())
}
