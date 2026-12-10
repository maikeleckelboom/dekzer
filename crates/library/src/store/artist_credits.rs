//! Source credits keep their text and ordered membership. A provisional artist
//! groups a spelling for browsing. Authored identities can share a name.
use super::{Store, Track, TrackId, WriteTransaction};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtistId(pub i64);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArtistRow {
    pub id: ArtistId,
    pub name: String,
    pub tracks: usize,
    pub releases: usize,
}

pub(super) struct Credits {
    pub performer: Option<i64>,
    pub album_artist_credit_id: Option<i64>,
}

/// Explicit feature markers supply a local inference. Punctuation, ampersands,
/// slashes, initials and bare "with" also occur in indivisible artist names.
fn featured(name: &str) -> Option<(&str, &str, &str)> {
    let mut markers = name.split_whitespace().filter(|w| {
        ["feat.", "ft.", "featuring"]
            .iter()
            .any(|m| w.eq_ignore_ascii_case(m))
    });
    let marker = markers.next()?;
    if markers.next().is_some() {
        return None;
    }
    let at = marker.as_ptr() as usize - name.as_ptr() as usize;
    let left = name[..at].trim_end();
    let right = name[at + marker.len()..].trim_start();
    if left.trim().is_empty() || right.trim().is_empty() {
        return None;
    }
    Some((left, &name[left.len()..name.len() - right.len()], right))
}

fn observed_artist(db: &Connection, spelling: &str) -> Result<ArtistId> {
    let display = spelling.trim();
    let key = display.to_lowercase();
    db.prepare_cached("INSERT INTO artists(provisional_key,name) VALUES(?1,?2) ON CONFLICT(provisional_key) DO NOTHING")?.execute((&key,display))?;
    Ok(ArtistId(
        db.prepare_cached("SELECT id FROM artists WHERE provisional_key=?1")?
            .query_row([key], |r| r.get(0))?,
    ))
}

fn add_member(db: &Connection, credit: i64, pos: i64, spelling: &str, join: &str) -> Result<()> {
    let artist = observed_artist(db, spelling)?;
    db.prepare_cached(
        "INSERT INTO artist_credit_members(credit,position,artist,credited_name,join_phrase)
        VALUES(?1,?2,?5,?3,?4)",
    )?
    .execute(params![credit, pos, spelling, join, artist.0])?;
    Ok(())
}

fn record(db: &Connection, name: &str, values: &[String]) -> Result<Option<i64>> {
    if name.trim().is_empty() {
        return Ok(None);
    }
    let encoded = if values.is_empty() {
        String::new()
    } else {
        serde_json::to_string(values)?
    };
    if let Some(id) = db.prepare_cached("SELECT id FROM artist_credits WHERE name=?1 AND tag_values=?2 AND origin <> 'authored'")?
        .query_row((name,&encoded), |r| r.get(0)).optional()? {
        return Ok(Some(id));
    }
    let split = values.is_empty().then(|| featured(name)).flatten();
    let origin = if !values.is_empty() {
        "tag_values"
    } else if split.is_some() {
        "featured"
    } else {
        "literal"
    };
    let id = db.prepare_cached("INSERT INTO artist_credits(name,origin,name_key,tag_values) VALUES(?1,?2,?3,?4) RETURNING id")?
        .query_row((name,origin,name.trim().to_lowercase(),encoded), |r| r.get(0))?;
    if !values.is_empty() {
        for (i, value) in values
            .iter()
            .enumerate()
            .filter(|(_, v)| !v.trim().is_empty())
        {
            add_member(
                db,
                id,
                i as i64,
                value,
                if i + 1 == values.len() { "" } else { "; " },
            )?;
        }
    } else if let Some((lead, join, guest)) = split {
        add_member(db, id, 0, lead, join)?;
        add_member(db, id, 1, guest, "")?;
    } else {
        add_member(db, id, 0, name, "")?;
    }
    Ok(Some(id))
}

pub(super) fn record_credits(db: &Connection, track: &Track) -> Result<Credits> {
    Ok(Credits {
        performer: record(db, &track.artist, &track.artist_values)?,
        album_artist_credit_id: record(
            db,
            track.album_artist.as_deref().unwrap_or_default(),
            &track.album_artist_values,
        )?,
    })
}

