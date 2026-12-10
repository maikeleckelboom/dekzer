//! Reproducible workload measurements for the library store.
//!
//! `cargo test --locked --release -p library-core --lib store::workloads -- --ignored --nocapture`
//! builds file-backed synthetic libraries at small, typical and large scale
//! (`DEKZER_WORKLOAD_SCALES`, default `1000,20000,100000`), times the store's
//! browse, sort, search, playlist, listening and write paths, records the
//! statements that dominate each one with their query plans, and reports the
//! store's size by table and index. Set `DEKZER_WORKLOAD_REPORT` to write the
//! report as JSON.
//!
//! The data distribution: albums of 8 to 14 tracks, about one album artist
//! per 40 tracks with a skewed (squared uniform) share of albums, two-word
//! titles from a 64-word vocabulary so a plain word matches about 3% of
//! tracks, one playlist per 200 tracks with 25 entries plus one of 5,000,
//! 5% liked and 10% rated tracks, and two listening occurrences per track
//! over five years. No CUE programs, artwork edits or cue points.
//! Each configuration in [`CONFIGURATIONS`] runs on a copy of the same
//! fixture (`DEKZER_WORKLOAD_CONFIGURATIONS` selects by name). Shelf reads
//! also run as the Music Browser runs them: on a fresh [`Store::reader`] per
//! request, at each page-cache size in [`READER_CACHES`]. SQLite's own
//! memory high-water mark covers every connection in the process.
use super::{
    PlaylistId, Store, TrackId,
    query::{Order, Query, Scope},
    worker::Ticket,
};
use crate::listening::Period;
use rusqlite::{
    params,
    trace::{TraceEvent, TraceEventCodes},
};
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

const WORDS: &str = "amber,anchor,arrow,aurora,autumn,beacon,blossom,breeze,canyon,cascade,cedar,cinder,cloud,comet,coral,crystal,dawn,delta,desert,drift,ember,echo,falcon,feather,fern,field,flame,forest,frost,garden,glacier,harbor,haven,horizon,island,ivory,jade,lagoon,lantern,meadow,mirror,moon,mountain,nebula,ocean,orchid,pebble,prairie,quartz,raven,ridge,river,shadow,silver,sparrow,spring,stone,summit,thunder,valley,velvet,willow,winter,zephyr";

static STATEMENTS: Mutex<Vec<(String, Duration)>> = Mutex::new(Vec::new());

fn record(event: TraceEvent<'_>) {
    if let TraceEvent::Profile(stmt, elapsed) = event {
        STATEMENTS
            .lock()
            .unwrap()
            .push((stmt.sql().into_owned(), elapsed));
    }
}

