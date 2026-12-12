use super::{History, Transforms, measured, ticks_per};
use crate::{instruments::spectral_history as spectral, instruments::spectrum::RefreshRate};
use async_channel::Sender;
use std::{
    collections::HashMap,
    sync::{Arc, atomic::Ordering::Relaxed},
};

/// The analysis a spectral history panel shares with every panel that
/// requests the same one. The refresh rate only paces each panel.
pub type Request = spectral::AnalysisConfig;
pub struct VisualFrame {
    pub published: std::time::Instant,
    pub epoch: u64,
    pub continuity: u64,
    pub rate: u32,
    pub data: spectral::History,
}

struct Client {
    id: usize,
    delivery: RefreshRate,
    tx: Sender<Option<Arc<VisualFrame>>>,
    sent: bool,
    last_end: Option<u64>,
}
#[derive(Default)]
struct Group {
    clients: Vec<Client>,
    state: Option<(spectral::Scale, spectral::History)>,
    /// During activation a reused PCM tail can predate the panel.
    first: u64,
}
#[derive(Default)]
pub(super) struct Streams {
    groups: HashMap<Request, Group>,
}
impl Streams {
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
    pub fn hz(&self) -> u32 {
        self.groups
            .values()
            .flat_map(|g| &g.clients)
            .map(|c| c.delivery.hz())
            .max()
            .unwrap_or(0)
    }
    pub fn add(
        &mut self,
        id: usize,
        request: Request,
        delivery: RefreshRate,
        tx: Sender<Option<Arc<VisualFrame>>>,
        start: u64,
    ) {
        let group = self.groups.entry(request).or_insert_with(|| Group {
            first: start,
            ..Default::default()
        });
        group.clients.push(Client {
            id,
            delivery,
            tx,
            sent: false,
            last_end: None,
        });
    }
    pub fn set_delivery(&mut self, id: usize, delivery: RefreshRate) {
        for g in self.groups.values_mut() {
            if let Some(client) = g.clients.iter_mut().find(|c| c.id == id) {
                if client.delivery != delivery {
                    client.delivery = delivery;
                    client.last_end = None;
                }
                break;
            }
        }
    }
    pub fn remove(&mut self, id: usize) {
        self.groups.retain(|_, g| {
            g.clients.retain(|c| c.id != id);
            !g.clients.is_empty()
        });
    }
    pub fn reset(&mut self) {
        for g in self.groups.values_mut() {
            g.state = None;
            g.first = 0;
            for c in &mut g.clients {
                if c.sent {
                    let _ = c.tx.force_send(None);
                    c.sent = false;
                }
            }
        }
    }
    pub fn observe(&mut self, h: &History, transforms: &mut Transforms) {
        for (&a, g) in &mut self.groups {
            let n = a.resolution.len(h.rate);
            if h.end <= g.first
                || h.valid < n
                || h.end - g.first < n as u64
                || !h.end.is_multiple_of((n / 4) as u64)
            {
                continue;
            }
            let (scale, ring) = g.state.get_or_insert_with(|| {
                (
                    spectral::Scale::new(a, h.rate, n),
                    spectral::History::new(h.rate, n),
                )
            });
            let silent = h.end - h.audible_end >= n as u64;
            let column = if silent {
                [0; spectral::ROWS]
            } else {
                let fft = measured(h, n, transforms);
                let _timer = diagnostics::Timer::measure(|d| &d.history_us);
                scale.column(fft)
            };
            ring.push(h.end - n as u64 / 2, column);
            if let Some(d) = diagnostics::get() {
                d.columns.fetch_add(1, Relaxed);
            }
        }
    }
    pub fn publish(&mut self, h: &History, current: bool, tick: u64) {
        if !current {
            self.reset();
            return;
        }
        for g in self.groups.values_mut() {
            let Some((_, ring)) = g.state.as_ref() else {
                continue;
            };
            let end = ring.end;
            let mut frame = None;
            for c in &mut g.clients {
                if !tick.is_multiple_of(ticks_per(c.delivery.hz()))
                    || (c.sent && c.last_end == Some(end))
                {
                    continue;
                }
                // Every client of a group shares one copy of the history.
                let frame = frame
                    .get_or_insert_with(|| {
                        Arc::new(VisualFrame {
                            published: std::time::Instant::now(),
                            epoch: h.epoch,
                            continuity: h.continuity,
                            rate: h.rate,
                            data: ring.clone(),
                        })
                    })
                    .clone();
                let _ = c.tx.force_send(Some(frame));
                c.sent = true;
                c.last_end = Some(end);
                if let Some(d) = diagnostics::get() {
                    d.visual_updates.fetch_add(1, Relaxed);
                }
            }
        }
    }
}
