//! Observe outstanding thumbnail requests, including time waiting for a decoder.
use gpui_kit::{prelude::*, *};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Clone)]
struct Pending {
    count: Arc<AtomicUsize>,
    changed: async_channel::Sender<()>,
}

pub(crate) struct ThumbnailActivity {
    pending: Pending,
    pub busy: bool,
}

struct Authority(Entity<ThumbnailActivity>);
impl Global for Authority {}

pub(crate) fn observe(cx: &mut App) -> Entity<ThumbnailActivity> {
    if let Some(authority) = cx.try_global::<Authority>() {
        return authority.0.clone();
    }
    let activity = cx.new(|cx| {
        let (changed, receiver) = async_channel::bounded(1);
        cx.spawn(async move |entity, cx| {
            while receiver.recv().await.is_ok() {
                if entity
                    .update(cx, |state: &mut ThumbnailActivity, cx| {
                        let busy = state.pending.count.load(Ordering::Acquire) > 0;
                        if busy != state.busy {
                            state.busy = busy;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        ThumbnailActivity {
            pending: Pending {
                count: Arc::default(),
                changed,
            },
            busy: false,
        }
    });
    cx.set_global(Authority(activity.clone()));
    activity
}

/// Dropping the asset future also ends its request when its last presenter leaves.
pub(super) fn begin(cx: &mut App) -> impl Drop + Send + 'static {
    struct Request(Pending);
    impl Drop for Request {
        fn drop(&mut self) {
            if self.0.count.fetch_sub(1, Ordering::AcqRel) == 1 {
                let _ = self.0.changed.try_send(());
            }
        }
    }
    let pending = observe(cx).read(cx).pending.clone();
    if pending.count.fetch_add(1, Ordering::AcqRel) == 0 {
        let _ = pending.changed.try_send(());
    }
    Request(pending)
}
