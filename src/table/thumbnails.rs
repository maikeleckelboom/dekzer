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

// Folder and CUE navigation use physical row identities. Both columns share
// one bounded catalog lookup, including observations of unregistered rows.
#[derive(Default)]
struct FolderRows {
    source: Option<TrackList>,
    revision: (u64, u64, Option<[u8; 16]>),
    visible: Range<usize>,
    failed: bool,
    rows: HashMap<usize, Option<store::Row>>,
    catalog: Option<[u8; 16]>,
    ticket: Ticket,
    task: Option<Task<()>>,
}

impl Drop for FolderRows {
    fn drop(&mut self) {
        self.ticket.next();
    }
}

/// Stop is dispatched to each live table on the UI thread, before the
/// coordinator withdraws the observed leases on its worker.
#[derive(Default)]
struct PreviewTables(HashMap<EntityId, WeakEntity<TableState<MusicTable>>>);
impl Global for PreviewTables {}

pub(super) fn stop_previews(
    track: &Track,
    interests: &[analysis_core::PreviewLeaseId],
    cx: &mut App,
) {
    let mut interests = interests.to_vec();
    if let Some(tables) = cx.try_global::<PreviewTables>() {
        let tables: Vec<_> = tables.0.values().cloned().collect();
        for table in tables {
            let _ = table.update(cx, |table, cx| {
                let table = table.delegate_mut();
                if table.thumbnails.stop(track, &mut interests) {
                    cx.notify();
                }
            });
        }
    }
    crate::analysis_observation::stop_previews(interests, cx);
}

#[derive(Default)]
pub(super) struct WindowDemand {
    folder: FolderRows,
    presented: bool,
    waveform_column: bool,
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

    pub(super) fn analysis_catalog(&self) -> Option<[u8; 16]> {
        match &self.rows.data {
            Contents::Library(p) => p.catalog,
            Contents::Folder { .. } => self.thumbnails.folder.catalog,
        }
    }

    pub(super) fn folder_row(&self, index: usize) -> Option<&store::Row> {
        self.thumbnails.folder.rows.get(&index)?.as_ref()
    }

    pub(super) fn catalog_row(&self, index: usize) -> Option<&store::Row> {
        self.rows
            .row(index)
            .or_else(|| self.folder_row(self.rows.sections.data_index(index)?))
    }

    pub(super) fn folder_lookup_done(&self, index: usize) -> bool {
        self.rows
            .sections
            .data_index(index)
            .is_some_and(|i| self.thumbnails.folder.rows.contains_key(&i))
    }

    pub(super) fn folder_lookup_failed(&self) -> bool {
        self.thumbnails.folder.failed
    }

    fn sync_folder_rows(&mut self, presented: bool, cx: &mut Context<TableState<Self>>) {
        let needed = presented
            && (self.layout().has(Field::Waveform)
                || (self.context != ContextKind::Release && self.layout().has(Field::Analysis)));
        let source = match &self.rows.data {
            Contents::Folder { sorted, .. } if needed => sorted,
            _ => {
                if self.thumbnails.folder.source.is_some() {
                    self.thumbnails.folder = FolderRows::default();
                }
                return;
            }
        };
        let folder = &mut self.thumbnails.folder;
        let revision = (
            self.view,
            self.media_revision,
            self.catalog.read(cx).instance,
        );
        let same = folder.revision == revision
            && folder
                .source
                .as_ref()
                .is_some_and(|s| Arc::ptr_eq(s, source));
        if same && folder.visible == self.visible {
            return;
        }
        let generation = folder.ticket.next();
        folder.task.take();
        folder.failed = false;
        if !same {
            folder.rows.clear();
            folder.catalog = None;
        }
        folder.source = Some(source.clone());
        folder.revision = revision;
        folder.visible = self.visible.clone();
        let indices: Vec<_> = self
            .visible
            .clone()
            .take(PREVIEW_WINDOW)
            .filter_map(|row| {
                self.rows
                    .sections
                    .data_index(row)
                    .filter(|i| *i < source.len())
            })
            .collect();
        folder.rows.retain(|i, _| indices.binary_search(i).is_ok());
        let missing: Vec<_> = indices
            .into_iter()
            .filter(|i| !folder.rows.contains_key(i))
            .collect();
        if missing.is_empty() {
            return;
        }
        let ticket = folder.ticket.clone();
        let tracks = missing.iter().map(|i| source[*i].clone()).collect();
        let pending = self
            .catalog
            .read(cx)
            .folder_catalog_rows(tracks, &ticket, generation);
        folder.task = Some(cx.spawn(async move |table, cx| {
            let result = pending.await;
            if !ticket.is_current(generation) {
                return;
            }
            let failed = result.is_err();
            let _ = table.update(cx, |table, cx| {
                let d = table.delegate_mut();
                let folder = &mut d.thumbnails.folder;
                if let Ok((catalog, rows)) = result {
                    folder.catalog = Some(catalog);
                    folder.rows.extend(missing.into_iter().zip(rows));
                } else {
                    folder.failed = true;
                }
                d.sync_thumbnails(cx);
                cx.notify();
            });
            if failed {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                if ticket.is_current(generation) {
                    let _ = table.update(cx, |table, cx| {
                        let d = table.delegate_mut();
                        d.thumbnails.folder.visible = 0..0;
                        d.sync_thumbnails(cx);
                        cx.notify();
                    });
                }
            }
        }));
    }