fn populate(s: &mut Store, n: i64) -> anyhow::Result<()> {
    let tx = s.db.transaction()?;
    tx.execute_batch(&format!(
        "CREATE TEMP TABLE words(i INTEGER PRIMARY KEY, w TEXT NOT NULL);
         INSERT INTO words(w) SELECT value FROM json_each('[\"{}\"]');",
        WORDS.replace(',', "\",\"")
    ))?;
    tx.execute(
        "INSERT INTO roots(id,path,path_key,name,added_at,scanned_at) VALUES(1,'D:\\Music','d:/music','Music',0,0)",
        [],
    )?;
    let artist_credits = (n / 40).max(20);
    tx.execute(
        "WITH RECURSIVE a(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM a WHERE i<?1)
         INSERT INTO artists(id,provisional_key,name) SELECT i,
            lower((SELECT w FROM words WHERE i=1+(a.i*7)%64)||' '||(SELECT w FROM words WHERE i=1+(a.i*13/3)%64)||' '||a.i),
            (SELECT w FROM words WHERE i=1+(a.i*7)%64)||' '||(SELECT w FROM words WHERE i=1+(a.i*13/3)%64)||' '||a.i
         FROM a",
        [artist_credits],
    )?;
    tx.execute_batch("INSERT INTO artist_credits(id,name,name_key,origin) SELECT id,name,provisional_key,'literal' FROM artists; INSERT INTO artist_credit_members SELECT id,0,id,name,'' FROM artists;")?;
    // Discs take 8 to 14 Tracks; album-artist credits follow a squared uniform draw.
    tx.execute_batch(&format!(
        "CREATE TEMP TABLE plan(album INTEGER PRIMARY KEY, first INTEGER, size INTEGER, artist INTEGER);
         WITH RECURSIVE p(album, first, size) AS (
            SELECT 1, 1, 8 + (1*2654435761 % 7)
            UNION ALL SELECT album+1, first+size, 8 + ((album+1)*2654435761 % 7) FROM p WHERE first+size <= {n})
         INSERT INTO plan SELECT album, first, min(size, {n}-first+1),
            1 + CAST({artist_credits} * ((album*40503 % 10007)/10007.0) * ((album*40503 % 10007)/10007.0) AS INTEGER)
         FROM p;
         CREATE TEMP TABLE slots(i INTEGER PRIMARY KEY, album INTEGER NOT NULL);
         WITH RECURSIVE k(j) AS (SELECT 0 UNION ALL SELECT j+1 FROM k WHERE j<13)
         INSERT INTO slots SELECT p.first+k.j, p.album FROM plan p JOIN k ON k.j < p.size;
         INSERT INTO discs(id,key,root_id,title,album_artist_credit_id,is_release,year,folder,sort_key)
         SELECT p.album, 'release:'||p.album, 1,
            (SELECT w FROM words WHERE i=1+(p.album*31)%64)||' '||(SELECT w FROM words WHERE i=1+(p.album*17/5)%64),
            p.artist, 1, 1960 + p.album%64,
            'D:\\Music\\'||a.name||'\\Album '||p.album, lower(a.name)||char(1)||'album '||p.album
         FROM plan p JOIN artists a ON a.id=p.artist;
         WITH RECURSIVE t(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM t WHERE i<{n})
         INSERT INTO files(id,path,path_key,name,kind,root_id,size,modified,tagged,seen,audio_scheme,verified_audio)
         SELECT t.i, al.folder||'\\'||printf('%02d',t.i-p.first+1)||'.flac',
            lower(replace(al.folder,'\\','/'))||'/'||printf('%02d',t.i-p.first+1)||'.flac',
            printf('%02d',t.i-p.first+1)||'.flac', 0, 1, 30000000 + t.i, 1700000000 + t.i, -(1700000000 + t.i) - 2, 0,
            'flac-audio-sha256-v2', randomblob(32)
         FROM t JOIN slots sl ON sl.i=t.i JOIN plan p ON p.album=sl.album JOIN discs al ON al.id=p.album;
         INSERT INTO tracks(id,anchor,part,source,root_id,disc_id,ordinal,title,artist,performer_credit_id,album_artist_credit_id,album,
            number,disc_number,year,duration,format,title_key,artist_key,album_key,search,present,seen,added_at)
         SELECT f.id, f.id, 0, f.id, 1, al.id, f.id-p.first,
            (SELECT w FROM words WHERE i=1+(f.id*11)%64)||' '||(SELECT w FROM words WHERE i=1+(f.id*29/7)%64),
            a.name, a.id, a.id, al.title, f.id-p.first+1, 1, al.year, 120 + f.id%360, 'FLAC',
            lower((SELECT w FROM words WHERE i=1+(f.id*11)%64)||' '||(SELECT w FROM words WHERE i=1+(f.id*29/7)%64)),
            a.provisional_key, lower(al.title),
            lower((SELECT w FROM words WHERE i=1+(f.id*11)%64)||' '||(SELECT w FROM words WHERE i=1+(f.id*29/7)%64)||char(1)||a.name||char(1)||al.title),
            1, 0, 1700000000
         FROM files f JOIN slots sl ON sl.i=f.id JOIN plan p ON p.album=sl.album
         JOIN discs al ON al.id=p.album JOIN artists a ON a.id=p.artist;
         INSERT INTO likes SELECT id, 1700000000 FROM tracks WHERE id % 20 = 0;
         INSERT INTO ratings SELECT id, 1 + id % 5, 1700000000 FROM tracks WHERE id % 10 = 3;
         WITH RECURSIVE l(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM l WHERE i<max(1,{n}/200))
         INSERT INTO playlists(id,name,created_at,modified_at) SELECT i, 'Playlist '||i, 0, 0 FROM l;
         WITH RECURSIVE e(j) AS (SELECT 0 UNION ALL SELECT j+1 FROM e WHERE j<24)
         INSERT INTO playlist_entries(playlist_id,track_id,position,added_at)
         SELECT p.id, 1 + (p.id*977 + e.j*131) % {n}, e.j, 0 FROM playlists p, e;
         INSERT INTO playlists(name,created_at,modified_at) VALUES('Long Set',0,0);
         WITH RECURSIVE e(j) AS (SELECT 0 UNION ALL SELECT j+1 FROM e WHERE j<4999)
         INSERT INTO playlist_entries(playlist_id,track_id,position,added_at)
         SELECT (SELECT id FROM playlists WHERE name='Long Set'), 1 + (e.j*7919) % {n}, e.j, 0 FROM e;"
    ))?;
    let base = 1_600_000_000_000_000_i64;
    tx.execute(
        "WITH RECURSIVE o(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM o WHERE i<?1*2-1)
         INSERT INTO listening_occurrences(token,track_id,title,artist,artist_key,album,release_key,search,snapshot,
             started_at,activity_at,ended_at,reason,credited_us,qualified_at,checkpoint)
         SELECT 'w'||o.i, t.id, t.title, t.artist, t.artist_key, t.album, 'release:'||t.disc_id, t.search, '{}',
             ?2+(o.i*113%1825)*86400000000+(o.i%1440)*60000000,
             ?2+(o.i*113%1825)*86400000000+(o.i%1440)*60000000+90000000,
             ?2+(o.i*113%1825)*86400000000+(o.i%1440)*60000000+90000000,
             'completed', 90000000, ?2+(o.i*113%1825)*86400000000+(o.i%1440)*60000000+30000000, 1
         FROM o JOIN tracks t ON t.id = 1 + (o.i*7907) % ?1",
        params![n, base],
    )?;
    tx.execute_batch(
        "INSERT INTO listening_minutes SELECT id, started_at/60000000*60000000, 60000000 FROM listening_occurrences;
         INSERT INTO listening_minutes SELECT id, started_at/60000000*60000000+60000000, 30000000 FROM listening_occurrences;
         DROP TABLE temp.words; DROP TABLE temp.plan; DROP TABLE temp.slots;",
    )?;
    tx.commit()?;
    s.db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    Ok(())
}

