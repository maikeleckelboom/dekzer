//! The table owns visible demand and presentation state. Analysis Core owns preview evidence.
use super::*;
use crate::musical_analysis::{
    AnalysisHost,
    previews::{self, Demand, Preview},
};
use analysis_core::{CatalogPreview, PREVIEW_WINDOW};
use waveform::thumbnail::Thumbnail;

#[derive(Clone, PartialEq, Eq, Hash)]
enum PreviewKey {
    Catalog(store::TrackId, Option<CatalogPreview>),
    Folder(RowKey),
}

impl PreviewKey {
    fn new(track: &Track, row: Option<&store::Row>) -> Self {
        match row {
            Some(row) => Self::Catalog(row.id, row.catalog_preview()),
            None => Self::Folder(super::key(track)),
        }
    }

    fn resident(&self, cx: &App) -> Option<Arc<Thumbnail>> {
        let Self::Catalog(_, Some(key)) = self else {
            return None;
        };
        cx.try_global::<AnalysisHost>()?
            .observed_coordinator()
            .ok()
            .flatten()?
            .resident_preview(key)
    }
}

#[derive(Default)]
pub(super) struct WindowDemand {
    presented: bool,
    tracks: bool,
    revision: (u64, u64),
    wanted: Vec<(PreviewKey, Arc<Track>)>,
    results: HashMap<PreviewKey, Preview>,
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
        let revision = (self.view, self.media_revision);
        let mut wanted = HashSet::new();
        let rows: Vec<_> = if visible {
            self.visible
                .clone()
                .take(PREVIEW_WINDOW)
                .filter_map(|index| {
                    let track = self.rows.track(index)?;
                    let row = self.rows.row(index);
                    if row.is_some_and(|r| !r.available) || self.unreadable.contains(&track.source)
                    {
                        return None;
                    }
                    let key = PreviewKey::new(track, row);
                    wanted.insert(key.clone()).then_some((key, track, row))
                })
                .collect()
        } else {
            Vec::new()
        };
        let demand = &mut self.thumbnails;
        if demand.revision == revision
            && rows
                .iter()
                .map(|(key, track, _)| (key, Arc::as_ptr(track)))
                .eq(demand
                    .wanted
                    .iter()
                    .map(|(key, track)| (key, Arc::as_ptr(track))))
        {
            return;
        }
        if demand.revision == revision {
            demand.results.retain(|key, _| wanted.contains(key));
        } else {
            demand.results.clear();
            demand.revision = revision;
        }
        demand.wanted = rows
            .iter()
            .map(|(key, track, _)| (key.clone(), (*track).clone()))
            .collect();
        let ticket = demand.ticket.clone();
        let generation = ticket.next();
        demand.task.take();
        let (keys, mut tracks): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .filter_map(|(key, track, row)| {
                (!matches!(demand.results.get(&key), Some(Preview::Ready(_)))).then(|| {
                    (
                        key,
                        Demand {
                            track: track.clone(),
                            row: row.cloned(),
                        },
                    )
                })
            })
            .unzip();
        if tracks.is_empty() {
            return;
        }
        let Some(host) = cx.try_global::<AnalysisHost>().cloned() else {
            return;
        };
        let folder = matches!(self.rows.data, Contents::Folder { .. }).then(|| {
            let tracks = tracks.iter().map(|demand| demand.track.clone()).collect();
            self.catalog
                .read(cx)
                .folder_preview_rows(tracks, &ticket, generation)
        });
        let (send, receive) = async_channel::bounded(16);
        demand.task = Some(cx.spawn(async move |table, cx| {
            if let Some(folder) = folder
                && let Ok(rows) = folder.await
            {
                for (demand, row) in tracks.iter_mut().zip(rows) {
                    demand.row = row;
                }
            }
            let worker_ticket = ticket.clone();
            let executor = cx.background_executor().clone();
            let _worker = cx.background_spawn(async move {
                let alive = move || worker_ticket.is_current(generation);
                if let Err(error) =
                    previews::deliver(&host, &tracks, &executor, &send, &alive).await
                    && alive()
                {
                    eprintln!("Deliver waveform previews: {error:#}");
                    for index in 0..tracks.len() {
                        if send.send((index, Preview::Unavailable)).await.is_err() {
                            break;
                        }
                    }
                }
            });
            while let Ok((index, result)) = receive.recv().await {
                if !ticket.is_current(generation) {
                    break;
                }
                if table
                    .update(cx, |t, cx| {
                        let results = &mut t.delegate_mut().thumbnails.results;
                        for (index, result) in std::iter::once((index, result))
                            .chain(std::iter::from_fn(|| receive.try_recv().ok()))
                        {
                            if !matches!(results.get(&keys[index]), Some(Preview::Ready(_))) {
                                results.insert(keys[index].clone(), result);
                            }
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
    pub(super) fn label(
        &self,
        track: &Track,
        row: Option<&store::Row>,
        available: bool,
        cx: &App,
    ) -> &'static str {
        if !available {
            return "Waveform unavailable";
        }
        let key = PreviewKey::new(track, row);
        match self.results.get(&key) {
            Some(Preview::Ready(_)) => "Waveform ready",
            Some(Preview::Outdated) => "Waveform outdated",
            _ if key.resident(cx).is_some() => "Waveform ready",
            Some(Preview::Unavailable) => "Waveform unavailable",
            Some(Preview::Unanalyzed) => "Waveform not analyzed",
            None => "Waveform pending",
        }
    }

    pub(super) fn cell(
        &self,
        track: &Track,
        row: Option<&store::Row>,
        available: bool,
        playing: bool,
        cx: &App,
    ) -> AnyElement {
        let m = materials(cx);
        let color = if playing { m.accent } else { m.text_muted };
        let mut cell = h_flex().size_full().min_w_0().items_center();
        if available {
            let key = PreviewKey::new(track, row);
            let thumbnail = match self.results.get(&key) {
                Some(Preview::Ready(thumbnail)) => Some(thumbnail.clone()),
                Some(Preview::Outdated) => None,
                _ => key.resident(cx),
            };
            if let Some(thumbnail) = thumbnail {
                cell = cell.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            waveform::gpui::paint_thumbnail(
                                window,
                                bounds,
                                &thumbnail,
                                color.into(),
                            );
                        },
                    )
                    .w_full()
                    .h(px(20.)),
                );
            }
        }
        cell.into_any_element()
    }
}
