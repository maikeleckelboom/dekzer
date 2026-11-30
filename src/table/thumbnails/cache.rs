//! Rebuildable preview records have their own schema version and storage budget.
use crate::{cache::Revision, timeline::Source};
use rusqlite::{Connection, TransactionBehavior, params};
use std::{fs, path::Path, time::Duration};
use waveform::{FrameRange, thumbnail::Thumbnail};

const VERSION: u32 = 1;
const ROW_LIMIT: i64 = 4096;
const PAGE_SIZE: u32 = 4096;
const PAGE_LIMIT: u32 = 8192;
const RECORD_LIMIT: usize = 55 + 2 * waveform::thumbnail::MAX_BINS;

pub(super) struct ThumbnailCache(Connection);

impl ThumbnailCache {
    pub(super) fn open(dir: &Path) -> anyhow::Result<Self> {
        fs::create_dir_all(dir)?;
        let mut db = Connection::open(dir.join("waveform-thumbnails.sqlite3"))?;
        db.busy_timeout(Duration::from_millis(50))?;
        db.pragma_update(None, "page_size", PAGE_SIZE)?;
        db.pragma_update(None, "max_page_count", PAGE_LIMIT)?;
        if Self::version(&db)? != VERSION {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let version = Self::version(&tx)?;
            anyhow::ensure!(version <= VERSION, "Newer waveform thumbnail cache");
            if version != VERSION {
                tx.execute_batch(&format!(
                    "DROP TABLE IF EXISTS wave_thumbnails;
                     CREATE TABLE wave_thumbnails(
                         id INTEGER PRIMARY KEY,
                         path BLOB NOT NULL, first INTEGER NOT NULL, end INTEGER NOT NULL,
                         size INTEGER NOT NULL, modified INTEGER NOT NULL,
                         volume INTEGER, object INTEGER, rate INTEGER NOT NULL,
                         frames INTEGER NOT NULL, stream INTEGER,
                         data BLOB NOT NULL CHECK(length(data) <= {RECORD_LIMIT}),
                         UNIQUE(path,first,end));"
                ))?;
                tx.pragma_update(None, "user_version", VERSION)?;
            }
            tx.commit()?;
        }
        Ok(Self(db))
    }

    fn version(db: &Connection) -> rusqlite::Result<u32> {
        db.pragma_query_value(None, "user_version", |row| row.get(0))
    }

    /// Reuse the validated stream description without reopening the codec.
    pub(super) fn source(&self, path: &Path) -> Option<Source> {
        let revision = Revision::read(path)?;
        let (volume, object) = revision.object.map(|id| (id.0, id.1)).unzip();
        let (rate, frames, stream_key) = self
            .0
            .prepare_cached(
                "SELECT rate,frames,stream FROM wave_thumbnails
             WHERE path=? AND size=? AND modified=? AND volume IS ? AND object IS ? LIMIT 1",
            )
            .ok()?
            .query_row(
                params![
                    path.as_os_str().as_encoded_bytes(),
                    revision.stamp.bytes,
                    revision.stamp.modified,
                    volume,
                    object
                ],
                |row| Ok((row.get(0)?, row.get::<_, i64>(1)?, row.get(2)?)),
            )
            .ok()?;
        Some(Source {
            path: path.into(),
            stamp: revision.stamp,
            object: revision.object,
            stream_key,
            rate,
            frames: usize::try_from(frames).ok()?,
            available: true,
        })
    }

    pub(super) fn record(&self, source: &Source, interval: FrameRange) -> Option<Vec<u8>> {
        let (volume, object) = source.object.map(|id| (id.0, id.1)).unzip();
        self.0
            .prepare_cached(
                "SELECT data FROM wave_thumbnails WHERE path=? AND first=? AND end=?
             AND size=? AND modified=? AND volume IS ? AND object IS ?",
            )
            .ok()?
            .query_row(
                params![
                    source.path.as_os_str().as_encoded_bytes(),
                    interval.start as i64,
                    interval.end as i64,
                    source.stamp.bytes,
                    source.stamp.modified,
                    volume,
                    object
                ],
                |row| row.get(0),
            )
            .ok()
    }

