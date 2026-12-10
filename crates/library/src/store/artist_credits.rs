//! Indexed artist credits: the performer and album-artist strings of
//! Tracks, each interned whole. A credit is not a person: `A feat. B` is
//! one credit, and two spellings of one person are two credits. Credits
//! are compared trimmed and lowercased with Rust's Unicode lowercase
//! mapping, which is not full case folding, and are never split on
//! punctuation.
use super::{Store, Track};
use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

/// One artist credit in the catalog, stable while any Track or disc keeps
/// its normalized string. The Artists destination lists these credits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtistCreditId(pub i64);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArtistCreditRow {
    pub id: ArtistCreditId,
    pub name: String,
    /// Available Tracks with this performer credit.
    pub tracks: usize,
    /// Distinct releases it performs on or is credited for as album artist.
    pub releases: usize,
}

pub(super) struct Credits {
    pub performer_credit_key: String,
    pub album_artist_credit_id: Option<i64>,
}

fn record(tx: &Connection, name: &str, key: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO artist_credits(key, name) VALUES (?1, ?2) ON CONFLICT(key) DO NOTHING",
    )?
    .execute((key, name))?;
    Ok(())
}

pub(super) fn record_credits(tx: &Connection, track: &Track) -> Result<Credits> {
    let performer = track.artist.trim();
    let performer_credit_key = performer.to_lowercase();
    if !performer.is_empty() {
        record(tx, performer, &performer_credit_key)?;
    }
    let album_artist_credit_id = if let Some(name) = track
        .album_artist
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        let key = name.to_lowercase();
        record(tx, name, &key)?;
        Some(
            tx.prepare_cached("SELECT id FROM artist_credits WHERE key = ?1")?
                .query_row([key], |r| r.get(0))?,
        )
    } else {
        None
    };
    Ok(Credits {
        performer_credit_key,
        album_artist_credit_id,
    })
}

// All statements share the performer index and the published album credit.
// A release counts once even if the artist has several credits across discs.
pub(super) const PERFORMS: &str = "t.present = 1 AND t.root_id IS NOT NULL AND t.artist_key <> ''";
const CREDITED_ALBUMS: &str =
    "a.album_artist_credit_id = p.id AND a.is_release = 1 AND a.root_id IS NOT NULL AND EXISTS (
        SELECT 1 FROM tracks t WHERE t.disc_id = a.id AND t.present = 1
          AND t.root_id = a.root_id)";

pub(super) fn active() -> String {
    format!(
        "(EXISTS (SELECT 1 FROM tracks t WHERE {PERFORMS} AND t.artist_key = p.key)
          OR EXISTS (SELECT 1 FROM discs a WHERE {CREDITED_ALBUMS}))"
    )
}

impl Store {
    #[cfg(any(test, feature = "test-support"))]
    pub fn artist_credits(&self, search: &str) -> Result<Vec<ArtistCreditRow>> {
        let mut rows = Vec::new();
        self.visit_artist_credits(search, |row| {
            rows.push(row);
            Ok(())
        })?;
        Ok(rows)
    }

    pub fn visit_artist_credits(
        &self,
        search: &str,
        mut visit: impl FnMut(ArtistCreditRow) -> Result<()>,
    ) -> Result<()> {
        let sql = format!(
            "SELECT p.id, p.name,
                (SELECT count(*) FROM tracks t WHERE {PERFORMS} AND t.artist_key = p.key),
                (SELECT count(*) FROM (
                    SELECT coalesce(d.first_id, t.disc_id)
                    FROM tracks t JOIN discs a ON a.id = t.disc_id
                    LEFT JOIN release_discs d ON d.disc_id = a.id
                    WHERE {PERFORMS} AND t.artist_key = p.key AND a.is_release = 1
                    UNION
                    SELECT coalesce(d.first_id, a.id)
                    FROM discs a LEFT JOIN release_discs d ON d.disc_id = a.id
                    WHERE {CREDITED_ALBUMS}
                ))
             FROM artist_credits p WHERE instr(p.key, ?1) > 0 AND {}
             ORDER BY p.key, p.id",
            active(),
        );
        let mut stmt = self.db.prepare_cached(&sql)?;
        let rows = stmt.query_map([search.trim().to_lowercase()], |r| {
            Ok(ArtistCreditRow {
                id: ArtistCreditId(r.get(0)?),
                name: r.get(1)?,
                tracks: r.get::<_, i64>(2)? as usize,
                releases: r.get::<_, i64>(3)? as usize,
            })
        })?;
        for row in rows {
            visit(row?)?;
        }
        Ok(())
    }
}

pub(super) fn tracks_of(arg: usize) -> String {
    format!("{PERFORMS} AND t.artist_key = (SELECT key FROM artist_credits WHERE id = ?{arg})")
}

pub(super) fn discs_of(arg: usize) -> String {
    let performs = tracks_of(arg);
    format!(
        "WITH credited(album) AS MATERIALIZED (
            SELECT DISTINCT t.disc_id FROM tracks t JOIN discs a ON a.id = t.disc_id
            WHERE {performs} AND a.is_release = 1
            UNION
            SELECT a.id FROM artist_credits p JOIN discs a ON a.album_artist_credit_id = p.id
            WHERE p.id = ?{arg} AND {CREDITED_ALBUMS}
         )
         SELECT album FROM credited
         UNION
         SELECT d.disc_id FROM release_discs d WHERE d.first_id IN (
            SELECT m.first_id FROM credited c JOIN release_discs m ON m.disc_id = c.album
         )"
    )
}
