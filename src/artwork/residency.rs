//! GPUI owns the pending task, subscribers and decoded result. A frame
//! retains one shared lease per presented rendition, including pending and
//! progressive stand-ins. Cached GPUI subtrees replay their element state.
use super::{CoverThumbnail, Covers, Thumbnail};
use gpui_kit::{App, AppContext, WeakEntity, Window};
use hashlink::LinkedHashMap;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

const IDLE_BYTES: usize = 16 << 20;
const IDLE_ENTRIES: usize = 256;

struct Lease;
struct Presented {
    lease: WeakEntity<Lease>,
    worker: Arc<()>,
}

#[derive(Default)]
pub(super) struct Residency {
    visible: HashMap<Thumbnail, Presented>,
    idle: LinkedHashMap<Thumbnail, usize>,
    idle_bytes: usize,
}

impl Residency {
    fn trace(&self) {
        crate::diagnostics::stage(
            crate::diagnostics::begin_stage(),
            "artwork_thumbnail_residency",
            self.visible.len() as u64,
            self.idle_bytes as u64,
        );
    }

    pub fn contains(key: &Thumbnail, cx: &App) -> bool {
        cx.try_global::<Covers>()
            .is_some_and(|c| c.images.visible.contains_key(key) || c.images.idle.contains_key(key))
    }

    pub fn worker(key: &Thumbnail, cx: &App) -> Weak<()> {
        Arc::downgrade(&cx.global::<Covers>().images.visible[key].worker)
    }

    pub fn present(key: &Thumbnail, window: &mut Window, cx: &mut App) {
        let cache = &mut cx.default_global::<Covers>().images;
        let lease = if let Some(lease) = cache.visible.get(key).and_then(|v| v.lease.upgrade()) {
            lease
        } else {
            if let Some(bytes) = cache.idle.remove(key) {
                cache.idle_bytes -= bytes;
                if let Some(d) = crate::diagnostics::get() {
                    d.cover_reactivations
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
            // An element can return before GPUI flushes the old entity's
            // release observer. Keep the existing worker in that case.
            let worker = cache
                .visible
                .get(key)
                .map(|v| v.worker.clone())
                .unwrap_or_default();
            let source = key.clone();
            let lease = cx.new(|cx| {
                let owner = cx.entity_id();
                cx.on_release(move |_: &mut Lease, cx| {
                    let cache = &mut cx.global_mut::<Covers>().images;
                    if cache
                        .visible
                        .get(&source)
                        .is_some_and(|v| v.lease.entity_id() == owner)
                    {
                        cache.visible.remove(&source);
                        Self::retire(source, cx);
                    }
                })
                .detach();
                Lease
            });
            cx.global_mut::<Covers>().images.visible.insert(
                key.clone(),
                Presented {
                    lease: lease.downgrade(),
                    worker,
                },
            );
            cx.global::<Covers>().images.trace();
            lease
        };
        window.with_global_id(
            ("cover-rendition", lease.entity_id()).into(),
            |id, window| {
                window.with_element_state(id, |_, _| ((), lease));
            },
        );
    }

    fn retire(key: Thumbnail, cx: &mut App) {
        let Some(result) = cx.fetch_asset::<CoverThumbnail>(&key) else {
            // Dropping the GPUI entry cancels queued work and prevents a
            // late worker from publishing into a newly requested entry.
            if let Some(d) = crate::diagnostics::get() {
                d.cover_canceled
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            cx.remove_asset::<CoverThumbnail>(&key);
            cx.global::<Covers>().images.trace();
            return;
        };
        let mut bytes = 0;
        if let Some(cover) = result {
            bytes = cover.image.as_bytes(0).map_or(0, <[u8]>::len);
            // Entity release is flushed outside the window update. All
            // windows are available here, including the last presenter.
            if let Some(d) = crate::diagnostics::get() {
                d.cover_atlas_releases
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            cx.drop_image(cover.image, None);
        }
        let cache = &mut cx.global_mut::<Covers>().images;
        let evicted = cache.keep_idle(key, bytes);
        cache.trace();
        if let Some(d) = crate::diagnostics::get() {
            d.cover_evictions
                .fetch_add(evicted.len() as u64, std::sync::atomic::Ordering::Relaxed);
        }
        for old in evicted {
            cx.remove_asset::<CoverThumbnail>(&old);
        }
    }

    fn keep_idle(&mut self, key: Thumbnail, bytes: usize) -> Vec<Thumbnail> {
        self.idle.insert(key, bytes);
        self.idle_bytes += bytes;
        let mut evicted = Vec::new();
        while self.idle_bytes > IDLE_BYTES || self.idle.len() > IDLE_ENTRIES {
            let (old, bytes) = self.idle.pop_front().unwrap();
            self.idle_bytes -= bytes;
            evicted.push(old);
        }
        evicted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artwork::ThumbnailSource;

    #[test]
    fn idle_rasters_and_negative_results_have_independent_byte_and_entry_limits() {
        let key = |n: usize| Thumbnail {
            file: ThumbnailSource::embedded(format!("{n}.flac").into(), 1, vec![]),
            edge: 512,
        };
        let mut cache = Residency::default();
        for n in 0..IDLE_ENTRIES {
            assert!(cache.keep_idle(key(n), 0).is_empty());
        }
        assert_eq!(cache.keep_idle(key(IDLE_ENTRIES), 0), vec![key(0)]);
        // The small pool contains only retired entries. At one MiB per
        // image, long traversals keep at most sixteen of these idle rasters.
        for n in IDLE_ENTRIES + 1..IDLE_ENTRIES + 65 {
            cache.keep_idle(key(n), 1 << 20);
        }
        assert_eq!(cache.idle.len(), 16);
        assert_eq!(cache.idle_bytes, IDLE_BYTES);
        assert!(cache.idle.contains_key(&key(IDLE_ENTRIES + 64)));
    }
}
