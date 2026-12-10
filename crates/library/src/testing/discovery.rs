//! Folder reading and tagged files.

use crate::{cache::Cache, discovery::scan, library::Track};
use std::{path::Path, sync::Arc};

pub fn collect(
    path: &Path,
    recursive: bool,
    cache: Option<&Cache>,
) -> (Vec<Arc<Track>>, Vec<String>) {
    let (tx, rx) = async_channel::unbounded();
    scan(path, recursive, cache, None, &tx);
    drop(tx);
    let mut slots = Vec::new();
    let mut notices = Vec::new();
    while let Ok(batch) = rx.try_recv() {
        notices.extend(batch.notice);
        for (i, t) in batch.rows {
            if i == slots.len() {
                slots.push(t);
            } else {
                slots[i] = t;
            }
        }
    }
    (slots.into_iter().flatten().collect(), notices)
}

pub fn tagged_mix(path: &Path, title: &str, number: u32) {
    use lofty::{
        config::WriteOptions,
        prelude::*,
        tag::{Tag, TagType},
    };
    media_core::fixtures::stereo_wav(path, 32000, 64000);
    let mut tag = Tag::new(TagType::Id3v2);
    tag.set_title(title.into());
    tag.set_artist("Ensemble".into());
    tag.set_album("Harbor".into());
    tag.set_disk(number);
    tag.set_track(1);
    tag.save_to_path(path, WriteOptions::default()).unwrap();
}

pub fn sheet_text(title: &str, declared: &str) -> String {
    format!(
        "PERFORMER Ensemble\nTITLE \"{title}\"\nFILE \"{declared}\" WAVE\nTRACK 01 AUDIO\nTITLE First\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nTITLE Second\nINDEX 01 00:01:00"
    )
}