    pub(super) fn sync_thumbnails(&mut self, cx: &mut Context<TableState<Self>>) {
        let presented = self.thumbnails.presented && self.thumbnails.tracks;
        self.sync_folder_rows(presented, cx);
        self.sync_analysis(presented, cx);
        let waveform_column = self.layout().has(Field::Waveform);
        let observe_loose =
            self.context != ContextKind::Release && self.layout().has(Field::Analysis);
        let visible = presented && (waveform_column || observe_loose);
        let revision = (self.view, self.media_revision);
        let mut wanted = HashSet::new();
        let rows: Vec<_> = if visible {
            self.visible
                .clone()
                .take(PREVIEW_WINDOW)
                .filter_map(|index| {
                    let track = self.rows.track(index)?;
                    let row = self.catalog_row(index);
                    if !waveform_column && row.is_some() {
                        return None;
                    }
                    if matches!(self.rows.data, Contents::Folder { .. })
                        && !self.folder_lookup_done(index)
                    {
                        return None;
                    }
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
        let demand = &self.thumbnails;
        if demand.revision == revision
            && demand.waveform_column == waveform_column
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
        if demand.wanted.is_empty() && !rows.is_empty() {
            let id = cx.entity_id();
            let table = cx.weak_entity();
            if cx
                .default_global::<PreviewTables>()
                .0
                .insert(id, table)
                .is_none()
            {
                cx.on_release(move |_, cx| {
                    cx.global_mut::<PreviewTables>().0.remove(&id);
                })
                .detach();
            }
        }
        let wanted_tracks = rows
            .iter()
            .map(|(key, track, _)| (key.clone(), (*track).clone()))
            .collect();
        let (keys, mut tracks): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .filter(|(key, _, _)| {
                demand.revision != revision
                    || !matches!(demand.results.get(key), Some(Preview::Ready(_)))
            })
            .map(|(key, track, row)| {
                let stopped = demand.revision == revision
                    && matches!(demand.results.get(&key), Some(Preview::Stopped));
                (
                    key,
                    Demand {
                        track: track.clone(),
                        row: row.cloned(),
                        allow_preparation: waveform_column && !stopped,
                    },
                )
            })
            .unzip();
        let demand = &mut self.thumbnails;
        if demand.revision == revision {
            demand.results.retain(|key, _| wanted.contains(key));
        } else {
            demand.results.clear();
            demand.revision = revision;
        }
        demand
            .results
            .retain(|_, result| !matches!(result, Preview::Preparing(_)));
        demand.waveform_column = waveform_column;
        demand.wanted = wanted_tracks;
        let ticket = demand.ticket.clone();
        let generation = ticket.next();
        demand.task.take();
        if tracks.is_empty() {
            return;
        }
        let Some(host) = cx.try_global::<AnalysisHost>().cloned() else {
            return;
        };
        let (send, receive) = async_channel::bounded(16);
        demand.task = Some(cx.spawn(async move |table, cx| {
            let worker_ticket = ticket.clone();
            let executor = cx.background_executor().clone();
            let _worker = cx.background_spawn(async move {
                let alive = move || worker_ticket.is_current(generation);
                if let Err(error) =
                    previews::deliver(&host, &mut tracks, &executor, &send, &alive).await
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
                        let demand = &mut t.delegate_mut().thumbnails;
                        let mut withdrawn = Vec::new();
                        for (index, result) in std::iter::once((index, result))
                            .chain(std::iter::from_fn(|| receive.try_recv().ok()))
                        {
                            if let Some(id) = demand.receive(&keys[index], result) {
                                withdrawn.push(id);
                            }
                        }
                        if !withdrawn.is_empty() {
                            crate::analysis_observation::stop_previews(withdrawn, cx);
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
    /// Keep a stopped row cache-only across demand generations for as long
    /// as this viewport contains it. Leaving the view retires its result.
    fn stop(&mut self, track: &Track, interests: &mut Vec<analysis_core::PreviewLeaseId>) -> bool {
        let mut changed = false;
        for (key, visible) in &self.wanted {
            if visible.source == track.source
                && visible.analysis_span() == track.analysis_span()
                && !matches!(
                    self.results.get(key),
                    Some(Preview::Ready(_) | Preview::Stopped)
                )
            {
                if let Some(Preview::Preparing(id)) = self.results.get(key)
                    && !interests.contains(id)
                {
                    interests.push(*id);
                }
                self.results.insert(key.clone(), Preview::Stopped);
                changed = true;
            }
        }
        changed
    }

    /// A worker may already be binding a source when Stop reaches the table.
    /// Withdraw its lease as soon as it arrives, leaving other rows alone.
    fn receive(
        &mut self,
        key: &PreviewKey,
        result: Preview,
    ) -> Option<analysis_core::PreviewLeaseId> {
        match (self.results.get(key), &result) {
            (Some(Preview::Ready(_)), _) => return None,
            (Some(Preview::Stopped), Preview::Preparing(id)) => return Some(*id),
            (Some(Preview::Stopped), Preview::Ready(_)) => {}
            (Some(Preview::Stopped), _) => return None,
            _ => {}
        }
        self.results.insert(key.clone(), result);
        None
    }

    pub(super) fn preview(&self, track: &Track, row: Option<&store::Row>) -> Option<&Preview> {
        self.results.get(&PreviewKey::new(track, row))
    }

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
            Some(Preview::Preparing(_)) => "Preparing waveform preview",
            Some(Preview::Stopped) => "Waveform preview stopped",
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
