//! A collection scan admits independently verified programs as it walks. Whole-file
//! Tracks wait for the walk's CUE claims and stay out of unresolved program scopes.
//! A completed inventory owns missing-file and one-to-one relocation decisions.
#[cfg(windows)]
mod journal;
mod publication;

use super::{DiscId, RootId, Store, now, path_key};
use crate::{
    cache::{Cache, Stamp},
    library::{self, Track},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use super::identity::{Evidence, Revision};

const AUDIO: i64 = 0;
const SHEET: i64 = 1;
/// Tracks written per transaction, so browsing and user actions never wait
/// long for the indexer's write lock.
const CHUNK: usize = 1000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub tracks: usize,
    pub added: usize,
    pub missing: usize,
    pub relocated: usize,
    pub relocated_folders: Vec<PathBuf>,
    pub ambiguous: usize,
    /// False when part of the collection could not be read; nothing under
    /// those folders was marked missing.
    pub complete: bool,
}

#[derive(Clone, Debug)]
pub enum Progress {
    Walking,
    Publishing(ScanCounts),
    /// The collection is browsable; headers are still being read.
    Indexed(Summary),
    Reading {
        done: usize,
        total: usize,
    },
}

pub use publication::ScanCounts;

struct FileInfo {
    header: Option<ObservedHeader>,
    path: PathBuf,
    key: String,
    name: String,
    kind: i64,
    size: i64,
    modified: i64,
    evidence: Evidence,
    container: [u8; 32],
    audio_scheme: String,
    audio: [u8; 32],
    /// The collection whose folder contains the file.
    owner: Option<RootId>,
}
struct ObservedHeader {
    tags_complete: bool,
    track: Track,
    revision: crate::cache::Revision,
    rate: u32,
    frames: u64,
}

impl ObservedHeader {
    fn read(
        path: &Path,
        file: std::fs::File,
        alive: &dyn Fn() -> bool,
    ) -> std::io::Result<Option<Self>> {
        use std::io::ErrorKind;
        match Self::probe(path, file, alive) {
            Ok(header) => Ok(Some(header)),
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::InvalidData | ErrorKind::Unsupported | ErrorKind::UnexpectedEof
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn probe(path: &Path, file: std::fs::File, alive: &dyn Fn() -> bool) -> std::io::Result<Self> {
        // A non-Windows verified reader may be a snapshot. Fingerprint the
        // locator whose tags will be enriched, then revalidate the binding.
        let revision = crate::cache::Revision::read(path)
            .ok_or_else(|| std::io::Error::other("Source revision unavailable"))?;
        let source = media_core::MediaSource::from_file_while(file, alive)?;
        let stream = source.default_stream_id();
        let mut reader = source.select_with_cache(stream, None, alive)?;
        let rate = reader.sample_rate();
        let frames = reader.require_length_while(alive)?;
        if reader.next_block_while(alive)?.is_none() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Empty audio stream",
            ));
        }
        let mut track = Track::file(path.to_owned());
        let tags_complete = track.read_tags_while(alive).ok() == Some(library::TagRead::Complete);
        Ok(Self {
            tags_complete,
            track,
            revision,
            rate,
            frames,
        })
    }

    fn contains(&self, t: &Track) -> bool {
        let (start, end) = t
            .cue
            .as_ref()
            .map_or((0, None), |d| (d.start_tick, d.end_tick));
        let frame = |tick| crate::playback_reader::cue_tick_frame(tick, self.rate) as u64;
        let end = end.map_or(self.frames, frame);
        frame(start) < end && end <= self.frames
    }
}

impl FileInfo {
    fn audio(path: &Path, root: Option<(&str, RootId)>, alive: &dyn Fn() -> bool) -> Option<Self> {
        let binding = media_core::VerifiedSource::open_while(path, alive).ok()?;
        Self::from_verified(path, &binding, AUDIO, root, alive)
    }

    fn from_verified(
        path: &Path,
        binding: &media_core::VerifiedSource,
        kind: i64,
        root: Option<(&str, RootId)>,
        alive: &dyn Fn() -> bool,
    ) -> Option<Self> {
        let stamp = Stamp::read(path)?;
        path.to_str()?;
        let key = path_key(path);
        let owner = root.and_then(|(prefix, id)| inside(prefix, &key).then_some(id));
        let evidence = Evidence::read(path, kind == SHEET, &stamp)?;
        let header = if kind == AUDIO && root.is_some() {
            ObservedHeader::read(path, binding.reader().ok()?, alive).ok()?
        } else {
            None
        };
        binding.revalidate_while(alive).ok()?;
        Some(Self {
            header,
            evidence,
            container: *binding.revision().as_bytes(),
            audio_scheme: binding.audio_revision().scheme().to_owned(),
            audio: *binding.audio_revision().as_bytes(),
            name: library::folder_name(path),
            path: path.to_owned(),
            key,
            kind,
            size: stamp.bytes,
            modified: stamp.modified,
            owner,
        })
    }
}

type ScanCache<'a> = Option<(&'a Connection, &'a Cache, ScanMode)>;

enum SheetAudio {
    Verified(media_core::VerifiedSource),
    #[cfg(windows)]
    Journal(Box<FileInfo>, std::fs::File),
}

fn open_sheet(path: &Path, alive: &dyn Fn() -> bool) -> Result<media_core::VerifiedSource> {
    ensure!(
        std::fs::metadata(path)?.len() <= crate::cue::MAX_SHEET_BYTES,
        "Sheet exceeds 1 MiB"
    );
    Ok(media_core::VerifiedSource::open_while(path, alive)?)
}

fn read_sheet(
    reader: &mut crate::cue::SheetReader<'_>,
    path: &Path,
    source: &media_core::VerifiedSource,
    owner: Option<(&str, RootId)>,
    files: &mut HashMap<PathBuf, FileInfo>,
    scan: ScanCache<'_>,
    alive: &dyn Fn() -> bool,
) -> Result<(crate::cue::SheetProgram, FileInfo)> {
    // Keep an exceptional filename recovery tied to the exact audio whose
    // recording tags and selected timeline corroborated the association.
    let mut candidate = None;
    #[cfg(not(windows))]
    let _ = scan;
    let program = reader.read_from(
        path,
        source.reader()?,
        |path| {
            #[cfg(windows)]
            if let Some((db, cache, ScanMode::Discover)) = scan
                && let Some((info, pin)) = journal::cached(db, cache, path, owner)
            {
                let input = pin.try_clone()?;
                candidate = Some((path.to_owned(), SheetAudio::Journal(Box::new(info), pin)));
                return Ok(input);
            }
            let pin = media_core::VerifiedSource::open_while(path, alive)?;
            let input = pin.reader()?;
            candidate = Some((path.to_owned(), SheetAudio::Verified(pin)));
            Ok(input)
        },
        alive,
    )?;
    if let Some((path, pin)) = candidate
        && program.tracks.first().is_some_and(|t| t.source == path)
    {
        let info = match pin {
            SheetAudio::Verified(pin) => {
                let info = FileInfo::from_verified(&path, &pin, AUDIO, owner, alive)
                    .context("The recovered CUE audio file changed during verification")?;
                #[cfg(windows)]
                if let Some((_, cache, _)) = scan {
                    journal::remember(cache, &info, &pin);
                }
                info
            }
            #[cfg(windows)]
            SheetAudio::Journal(info, pin) => {
                ensure!(
                    journal::same_locator(&pin, &path),
                    "The recovered CUE audio file moved during verification"
                );
                let mut info = *info;
                info.header = ObservedHeader::read(&path, pin, alive)?;
                info
            }
        };
        ensure!(
            files
                .get(&path)
                .is_none_or(|old| old.container == info.container),
            "The recovered CUE audio file changed during this scan"
        );
        files.insert(path, info);
    }
    let info = FileInfo::from_verified(path, source, SHEET, owner, alive)
        .with_context(|| format!("CUE observation changed at {}", path.display()))?;
    Ok((program, info))
}