pub(super) fn tag_values(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<Vec<String>> {
    match row.get_ref(column)?.as_str_or_null()? {
        None | Some("") => Ok(Vec::new()),
        Some(json) => serde_json::from_str(json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                column,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        }),
    }
}

const LIVE: &str = "t.present=1 AND t.root_id IS NOT NULL";
const LIVE_ALBUM: &str = "a.is_release=1 AND a.root_id IS NOT NULL AND EXISTS (
    SELECT 1 FROM tracks t WHERE t.disc_id=a.id AND t.root_id=a.root_id AND t.present=1)";

fn members(artist: &str) -> String {
    format!(
        "SELECT credit FROM artist_credit_members WHERE artist IN (SELECT source FROM artist_sources WHERE artist=coalesce((SELECT target FROM artist_links WHERE source={artist}),{artist}))"
    )
}

pub(super) fn active() -> String {
    format!("(EXISTS (SELECT 1 FROM artist_credit_members m JOIN tracks t ON t.performer_credit_id=m.credit
               WHERE m.artist IN (SELECT source FROM artist_sources WHERE artist=p.id) AND {LIVE}) OR EXISTS (
        SELECT 1 FROM artist_credit_members m JOIN discs a ON a.album_artist_credit_id=m.credit
        WHERE m.artist IN (SELECT source FROM artist_sources WHERE artist=p.id) AND {LIVE_ALBUM}))")
}

impl Store {
    #[cfg(any(test, feature = "test-support"))]
    pub fn artists(&self, search: &str) -> Result<Vec<ArtistRow>> {
        let mut rows = Vec::new();
        self.visit_artists(search, |row| {
            rows.push(row);
            Ok(())
        })?;
        Ok(rows)
    }

