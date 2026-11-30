//! Lightweight evidence for the displayed portion of a track table.
mod cache;
mod schedule;

use super::*;
use crate::{
    cache::Cache,
    timeline::{self, Source},
    waveform_source::{self, Evidence, Reader},
};
use cache::ThumbnailCache;
use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};
use waveform::{
    FrameRange, SampleRate, Segment, SourceInfo, SourceKey,
    analysis::{OVERVIEW_COLUMNS, Plan},
    thumbnail::{Appearance, Thumbnail, ThumbnailKey},
};

const WINDOW: usize = 128;
const DECODE_FRAMES: usize = 32_768;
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
        let (send, receive) = async_channel::bounded(4);
        demand.task = Some(cx.spawn(async move |table, cx| {
            let worker_ticket = ticket.clone();
            let executor = cx.background_executor().clone();
            let _worker = cx.background_spawn(async move {
                let current = || worker_ticket.is_current(generation);
                if !current() {
                    return;
                }
                let mut session = Session::new();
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
                    let result = session.load(&track, &executor, &current).await;
                    if !current() {
                        break;
                    }
                    if result.is_err() {
                        session.source = None;
                        session.reader = None;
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

struct Session {
    source: Option<Source>,
    reader: Option<Reader>,
    thumbnails: Option<ThumbnailCache>,
    evidence: Option<Cache>,
}

fn fingerprint(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

impl Session {
    fn new() -> Self {
        let dir = crate::profile::location().map(|path| path.with_file_name("Cache"));
        Self {
            source: None,
            reader: None,
            thumbnails: dir
                .as_deref()
                .and_then(|path| ThumbnailCache::open(path).ok()),
            evidence: dir.as_deref().and_then(|path| Cache::open(path).ok()),
        }
    }

    async fn load(
        &mut self,
        track: &Track,
        executor: &BackgroundExecutor,
        current: &impl Fn() -> bool,
    ) -> anyhow::Result<Thumbnail> {
        if !self
            .source
            .as_ref()
            .is_some_and(|s| s.path == track.source && s.unchanged())
        {
            self.source = Some(
                match self
                    .thumbnails
                    .as_ref()
                    .and_then(|cache| cache.source(&track.source))
                {
                    Some(source) => source,
                    None => {
                        schedule::decode(executor, current, || {
                            timeline::describe(&track.source, None, None, current)
                        })
                        .await?
                    }
                },
            );
        }
        let source = self.source.as_ref().unwrap();
        let range = source
            .playable(track)
            .ok_or_else(|| anyhow::anyhow!("Invalid recording interval"))?;
        let info = SourceInfo::new(SampleRate::new(source.rate)?, source.frames as u64)?;
        let interval = FrameRange::new(range.start as u64, range.end as u64)?;
        let id = SourceKey::new(
            fingerprint(&source.path),
            fingerprint((&source.stamp, source.object, source.stream_key)),
        );
        let segment = Segment::new(id, info, interval)?;
        let key = ThumbnailKey::new(segment, Appearance::Monochrome)?;
        if let Some(record) = self
            .thumbnails
            .as_ref()
            .and_then(|cache| cache.record(source, interval))
            && let Ok(thumbnail) = Thumbnail::decode(key, &record)
        {
            anyhow::ensure!(current() && source.unchanged(), "Thumbnail superseded");
            crate::diagnostics::stage(
                crate::diagnostics::begin_stage(),
                "thumbnail_cached",
                range.len() as u64,
                record.len() as u64,
            );
            return Ok(thumbnail);
        }
        let overview = Evidence {
            playable: range.clone(),
            plan: Plan::overview(source.rate, range.len(), OVERVIEW_COLUMNS)
                .with_channel_power(waveform_source::CHANNEL_POWER),
        };
        let thumbnail = match waveform_source::cached(source, &overview, self.evidence.as_ref())
            .and_then(|page| key.derive(segment, &page).ok())
        {
            Some(thumbnail) => {
                crate::diagnostics::stage(
                    crate::diagnostics::begin_stage(),
                    "thumbnail_derived",
                    range.len() as u64,
                    0,
                );
                thumbnail
            }
            None => {
                crate::diagnostics::stage(
                    crate::diagnostics::begin_stage(),
                    "thumbnail_measure_started",
                    range.len() as u64,
                    0,
                );
                let measurement = Evidence {
                    playable: range.clone(),
                    plan: key.measurement().plan,
                };
                let mut analyzer = measurement.begin(source.rate)?;
                for start in (range.start..range.end).step_by(DECODE_FRAMES) {
                    schedule::decode(executor, current, || {
                        waveform_source::feed(
                            source,
                            start..(start + DECODE_FRAMES).min(range.end),
                            &mut analyzer,
                            &mut self.reader,
                            current,
                        )
                    })
                    .await?;
                }
                let thumbnail = key.derive(segment, &analyzer.finish()?)?;
                crate::diagnostics::stage(
                    crate::diagnostics::begin_stage(),
                    "thumbnail_measured",
                    range.len() as u64,
                    0,
                );
                thumbnail
            }
        };
        anyhow::ensure!(current() && source.unchanged(), "Thumbnail superseded");
        if let Some(cache) = self.thumbnails.as_mut() {
            let _ = cache.store(source, interval, &thumbnail, current);
        }
        anyhow::ensure!(current() && source.unchanged(), "Thumbnail superseded");
        Ok(thumbnail)
    }
}