fn inside(folder: &str, key: &str) -> bool {
    key.strip_prefix(folder)
        .is_some_and(|rest| rest.starts_with(['\\', '/']) || folder.ends_with(['\\', '/']))
}

/// One anchor and the tracks it anchors, in program order.
#[derive(Clone)]
struct Group {
    anchor: PathBuf,
    sheet: bool,
    tracks: Vec<Arc<Track>>,
}
fn groups(tracks: Vec<Arc<Track>>) -> Vec<Group> {
    let mut at = HashMap::new();
    let mut out: Vec<Group> = vec![];
    for t in tracks {
        let (anchor, sheet) = match &t.cue {
            Some(d) => (d.sheet.clone(), true),
            None => (t.source.clone(), false),
        };
        let i = *at.entry(anchor.clone()).or_insert_with(|| {
            out.push(Group {
                anchor,
                sheet,
                tracks: vec![],
            });
            out.len() - 1
        });
        out[i].tracks.push(t);
    }
    out
}

/// The part code of each track in a program: 0 for a whole file, the
/// chapter number, or minus the number of the chapter its pre-track audio precedes.
fn parts(group: &Group) -> Vec<i64> {
    let t = &group.tracks;
    (0..t.len())
        .map(|i| match &t[i].cue {
            None => 0,
            Some(d) if d.number > 0 => i64::from(d.number),
            Some(_) => -t[i + 1..]
                .iter()
                .find_map(|n| n.cue.as_ref().map(|d| i64::from(d.number)))
                .unwrap_or(100),
        })
        .collect()
}

/// A file the library knows that this scan did not find.
struct Missing {
    id: i64,
    kind: i64,
    size: i64,
    modified: i64,
    name: String,
    path: PathBuf,
    volume: Option<i64>,
    index: Option<i64>,
    digest: Option<i64>,
    sample: Option<i64>,
}
impl Missing {
    // A content sample identifies possible copies, never a relocation on its own.
    fn plausible(&self, new: &FileInfo, e: &Evidence) -> bool {
        self.kind == new.kind
            && self.size == new.size
            && self.digest == Some(e.digest)
            && (self.modified == new.modified || self.name.eq_ignore_ascii_case(&new.name))
    }

    fn verified(&self, new: &FileInfo, e: &Evidence) -> bool {
        e.volume.is_some()
            && e.index.is_some_and(|id| id != 0)
            && (self.volume, self.index) == (e.volume, e.index)
            && self.sample == Some(e.sample)
            && self.modified == new.modified
            && self.plausible(new, e)
    }
}

fn scan_transaction<'db>(
    db: &'db Connection,
    root: RootId,
    generation: i64,
    alive: &dyn Fn() -> bool,
) -> Result<Transaction<'db>> {
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    let current: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM roots WHERE id = ?1 AND generation = ?2)",
        params![root, generation],
        |row| row.get(0),
    )?;
    if !current || !alive() {
        return Err(super::worker::Canceled.into());
    }
    Ok(tx)
}