#[derive(serde::Serialize)]
struct Operation {
    name: &'static str,
    median_ms: f64,
    rows: usize,
    /// The statements that took most of the operation's time, with plans.
    dominant: Vec<Statement>,
}

#[derive(serde::Serialize)]
struct Statement {
    sql: String,
    ms: f64,
    plan: Vec<String>,
}

fn plan(s: &Store, sql: &str) -> Vec<String> {
    // Statements with parameters are explained with NULL bindings; the plan
    // does not depend on the values.
    let Ok(mut stmt) = s.db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")) else {
        return vec!["(not explainable)".into()];
    };
    let count = stmt.parameter_count();
    let nulls = vec![rusqlite::types::Null; count];
    stmt.query_map(rusqlite::params_from_iter(nulls), |r| r.get::<_, String>(3))
        .and_then(|rows| rows.collect())
        .unwrap_or_else(|e| vec![format!("(plan failed: {e})")])
}

fn measure(
    s: &mut Store,
    name: &'static str,
    runs: usize,
    mut op: impl FnMut(&mut Store) -> anyhow::Result<usize>,
) -> Operation {
    let mut times = Vec::new();
    let mut rows = 0;
    let mut statements = BTreeMap::<String, Duration>::new();
    for _ in 0..runs {
        STATEMENTS.lock().unwrap().clear();
        let start = Instant::now();
        rows = op(s).unwrap_or_else(|e| panic!("{name}: {e:#}"));
        times.push(start.elapsed());
        for (sql, elapsed) in STATEMENTS.lock().unwrap().drain(..) {
            *statements.entry(sql).or_default() += elapsed;
        }
    }
    times.sort();
    let mut dominant: Vec<_> = statements.into_iter().collect();
    dominant.sort_by_key(|&(_, time)| std::cmp::Reverse(time));
    let dominant = dominant
        .into_iter()
        .take(2)
        .filter(|(_, d)| *d > Duration::from_micros(200) * runs as u32)
        .map(|(sql, d)| Statement {
            plan: plan(s, &sql),
            ms: d.as_secs_f64() * 1000. / runs as f64,
            sql: sql.split_whitespace().collect::<Vec<_>>().join(" "),
        })
        .collect();
    Operation {
        name,
        median_ms: times[times.len() / 2].as_secs_f64() * 1000.,
        rows,
        dominant,
    }
}