    pub(super) fn store(
        &mut self,
        source: &Source,
        interval: FrameRange,
        thumbnail: &Thumbnail,
        current: &impl Fn() -> bool,
    ) -> rusqlite::Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (volume, object) = source.object.map(|id| (id.0, id.1)).unzip();
        if !current() || !source.unchanged() {
            return Ok(());
        }
        tx.prepare_cached(
            "INSERT OR REPLACE INTO wave_thumbnails(path,first,end,size,modified,volume,object,rate,frames,stream,data)
             VALUES(?,?,?,?,?,?,?,?,?,?,?)",
        )?.execute(params![
            source.path.as_os_str().as_encoded_bytes(), interval.start as i64, interval.end as i64,
            source.stamp.bytes, source.stamp.modified, volume, object, source.rate,
            source.frames as i64, source.stream_key, thumbnail.encode(),
        ])?;
        // Oldest writes go first. Warm reads never write or prolong stale records.
        tx.prepare_cached(
            "DELETE FROM wave_thumbnails WHERE id <= (
                 SELECT id FROM wave_thumbnails ORDER BY id DESC LIMIT 1 OFFSET ?
             )",
        )?
        .execute([ROW_LIMIT])?;
        if current() && source.unchanged() {
            tx.commit()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::waveform_source::Evidence;
    use waveform::{
        SampleRate, Segment, SourceInfo, SourceKey,
        thumbnail::{Appearance, ThumbnailKey},
    };

    #[test]
    fn preview_cache_rebuilds_its_own_schema_and_evicts_oldest_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recording.wav");
        fs::write(&path, b"first revision").unwrap();
        let revision = Revision::read(&path).unwrap();
        let source = Source {
            path: path.clone(),
            stamp: revision.stamp,
            object: revision.object,
            rate: 48_000,
            frames: 64,
            stream_key: None,
            available: true,
        };
        let interval = FrameRange::new(0, 64).unwrap();
        let info = SourceInfo::new(SampleRate::new(source.rate).unwrap(), 64).unwrap();
        let segment = Segment::new(SourceKey::new(1, 1), info, interval).unwrap();
        let key = ThumbnailKey::new(segment, Appearance::Monochrome).unwrap();
        let mut analyzer = Evidence {
            playable: 0..64,
            plan: key.measurement().plan,
        }
        .begin(source.rate)
        .unwrap();
        analyzer.push(&[[0.; 2]; 64]).unwrap();
        let thumbnail = key.derive(segment, &analyzer.finish().unwrap()).unwrap();

        let mut cache = ThumbnailCache::open(dir.path()).unwrap();
        cache
            .0
            .execute(
                "WITH RECURSIVE slot(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM slot WHERE n<?)
             INSERT INTO wave_thumbnails(path,first,end,size,modified,rate,frames,data)
             SELECT X'00',n,n+1,0,0,48000,64,X'00' FROM slot",
                [ROW_LIMIT],
            )
            .unwrap();
        cache
            .store(&source, interval, &thumbnail, &|| false)
            .unwrap();
        assert!(cache.record(&source, interval).is_none());
        cache
            .store(&source, interval, &thumbnail, &|| true)
            .unwrap();
        let (count, oldest): (i64, i64) = cache
            .0
            .query_row("SELECT COUNT(*),MIN(id) FROM wave_thumbnails", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!((count, oldest), (ROW_LIMIT, 2));
        let record = cache.record(&source, interval).unwrap();
        assert!(Thumbnail::decode(key, &record).is_ok());
        assert_eq!(cache.source(&path).as_ref(), Some(&source));
        fs::write(&path, b"replacement").unwrap();
        assert!(cache.source(&path).is_none());

        cache.0.pragma_update(None, "user_version", 0).unwrap();
        drop(cache);
        let cache = ThumbnailCache::open(dir.path()).unwrap();
        assert_eq!(ThumbnailCache::version(&cache.0).unwrap(), VERSION);
        assert!(cache.record(&source, interval).is_none());
        assert_eq!(fs::read(path).unwrap(), b"replacement");
    }
}