/// Indexes a registered collection. `alive` turning false cancels the scan;
/// a canceled or partly unreadable scan never marks anything missing.
#[cfg(any(test, feature = "test-support"))]
pub fn index_root(
    store: &mut Store,
    root: RootId,
    cache: Option<&Cache>,
    alive: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Summary> {
    scan_root(store, root, cache, ScanMode::Verify, alive, progress)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ScanMode {
    Discover,
    Verify,
}

pub fn scan_root(
    store: &mut Store,
    root: RootId,
    cache: Option<&Cache>,
    mode: ScanMode,
    alive: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Summary> {
    index_from_walk(store, root, cache, mode, alive, progress, walk)
}

fn index_from_walk(
    store: &mut Store,
    root: RootId,
    cache: Option<&Cache>,
    mode: ScanMode,
    alive: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(Progress),
    discover: impl FnOnce(
        &Path,
        Option<(&str, RootId)>,
        &dyn Fn() -> bool,
        ScanCache<'_>,
        &mut publication::Publication<'_>,
    ) -> Result<Found>,
) -> Result<Summary> {
    let db = &store.db;
    let (path, root_key): (String, String) = db
        .query_row(
            "SELECT path, path_key FROM roots WHERE id = ?1",
            [root],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .context("The collection is no longer registered")?;
    let path = PathBuf::from(path);
    ensure!(path.is_dir(), "{} is not available", path.display());
    let generation: i64 = db.query_row(
        "UPDATE roots SET generation = ?2 WHERE id = ?1 RETURNING generation",
        params![root, fastrand::i64(1..i64::MAX)],
        |r| r.get(0),
    )?;
    progress(Progress::Walking);
    let owner = Some((root_key.as_str(), root));
    let before: i64 = db.query_row("SELECT count(*) FROM tracks", [], |r| r.get(0))?;
    let mut publication = publication::Publication::new(
        db, root, generation, cache, mode, &root_key, alive, progress,
    )?;
    let mut found = discover(
        &path,
        owner,
        alive,
        cache.map(|c| (db, c, mode)),
        &mut publication,
    )?;
    let groups = groups(found.tracks);
    if found.gaps.is_empty() && !found.verification_failed {
        publication.inventory(&groups);
    }
    for group in &groups {
        if group.sheet || !found.gaps.may_claim(&group.anchor) {
            publication.observe(
                group,
                &mut found.observations,
                &mut found.verification_failed,
            )?;
        }
    }
    let published = publication.finish(&found.observations)?;
    let referenced: HashSet<_> = groups
        .iter()
        .flat_map(|g| std::iter::once(&g.anchor).chain(g.tracks.iter().map(|t| &t.source)))
        .collect();
    found.observations.retain(|p, _| referenced.contains(p));
    let by_path = found
        .observations
        .iter()
        .map(|(p, f)| (p.clone(), f.key.clone()))
        .collect::<HashMap<_, _>>();
    let files = found
        .observations
        .into_values()
        .map(|f| (f.key.clone(), f))
        .collect::<HashMap<_, _>>();

    let complete = found.gaps.is_empty() && !found.verification_failed;
    // Known paths, and the collection's files this walk did not find.
    let mut known = HashSet::new();
    {
        let mut find = db.prepare_cached("SELECT id FROM files WHERE path_key = ?1")?;
        for key in files.keys() {
            if find.exists([key])? {
                known.insert(key.clone());
            }
        }
    }
    let mut missing: HashMap<(i64, i64), Vec<Missing>> = HashMap::new();
    {
        let mut stmt = db.prepare(
            "SELECT id, kind, size, modified, name, volume, file_index, digest, path_key, path, sample
             FROM files WHERE root_id = ?1 AND present = 1",
        )?;
        let rows = stmt.query_map([root], |r| {
            Ok((
                Missing {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    size: r.get(2)?,
                    modified: r.get(3)?,
                    name: r.get(4)?,
                    volume: r.get(5)?,
                    index: r.get(6)?,
                    digest: r.get(7)?,
                    sample: r.get(10)?,
                    path: PathBuf::from(r.get::<_, String>(9)?),
                },
                r.get::<_, String>(8)?,
            ))
        })?;
        for row in rows {
            let (m, key) = row?;
            if !files.contains_key(&key) {
                missing.entry((m.kind, m.size)).or_default().push(m);
            }
        }
    }

    // Verified relocation: a one-to-one match between a new path and a file
    // the library can no longer find, here or anywhere else.
    let mut relocated = HashMap::new();
    let mut ambiguous = 0;
    if complete {
        let mut elsewhere = db.prepare_cached(
            "SELECT id, kind, size, modified, name, volume, file_index, digest, path, sample
             FROM files WHERE present = 0 AND path_key IS NOT NULL AND kind = ?1 AND size = ?2
             UNION ALL
             SELECT id, kind, size, modified, name, volume, file_index, digest, path, sample
             FROM files WHERE root_id IS NULL AND present = 1 AND kind = ?1 AND size = ?2",
        )?;
        let mut matches = Vec::new();
        let mut claims: HashMap<i64, usize> = HashMap::new();
        for (key, info) in files.iter().filter(|(k, _)| !known.contains(*k)) {
            let candidates: Vec<Missing> = elsewhere
                .query_map(params![info.kind, info.size], |r| {
                    Ok(Missing {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        size: r.get(2)?,
                        modified: r.get(3)?,
                        name: r.get(4)?,
                        volume: r.get(5)?,
                        index: r.get(6)?,
                        digest: r.get(7)?,
                        sample: r.get(9)?,
                        path: PathBuf::from(r.get::<_, String>(8)?),
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            let local = missing.get(&(info.kind, info.size)).into_iter().flatten();
            let candidates: Vec<&Missing> = local.chain(candidates.iter()).collect();
            if candidates.is_empty() {
                continue;
            }
            let e = &info.evidence;
            let hits: Vec<_> = candidates
                .iter()
                .copied()
                .filter(|c| c.plausible(info, e) && matches!(c.path.try_exists(), Ok(false)))
                .collect();
            for hit in &hits {
                *claims.entry(hit.id).or_default() += 1;
            }
            match hits.as_slice() {
                [] => {}
                [old] => {
                    let verified = old.verified(info, e)
                        && db
                            .prepare_cached(
                                "SELECT 1 FROM files WHERE id=? AND verified_container=?",
                            )?
                            .exists(params![old.id, info.container])?;
                    matches.push((key.clone(), old.id, old.path.clone(), e.clone(), verified));
                }
                _ => ambiguous += 1,
            }
        }
        for (key, old, old_path, e, verified) in matches {
            if verified && claims[&old] == 1 {
                relocated.insert(key, (old, old_path, e));
            } else {
                ambiguous += 1;
            }
        }
    }

    // Write in chunks. Relocations first, so their tracks keep identities.
    {
        let tx = scan_transaction(db, root, generation, alive)?;
        for (key, (old, _, e)) in &relocated {
            let f = &files[key];
            tx.execute(
                "UPDATE files SET path = ?2, path_key = ?3, name = ?4, root_id = coalesce(?5, root_id),
                    size = ?6, modified = ?7, volume = ?8, file_index = ?9, digest = ?10,
                    tagged = NULL,
                    present = 1, seen = ?11 WHERE id = ?1",
                params![
                    old,
                    f.path.to_str(),
                    f.key,
                    f.name,
                    f.owner,
                    f.size,
                    f.modified,
                    e.volume,
                    e.index,
                    e.digest,
                    generation
                ],
            )?;
        }
        tx.commit()?;
    }
    let mut pending = groups
        .iter()
        .filter(|g| complete && !published.contains(&g.anchor))
        .peekable();
    while pending.peek().is_some() {
        if !alive() {
            return Err(super::worker::Canceled.into());
        }
        let mut prepared = Vec::new();
        let mut count = 0;
        while count < CHUNK
            && let Some(g) = pending.next()
        {
            let Some(anchor) = by_path.get(&g.anchor).and_then(|k| files.get(k)) else {
                continue;
            };
            let tracks = g
                .tracks
                .iter()
                .map(|t| enriched(db, t, by_path.get(&t.source).and_then(|k| files.get(k))))
                .collect::<Result<Vec<_>>>()?;
            count += g.tracks.len();
            prepared.push((g, tracks, anchor));
        }
        let tx = scan_transaction(db, root, generation, alive)?;
        for (g, tracks, anchor) in prepared {
            write_group(
                &tx,
                g,
                &tracks,
                anchor,
                &|p| by_path.get(p).and_then(|k| files.get(k)),
                generation,
            )?;
        }
        tx.commit()?;
    }

    // Missing files and tracks, unless their folder or sheet was unreadable.
    let mut newly_missing = 0;
    {
        let tx = scan_transaction(db, root, generation, alive)?;
        if complete {
            tx.execute(
                "UPDATE files SET present=0 WHERE root_id=? AND present=1 AND seen<>?",
                params![root, generation],
            )?;
            newly_missing = tx.execute(
                "UPDATE tracks SET present=0 WHERE root_id=? AND present=1 AND seen<>?",
                params![root, generation],
            )?;
            tx.execute("DELETE FROM discs WHERE id NOT IN (SELECT disc_id FROM tracks WHERE disc_id IS NOT NULL)",[])?;
            tx.execute(
                "UPDATE roots SET scanned_at=?2 WHERE id=?1",
                params![root, now()],
            )?;
        }
        // A collection can disconnect after enumeration. Roll back the missing
        // transitions and keep the last completed reconciliation in that case.
        ensure!(path.is_dir(), "{} is not available", path.display());
        tx.commit()?;
    }
    let after: i64 = db.query_row("SELECT count(*) FROM tracks", [], |r| r.get(0))?;
    let summary = Summary {
        tracks: db.query_row(
            "SELECT count(*) FROM tracks WHERE root_id=? AND present",
            [root],
            |r| r.get::<_, i64>(0),
        )? as usize,
        added: (after - before).max(0) as usize,
        missing: newly_missing,
        relocated: relocated.len(),
        relocated_folders: relocated
            .iter()
            .flat_map(|(key, (_, from, _))| [from.parent(), files[key].path.parent()])
            .flatten()
            .map(Path::to_owned)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
        ambiguous,
        complete,
    };
    progress(Progress::Indexed(summary.clone()));
    enrich(db, root, generation, cache, &files, alive, progress)?;
    let tx = Transaction::new_unchecked(&store.db, TransactionBehavior::Immediate)?;
    let current: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM roots WHERE id=?1 AND generation=?2)",
        params![root, generation],
        |row| row.get(0),
    )?;
    if !current || !alive() {
        return Err(super::worker::Canceled.into());
    }
    if complete {
        Store::refresh_release_index(&tx, root)?;
    }
    super::catalog_owners::reconcile(&tx, root, generation, complete)?;
    store.remember_listening_releases(&tx, root)?;
    tx.commit()?;
    super::optimize(&store.db)?;
    Ok(summary)
}

struct Found {
    tracks: Vec<Arc<Track>>,
    observations: HashMap<PathBuf, FileInfo>,
    gaps: InventoryGaps,
    verification_failed: bool,
}

#[derive(Default)]
struct InventoryGaps {
    // These folders could not be fully listed or contain an unresolved sheet
    // which might need local filename recovery.
    folders: HashSet<PathBuf>,
    // A readable FILE line in an otherwise invalid sheet can name a sibling
    // folder's recording, including through an alias.
    references: HashSet<String>,
}

impl InventoryGaps {
    fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.references.is_empty()
    }

    /// True when every FILE resolves and only those recordings need to wait.
    /// A missing or unreadable declaration leaves local recovery ambiguous.
    fn reserve_sheet(
        &mut self,
        sheet: &Path,
        source: &media_core::VerifiedSource,
        alive: &dyn Fn() -> bool,
    ) -> bool {
        let Some(refs) = source
            .reader()
            .ok()
            .and_then(|input| crate::cue::file_references(sheet, input).ok())
        else {
            return false;
        };
        let mut resolved = !refs.is_empty();
        for reference in refs {
            if !alive() {
                return false;
            }
            if let Some(path) = reference {
                self.references.insert(path_key(&path));
                if let Ok(canonical) = path.canonicalize() {
                    self.references.insert(path_key(&canonical));
                    continue;
                }
            }
            resolved = false;
        }
        resolved
    }

    fn may_claim(&self, source: &Path) -> bool {
        source.parent().is_some_and(|p| self.folders.contains(p))
            || (!self.references.is_empty()
                && (self.references.contains(&path_key(source))
                    || source
                        .canonicalize()
                        .map_or(true, |p| self.references.contains(&path_key(&p)))))
    }
}
fn walk(
    root: &Path,
    owner: Option<(&str, RootId)>,
    alive: &dyn Fn() -> bool,
    scan: ScanCache<'_>,
    publication: &mut publication::Publication<'_>,
) -> Result<Found> {
    let observations = std::cell::RefCell::new(HashMap::new());
    let mut error = None;
    let mut unreadable_dirs = Vec::new();
    let mut slots: Vec<Option<Arc<Track>>> = vec![];
    let mut found = Found {
        tracks: vec![],
        observations: HashMap::new(),
        gaps: InventoryGaps::default(),
        verification_failed: false,
    };
    crate::discovery::walk_bounded(
        root,
        true,
        None,
        alive,
        &mut |batch| {
            publication.discovered(batch.media_files);
            let programs = groups(
                batch
                    .rows
                    .iter()
                    .filter_map(|(_, t)| t.as_ref().filter(|t| t.cue.is_some()).cloned())
                    .collect(),
            );
            for group in &programs {
                if !publication.needs_first_program() {
                    break;
                }
                if let Err(e) = publication.observe(
                    group,
                    &mut observations.borrow_mut(),
                    &mut found.verification_failed,
                ) {
                    error = Some(e);
                    return false;
                }
            }
            for (i, t) in batch.rows {
                if i == slots.len() {
                    slots.push(t);
                } else {
                    slots[i] = t;
                }
            }
            unreadable_dirs.extend(batch.incomplete);
            true
        },
        &mut |dir| {
            let mut reader = crate::cue::SheetReader::new(dir);
            let mut reserved = HashSet::new();
            let folder = library::browse_with(dir, alive, |sheet| {
                let source = open_sheet(sheet, alive)?;
                let (program, info) = read_sheet(
                    &mut reader,
                    sheet,
                    &source,
                    owner,
                    &mut observations.borrow_mut(),
                    scan,
                    alive,
                )
                .inspect_err(|_| {
                    if alive() && found.gaps.reserve_sheet(sheet, &source, alive) {
                        reserved.insert(sheet.to_owned());
                    }
                })?;
                observations.borrow_mut().insert(sheet.to_owned(), info);
                Ok(program)
            })?;
            if folder
                .failed_sheets
                .iter()
                .any(|sheet| !reserved.contains(sheet))
            {
                found.gaps.folders.insert(dir.to_owned());
            }
            Ok(folder)
        },
    )
    .ok_or_else(|| error.unwrap_or_else(|| super::Canceled.into()))?;
    found.observations = observations.into_inner();
    found.gaps.folders.extend(unreadable_dirs);
    found.tracks = slots.into_iter().flatten().collect();
    Ok(found)
}

/// The best metadata available without reading the file: cached tags for
/// its current revision, or what the library recorded for an unchanged file.
fn enriched(db: &Connection, t: &Arc<Track>, source: Option<&FileInfo>) -> Result<Arc<Track>> {
    let Some(source) = source else {
        return Ok(t.clone());
    };
    if let Some(header) = source.header.as_ref().filter(|h| h.tags_complete) {
        if t.cue.is_none() {
            return Ok(Arc::new(header.track.clone()));
        }
        let mut chapter = (**t).clone();
        chapter
            .detected_format
            .clone_from(&header.track.detected_format);
        if let Some(cue) = &chapter.cue
            && cue.end_tick.is_none()
        {
            chapter.duration = Some(
                (header.frames as f64 / f64::from(header.rate) - cue.start_tick as f64 / 75.)
                    .max(0.),
            );
        }
        return Ok(Arc::new(chapter));
    }
    if t.cue.is_some() {
        return Ok(t.clone());
    }
    let recorded = db
        .prepare_cached(
            "SELECT t.title, t.artist, t.album, t.number, t.disc_number, t.year, t.duration, credit.name, t.format, performer.tag_values, credit.tag_values
             FROM tracks t JOIN files f ON f.id = t.anchor
             LEFT JOIN artist_credits credit ON credit.id = t.album_artist_credit_id
             LEFT JOIN artist_credits performer ON performer.id=t.performer_credit_id
             WHERE f.path_key = ?1 AND t.part = 0 AND f.tagged = (-?2 - 2) AND f.verified_container = ?3",
        )?
        .query_row(params![source.key, source.modified, source.container], |r| {
            let mut t = (**t).clone();
            t.title = r.get(0)?;
            t.artist = r.get(1)?;
            t.album = r.get(2)?;
            t.number = r.get(3)?;
            t.disc_number = r.get(4)?;
            t.year = r.get(5)?;
            t.duration = r.get(6)?;
            t.album_artist = r.get(7)?;
            t.detected_format = r.get(8)?;
            t.artist_values = super::artist_credits::tag_values(r,9)?;
            t.album_artist_values = super::artist_credits::tag_values(r,10)?;
            Ok(t)
        })
        .optional()?;
    Ok(recorded.map_or_else(|| t.clone(), Arc::new))
}

/// Writes the current source and authored slices in one transaction.
fn write_group<'a>(
    tx: &Connection,
    group: &Group,
    tracks: &[Arc<Track>],
    anchor: &FileInfo,
    file: &dyn Fn(&Path) -> Option<&'a FileInfo>,
    generation: i64,
) -> Result<()> {
    let anchor_id = upsert_file(tx, anchor, generation)?;
    let mut ids = HashMap::from([(anchor.key.as_str(), anchor_id)]);
    let parts = parts(group);
    for (ordinal, (t, part)) in tracks.iter().zip(parts).enumerate() {
        let Some(source) = file(&t.source) else {
            continue;
        };
        let source_id = match ids.entry(source.key.as_str()) {
            std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                *entry.insert(upsert_file(tx, source, generation)?)
            }
        };
        if generation != 0 && !source.header.as_ref().is_some_and(|h| h.contains(t)) {
            continue;
        }
        let album = disc_for(tx, t, group, anchor_id, anchor.owner)?;
        upsert_track(
            tx,
            anchor_id,
            part,
            source_id,
            t,
            ordinal,
            album,
            anchor.owner,
            generation,
        )?;
    }
    Ok(())
}

fn upsert_file(tx: &Connection, f: &FileInfo, generation: i64) -> Result<i64> {
    let e = &f.evidence;
    let existing = tx
        .prepare_cached(
            "SELECT id, size, modified, volume, file_index, digest, sample,
            verified_container = ?4 OR (audio_scheme = ?2 AND verified_audio = ?3)
            FROM files WHERE path_key = ?1",
        )?
        .query_row(params![f.key, f.audio_scheme, f.audio, f.container], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                Revision::columns(r, 1)?,
                r.get::<_, Option<bool>>(7)?,
            ))
        })
        .optional()?;
    if let Some((id, old, equivalent)) = existing
        && f.kind == AUDIO
        // An explicitly converted profile has only the prior logical identity
        // observations until its first scan. Every subsequent scan uses the
        // full audio revision for the selected file format.
        && !equivalent.unwrap_or_else(|| old.matches(f.size, f.modified, e))
    {
        tx.prepare_cached("UPDATE files SET present = 0, path_key = NULL WHERE id = ?1")?
            .execute([id])?;
        tx.prepare_cached("UPDATE tracks SET present = 0 WHERE anchor = ?1 OR source = ?1")?
            .execute([id])?;
    }
    Ok(tx.prepare_cached(
        "INSERT INTO files(path, path_key, name, kind, root_id, size, modified, volume, file_index, digest, sample, present, seen, verified_container, audio_scheme, verified_audio)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 1, ?12, ?13, ?14, ?15)
         ON CONFLICT(path_key) DO UPDATE SET path = excluded.path, name = excluded.name,
            root_id = coalesce(excluded.root_id, root_id), size = excluded.size, modified = excluded.modified,
            volume = excluded.volume, file_index = excluded.file_index, digest = excluded.digest, sample = excluded.sample,
            tagged = CASE WHEN verified_container = excluded.verified_container AND modified = excluded.modified THEN tagged END,
            verified_container=excluded.verified_container, audio_scheme=excluded.audio_scheme, verified_audio=excluded.verified_audio,
            present = 1, seen = CASE WHEN excluded.root_id IS NULL THEN seen ELSE excluded.seen END
         RETURNING id",
    )?.query_row(params![f.path.to_str(), f.key, f.name, f.kind, f.owner, f.size, f.modified,
        e.volume, e.index, e.digest, e.sample, generation, f.container, f.audio_scheme, f.audio], |r| r.get(0))?)
}