fn reads(s: &mut Store, long: PlaylistId) -> Vec<Operation> {
    let all = |order| Query {
        scope: Scope::Library(None),
        search: String::new(),
        order,
    };
    let mut ops = vec![
        measure(s, "library keys, own order", 5, |s| {
            Ok(s.keys(&all(None))?.len())
        }),
        measure(s, "library keys by title", 5, |s| {
            Ok(s.keys(&all(Some((Order::Title, false))))?.len())
        }),
        measure(s, "library keys by artist", 5, |s| {
            Ok(s.keys(&all(Some((Order::Artist, false))))?.len())
        }),
        measure(s, "library keys by plays", 5, |s| {
            Ok(s.keys(&all(Some((Order::Plays, true))))?.len())
        }),
        measure(s, "library filter, one word", 5, |s| {
            Ok(s.keys(&Query {
                search: "harbor".into(),
                ..all(None)
            })?
            .len())
        }),
        measure(s, "library filter, field terms", 5, |s| {
            Ok(s.keys(&Query {
                search: "artist:river rating:3".into(),
                ..all(None)
            })?
            .len())
        }),
    ];
    let keys = s.keys(&all(Some((Order::Title, false)))).unwrap();
    let page: Vec<i64> = keys
        .iter()
        .copied()
        .skip(keys.len() / 2)
        .take(100)
        .collect();
    ops.extend([
        measure(s, "table page of 100 rows", 5, |s| {
            Ok(s.rows(Scope::Library(None), &page)?.len())
        }),
        measure(s, "library search, first 50", 5, |s| {
            Ok(s.search_library("harbor", 50, 0)?.hits.len())
        }),
        measure(s, "artist summaries", 3, |s| Ok(s.artists("")?.len())),
        measure(s, "release shelf", 3, |s| {
            Ok(s.collection_discs(Scope::Releases, "")?.len())
        }),
        measure(s, "liked keys", 5, |s| {
            Ok(s.keys(&Query {
                scope: Scope::Liked,
                search: String::new(),
                order: None,
            })?
            .len())
        }),
        measure(s, "recently played keys", 5, |s| {
            Ok(s.keys(&Query {
                scope: Scope::RecentlyPlayed,
                search: String::new(),
                order: None,
            })?
            .len())
        }),
        measure(s, "playlists", 5, |s| Ok(s.playlists()?.len())),
        measure(s, "5,000-entry playlist entries", 5, |s| {
            Ok(s.entries(long)?.len())
        }),
        measure(s, "5,000-entry playlist keys by title", 5, |s| {
            Ok(s.keys(&Query {
                scope: Scope::Playlist(long),
                search: String::new(),
                order: Some((Order::Title, false)),
            })?
            .len())
        }),
        measure(s, "listening statistics, all time", 3, |s| {
            Ok(s.listening_statistics(Period::All, false)?.performers.len())
        }),
        measure(s, "listening statistics, month", 3, |s| {
            Ok(s.listening_statistics(Period::Month, true)?
                .performers
                .len())
        }),
        measure(s, "listening history first page", 5, |s| {
            Ok(s.history_page((i64::MIN, i64::MAX), "", false, None)?.len())
        }),
        measure(s, "listening history search", 5, |s| {
            Ok(s.history_page((i64::MIN, i64::MAX), "harbor", false, None)?
                .len())
        }),
    ]);
    ops
}

