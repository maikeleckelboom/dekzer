//! Indexed destination summaries. Build ranks once per filter or sort, then
//! hydrate only the displayed window. Each release occupies one rank.
use super::*;
use crate::browse::table::RowKey;
use library_core::{
    ordered_result::{Snapshot, Writer},
    store::{Store, Ticket},
};

const PAGE: usize = 256;

pub(crate) struct ShelfIndex {
    pub snapshot: Arc<Snapshot>,
    pub count: usize,
    pub duration: Option<f64>,
}

impl ShelfIndex {
    pub fn build(
        store: &Store,
        artist_credits: bool,
        filter: &str,
        sort: Option<(Field, ColumnSort)>,
        ticket: Ticket,
        generation: u64,
    ) -> anyhow::Result<Self> {
        let writer = Writer::new()?;
        let mut count = 0;
        let mut duration = (!artist_credits).then_some(0.);
        let append = |row: Shelf| -> anyhow::Result<()> {
            anyhow::ensure!(ticket.is_current(generation), library_core::store::Canceled);
            let order = sort.map_or_else(Default::default, |(field, _)| shelf_order(&row, field));
            writer.append(&row.key(), &row, order)
        };
        if artist_credits {
            store.visit_artist_credits(filter, |credit| {
                count += 1;
                append(Shelf::ArtistCredit(Arc::new(credit)))
            })?;
        } else {
            let mut discs = Vec::new();
            let mut group = None;
            store.visit_releases(filter, |album| {
                let key = album
                    .release
                    .as_ref()
                    .map_or(album.id, |release| release.first);
                if group != Some(key) {
                    crate::catalog::discs::releases(std::mem::take(&mut discs))
                        .into_iter()
                        .try_for_each(&append)?;
                    group = Some(key);
                }
                count += album.count;
                duration = duration
                    .filter(|_| album.duration_complete)
                    .map(|sum| sum + album.duration);
                discs.push(Arc::new(Disc::from_row(album)));
                Ok(())
            })?;
            crate::catalog::discs::releases(discs)
                .into_iter()
                .try_for_each(append)?;
        }
        let descending = sort.is_some_and(|(_, d)| d == ColumnSort::Descending);
        Ok(Self {
            snapshot: writer.finish(descending, ticket, generation)?,
            count,
            duration,
        })
    }
}

pub(crate) struct ShelfPage {
    pub(super) index: Arc<Snapshot>,
    offset: usize,
    known: HashMap<RowKey, usize>,
    revealed: Option<(RowKey, usize)>,
    wanted: Range<usize>,
    task: Option<Task<()>>,
}

impl ShelfPage {
    pub fn initial(
        index: Arc<Snapshot>,
        keys: &[RowKey],
        store: &Store,
    ) -> anyhow::Result<(Self, Vec<Shelf>)> {
        let mut known = HashMap::new();
        for key in keys {
            let mut rank = index.position(key)?;
            // Older bookmarks can name a disc which now shares its release's row.
            if rank.is_none()
                && let RowKey::Disc(DiscRef::Library(disc)) = key
                && let Some(member) = store.membership(*disc)?
            {
                rank = index.position(&RowKey::Release(DiscRef::Library(member.first)))?;
            }
            if let Some(rank) = rank {
                known.insert(key.clone(), rank);
            }
        }
        let at = keys.iter().find_map(|k| known.get(k)).copied().unwrap_or(0);
        let offset = (at / PAGE).saturating_sub(1) * PAGE;
        let rows = index.rows(offset, PAGE * 3)?;
        let end = offset + rows.len();
        Ok((
            Self {
                index,
                offset,
                known,
                revealed: None,
                wanted: offset..end,
                task: None,
            },
            rows,
        ))
    }
}

impl Discs {
    pub(crate) fn install_page(&mut self, page: ShelfPage, rows: Vec<Shelf>) {
        self.original = Arc::default();
        self.rows = rows;
        self.page = Some(page);
    }
    pub(crate) fn row(&self, index: usize) -> Option<&Shelf> {
        self.rows
            .get(index.checked_sub(self.page.as_ref().map_or(0, |p| p.offset))?)
    }
    pub(crate) fn key_at(&self, index: usize) -> Option<RowKey> {
        self.row(index).map(Shelf::key).or_else(|| {
            let page = self.page.as_ref()?;
            if let Some((key, at)) = &page.revealed
                && *at == index
            {
                return Some(key.clone());
            }
            page.known
                .iter()
                .find(|(_, rank)| **rank == index)
                .map(|(key, _)| key.clone())
        })
    }
    pub(crate) fn page_index(&self) -> Option<&Arc<Snapshot>> {
        self.page.as_ref().map(|page| &page.index)
    }

    pub(crate) fn remember_rank(&mut self, key: RowKey, rank: usize) {
        if let Some(page) = &mut self.page {
            page.revealed = Some((key, rank));
        }
    }

    pub(crate) fn position(&self, key: &RowKey) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| r.key() == *key)
            .map(|i| i + self.page.as_ref().map_or(0, |p| p.offset))
            .or_else(|| {
                let page = self.page.as_ref()?;
                page.known.get(key).copied().or_else(|| {
                    page.revealed
                        .as_ref()
                        .and_then(|(id, rank)| (id == key).then_some(*rank))
                })
            })
    }
    /// The row of a disc: its own, or its release's when it belongs to one.
    pub(crate) fn track_disc(&self, id: &DiscRef) -> Option<usize> {
        self.position(&RowKey::Disc(id.clone())).or_else(|| {
            let release = self.rows.iter().find_map(|row| match row {
                Shelf::Release(release) if release.discs.iter().any(|d| d.id.same(id)) => {
                    Some(release.key.clone())
                }
                _ => None,
            })?;
            self.position(&RowKey::Release(release))
        })
    }
    pub(super) fn request_shelf_page(
        &mut self,
        visible: Range<usize>,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Some(page) = &mut self.page else {
            return;
        };
        let start = (visible.start / PAGE).saturating_sub(1) * PAGE;
        let end = ((visible.end.div_ceil(PAGE) + 1) * PAGE).min(page.index.len);
        if start >= end || page.wanted.start <= visible.start && page.wanted.end >= visible.end {
            return;
        }
        page.wanted = start..end;
        let index = page.index.clone();
        page.task = Some(cx.spawn(async move |table, cx| {
            let loaded = cx
                .background_spawn(async move { index.rows::<Shelf>(start, end - start) })
                .await;
            let _ = table.update(cx, |table, cx| {
                let selected = table
                    .selected_row()
                    .and_then(|i| table.delegate().key_at(i).map(|k| (k, i)));
                let d = table.delegate_mut();
                let Some(page) = &mut d.page else {
                    return;
                };
                if page.wanted != (start..end) {
                    return;
                }
                match loaded {
                    Ok(rows) => {
                        page.known.clear();
                        page.known.extend(selected);
                        page.offset = start;
                        d.rows = rows;
                    }
                    Err(err) => {
                        d.empty = format!("Unable to read results: {err}").into();
                        d.page = None;
                        d.rows.clear();
                    }
                }
                cx.notify();
            });
        }));
    }
}