    pub fn visit_artists(
        &self,
        search: &str,
        mut visit: impl FnMut(ArtistRow) -> Result<()>,
    ) -> Result<()> {
        let sql = format!("SELECT p.id,p.name,
            (SELECT count(*) FROM (SELECT DISTINCT credit FROM artist_credit_members WHERE artist IN (SELECT source FROM artist_sources WHERE artist=p.id)) m JOIN tracks t ON t.performer_credit_id=m.credit WHERE {LIVE}),
            (SELECT count(*) FROM (
                SELECT coalesce(d.first_id,a.id) FROM (
                    SELECT DISTINCT t.disc_id FROM artist_credit_members m
                    JOIN tracks t ON t.performer_credit_id=m.credit WHERE m.artist IN (SELECT source FROM artist_sources WHERE artist=p.id) AND {LIVE}
                ) performed JOIN discs a ON a.id=performed.disc_id AND a.is_release=1
                LEFT JOIN release_discs d ON d.disc_id=a.id
                UNION
                SELECT coalesce(d.first_id,a.id) FROM artist_credit_members m JOIN discs a ON a.album_artist_credit_id=m.credit
                LEFT JOIN release_discs d ON d.disc_id=a.id WHERE m.artist IN (SELECT source FROM artist_sources WHERE artist=p.id) AND {LIVE_ALBUM}
            ))
            FROM artists p WHERE (?1='' OR EXISTS (SELECT 1 FROM artist_aliases n WHERE n.artist IN (SELECT source FROM artist_sources WHERE artist=p.id) AND instr(n.key,?1)>0))
            AND {} ORDER BY coalesce(p.provisional_key,lower(p.name)),p.id", active());
        let mut stmt = self.db.prepare_cached(&sql)?;
        let rows = stmt.query_map([search.trim().to_lowercase()], |r| {
            Ok(ArtistRow {
                id: ArtistId(r.get(0)?),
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
    let credits = members(&format!("?{arg}"));
    format!("{LIVE} AND t.performer_credit_id IN ({credits})")
}

pub(super) fn discs_of(arg: usize) -> String {
    let performs = tracks_of(arg);
    let credits = members(&format!("?{arg}"));
    format!("WITH credited(album) AS MATERIALIZED (
        SELECT DISTINCT t.disc_id FROM tracks t JOIN discs a ON a.id=t.disc_id WHERE {performs} AND a.is_release=1
        UNION SELECT a.id FROM discs a WHERE a.album_artist_credit_id IN ({credits}) AND {LIVE_ALBUM})
        SELECT album FROM credited UNION SELECT d.disc_id FROM release_discs d WHERE d.first_id IN (
            SELECT m.first_id FROM credited c JOIN release_discs m ON m.disc_id=c.album)")
}

/// A particular interpretation of a source credit. Several Tracks with the
/// same printed name may credit different people.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtistCreditId(pub i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreditedArtist {
    pub artist: ArtistId,
    pub name: String,
    pub join_phrase: String,
}

impl Store {
    /// Creates a confirmed identity. Neither a canonical name nor an alias is
    /// globally unique. Only an explicit assignment connects it to a Track.
    pub fn create_artist(&self, name: &str, aliases: &[String]) -> Result<ArtistId> {
        ensure!(!name.trim().is_empty(), "An artist needs a name");
        let tx = WriteTransaction::begin(&self.db)?;
        let id = tx.query_row(
            "INSERT INTO artists(name) VALUES(?1) RETURNING id",
            [name],
            |r| r.get(0),
        )?;
        for alias in std::iter::once(name).chain(aliases.iter().map(String::as_str)) {
            ensure!(!alias.trim().is_empty(), "An alias needs a name");
            tx.prepare_cached(
                "INSERT INTO artist_aliases(artist,name,key) VALUES(?1,?2,?3)
                ON CONFLICT(artist,name) DO UPDATE SET key=excluded.key",
            )?
            .execute(params![id, alias, alias.trim().to_lowercase()])?;
        }
        tx.commit()?;
        Ok(ArtistId(id))
    }

    pub fn performer_credit(&self, track: TrackId) -> Result<Option<ArtistCreditId>> {
        Ok(self
            .db
            .query_row(
                "SELECT performer_credit_id FROM tracks WHERE id=?1",
                [track],
                |r| r.get::<_, Option<i64>>(0),
            )?
            .map(ArtistCreditId))
    }

    pub fn credit_members(&self, credit: ArtistCreditId) -> Result<Vec<CreditedArtist>> {
        Ok(self.db.prepare_cached("SELECT artist,credited_name,join_phrase FROM artist_credit_members WHERE credit=?1 ORDER BY position")?
            .query_map([credit.0],|r|Ok(CreditedArtist{artist:ArtistId(r.get(0)?),name:r.get(1)?,join_phrase:r.get(2)?}))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn tracks_with_credit(&self, credit: ArtistCreditId) -> Result<Vec<TrackId>> {
        Ok(self.db.prepare_cached("SELECT id FROM tracks WHERE performer_credit_id=?1 AND present=1 AND root_id IS NOT NULL ORDER BY id")?
            .query_map([credit.0],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Binds the exact source spelling to ordered identities on this Track.
    /// A concurrent edit or rescan invalidates the caller's observed credit.
    pub fn assign_performer_credit(
        &self,
        track: TrackId,
        expected: ArtistCreditId,
        members: &[CreditedArtist],
    ) -> Result<ArtistCreditId> {
        self.assign_performer_credits(&[track], expected, members)
    }

    pub fn split_credit_member(
        &self,
        member: &CreditedArtist,
        separator: &str,
    ) -> Result<Vec<CreditedArtist>> {
        ensure!(!separator.is_empty(), "Choose a joining phrase.");
        let names = member.name.split(separator).collect::<Vec<_>>();
        ensure!(
            names.len() >= 2 && names.iter().all(|n| !n.trim().is_empty()),
            "Each part needs a credited name."
        );
        let tx = WriteTransaction::begin(&self.db)?;
        let parts = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                Ok(CreditedArtist {
                    artist: observed_artist(&tx, name)?,
                    name: (*name).into(),
                    join_phrase: if i + 1 == names.len() {
                        member.join_phrase.clone()
                    } else {
                        separator.to_owned()
                    },
                })
            })
            .collect::<Result<Vec<_>>>()?;
        tx.commit()?;
        Ok(parts)
    }

    pub fn assign_performer_credits(
        &self,
        tracks: &[TrackId],
        expected: ArtistCreditId,
        members: &[CreditedArtist],
    ) -> Result<ArtistCreditId> {
        let track = tracks
            .first()
            .ok_or_else(|| anyhow::anyhow!("Select at least one Track."))?;
        ensure!(!members.is_empty(), "A credit needs at least one member");
        let tx = WriteTransaction::begin(&self.db)?;
        let (source,observed,values): (String,i64,String) = tx.query_row("SELECT t.artist,o.id,o.tag_values FROM tracks t JOIN artist_credits current ON current.id=t.performer_credit_id JOIN artist_credits o ON o.name=current.name AND o.tag_values=current.tag_values AND o.origin<>'authored' WHERE t.id=?1 AND current.id=?2",
            params![track,expected.0], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        let mut start = source.as_str();
        for m in members {
            start = start
                .strip_prefix(&m.name)
                .and_then(|s| s.strip_prefix(&m.join_phrase))
                .ok_or_else(|| {
                    anyhow::anyhow!("Credit members must reproduce the source spelling")
                })?;
        }
        ensure!(
            start.is_empty(),
            "Credit members must reproduce the complete source spelling"
        );
        let credit: i64 = tx.query_row("INSERT INTO artist_credits(name,name_key,origin,tag_values) VALUES(?1,?2,'authored',?3) RETURNING id",
            (&source,source.trim().to_lowercase(),values), |r| r.get(0))?;
        for (pos, m) in members.iter().enumerate() {
            tx.prepare_cached("INSERT INTO artist_credit_members VALUES(?1,?2,?3,?4,?5)")?
                .execute(params![
                    credit,
                    pos as i64,
                    m.artist.0,
                    m.name,
                    m.join_phrase
                ])?;
        }
        for track in tracks {
            let changed=tx.prepare_cached("UPDATE tracks SET performer_credit_id=?2 WHERE id=?1 AND performer_credit_id=?3")?
                .execute(params![track,credit,expected.0])?;
            ensure!(changed == 1, "A selected Track’s credit has changed.");
            tx.prepare_cached("INSERT INTO track_artist_edits VALUES(?1,?2,?3) ON CONFLICT(track,observed) DO UPDATE SET credit=excluded.credit")?
                .execute(params![track,observed,credit])?;
        }
        tx.execute("DELETE FROM artist_credits WHERE id=?1 AND origin='authored' AND NOT EXISTS(SELECT 1 FROM track_artist_edits WHERE credit=?1)",[expected.0])?;
        tx.commit()?;
        Ok(ArtistCreditId(credit))
    }
}

impl Store {
    /// Compare the observed link inside the write transaction, including undo.
    pub fn set_artist_link(
        &self,
        source: ArtistId,
        previous: Option<ArtistId>,
        target: Option<ArtistId>,
    ) -> Result<()> {
        let tx = WriteTransaction::begin(&self.db)?;
        let current: Option<i64> = tx
            .query_row(
                "SELECT target FROM artist_links WHERE source=?1",
                [source.0],
                |r| r.get(0),
            )
            .optional()?;
        ensure!(
            current == previous.map(|id| id.0),
            "This credited name has changed."
        );
        tx.execute("DELETE FROM artist_links WHERE source=?1", [source.0])?;
        if let Some(target) = target {
            tx.execute(
                "INSERT INTO artist_links(source,target) VALUES(?1,?2)",
                (source.0, target.0),
            )?;
        }
        tx.commit()
    }

    pub fn resolved_artist(&self, source: ArtistId) -> Result<(ArtistId, String)> {
        Ok(self.db.query_row("SELECT id,name FROM artists WHERE id=coalesce((SELECT target FROM artist_links WHERE source=?1),?1)",[source.0],|r|Ok((ArtistId(r.get(0)?),r.get(1)?)))?)
    }

    pub fn linked_names(&self, artist: ArtistId) -> Result<Vec<(ArtistId, String)>> {
        Ok(self.db.prepare_cached("SELECT a.id,a.name FROM artist_links l JOIN artists a ON a.id=l.source WHERE l.target=?1 ORDER BY a.name,a.id")?
            .query_map([artist.0], |r| Ok((ArtistId(r.get(0)?),r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }
}