fn writes(s: &mut Store, n: i64, long: PlaylistId) -> Vec<Operation> {
    let ids: Vec<TrackId> = (0..1000)
        .map(|i| TrackId::from_key(1 + (i * 37) % n))
        .collect();
    let mut stars = 3;
    vec![
        // Each run changes every rating: an unchanged rating is not written.
        measure(s, "rate 1,000 tracks", 3, |s| {
            stars = if stars == 4 { 5 } else { 4 };
            s.set_rating(&ids, stars)?;
            Ok(ids.len())
        }),
        measure(s, "like 1,000 tracks", 3, |s| {
            s.set_liked(&ids, true)?;
            s.set_liked(&ids, false)?;
            Ok(ids.len())
        }),
        measure(s, "append 1,000 playlist entries", 3, |s| {
            s.add_entries(long, &ids, None)?;
            Ok(ids.len())
        }),
        measure(s, "retag every track (rescan metadata write)", 1, |s| {
            let tx = s.db.transaction()?;
            let changed = tx.execute(
                "UPDATE tracks SET title = title || ' (remaster)', title_key = title_key || ' (remaster)',
                    search = search || ' remaster'",
                [],
            )?;
            tx.commit()?;
            Ok(changed)
        }),
    ]
}

/// Page size, page count, free pages and the largest objects in bytes.
type Storage = (i64, i64, i64, Vec<(String, i64)>);

fn storage(s: &Store) -> anyhow::Result<Storage> {
    let pragma = |name: &str| s.db.pragma_query_value(None, name, |r| r.get::<_, i64>(0));
    let mut objects: Vec<(String, i64)> = s
        .db
        .prepare("SELECT name, sum(pgsize) FROM dbstat GROUP BY name ORDER BY 2 DESC LIMIT 14")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    objects.retain(|(_, bytes)| *bytes > 0);
    Ok((
        pragma("page_size")?,
        pragma("page_count")?,
        pragma("freelist_count")?,
        objects,
    ))
}

/// Foreground reads and personal writes on the catalog connection while a
/// scan connection commits a rescan's metadata in chunks of 1,000 Tracks.
#[derive(serde::Serialize)]
struct DuringRescan {
    writer_ms: f64,
    chunks: usize,
    reads: usize,
    page_median_ms: f64,
    page_max_ms: f64,
    search_median_ms: f64,
    search_max_ms: f64,
    /// Changing one Track's rating, which waits for the scan's chunk to commit.
    rating_median_ms: f64,
    rating_max_ms: f64,
    /// Appending one Track to a playlist.
    append_median_ms: f64,
    append_max_ms: f64,
    /// The largest write-ahead log observed while the writer ran.
    wal_max_bytes: u64,
    /// The log once the scan has finished and the catalog has read again.
    wal_after_bytes: u64,
}