/// A CUE program is its own disc. Other files group by folder, album title
/// and disc number, so identical album names never merge editions; files
/// without an album title form one loose disc per folder.
fn disc_for(
    tx: &Connection,
    t: &Track,
    group: &Group,
    anchor_id: i64,
    root: Option<RootId>,
) -> Result<DiscId> {
    let folder = group.anchor.parent().unwrap_or(Path::new(""));
    let (key, title) = if group.sheet {
        let title = if t.album.is_empty() {
            library::name(&group.anchor)
        } else {
            t.album.clone()
        };
        (format!("sheet:{anchor_id}"), title)
    } else {
        let title = if t.album.is_empty() {
            library::folder_name(folder)
        } else {
            t.album.clone()
        };
        (
            format!(
                "dir:{}\u{1}{}\u{1}{}",
                path_key(folder),
                t.album.to_lowercase(),
                t.disc_number.unwrap_or(0)
            ),
            title,
        )
    };
    let sort_key = format!("{}\u{1}{}", path_key(folder), title.to_lowercase());
    Ok(tx
        .prepare_cached(
            "INSERT INTO discs(key, root_id, title, year, folder, sort_key)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(key) DO UPDATE SET root_id = coalesce(excluded.root_id, root_id),
                title = excluded.title, year = excluded.year,
                folder = excluded.folder,
                sort_key = excluded.sort_key
             RETURNING id",
        )?
        .query_row(
            params![key, root, title, t.year, folder.to_string_lossy(), sort_key],
            |r| r.get(0),
        )?)
}

