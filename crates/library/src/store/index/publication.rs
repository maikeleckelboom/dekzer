//! A scan may publish a new, playable program before it knows the fate of
//! existing identities. Reconciliation handles every program with a possible
//! predecessor, including detached library items.
use super::*;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanCounts {
    pub discovered_files: usize,
    pub verified_sources: usize,
    pub indexed_tracks: usize,
    pub available_tracks: usize,
}

pub(super) struct Publication<'a> {
    db: &'a Connection,
    root: RootId,
    generation: i64,
    cache: Option<&'a Cache>,
    mode: ScanMode,
    prefix: &'a str,
    alive: &'a dyn Fn() -> bool,
    progress: &'a mut dyn FnMut(Progress),
    verified: HashSet<PathBuf>,
    attempted: HashSet<PathBuf>,
    published: HashSet<PathBuf>,
    counts: ScanCounts,
    last: Instant,
    last_available: usize,
    remaining: Option<HashMap<PathBuf, usize>>,
    pending: Vec<Group>,
    pending_rows: usize,
    commit_at: Instant,
    fresh: bool,
}

impl<'a> Publication<'a> {
    #[expect(
        clippy::too_many_arguments,
        reason = "one worker owns the scan and its publication fence"
    )]
    pub fn new(
        db: &'a Connection,
        root: RootId,
        generation: i64,
        cache: Option<&'a Cache>,
        mode: ScanMode,
        prefix: &'a str,
        alive: &'a dyn Fn() -> bool,
        progress: &'a mut dyn FnMut(Progress),
    ) -> Result<Self> {
        let available_tracks = db.query_row(
            "SELECT count(*) FROM tracks WHERE root_id=? AND present",
            [root],
            |r| r.get::<_, i64>(0),
        )? as usize;
        Ok(Self {
            db,
            root,
            generation,
            cache,
            mode,
            prefix,
            alive,
            progress,
            verified: HashSet::new(),
            attempted: HashSet::new(),
            published: HashSet::new(),
            counts: ScanCounts {
                indexed_tracks: available_tracks,
                ..Default::default()
            },
            last: Instant::now(),
            last_available: 0,
            remaining: None,
            pending: Vec::new(),
            pending_rows: 0,
            commit_at: Instant::now(),
            fresh: available_tracks == 0,
        })
    }

    pub fn needs_first_program(&self) -> bool {
        self.counts.indexed_tracks == 0
    }

    pub fn inventory(&mut self, groups: &[Group]) {
        if !self.fresh {
            return;
        }
        let mut outstanding = HashMap::new();
        for group in groups
            .iter()
            .filter(|g| !self.published.contains(&g.anchor))
        {
            for dir in group.anchor.ancestors().skip(1) {
                *outstanding.entry(dir.to_owned()).or_default() += 1;
            }
        }
        self.remaining = Some(outstanding);
    }

    pub fn discovered(&mut self, files: usize) {
        self.counts.discovered_files += files;
        self.report(false);
    }

    pub fn observe(
        &mut self,
        group: &Group,
        observations: &mut HashMap<PathBuf, FileInfo>,
        uncertain: &mut HashSet<String>,
    ) -> Result<()> {
        ensure!((self.alive)(), super::super::Canceled);
        if !self.attempted.insert(group.anchor.clone()) {
            return Ok(());
        }
        let owner = Some((self.prefix, self.root));
        for track in &group.tracks {
            let path = &track.source;
            if !self.verified.insert(path.clone()) {
                continue;
            }
            if !observations.contains_key(path) {
                #[cfg(windows)]
                let info = journal::audio(self.db, self.cache, self.mode, path, owner, self.alive);
                #[cfg(not(windows))]
                let info = {
                    let _ = (self.cache, self.mode);
                    FileInfo::audio(path, owner, self.alive)
                };
                if let Some(info) = info {
                    observations.insert(path.clone(), info);
                } else {
                    uncertain.insert(path_key(path));
                    continue;
                }
            }
            self.counts.verified_sources += 1;
            self.report(false);
        }

        if !observations.contains_key(&group.anchor) {
            return Ok(());
        }
        // A known anchor goes through the final identity reconciliation.
        // Avoid taking a write lock per unchanged group on a warm scan.
        if !self.fresh
            && self
                .db
                .prepare_cached("SELECT 1 FROM files WHERE path_key=?")?
                .exists([&observations[&group.anchor].key])?
        {
            return Ok(());
        }
        if !group.tracks.iter().all(|t| {
            observations
                .get(&t.source)
                .and_then(|f| f.header.as_ref())
                .is_some_and(|h| h.contains(t))
        }) {
            return Ok(());
        }

        self.pending.push(group.clone());
        self.pending_rows += group.tracks.len();
        if self.published.is_empty()
            || self.pending_rows >= 256
            || self.commit_at.elapsed() >= Duration::from_millis(650)
        {
            self.flush(observations)?;
        }
        Ok(())
    }

    fn flush(&mut self, observations: &HashMap<PathBuf, FileInfo>) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let tx = scan_transaction(self.db, self.root, self.generation, self.alive)?;
        let first = self.published.is_empty();
        let mut closed = false;
        for group in self.pending.drain(..) {
            let anchor = &observations[&group.anchor];
            // Recheck under the write lock. A detached personal item may
            // have been adopted while we were reading the recording.
            let paths = std::iter::once(&group.anchor)
                .chain(group.tracks.iter().map(|t| &t.source))
                .collect::<HashSet<_>>();
            let mut possible_predecessor = false;
            for path in paths {
                let f = &observations[path];
                possible_predecessor = tx.prepare_cached(
                    "SELECT 1 FROM files WHERE path_key IS NOT NULL AND (seen<>?1 OR root_id IS NOT ?2)
                     AND (path_key=?3 OR (kind=?4 AND size=?5 AND digest=?6 AND (root_id=?2 OR root_id IS NULL OR present=0))) LIMIT 1"
                )?.exists(params![self.generation,self.root,f.key,f.kind,f.size,f.evidence.digest])?;
                if possible_predecessor {
                    break;
                }
            }
            if possible_predecessor {
                continue;
            }
            let tracks = group
                .tracks
                .iter()
                .map(|t| enriched(&tx, t, observations.get(&t.source)))
                .collect::<Result<Vec<_>>>()?;
            write_group(
                &tx,
                &group,
                &tracks,
                anchor,
                &|p| observations.get(p),
                self.generation,
            )?;
            if let Some(remaining) = &mut self.remaining {
                for dir in group.anchor.ancestors().skip(1) {
                    if let Some(count) = remaining.get_mut(dir) {
                        *count -= 1;
                        if *count == 0 {
                            remaining.remove(dir);
                            closed = true;
                        }
                    }
                }
            }
            self.published.insert(group.anchor);
            self.counts.available_tracks += tracks.len();
            self.counts.indexed_tracks += tracks.len();
        }
        if closed && let Some(remaining) = &self.remaining {
            Store::publish_release_index(&tx, self.root, |folder| {
                let family = if folder
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(release_structure::disc_folder)
                    .is_some()
                {
                    folder.parent().unwrap_or(folder)
                } else {
                    folder
                };
                !remaining.contains_key(family)
            })?;
        }
        tx.commit()?;
        self.commit_at = Instant::now();
        self.pending_rows = 0;
        self.report(first && !self.published.is_empty());
        Ok(())
    }

    fn report(&mut self, first: bool) {
        if first || self.last.elapsed() >= Duration::from_millis(650) {
            (self.progress)(Progress::Publishing(self.counts));
            self.last_available = self.counts.available_tracks;
            self.last = Instant::now();
        }
    }

    pub fn finish(mut self, observations: &HashMap<PathBuf, FileInfo>) -> Result<HashSet<PathBuf>> {
        self.flush(observations)?;
        if self.last_available != self.counts.available_tracks {
            self.report(true);
        }
        Ok(self.published)
    }
}
