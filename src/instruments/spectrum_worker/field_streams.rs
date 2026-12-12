//! Stereo Field analyses: one per distinct [`field::Signal`], fanned out to
//! every subscriber's bounded feed as each capture block arrives.
use crate::instruments::stereo_field as field;
use media_core::StereoFrame;
use std::{collections::HashMap, sync::Arc, time::Instant};

#[derive(Default)]
pub(super) struct Fields {
    groups: HashMap<field::Signal, Group>,
}
struct Group {
    analysis: field::Analysis,
    feeds: Vec<(usize, Arc<field::Feed>)>,
}
impl Fields {
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
    pub fn add(&mut self, id: usize, signal: field::Signal, feed: Arc<field::Feed>) {
        self.groups
            .entry(signal)
            .or_insert_with(|| Group {
                analysis: field::Analysis::new(signal),
                feeds: Vec::new(),
            })
            .feeds
            .push((id, feed));
    }
    pub fn remove(&mut self, id: usize) {
        self.groups.retain(|_, g| {
            g.feeds.retain(|(feed, _)| *feed != id);
            !g.feeds.is_empty()
        });
    }
    pub fn observe(
        &mut self,
        frames: &[StereoFrame],
        heard: Instant,
        rate: u32,
        epoch: u64,
        continuity: u64,
    ) {
        for g in self.groups.values_mut() {
            let _timer = diagnostics::Timer::measure(|d| &d.field_us);
            let chunk = g.analysis.process(frames, heard, rate, epoch, continuity);
            for (_, feed) in &g.feeds {
                feed.push(chunk);
            }
        }
    }
}