fn during_rescan(path: &std::path::Path, s: &mut Store) -> anyhow::Result<DuringRescan> {
    let keys = s.keys(&Query {
        scope: Scope::Library(None),
        search: String::new(),
        order: Some((Order::Title, false)),
    })?;
    let page: Vec<i64> = keys
        .iter()
        .copied()
        .skip(keys.len() / 2)
        .take(100)
        .collect();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer = {
        let path = path.to_owned();
        let done = done.clone();
        std::thread::spawn(move || -> anyhow::Result<(Duration, usize)> {
            let w = Store::open(&path)?;
            let ids: Vec<i64> =
                w.db.prepare("SELECT id FROM tracks ORDER BY id")?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
            let start = Instant::now();
            for chunk in ids.chunks(1000) {
                let tx = rusqlite::Transaction::new_unchecked(
                    &w.db,
                    rusqlite::TransactionBehavior::Immediate,
                )?;
                tx.execute(
                    "UPDATE tracks SET title = title || ' (live)', title_key = title_key || ' (live)'
                     WHERE id BETWEEN ?1 AND ?2",
                    params![chunk[0], chunk[chunk.len() - 1]],
                )?;
                tx.commit()?;
            }
            let elapsed = start.elapsed();
            done.store(true, std::sync::atomic::Ordering::Release);
            Ok((elapsed, ids.len().div_ceil(1000)))
        })
    };
    let wal = path.with_extension("sqlite3-wal");
    let (mut pages, mut searches, mut ratings, mut appends) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut wal_max_bytes = 0;
    let rated = [TrackId::from_key(keys[keys.len() / 3])];
    let set = s.playlists()?.first().map(|p| p.id);
    while !done.load(std::sync::atomic::Ordering::Acquire) {
        let start = Instant::now();
        s.rows(Scope::Library(None), &page)?;
        pages.push(start.elapsed());
        let start = Instant::now();
        s.search_library("harbor", 50, 0)?;
        searches.push(start.elapsed());
        let start = Instant::now();
        s.set_rating(&rated, if ratings.len() % 2 == 0 { 2 } else { 3 })?;
        ratings.push(start.elapsed());
        if let Some(set) = set {
            let start = Instant::now();
            s.add_entries(set, &rated, None)?;
            appends.push(start.elapsed());
        }
        wal_max_bytes = wal_max_bytes.max(wal.metadata().map_or(0, |m| m.len()));
    }
    let (writer, chunks) = writer.join().expect("rescan writer")?;
    s.rows(Scope::Library(None), &page)?;
    let wal_after_bytes = wal.metadata().map_or(0, |m| m.len());
    let ms = |d: Duration| d.as_secs_f64() * 1000.;
    let reads = pages.len();
    anyhow::ensure!(reads > 0, "the rescan finished before a read");
    let median_max = |mut v: Vec<Duration>| {
        v.sort();
        v.last()
            .map_or((0., 0.), |max| (ms(v[v.len() / 2]), ms(*max)))
    };
    let (page_median_ms, page_max_ms) = median_max(pages);
    let (search_median_ms, search_max_ms) = median_max(searches);
    let (rating_median_ms, rating_max_ms) = median_max(ratings);
    let (append_median_ms, append_max_ms) = median_max(appends);
    Ok(DuringRescan {
        writer_ms: ms(writer),
        chunks,
        reads,
        page_median_ms,
        page_max_ms,
        search_median_ms,
        search_max_ms,
        rating_median_ms,
        rating_max_ms,
        append_median_ms,
        append_max_ms,
        wal_max_bytes,
        wal_after_bytes,
    })
}

/// Shelf reads through a fresh reader per request, as the Music Browser
/// makes them, at one reader page-cache size.
#[derive(serde::Serialize)]
struct ReaderPath {
    cache_mib: i64,
    open_median_ms: f64,
    operations: Vec<Operation>,
}

/// Page-cache sizes compared for the per-request readers, in MiB.
const READER_CACHES: [i64; 3] = [2, 16, 64];

fn reader_path(s: &Store, cache_mib: i64) -> anyhow::Result<ReaderPath> {
    let ticket = Ticket::default();
    let open = |ticket: &Ticket| -> anyhow::Result<Store> {
        let generation = ticket.next();
        let r = s.reader(ticket.clone(), generation)?;
        r.db.pragma_update(None, "cache_size", -1024 * cache_mib)?;
        Ok(r)
    };
    let mut opens = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        drop(open(&ticket)?);
        opens.push(start.elapsed());
    }
    opens.sort();
    // Each run opens its own reader, as each browser request does, so the
    // cache starts cold every time.
    let fresh = |name, runs, read: fn(&Store) -> anyhow::Result<usize>| {
        let mut times = Vec::new();
        let mut rows = 0;
        for _ in 0..runs {
            let r = open(&ticket)?;
            let start = Instant::now();
            rows = read(&r)?;
            times.push(start.elapsed());
        }
        times.sort();
        anyhow::Ok(Operation {
            name,
            median_ms: times[times.len() / 2].as_secs_f64() * 1000.,
            rows,
            dominant: Vec::new(),
        })
    };
    let operations = vec![
        fresh("artist shelf (reader)", 3, |r| {
            let mut n = 0;
            r.visit_artists("", |_| {
                n += 1;
                Ok(())
            })?;
            Ok(n)
        })?,
        fresh("release shelf (reader)", 3, |r| {
            let mut n = 0;
            r.visit_releases("", |_| {
                n += 1;
                Ok(())
            })?;
            Ok(n)
        })?,
        fresh("release shelf, filtered (reader)", 3, |r| {
            let mut n = 0;
            r.visit_releases("harbor", |_| {
                n += 1;
                Ok(())
            })?;
            Ok(n)
        })?,
    ];
    Ok(ReaderPath {
        cache_mib,
        open_median_ms: opens[opens.len() / 2].as_secs_f64() * 1000.,
        operations,
    })
}

