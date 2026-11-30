//! Lightweight evidence for the displayed portion of a track table.
use super::*;
use crate::{
    cache::Cache,
    timeline::{self, Source},
    waveform_source::{self, Evidence, Reader},
};
use rusqlite::params;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};
use waveform::{
    FrameRange, SampleRate, Segment, SourceInfo, SourceKey,
    analysis::{OVERVIEW_COLUMNS, Plan},
    thumbnail::{Appearance, BackgroundDuty, Thumbnail, ThumbnailKey},
};

const WINDOW: usize = 128;
// One independent decoder across all Music Browsers. Playback and interactive
// evidence use their own readers and never acquire this permit.
static DECODER: async_lock::Semaphore = async_lock::Semaphore::new(1);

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
            let _worker = cx.background_spawn(async move {
                let current = || worker_ticket.is_current(generation);
                if !current() {
                    return;
                }
                let cache = crate::profile::location()
                    .and_then(|p| Cache::open(&p.with_file_name("Cache")).ok());
                let mut session = Session::default();
                for track in rows {
                    let permit = DECODER.acquire().await;
                    if !current() {
                        break;
                    }
                    let key = super::key(&track);
                    let thumbnail = session
                        .load(&track, cache.as_ref(), &current)
                        .ok()
                        .map(Arc::new);
                    drop(permit);
                    if !current() || send.send((key, thumbnail)).await.is_err() {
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

#[derive(Default)]
struct Session {
    source: Option<Source>,
    reader: Option<Reader>,
}

fn fingerprint(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

/// A cache hit needs only a file revision check and the validated stream
/// description from the original measurement. Never open the codec on a hit.
fn cached_source(cache: &Cache, path: &std::path::Path) -> Option<Source> {
    let revision = crate::cache::Revision::read(path)?;
    let (volume, object) = (revision.object.map(|v| v.0), revision.object.map(|v| v.1));
    let (rate, frames, stream_key) = cache.0.query_row(
        "SELECT rate,frames,stream FROM wave_thumbnails WHERE path=? AND size=? AND modified=? AND volume IS ? AND object IS ? LIMIT 1",
        params![path.as_os_str().as_encoded_bytes(), revision.stamp.bytes, revision.stamp.modified, volume, object],
        |row| Ok((row.get(0)?, row.get::<_, i64>(1)?, row.get(2)?)),
    ).ok()?;
    Some(Source {
        path: path.into(),
        stamp: revision.stamp,
        object: revision.object,
        stream_key,
        rate,
        frames: usize::try_from(frames).ok()?,
        available: true,
    })
}

impl Session {
    fn load(
        &mut self,
        track: &Track,
        cache: Option<&Cache>,
        current: &impl Fn() -> bool,
    ) -> anyhow::Result<Thumbnail> {
        if !self
            .source
            .as_ref()
            .is_some_and(|s| s.path == track.source && s.unchanged())
        {
            self.source = Some(
                match cache.and_then(|cache| cached_source(cache, &track.source)) {
                    Some(source) => source,
                    None => timeline::describe(&track.source, None, None, current)?,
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
        let path = source.path.as_os_str().as_encoded_bytes();
        let (volume, object) = (source.object.map(|v| v.0), source.object.map(|v| v.1));
        if let Some(cache) = cache {
            let record: Option<Vec<u8>> = cache.0.query_row(
                "SELECT data FROM wave_thumbnails WHERE path=? AND first=? AND end=? AND size=? AND modified=? AND volume IS ? AND object IS ?",
                params![path, interval.start as i64, interval.end as i64, source.stamp.bytes, source.stamp.modified, volume, object], |r| r.get(0)
            ).ok();
            if let Some(record) = record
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
        }
        let overview = Evidence {
            playable: range.clone(),
            plan: Plan::overview(source.rate, range.len(), OVERVIEW_COLUMNS)
                .with_channel_power(waveform_source::CHANNEL_POWER),
        };
        let thumbnail = match waveform_source::cached(source, &overview, cache)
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
                let measurement = Evidence {
                    playable: range.clone(),
                    plan: key.measurement().plan,
                };
                let mut analyzer = measurement.begin(source.rate)?;
                let duty = BackgroundDuty::new(25)?;
                for start in (range.start..range.end).step_by(32768) {
                    let began = Instant::now();
                    waveform_source::feed(
                        source,
                        start..(start + 32768).min(range.end),
                        &mut analyzer,
                        &mut self.reader,
                        current,
                    )?;
                    let rest = duty.rest_after(began.elapsed());
                    let rest_start = Instant::now();
                    while current() && rest_start.elapsed() < rest {
                        std::thread::sleep(
                            rest.saturating_sub(rest_start.elapsed())
                                .min(Duration::from_millis(5)),
                        );
                    }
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
        if let Some(cache) = cache {
            let _ = cache.0.execute("INSERT OR REPLACE INTO wave_thumbnails(path,first,end,size,modified,volume,object,rate,frames,stream,data) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                params![path, interval.start as i64, interval.end as i64, source.stamp.bytes, source.stamp.modified, volume, object, source.rate, source.frames as i64, source.stream_key, thumbnail.encode()]);
        }
        Ok(thumbnail)
    }
}
