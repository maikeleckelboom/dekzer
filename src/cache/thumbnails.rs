//! Derived pixels for verified artwork. Access remains conditional on the
//! caller opening the current occurrence and checking its owner. Identical
//! content at different locations can share the same rendition.
use super::Cache;
use rusqlite::params;

const MAX_BYTES: i64 = 128 << 20;
const MAX_ENTRIES: i64 = 2048;

/// Straight RGBA pixels, four bytes per pixel, row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbaPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Cache {
    pub(crate) fn thumbnail(&self, digest: &[u8; 32], edge: u32) -> Option<RgbaPixels> {
        if !(1..=512).contains(&edge) {
            return None;
        }
        let (width, height, bytes) = self
            .0
            .query_row(
                "SELECT width,height,rgba FROM thumbnail_rgba_v1 WHERE digest=?1 AND edge=?2
             AND width BETWEEN 1 AND ?2 AND height BETWEEN 1 AND ?2
             AND length(rgba)=4*width*height",
                params![digest, edge],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, Vec<u8>>(2)?)),
            )
            .ok()?;
        Some(RgbaPixels {
            width,
            height,
            rgba: bytes,
        })
    }

    pub(crate) fn store_thumbnail(
        &mut self,
        digest: &[u8; 32],
        edge: u32,
        pixels: &RgbaPixels,
    ) -> rusqlite::Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR REPLACE INTO thumbnail_rgba_v1(digest,edge,width,height,rgba) VALUES(?,?,?,?,?)",
            params![digest, edge, pixels.width, pixels.height, pixels.rgba],
        )?;
        let (mut count, mut bytes): (i64, i64) = tx.query_row(
            "SELECT count(*),sum(length(rgba)) FROM thumbnail_rgba_v1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // FIFO keeps a hit read-only, including when another process is
        // using this profile. length(BLOB) reads SQLite's record header.
        while count > MAX_ENTRIES || bytes > MAX_BYTES {
            let removed: i64 = tx.query_row(
                "DELETE FROM thumbnail_rgba_v1 WHERE id=(SELECT min(id) FROM thumbnail_rgba_v1) RETURNING length(rgba)",
                [], |r| r.get(0),
            )?;
            count -= 1;
            bytes -= removed;
        }
        tx.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prepared_pixels_are_bound_to_content_and_size_and_survive_reopening() {
        let profile = tempfile::tempdir().unwrap();
        let pixels = RgbaPixels {
            width: 56,
            height: 22,
            rgba: [1, 25, 99, 150].repeat(56 * 22),
        };
        let mut cache = Cache::open(profile.path()).unwrap();
        cache.store_thumbnail(&[1; 32], 64, &pixels).unwrap();
        drop(cache);
        let cache = Cache::open(profile.path()).unwrap();
        assert_eq!(cache.thumbnail(&[1; 32], 64), Some(pixels));
        assert!(cache.thumbnail(&[2; 32], 64).is_none());
        assert!(cache.thumbnail(&[1; 32], 96).is_none());
        cache
            .0
            .execute("UPDATE thumbnail_rgba_v1 SET width=700", [])
            .unwrap();
        assert!(cache.thumbnail(&[1; 32], 64).is_none());
    }
}