/// SQLite's heap across every connection in the process: the current use
/// and the peak since `reset`.
fn sqlite_memory(reset: bool) -> (i64, i64) {
    // SAFETY: both functions only read or reset SQLite's global counters.
    unsafe {
        (
            rusqlite::ffi::sqlite3_memory_used(),
            rusqlite::ffi::sqlite3_memory_highwater(i32::from(reset)),
        )
    }
}

#[derive(serde::Serialize)]
struct Scale {
    tracks: i64,
    /// The connection configuration measured, applied after opening.
    configuration: &'static str,
    fixture_s: f64,
    /// Opening the copied fixture the first time: admission, write-ahead
    /// logging, configuration, and the planner statistics a bulk change
    /// leaves to gather.
    first_open_ms: f64,
    /// Opening it again, with statistics in place.
    reopen_ms: f64,
    /// Applying the configuration's statements after opening.
    configure_ms: f64,
    file_bytes: u64,
    page_size: i64,
    pages: i64,
    free_pages: i64,
    /// The largest tables and indexes, in bytes.
    objects: Vec<(String, i64)>,
    operations: Vec<Operation>,
    /// SQLite's peak heap while the operations ran, in bytes.
    operations_memory_peak: i64,
    readers: Vec<ReaderPath>,
    during_rescan: DuringRescan,
    /// SQLite's peak heap during the rescan, with the scan connection open.
    rescan_memory_peak: i64,
}

/// Catalog connection configurations compared on copies of the same
/// fixture, applied after the store's own: "current" is the store as it
/// opens. Removing `sqlite_stat1` and reloading the schema leaves the planner
/// without statistics until the next optimization.
const CONFIGURATIONS: [(&str, &str); 4] = [
    (
        "no statistics, 2 MiB cache",
        "PRAGMA cache_size=-2000; DELETE FROM sqlite_stat1; ANALYZE sqlite_schema;",
    ),
    ("statistics, 2 MiB cache", "PRAGMA cache_size=-2000;"),
    ("current", ""),
    ("current + 256 MiB map", "PRAGMA mmap_size=268435456;"),
];

