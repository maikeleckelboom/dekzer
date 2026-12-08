//! Background reads for both browsing and identity-based reveal.
use super::*;
use library_core::store::Handle;

pub(super) struct Reader {
    pub(super) explicit: Option<PathBuf>,
    /// Where page reads find and remember tags.
    pub(super) cache_dir: Option<PathBuf>,
    pub(super) descendants: Option<Arc<Descendants>>,
    pub(super) handle: Option<Handle>,
    pub(super) workers: Arc<async_lock::Semaphore>,
    pub(super) ticket: Ticket,
    pub(super) generation: u64,
}

impl Reader {
    async fn raw(
        &self,
        source: Source,
        cursor: Option<Cursor>,
        cx: &AsyncApp,
    ) -> anyhow::Result<Branch> {
        let ticket = &self.ticket;
        let generation = self.generation;
        let workers = self.workers.clone();
        anyhow::ensure!(ticket.is_current(generation), library_core::store::Canceled);
        match (source, self.handle.clone()) {
            (Source::Loaded(nodes), _) => Ok(Branch::slice(
                &nodes,
                match cursor {
                    Some(Cursor::Offset(offset)) => offset,
                    _ => 0,
                },
                PAGE,
            )),
            (Source::Offline, _) => Err(anyhow::anyhow!("This collection is unavailable.")),
            (
                Source::Folder {
                    root: Some(root),
                    path,
                },
                Some(store),
            ) => {
                let contents_at = match &cursor {
                    Some(Cursor::Indexed(IndexedCursor::Contents(at))) => Some(*at),
                    _ => None,
                };
                // Subfolders are read from disk on a worker, never on
                // the catalog thread.
                let dirs = match (contents_at, &cursor) {
                    (Some(_), _) => Ok((Vec::new(), None)),
                    (None, cursor) => {
                        let after = match cursor {
                            Some(Cursor::Indexed(IndexedCursor::Dirs(name))) => Some(name.clone()),
                            _ => None,
                        };
                        let (work, path) = (ticket.clone(), path.clone());
                        cx.background_spawn(async move {
                            let _slot = workers.acquire().await;
                            let current = || work.is_current(generation);
                            anyhow::ensure!(current(), library_core::store::Canceled);
                            // An unreadable folder still lists its
                            // indexed recordings.
                            Ok(indexed_dirs(root, &path, after.as_deref(), &current)
                                .unwrap_or_default())
                        })
                        .await
                    }
                };
                match dirs {
                    Ok((dirs, Some(more))) => Ok(indexed_page(dirs, None, Some(more))),
                    Ok((dirs, None)) => {
                        store
                            .query(ticket, generation, move |s| {
                                let (contents, taken, more) = indexed_contents(
                                    s,
                                    root,
                                    &path,
                                    contents_at.unwrap_or_default(),
                                )?;
                                Ok(indexed_page(dirs, Some((contents, taken)), more))
                            })
                            .await
                    }
                    Err(error) => Err(error),
                }
            }
            (Source::Album(id, disc), Some(store)) => {
                let offset = match cursor {
                    Some(Cursor::Offset(offset)) => offset,
                    _ => 0,
                };
                store
                    .query(ticket, generation, move |s| {
                        let (rows, next) = s.disc_page(id, offset, PAGE)?;
                        Ok(Branch::page(
                            rows.into_iter()
                                .filter(|row| row.available)
                                .map(|row| Node::track(row.track, Some(disc.clone())))
                                .collect(),
                            next.map(Cursor::Offset),
                        ))
                    })
                    .await
            }
            (Source::Folder { root: None, path }, _) => {
                let explicit = self.explicit.clone();
                let cache_dir = self.cache_dir.clone();
                let work = ticket.clone();
                let after = match cursor {
                    Some(Cursor::Listing(after)) => Some(after),
                    _ => None,
                };
                cx.background_spawn(async move {
                    let _slot = workers.acquire().await;
                    anyhow::ensure!(work.is_current(generation), library_core::store::Canceled);
                    let cache = cache_dir
                        .as_deref()
                        .and_then(|dir| library_core::cache::Cache::open(dir).ok());
                    physical_page(
                        &path,
                        after.as_ref(),
                        PAGE,
                        library_core::library::GROUPED_FILES,
                        explicit.as_deref(),
                        cache.as_ref(),
                        &|| work.is_current(generation),
                    )
                })
                .await
            }
            _ => Err(anyhow::anyhow!("The library is unavailable.")),
        }
    }
    pub(super) async fn read(
        &self,
        source: Source,
        cursor: Option<Cursor>,
        cx: &AsyncApp,
    ) -> anyhow::Result<Branch> {
        let page = self.raw(source, cursor, cx).await?;
        if let Some(index) = self.descendants.clone() {
            cx.background_spawn(async move { index.annotate(page) })
                .await
        } else {
            Ok(page)
        }
    }
}