#[expect(
    clippy::too_many_arguments,
    reason = "one row written from its parsed track and the scan's resolved keys"
)]
fn upsert_track(
    tx: &Connection,
    anchor: i64,
    part: i64,
    source: i64,
    t: &Track,
    ordinal: usize,
    disc: DiscId,
    root: Option<RootId>,
    generation: i64,
) -> Result<()> {
    let (first, last) = t.cue.as_ref().map_or((None, None), |d| {
        (Some(d.start_tick as i64), d.end_tick.map(|e| e as i64))
    });
    let credit = super::artist_credits::record_credits(tx, t)?;
    if t.cue.is_some() {
        tx.prepare_cached(
            "UPDATE tracks SET present = 0 WHERE anchor = ?1 AND part = ?2 AND present = 1
             AND (source != ?3 OR start_tick IS NOT ?4 OR end_tick IS NOT ?5)",
        )?
        .execute(params![anchor, part, source, first, last])?;
    }
    // A rescan may discover chapters after the unchanged source was
    // enriched as a whole recording. Reuse its observed end for the new
    // final slice. A zero-length chapter starting beyond EOF cannot supply it.
    tx.prepare_cached(
        "INSERT INTO tracks(anchor, part, source, start_tick, end_tick, root_id, disc_id, ordinal,
            title, artist, album, number, disc_number, year, duration, format,
            title_key, artist_key, album_key, search, present, seen, added_at, album_artist_credit_id, performer_credit_id)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, coalesce(?15,
            (SELECT max(0.0, prior.duration + (coalesce(prior.start_tick, 0) - coalesce(?4, 0)) / 75.0)
             FROM tracks prior JOIN files f ON f.id = prior.source
             WHERE prior.source = ?3 AND f.tagged = (-f.modified - 2) AND ?5 IS NULL
               AND prior.end_tick IS NULL AND (prior.duration > 0 OR prior.start_tick IS NULL)
               AND prior.duration IS NOT NULL LIMIT 1)), coalesce(
            (SELECT prior.format FROM tracks prior JOIN files f ON f.id=prior.source
             WHERE prior.source=?3 AND f.tagged=(-f.modified - 2) LIMIT 1), ?16),
            ?17, ?18, ?19, ?20, 1, ?21, ?22, ?23, ?24)
         ON CONFLICT(anchor, part, source, ifnull(start_tick,-1), ifnull(end_tick,-1)) DO UPDATE SET
            root_id = coalesce(excluded.root_id, root_id), disc_id = excluded.disc_id,
            ordinal = excluded.ordinal, title = excluded.title, artist = excluded.artist,
            album = excluded.album, number = excluded.number, disc_number = excluded.disc_number,
            year = excluded.year, duration = coalesce(excluded.duration, duration),
            format = excluded.format, title_key = excluded.title_key,
            artist_key = excluded.artist_key, album_key = excluded.album_key, album_artist_credit_id = excluded.album_artist_credit_id,
            performer_credit_id = coalesce((SELECT credit FROM track_artist_edits WHERE track=tracks.id AND observed=excluded.performer_credit_id), excluded.performer_credit_id),
            search = excluded.search, present = 1, seen = CASE WHEN excluded.root_id IS NULL THEN seen ELSE excluded.seen END",
    )?
    .execute(params![
        anchor,
        part,
        source,
        first,
        last,
        root,
        disc,
        ordinal as i64,
        t.title,
        t.artist,
        t.album,
        t.display_number(),
        t.disc_number,
        t.year,
        t.duration,
        t.format(),
        t.title.to_lowercase(),
        t.artist.trim().to_lowercase(),
        t.album.to_lowercase(),
        search_text(t),
        generation,
        now(),
        credit.album_artist_credit_id, credit.performer
    ])?;
    Ok(())
}