fn scale(n: i64, configurations: &[(&'static str, &str)]) -> anyhow::Result<Vec<Scale>> {
    let dir = tempfile::tempdir()?;
    let fixture = dir.path().join("fixture.sqlite3");
    let start = Instant::now();
    {
        let mut s = Store::open(&fixture)?;
        populate(&mut s, n)?;
    }
    let fixture_s = start.elapsed().as_secs_f64();
    let mut scales = Vec::new();
    for (index, &(configuration, sql)) in configurations.iter().enumerate() {
        let path = dir.path().join(format!("library-{index}.sqlite3"));
        std::fs::copy(&fixture, &path)?;
        let ms = |d: Duration| d.as_secs_f64() * 1000.;
        let start = Instant::now();
        drop(Store::open(&path)?);
        let first_open_ms = ms(start.elapsed());
        let start = Instant::now();
        let mut s = Store::open(&path)?;
        let reopen_ms = ms(start.elapsed());
        let start = Instant::now();
        s.db.execute_batch(sql)?;
        let configure_ms = ms(start.elapsed());
        sqlite_memory(true);
        let long: PlaylistId =
            s.db.query_row("SELECT id FROM playlists WHERE name='Long Set'", [], |r| {
                r.get(0)
            })?;
        s.db.trace_v2(TraceEventCodes::SQLITE_TRACE_PROFILE, Some(record))?;
        let mut operations = reads(&mut s, long);
        operations.extend(writes(&mut s, n, long));
        s.db.trace_v2(
            TraceEventCodes::SQLITE_TRACE_PROFILE,
            None::<fn(TraceEvent<'_>)>,
        )?;
        let operations_memory_peak = sqlite_memory(true).1;
        // The shelf readers depend on statistics, not on the catalog
        // connection's cache, so they run once, beside the store as it opens.
        let readers = if configuration == "current" {
            READER_CACHES
                .into_iter()
                .map(|mib| reader_path(&s, mib))
                .collect::<anyhow::Result<_>>()?
        } else {
            Vec::new()
        };
        sqlite_memory(true);
        let during_rescan = during_rescan(&path, &mut s)?;
        let rescan_memory_peak = sqlite_memory(true).1;
        s.db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        let (page_size, pages, free_pages, objects) = storage(&s)?;
        scales.push(Scale {
            tracks: n,
            configuration,
            fixture_s,
            first_open_ms,
            reopen_ms,
            configure_ms,
            file_bytes: path.metadata()?.len(),
            page_size,
            pages,
            free_pages,
            objects,
            operations,
            operations_memory_peak,
            readers,
            during_rescan,
            rescan_memory_peak,
        });
    }
    Ok(scales)
}

#[test]
#[ignore = "library workload baseline; run in release with --nocapture"]
fn library_workloads() {
    let scales: Vec<i64> = std::env::var("DEKZER_WORKLOAD_SCALES")
        .unwrap_or_else(|_| "1000,20000,100000".into())
        .split(',')
        .map(|v| v.trim().parse().unwrap())
        .collect();
    let only = std::env::var("DEKZER_WORKLOAD_CONFIGURATIONS").ok();
    let configurations: Vec<_> = CONFIGURATIONS
        .into_iter()
        .filter(|(name, _)| {
            only.as_deref()
                .is_none_or(|o| o.split(',').any(|c| c == *name))
        })
        .collect();
    let mut report = Vec::new();
    for &n in &scales {
        for scale in scale(n, &configurations).unwrap() {
            let mib = |bytes: i64| bytes as f64 / 1048576.;
            println!(
                "\n== {n} tracks, {}: fixture {:.1} s, first open {:.1} ms, reopen {:.1} ms, configure {:.1} ms, {:.1} MiB ({} free pages)",
                scale.configuration,
                scale.fixture_s,
                scale.first_open_ms,
                scale.reopen_ms,
                scale.configure_ms,
                scale.file_bytes as f64 / 1048576.,
                scale.free_pages
            );
            for op in &scale.operations {
                println!("{:>9.2} ms  {:>7} rows  {}", op.median_ms, op.rows, op.name);
                for st in &op.dominant {
                    println!(
                        "             {:>8.2} ms {}",
                        st.ms,
                        &st.sql[..st.sql.len().min(160)]
                    );
                    for line in &st.plan {
                        println!("                 {line}");
                    }
                }
            }
            println!(
                "SQLite memory peak: {:.1} MiB during the operations",
                mib(scale.operations_memory_peak)
            );
            for reader in &scale.readers {
                println!(
                    "reader with {} MiB cache: open {:.2} ms",
                    reader.cache_mib, reader.open_median_ms
                );
                for op in &reader.operations {
                    println!("{:>9.2} ms  {:>7} rows  {}", op.median_ms, op.rows, op.name);
                }
            }
            let r = &scale.during_rescan;
            println!(
                "during a rescan ({} chunks, {:.0} ms): {} rounds, page {:.2}/{:.2} ms, search {:.2}/{:.2} ms, rating {:.2}/{:.2} ms, append {:.2}/{:.2} ms (median/max), WAL up to {:.1} MiB, {:.1} MiB after, SQLite memory peak {:.1} MiB",
                r.chunks,
                r.writer_ms,
                r.reads,
                r.page_median_ms,
                r.page_max_ms,
                r.search_median_ms,
                r.search_max_ms,
                r.rating_median_ms,
                r.rating_max_ms,
                r.append_median_ms,
                r.append_max_ms,
                r.wal_max_bytes as f64 / 1048576.,
                r.wal_after_bytes as f64 / 1048576.,
                mib(scale.rescan_memory_peak)
            );
            for (name, bytes) in &scale.objects {
                println!("    {:>10.1} KiB  {name}", *bytes as f64 / 1024.);
            }
            report.push(scale);
        }
    }
    if let Some(path) = std::env::var_os("DEKZER_WORKLOAD_REPORT") {
        std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
}
