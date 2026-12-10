//! A remembered artist name can stand for a performer or an album artist.
//! Intersect the other words with title and release postings in the same read.
use super::{Kind, Store, Terms};
use anyhow::Result;

impl Store {
    pub(super) fn credited_results(
        &self,
        terms: &Terms,
        collect: &mut impl FnMut(String, Kind, &str) -> Result<()>,
    ) -> Result<()> {
        let length = terms.words.len();
        let mut names=self.db.prepare_cached("SELECT DISTINCT coalesce(l.target,n.artist)
            FROM json_each(?1) k JOIN artist_aliases n ON n.key=k.value LEFT JOIN artist_links l ON l.source=n.artist")?;
        for size in 1..=length {
            let starts = if size == length {
                &[0][..]
            } else {
                &[0, length - size][..]
            };
            for &start in starts {
                let end = start + size;
                let keys = serde_json::to_string(&terms.credit_spellings(start..end))?;
                let ids = names
                    .query_map([keys], |r| r.get::<_, i64>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                if ids.is_empty() {
                    continue;
                }
                let ids = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
                let credits=format!("WITH credits(id) AS MATERIALIZED (
                    SELECT DISTINCT credit FROM artist_credit_members WHERE artist IN (SELECT id FROM artists WHERE id IN ({ids}) UNION ALL SELECT source FROM artist_links WHERE target IN ({ids})))");
                let rest = if start == 0 { end..length } else { 0..start };
                let expr = terms.expression(rest.clone());
                let (track_filter, disc_filter) = if rest.is_empty() {
                    ("?1=''", "?1=''")
                } else {
                    (
                        "t.id IN (SELECT rowid FROM tracks_fts(?1))",
                        "a.id IN (SELECT rowid FROM discs_fts(?1))",
                    )
                };
                collect(format!("{credits} SELECT t.id,NULL,0,t.title,CASE WHEN t.title=?2 COLLATE NOCASE THEN 0 ELSE 300 END AS tier,0 FROM tracks t
                    WHERE (t.performer_credit_id IN credits OR t.album_artist_credit_id IN credits)
                    AND t.present=1 AND t.root_id IS NOT NULL AND {track_filter} ORDER BY tier,t.id LIMIT ?3"),Kind::Track,&expr)?;
                collect(format!("{credits}, performed(disc) AS MATERIALIZED (
                    SELECT DISTINCT t.disc_id FROM tracks t WHERE t.performer_credit_id IN credits AND t.present=1 AND t.root_id IS NOT NULL
                    UNION SELECT a.id FROM discs a WHERE a.album_artist_credit_id IN credits)
                    SELECT coalesce(d.first_id,a.id) AS dest,a.root_id,d.first_id IS NOT NULL,coalesce(d.title,a.title),
                    CASE WHEN coalesce(d.title,a.title)=?2 COLLATE NOCASE THEN 0 ELSE 400 END AS tier,0
                    FROM performed p JOIN discs a ON a.id=p.disc LEFT JOIN release_discs d ON d.disc_id=a.id
                    WHERE a.is_release=1 AND a.root_id IS NOT NULL AND {disc_filter} AND EXISTS(
                        SELECT 1 FROM tracks t INDEXED BY tracks_disc WHERE t.disc_id=a.id AND t.root_id=a.root_id AND t.present=1)
                    GROUP BY dest,a.root_id ORDER BY tier,dest LIMIT ?3"),Kind::Release,&expr)?;
            }
        }
        Ok(())
    }
}