fn search_text(t: &Track) -> String {
    format!("{}\u{1}{}\u{1}{}", t.title, t.artist, t.album).to_lowercase()
}

/// Current tag evidence uses a versioned transformation of the modification timestamp. Existing
/// rows refresh derived format and duration on their next ordinary scan.
/// Reads tags and durations for the files of this scan
/// that need them.
fn enrich(
    db: &Connection,
    root: RootId,
    generation: i64,
    cache: Option<&Cache>,
    files: &HashMap<String, FileInfo>,
    alive: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(Progress),
) -> Result<()> {
    struct Todo {
        id: i64,
        path: PathBuf,
        size: i64,
        modified: i64,
        container: [u8; 32],
    }
    let todo: Vec<Todo> = db
        .prepare(
            "SELECT id, path, size, modified, verified_container
             FROM files WHERE root_id = ?1 AND present = 1 AND seen = ?2
               AND kind = 0 AND EXISTS(SELECT 1 FROM tracks WHERE source=files.id AND present=1) AND (tagged IS NULL OR tagged != (-modified - 2))
             ORDER BY path_key",
        )?
        .query_map(params![root, generation], |r| {
            Ok(Todo {
                id: r.get(0)?,
                path: PathBuf::from(r.get::<_, String>(1)?),
                size: r.get(2)?,
                modified: r.get(3)?,
                container: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let total = todo.len();
    for (n, chunk) in todo.chunks(64).enumerate() {
        if !alive() {
            return Err(super::worker::Canceled.into());
        }
        let read: Vec<_> = chunk
            .iter()
            .map(|f| {
                let stamp = Stamp {
                    bytes: f.size,
                    modified: f.modified,
                };
                let mut t = Track::file(f.path.clone());
                if !alive() {
                    return None;
                }
                // These tags were read under the original full-content lease.
                // Reuse only for the same catalog revision and observed locator.
                if let Some(header) = files
                    .get(&path_key(&f.path))
                    .filter(|info| info.container == f.container)
                    .and_then(|info| info.header.as_ref())
                    .filter(|h| h.tags_complete)
                {
                    if crate::cache::Revision::read(&f.path).as_ref() != Some(&header.revision) {
                        return None;
                    }
                    if let Some(cache) = cache {
                        let _ = cache.store_tags(&header.track, &header.revision);
                    }
                    return Some(Some(header.track.clone()));
                }
                let pin = media_core::VerifiedSource::open_while(&f.path, alive).ok()?;
                if pin.revision().as_bytes() != &f.container {
                    return None;
                }
                let revision =
                    crate::cache::Revision::read(&f.path).filter(|r| r.stamp == stamp)?;
                let read = t.read_tags_while(alive);
                pin.revalidate_while(alive).ok()?;
                match read {
                    Ok(crate::library::TagRead::Complete) => {
                        if let Some(c) = cache {
                            let _ = c.store_tags(&t, &revision);
                        }
                        Some(Some(t))
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Unsupported => Some(None),
                    _ => None,
                }
            })
            .collect();
        let tx = scan_transaction(db, root, generation, alive)?;
        for (f, tags) in chunk.iter().zip(read) {
            let Some(tags) = tags else { continue };
            let updated = tx.prepare_cached("UPDATE files SET tagged = (-?2 - 2) WHERE id = ?1 AND modified = ?2 AND present = 1 AND size = ?3 AND verified_container = ?4")?
                .execute(params![f.id, f.modified, f.size, f.container])?;
            if updated == 0 {
                continue;
            }
            let Some(mut t) = tags else { continue };
            t.source = f.path.clone();
            tx.prepare_cached("UPDATE tracks SET format = ?2 WHERE source = ?1")?
                .execute(params![f.id, t.format()])?;
            if let Some(seconds) = t.duration {
                tx.prepare_cached(
                    "UPDATE tracks SET duration = max(0.0, ?2 - start_tick / 75.0)
                     WHERE source = ?1 AND start_tick IS NOT NULL AND end_tick IS NULL",
                )?
                .execute(params![f.id, seconds])?;
            }
            let whole: Option<(i64, i64)> = tx
                .prepare_cached("SELECT id, ordinal FROM tracks WHERE anchor = ?1 AND part = 0")?
                .query_row([f.id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            if let Some((id, ordinal)) = whole {
                let group = Group {
                    anchor: f.path.clone(),
                    sheet: false,
                    tracks: vec![],
                };
                let disc = disc_for(&tx, &t, &group, f.id, Some(root))?;
                let credit = super::artist_credits::record_credits(&tx, &t)?;
                tx.prepare_cached(
                    "UPDATE tracks SET title = ?2, artist = ?3, album = ?4, number = ?5,
                        disc_number = ?6, year = ?7, duration = ?8, title_key = ?9,
                        artist_key = ?10, album_key = ?11, search = ?12, disc_id = ?13,
                        ordinal = ?14, album_artist_credit_id = ?15,
                        performer_credit_id = coalesce((SELECT credit FROM track_artist_edits WHERE track=?1 AND observed=?16), ?16)
                     WHERE id = ?1",
                )?
                .execute(params![
                    id,
                    t.title,
                    t.artist,
                    t.album,
                    t.display_number(),
                    t.disc_number,
                    t.year,
                    t.duration,
                    t.title.to_lowercase(),
                    t.artist.trim().to_lowercase(),
                    t.album.to_lowercase(),
                    search_text(&t),
                    disc,
                    ordinal,
                    credit.album_artist_credit_id, credit.performer
                ])?;
            }
        }
        if (n + 1) * 64 >= total {
            tx.execute(
                "DELETE FROM discs WHERE id NOT IN (SELECT disc_id FROM tracks WHERE disc_id IS NOT NULL)",
                [],
            )?;
        }
        tx.commit()?;
        progress(Progress::Reading {
            done: ((n + 1) * 64).min(total),
            total,
        });
    }
    Ok(())
}

/// Gives a track met while browsing an identity outside any collection. A
/// CUE chapter brings its whole program, so every chapter has its own part.
pub(super) fn adopt(
    db: &Connection,
    t: &Track,
    mut touched: impl FnMut(&str),
    alive: &dyn Fn() -> bool,
) -> Result<()> {
    let mut sources = HashMap::new();
    let (program, anchor): (Vec<Arc<Track>>, FileInfo) = match &t.cue {
        None => (
            vec![Arc::new(t.clone())],
            FileInfo::audio(&t.source, None, alive)
                .with_context(|| format!("{} is not available", t.source.display()))?,
        ),
        Some(d) => {
            let mut reader =
                crate::cue::SheetReader::new(d.sheet.parent().unwrap_or(Path::new("")));
            let source = open_sheet(&d.sheet, alive)?;
            let (program, anchor) = read_sheet(
                &mut reader,
                &d.sheet,
                &source,
                None,
                &mut sources,
                None,
                alive,
            )?;
            let tracks = program
                .tracks
                .into_iter()
                .filter(|c| c.source.is_file())
                .map(Arc::new)
                .collect();
            (tracks, anchor)
        }
    };
    let mut groups = groups(program);
    ensure!(groups.len() == 1, "{} could not be read", t.title);
    let group = groups.remove(0);
    for track in &group.tracks {
        ensure!(alive(), super::Canceled);
        if track.source != anchor.path
            && !sources.contains_key(&track.source)
            && let Some(info) = FileInfo::audio(&track.source, None, alive)
        {
            sources.insert(track.source.clone(), info);
        }
    }
    let source = |path: &Path| {
        if path == anchor.path {
            Some(&anchor)
        } else {
            sources.get(path)
        }
    };
    let transaction = db
        .is_autocommit()
        .then(|| Transaction::new_unchecked(db, TransactionBehavior::Immediate))
        .transpose()?;
    let tx = db;
    let tracks = group
        .tracks
        .iter()
        .map(|track| enriched(tx, track, source(&track.source)))
        .collect::<Result<Vec<_>>>()?;
    if group.sheet {
        // Folder edits also reconcile chapters removed from the program.
        tx.execute("UPDATE tracks SET present = 0 WHERE anchor = (SELECT id FROM files WHERE path_key = ?1)", [&anchor.key])?;
    }
    write_group(tx, &group, &tracks, &anchor, &source, 0)?;
    ensure!(alive(), super::Canceled);
    if let Some(tx) = transaction {
        tx.commit()?;
    }
    touched(&anchor.key);
    for source in sources.values() {
        touched(&source.key);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_lost_during_discovery_does_not_hide_unrelated_recordings() -> Result<()> {
        use crate::store::Scope;
        use crate::testing::store::{all, titled};
        use std::fs;

        let temp = tempfile::tempdir()?;
        let music = temp.path().join("music");
        let sheets = music.join("Sheets");
        let singles = music.join("Singles");
        fs::create_dir_all(&sheets)?;
        fs::create_dir(&singles)?;
        media_core::fixtures::stereo_wav(&music.join("intro.wav"), 8000, 8000);
        fs::write(
            music.join("intro.cue"),
            "FILE intro.wav WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00",
        )?;
        media_core::fixtures::stereo_wav(&singles.join("whole.wav"), 8000, 16000);
        fs::write(
            sheets.join("program.cue"),
            "FILE ../Singles/whole.wav WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 00:01:00",
        )?;
        let mut store = Store::memory();
        let root = store.add_root(&music)?;
        let offline = temp.path().join("offline");
        let mut taken_offline = false;
        let partial = index_root(&mut store, root, None, &|| true, &mut |event| {
            if matches!(event, Progress::Publishing(c) if c.available_tracks > 0) && !taken_offline
            {
                // The root listing already scheduled this child. Its actual
                // read_dir will now fail, independently of platform permissions.
                fs::rename(&sheets, &offline).unwrap();
                taken_offline = true;
            }
        })?;
        assert!(taken_offline && !partial.complete);
        assert_eq!(
            (partial.tracks, partial.relocated, partial.missing),
            (2, 0, 0)
        );
        let scope = Scope::Library(Some(root));
        let rows = all(&store, scope);
        let whole = titled(&rows, "whole");
        assert!(whole.available && whole.track.cue.is_none());
        store.set_liked(&[whole.id], true)?;
        assert!(!store.roots()?[0].scanned);
        assert!(
            !store
                .db
                .prepare("SELECT 1 FROM catalog_owners")?
                .exists([])?
        );

        fs::rename(offline, sheets)?;
        let complete = index_root(&mut store, root, None, &|| true, &mut |_| {})?;
        assert!(complete.complete);
        assert_eq!(complete.tracks, 3);
        assert!(all(&store, scope).iter().all(|r| r.track.cue.is_some()));
        let liked = all(&store, Scope::Liked);
        assert_eq!(liked.len(), 1);
        assert_eq!(liked[0].id, whole.id);
        assert!(!liked[0].available && liked[0].track.cue.is_none());
        Ok(())
    }

    #[test]
    fn loose_files_publish_after_enumeration_before_the_other_source_is_verified() -> Result<()> {
        use crate::{store::Scope, testing::store::all};

        let temp = tempfile::tempdir()?;
        let music = temp.path().join("music");
        std::fs::create_dir(&music)?;
        std::fs::write(
            music.join("01.mp3"),
            include_bytes!("../../../media_core/tests/fixtures/headerless.mp3"),
        )?;
        std::fs::write(
            music.join("02.flac"),
            include_bytes!("../../../media_core/tests/fixtures/impulses.flac"),
        )?;
        let db = temp.path().join(crate::schema::FILE_NAME);
        let mut store = Store::open(&db)?;
        let foreground = Store::open(&db)?;
        let root = store.add_root(&music)?;
        let mut first = None;
        let summary = index_root(&mut store, root, None, &|| true, &mut |event| {
            if let Progress::Publishing(counts) = event
                && counts.available_tracks > 0
                && first.is_none()
            {
                let rows = all(&foreground, Scope::Library(Some(root)));
                assert_eq!(rows.len(), 1);
                let mut playback =
                    crate::playback_reader::PlaybackReader::open(&rows[0].track, None).unwrap();
                assert!(!playback.decode().unwrap().is_empty());
                first = Some((counts.discovered_files, counts.verified_sources));
            }
        })?;
        assert_eq!(first, Some((2, 1)));
        assert!(summary.complete);
        assert_eq!(summary.tracks, 2);
        Ok(())
    }

    #[test]
    fn published_program_can_play_and_keep_personal_edits_through_cancel_and_restart() -> Result<()>
    {
        use crate::store::Scope;
        use crate::testing::store::{all, releases};
        use std::cell::Cell;
        let temp = tempfile::tempdir()?;
        let music = temp.path().join("music");
        releases(&music);
        let db = temp.path().join(crate::schema::FILE_NAME);
        let mut writer = Store::open(&db)?;
        let mut foreground = Store::open(&db)?;
        let root = writer.add_root(&music)?;
        let live = Cell::new(true);
        let mut chosen = None;
        let scan = index_root(&mut writer, root, None, &|| live.get(), &mut |event| {
            if let Progress::Publishing(counts) = event
                && counts.available_tracks > 0
            {
                let rows = all(&foreground, Scope::Library(Some(root)));
                assert_eq!(rows.len(), 2);
                assert_eq!(counts.indexed_tracks, rows.len());
                assert_eq!(counts.verified_sources, 1);
                assert!(!foreground.roots().unwrap()[0].scanned);
                assert!(
                    !foreground
                        .db
                        .prepare("SELECT 1 FROM release_discs")
                        .unwrap()
                        .exists([])
                        .unwrap()
                );
                let row = &rows[0];
                let end = row.track.cue.as_ref().unwrap().end_tick;
                let mut reader =
                    crate::playback_reader::PlaybackReader::open(&row.track, end).unwrap();
                assert!(!reader.decode().unwrap().is_empty());
                foreground.set_liked(&[row.id], true).unwrap();
                foreground.set_rating(&[row.id], 5).unwrap();
                let playlist = foreground
                    .create_playlist("Keep", &[row.id, row.id])
                    .unwrap();
                chosen = Some((row.id, playlist));
                live.set(false);
            }
        });
        assert!(super::super::is_canceled(&scan.unwrap_err()));
        let (id, playlist) = chosen.unwrap();
        drop(writer);
        let mut restarted = Store::open(&db)?;
        let summary = index_root(&mut restarted, root, None, &|| true, &mut |_| {})?;
        assert!(summary.complete);
        assert_eq!(summary.tracks, 10);
        assert_eq!(all(&restarted, Scope::Liked)[0].id, id);
        assert!(
            all(&restarted, Scope::Playlist(playlist))
                .iter()
                .all(|row| row.id == id && row.available)
        );
        assert_eq!(restarted.marks_for(&[id])?[0].2.rating, 5);
        Ok(())
    }

    #[test]
    fn progressive_release_membership_matches_the_final_reconciliation() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let music = temp.path().join("music");
        crate::testing::store::releases(&music);
        let db = temp.path().join(crate::schema::FILE_NAME);
        let mut writer = Store::open(&db)?;
        let foreground = Store::open(&db)?;
        let root = writer.add_root(&music)?;
        let observed = || -> Result<Vec<(DiscId, DiscId)>> {
            let mut query = foreground.db.prepare(
                "SELECT d.id,coalesce(m.first_id,d.id) FROM discs d
                 LEFT JOIN release_discs m ON m.disc_id=d.id WHERE d.is_release ORDER BY d.id",
            )?;
            Ok(query
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?)
        };
        let mut snapshots = Vec::new();
        index_root(&mut writer, root, None, &|| true, &mut |event| {
            if matches!(event, Progress::Publishing(_)) {
                snapshots.push(observed().unwrap());
            }
        })?;
        let complete = observed()?;
        assert_eq!(complete.len(), 5);
        assert_eq!(
            complete
                .iter()
                .map(|(_, head)| head)
                .collect::<HashSet<_>>()
                .len(),
            3
        );
        assert!(snapshots.first().unwrap().is_empty());
        assert_eq!(snapshots.last(), Some(&complete));
        for snapshot in snapshots {
            for &(disc, head) in &snapshot {
                assert!(complete.contains(&(disc, head)));
                assert_eq!(
                    snapshot.iter().filter(|(_, h)| *h == head).count(),
                    complete.iter().filter(|(_, h)| *h == head).count()
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_verified_container_and_an_authored_title_do_not_prove_a_playable_slice() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let music = temp.path().join("music");
        std::fs::create_dir(&music)?;
        std::fs::write(music.join("invalid.flac"), b"not an audio stream")?;
        media_core::fixtures::stereo_wav(&music.join("disc.wav"), 8000, 8000);
        std::fs::write(
            music.join("disc.cue"),
            "FILE disc.wav WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 00:00:40\nTRACK 03 AUDIO\nINDEX 01 00:02:00\n",
        )?;
        let mut store = Store::memory();
        let root = store.add_root(&music)?;
        let scanned = index_root(&mut store, root, None, &|| true, &mut |_| {})?;
        let rows = crate::testing::store::all(&store, super::super::Scope::Library(Some(root)));
        assert_eq!((scanned.tracks, rows.len()), (1, 1));
        assert_eq!(rows[0].track.cue.as_ref().unwrap().end_tick, Some(40));
        Ok(())
    }

    #[test]
    fn disconnect_before_reconciliation_keeps_the_saved_collection() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("music");
        std::fs::create_dir(&folder)?;
        media_core::fixtures::stereo_wav(&folder.join("track.wav"), 32000, 64000);
        let mut store = Store::open(&temp.path().join("profile").join(crate::schema::FILE_NAME))?;
        let root = store.add_root(&folder)?;
        index_root(&mut store, root, None, &|| true, &mut |_| {})?;
        let result = index_from_walk(
            &mut store,
            root,
            None,
            ScanMode::Discover,
            &|| true,
            &mut |_| {},
            |dir, owner, alive, cache, publication| {
                let mut found = walk(dir, owner, alive, cache, publication)?;
                std::fs::rename(dir, temp.path().join("disconnected")).unwrap();
                found.tracks.clear();
                Ok(found)
            },
        );
        assert!(result.is_err());
        assert!(
            store
                .db
                .prepare("SELECT 1 FROM tracks WHERE present")?
                .exists([])?
        );
        Ok(())
    }

    #[test]
    fn stale_reference_records_the_audio_that_corroborated_the_sheet() -> Result<()> {
        use lofty::{
            config::WriteOptions,
            prelude::*,
            tag::{Tag, TagType},
        };
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("music");
        std::fs::create_dir(&folder)?;
        let audio = folder.join("harbor_mix.wav");
        media_core::fixtures::stereo_wav(&audio, 32000, 64000);
        let mut tags = Tag::new(TagType::Id3v2);
        tags.set_title("Harbor Mix".into());
        tags.save_to_path(&audio, WriteOptions::default())?;
        let original = media_core::VerifiedSource::open(&audio)?.revision();
        let sheet = folder.join("harbor_mix.cue");
        std::fs::write(
            &sheet,
            "TITLE \"Harbor Mix\"\nFILE \"Harbor - Mix.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n",
        )?;
        let mut store = Store::open(&temp.path().join("profile").join(crate::schema::FILE_NAME))?;
        let root = store.add_root(&folder)?;
        index_from_walk(
            &mut store,
            root,
            None,
            ScanMode::Verify,
            &|| true,
            &mut |_| {},
            |dir, owner, alive, cache, publication| {
                let found = walk(dir, owner, alive, cache, publication)?;
                // Same path, different timeline and no corroborating title.
                media_core::fixtures::stereo_wav(&audio, 32000, 32000);
                Ok(found)
            },
        )?;
        let actual:[u8;32]=store.db.query_row("SELECT s.verified_container FROM tracks t JOIN files s ON s.id=t.source WHERE t.present AND t.part=1",[],|r|r.get(0))?;
        assert_eq!(&actual, original.as_bytes());
        assert_ne!(
            original,
            media_core::VerifiedSource::open(&audio)?.revision()
        );
        Ok(())
    }

    #[test]
    fn replacing_sheet_between_walk_and_reconciliation_preserves_the_observed_program() -> Result<()>
    {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("music");
        std::fs::create_dir(&folder)?;
        media_core::fixtures::stereo_wav(&folder.join("image.wav"), 32000, 64000);
        let sheet = folder.join("disc.cue");
        let first = "FILE image.wav WAVE\nTRACK 01 AUDIO\nTITLE one\nINDEX 01 00:00:00\n";
        let second = first.replace("one", "two").replace("00:00:00", "00:00:01");
        std::fs::write(&sheet, first)?;
        let original = media_core::VerifiedSource::open(&sheet)?.revision();
        let mut store = Store::open(&temp.path().join("profile").join(crate::schema::FILE_NAME))?;
        let root = store.add_root(&folder)?;
        index_from_walk(
            &mut store,
            root,
            None,
            ScanMode::Verify,
            &|| true,
            &mut |_| {},
            |dir, owner, alive, cache, publication| {
                let found = walk(dir, owner, alive, cache, publication)?;
                std::fs::write(&sheet, &second).unwrap();
                Ok(found)
            },
        )?;
        let stored = |db: &Connection| -> Result<(String, i64, [u8; 32])> {
            Ok(db.query_row("SELECT t.title,t.start_tick,a.verified_container FROM tracks t JOIN files a ON a.id=t.anchor WHERE t.present AND t.part=1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?)
        };
        assert_eq!(stored(&store.db)?, ("one".into(), 0, *original.as_bytes()));
        let current = media_core::VerifiedSource::open(&sheet)?.revision();
        assert_ne!(original, current);
        index_root(&mut store, root, None, &|| true, &mut |_| {})?;
        assert_eq!(stored(&store.db)?, ("two".into(), 1, *current.as_bytes()));
        Ok(())
    }
}
