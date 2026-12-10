//! Ranked library lookup. FTS rowids are the catalog's durable ids. Resolve
//! display metadata in the same read transaction as the match.
use super::{ArtistId, DiscId, PlaylistId, RootId, Scope, Store, TrackId};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use std::collections::HashSet;
mod credits;
mod terms;
use terms::Terms;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Track(TrackId),
    Artist(ArtistId),
    Disc(RootId, DiscId),
    Release(RootId, DiscId),
    Playlist(PlaylistId),
    Collection(RootId),
}
impl Target {
    pub fn group(&self) -> &'static str {
        match self {
            Self::Track(_) => "Tracks",
            Self::Artist(_) => "Artists",
            Self::Disc(..) | Self::Release(..) => "Releases",
            Self::Playlist(_) => "Playlists",
            Self::Collection(_) => "Collections",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Hit {
    pub target: Target,
    pub title: String,
    pub detail: String,
    /// Where the hit belongs, beneath its title: the nonempty facts in order.
    pub context: Vec<String>,
    pub artwork: Option<(RootId, DiscId)>,
}
#[derive(Default)]
pub struct Matches {
    pub hits: Vec<Hit>,
    pub more: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Artist,
    Release,
    Track,
    Playlist,
    Collection,
}

struct Candidate {
    hit: Hit,
    tier: i64,
    rank: f64,
    kind: Kind,
    id: i64,
}

impl Store {
    fn candidates(
        &self,
        terms: &Terms,
        text: &str,
        count: i64,
        filter: Option<Kind>,
    ) -> Result<Vec<Candidate>> {
        let expression = terms.expression(0..terms.words.len());
        let mut found = Vec::new();
        // All selections return the same compact projection. Only the visible
        // Track page needs full catalog rows, CUE information and artwork.
        let mut collect = |sql: String, kind: Kind, expr: &str| -> Result<()> {
            if filter.is_some_and(|k| k != kind) {
                return Ok(());
            }
            let mut stmt = self.db.prepare(&sql)?;
            let rows = stmt.query_map(params![expr, text, count], |r| {
                let id = r.get(0)?;
                let root = r.get::<_, Option<i64>>(1)?;
                let family = r.get::<_, bool>(2)?;
                let target = match kind {
                    Kind::Artist => Target::Artist(ArtistId(id)),
                    Kind::Track => Target::Track(TrackId::from_key(id)),
                    Kind::Release if family => Target::Release(r.get(1)?, id),
                    Kind::Release => Target::Disc(r.get(1)?, id),
                    Kind::Collection => Target::Collection(id),
                    Kind::Playlist => Target::Playlist(id),
                };
                let hit = Hit {
                    target,
                    title: r.get(3)?,
                    detail: String::new(),
                    context: Vec::new(),
                    artwork: root.map(|root| (root, id)),
                };
                Ok(Candidate {
                    hit,
                    tier: r.get(4)?,
                    rank: r.get(5)?,
                    kind,
                    id,
                })
            })?;
            found.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);
            Ok(())
        };
        let tier = terms.field_tier("t.title");
        collect(
            format!(
                "SELECT t.id,NULL,0,t.title,{tier} AS tier,f.rank FROM tracks_fts(?1) f
            JOIN tracks t ON t.id=f.rowid WHERE t.present=1 AND t.root_id IS NOT NULL
            ORDER BY tier,f.rank,t.id LIMIT ?3"
            ),
            Kind::Track,
            &expression,
        )?;

        if filter.is_none_or(|k| matches!(k, Kind::Track | Kind::Release)) {
            self.credited_results(terms, &mut collect)?;
        }
        if filter != Some(Kind::Track) {
            let tier = terms.field_tier("n.name");
            collect(format!("SELECT p.id,NULL,0,p.name,min({tier}) AS tier,min(f.rank) AS relevance
                FROM artist_names_fts(?1) f JOIN artist_aliases n ON n.id=f.rowid
                LEFT JOIN artist_links l ON l.source=n.artist JOIN artists p ON p.id=coalesce(l.target,n.artist)
                WHERE {} GROUP BY p.id ORDER BY tier,relevance,p.id LIMIT ?3", super::artist_credits::active()),Kind::Artist,&expression)?;
            let title = "coalesce(d.title,a.title)";
            let tier = terms.field_tier(title);
            collect(format!("SELECT coalesce(d.first_id,a.id) AS dest,a.root_id,d.first_id IS NOT NULL,{title},
                min({tier}) AS tier,min(f.rank) AS relevance
                FROM discs_fts(?1) f JOIN discs a ON a.id=f.rowid LEFT JOIN release_discs d ON d.disc_id=a.id
                WHERE a.is_release AND a.root_id IS NOT NULL AND EXISTS (SELECT 1 FROM tracks t INDEXED BY tracks_disc
                    WHERE t.disc_id=a.id AND t.root_id=a.root_id AND t.present=1)
                GROUP BY a.root_id,dest ORDER BY tier,relevance,dest LIMIT ?3"),Kind::Release,&expression)?;
            for (index, kind) in [
                ("roots_fts", Kind::Collection),
                ("playlists_fts", Kind::Playlist),
            ] {
                let tier = terms.field_tier("name");
                collect(
                    format!(
                        "SELECT rowid,NULL,0,name,{tier} AS tier,rank FROM {index}(?1) ORDER BY tier,rank,rowid LIMIT ?3"
                    ),
                    kind,
                    &expression,
                )?;
            }
        }
        found.sort_by(|a, b| {
            a.tier
                .cmp(&b.tier)
                .then_with(|| (a.kind as u8).cmp(&(b.kind as u8)))
                .then_with(|| a.rank.total_cmp(&b.rank))
                .then(a.id.cmp(&b.id))
        });
        Ok(found)
    }

    fn ranked(
        &self,
        text: &str,
        count: usize,
        filter: Option<Kind>,
        refine: bool,
    ) -> Result<Vec<Hit>> {
        let mut terms = Terms::new(text);
        if terms.words.is_empty() {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        let sql_limit = i64::try_from(count).unwrap_or(i64::MAX);
        for pass in 0..=usize::from(refine) {
            if pass == 1 && !terms.expand(&self.db)? {
                break;
            }
            for c in self.candidates(&terms, text.trim(), sql_limit, filter)? {
                if seen.insert(c.hit.target.clone()) {
                    found.push(c.hit);
                    if found.len() == count {
                        return Ok(found);
                    }
                }
            }
        }
        Ok(found)
    }

    pub fn search_track_keys(&self, text: &str) -> Result<Vec<TrackId>> {
        let tx = self.db.unchecked_transaction()?;
        let hits = self.ranked(text, usize::MAX, Some(Kind::Track), true)?;
        tx.commit()?;
        Ok(hits
            .into_iter()
            .filter_map(|h| {
                if let Target::Track(id) = h.target {
                    Some(id)
                } else {
                    None
                }
            })
            .collect())
    }

    pub fn search_library(&self, text: &str, limit: usize, offset: usize) -> Result<Matches> {
        self.search_page(text, limit, offset, None, true)
    }

    pub fn search_page(
        &self,
        text: &str,
        limit: usize,
        offset: usize,
        filter: Option<Kind>,
        refine: bool,
    ) -> Result<Matches> {
        let snapshot = self.db.unchecked_transaction()?;
        let end = offset.saturating_add(limit);
        let all = self.ranked(text, end.saturating_add(1), filter, refine)?;
        let more = all.len() > end;
        let mut hits: Vec<_> = all.into_iter().skip(offset).take(limit).collect();
        self.hydrate(&mut hits)?;
        snapshot.commit()?;
        Ok(Matches { hits, more })
    }

    /// Indexed name and title starts give the palette a first frame while
    /// the complete cross-field query ranks its postings.
    pub fn search_starts(&self, text: &str, limit: usize) -> Result<Matches> {
        let snapshot = self.db.unchecked_transaction()?;
        let key = text.trim().to_lowercase();
        if key.is_empty() {
            return Ok(Matches::default());
        }
        let end = format!("{key}{}", char::MAX);
        let mut candidates = Vec::new();
        for kind in [Kind::Artist, Kind::Track] {
            let sql=match kind {
                Kind::Artist=>format!("SELECT p.id,p.name,n.key FROM artist_aliases n INDEXED BY artist_alias_key LEFT JOIN artist_links l ON l.source=n.artist
                    JOIN artists p ON p.id=coalesce(l.target,n.artist) WHERE n.key>=?1 AND n.key<?2 AND {}
                    ORDER BY n.key,n.artist LIMIT ?3",super::artist_credits::active()),
                _=>"SELECT id,title,title_key FROM tracks INDEXED BY tracks_title WHERE title_key>=?1 AND title_key<?2 AND present=1 AND root_id IS NOT NULL ORDER BY title_key,id LIMIT ?3".to_owned()
            };
            let mut stmt = self.db.prepare_cached(&sql)?;
            for item in stmt.query_map(params![key, end, i64::try_from(limit)?], |r| {
                let id = r.get(0)?;
                let title = r.get::<_, String>(1)?;
                let matched = r.get::<_, String>(2)?;
                let target = if kind == Kind::Artist {
                    Target::Artist(ArtistId(id))
                } else {
                    Target::Track(TrackId::from_key(id))
                };
                Ok((
                    (matched != key, kind as u8, matched, id),
                    Hit {
                        target,
                        title,
                        detail: String::new(),
                        context: Vec::new(),
                        artwork: None,
                    },
                ))
            })? {
                candidates.push(item?);
            }
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0));
        let mut seen = HashSet::new();
        let mut hits = candidates
            .into_iter()
            .map(|(_, h)| h)
            .filter(|h| seen.insert(h.target.clone()))
            .take(limit)
            .collect::<Vec<_>>();
        self.hydrate(&mut hits)?;
        snapshot.commit()?;
        Ok(Matches { hits, more: false })
    }

    fn hydrate(&self, hits: &mut [Hit]) -> Result<()> {
        let keys: Vec<_> = hits
            .iter()
            .filter_map(|h| match h.target {
                Target::Track(id) => Some(id.get()),
                _ => None,
            })
            .collect();
        let mut rows = self.rows(Scope::Library(None), &keys)?.into_iter();
        for hit in hits {
            match hit.target {
                Target::Release(_, id) | Target::Disc(_, id) => {
                    let sql = "SELECT a.year, c.name,
                                      (SELECT count(*) FROM release_discs d WHERE d.first_id=a.id)
                               FROM discs a LEFT JOIN artist_credits c ON c.id=a.album_artist_credit_id
                               WHERE a.id=?1";
                    let (year, artist, discs): (Option<i64>, Option<String>, i64) = self
                        .db
                        .prepare_cached(sql)?
                        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                    hit.context.push("Release".into());
                    hit.context.extend(artist);
                    hit.context
                        .extend(year.filter(|y| *y > 0).map(|y| y.to_string()));
                    if discs > 1 {
                        hit.context.push(format!("{discs} discs"));
                    }
                }
                Target::Playlist(id) | Target::Collection(id) => {
                    let (kind, sql) = match hit.target {
                        Target::Playlist(_) => (
                            "Playlist",
                            "SELECT count(*) FROM playlist_entries WHERE playlist_id=?1",
                        ),
                        _ => (
                            "Collection",
                            "SELECT count(*) FROM tracks WHERE root_id=?1 AND present=1",
                        ),
                    };
                    let count = self
                        .db
                        .prepare_cached(sql)?
                        .query_row([id], |r| r.get::<_, i64>(0))?;
                    hit.context = vec![
                        kind.into(),
                        if count == 1 {
                            "1 Track".into()
                        } else {
                            format!("{count} Tracks")
                        },
                    ];
                }
                _ => {}
            }
            hit.detail = hit.context.join(" · ");
            if let Target::Artist(id) = hit.target {
                let sql = "SELECT t.title,t.album FROM tracks t WHERE t.performer_credit_id IN (
                               SELECT m.credit FROM artist_credit_members m WHERE m.artist IN (
                                   SELECT source FROM artist_sources WHERE artist=?1))
                           AND t.present=1 AND t.root_id IS NOT NULL ORDER BY t.id LIMIT 1";
                let sample: Option<(String, String)> = self
                    .db
                    .prepare_cached(sql)?
                    .query_row([id.0], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?;
                if let Some((track, album)) = sample {
                    hit.context = vec![
                        "Artist".into(),
                        if album.is_empty() { track } else { album },
                    ];
                    hit.detail = hit.context.join(" · ");
                }
            }
            if let Target::Track(id) = hit.target {
                let row = rows
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing search result"))?;
                anyhow::ensure!(row.id == id, "Search result identity changed");
                hit.artwork = row.root.zip(row.disc);
                let t = row.track;
                let source = t.cue.as_ref().map_or_else(
                    || t.source.display().to_string(),
                    |d| format!("Chapter {} · {}", d.number, d.sheet.display()),
                );
                hit.context = [&t.artist, &t.album]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .collect();
                hit.detail = hit
                    .context
                    .iter()
                    .cloned()
                    .chain([source])
                    .collect::<Vec<_>>()
                    .join(" · ");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod evaluation;
