//! Ranked library lookup. FTS rowids are the catalog's durable ids. Resolve
//! display metadata in the same read transaction as the match.
use super::{ArtistCreditId, DiscId, PlaylistId, RootId, Scope, Store, TrackId};
use anyhow::Result;
use rusqlite::params;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Track(TrackId),
    ArtistCredit(ArtistCreditId),
    Disc(RootId, DiscId),
    Release(RootId, DiscId),
    Playlist(PlaylistId),
    Collection(RootId),
}
impl Target {
    pub fn group(&self) -> &'static str {
        match self {
            Self::Track(_) => "Tracks",
            Self::ArtistCredit(_) => "Artists",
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
}
#[derive(Default)]
pub struct Matches {
    pub hits: Vec<Hit>,
    pub more: bool,
}

fn search_expression(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .take(16)
        .map(|word| format!("\"{word}\"*"))
        .collect::<Vec<_>>()
        .join(" AND ")
}

impl Store {
    fn ranked_tracks(&self, expression: &str, limit: i64, offset: i64) -> Result<Vec<TrackId>> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT t.id FROM tracks_fts(?1) JOIN tracks t ON t.id=tracks_fts.rowid
             WHERE t.present=1 AND t.root_id IS NOT NULL
             ORDER BY rank, t.id LIMIT ?2 OFFSET ?3",
            )?
            .query_map(params![expression, limit, offset], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn search_track_keys(&self, text: &str) -> Result<Vec<TrackId>> {
        let expression = search_expression(text);
        if expression.is_empty() {
            return Ok(Vec::new());
        }
        self.ranked_tracks(&expression, -1, 0)
    }

    pub fn search_library(&self, text: &str, limit: usize, offset: usize) -> Result<Matches> {
        let expression = search_expression(text);
        let mut result = Matches::default();
        if expression.is_empty() {
            return Ok(result);
        }
        let snapshot = self.db.unchecked_transaction()?;
        let count = i64::try_from(limit)? + 1;
        let offset = i64::try_from(offset)?;
        let args = params![expression, count, offset];
        let mut ids = self.ranked_tracks(&expression, count, offset)?;
        result.more = ids.len() > limit;
        ids.truncate(limit);
        for row in self.rows(
            Scope::Library(None),
            &ids.iter().map(|id| id.get()).collect::<Vec<_>>(),
        )? {
            let t = row.track;
            let source = t.cue.as_ref().map_or_else(
                || t.source.display().to_string(),
                |d| format!("Chapter {} · {}", d.number, d.sheet.display()),
            );
            let chapter = t
                .cue
                .as_ref()
                .map(|disc| format!("Ch. {}", disc.number))
                .unwrap_or_default();
            result.hits.push(Hit {
                context: [t.artist.as_str(), &chapter, t.album.as_str()]
                    .into_iter()
                    .filter(|fact| !fact.is_empty())
                    .map(str::to_owned)
                    .collect(),
                target: Target::Track(row.id),
                title: t.title.clone(),
                detail: [t.artist.as_str(), t.album.as_str(), &source]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
            });
        }
        let artist_sql = format!(
            "SELECT p.id, p.name FROM artist_credits_fts(?1) f JOIN artist_credits p ON p.id = f.rowid
             WHERE {} ORDER BY rank, p.key LIMIT ?2 OFFSET ?3",
            super::artist_credits::active()
        );
        let artist_credits = self
            .db
            .prepare_cached(&artist_sql)?
            .query_map(args, |r| {
                Ok((ArtistCreditId(r.get(0)?), r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        result.more |= artist_credits.len() > limit;
        result.hits.extend(
            artist_credits
                .into_iter()
                .take(limit)
                .map(|(id, name)| Hit {
                    target: Target::ArtistCredit(id),
                    title: name,
                    detail: String::new(),
                    context: Default::default(),
                }),
        );
        let album_sql = "SELECT a.root_id, a.id, a.title, a.folder, d.first_id, d.title
            FROM discs_fts(?1) JOIN discs a ON a.id = discs_fts.rowid
            LEFT JOIN release_discs d ON d.disc_id = a.id
            WHERE a.root_id IS NOT NULL AND a.is_release = 1 AND EXISTS (
                SELECT 1 FROM tracks t INDEXED BY tracks_disc
                WHERE t.disc_id = a.id AND t.present = 1 AND t.root_id = a.root_id
            ) ORDER BY rank, a.id LIMIT ?2 OFFSET ?3";
        let albums = self
            .db
            .prepare_cached(album_sql)?
            .query_map(args, |r| {
                Ok((
                    r.get::<_, RootId>(0)?,
                    r.get::<_, DiscId>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<DiscId>>(4)?
                        .zip(r.get::<_, Option<String>>(5)?),
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        result.more |= albums.len() > limit;
        let mut releases = Vec::new();
        let mut seen = HashSet::new();
        for (root, id, title, detail, member) in albums.into_iter().take(limit) {
            if let Some((first, title)) = member
                && seen.insert(first)
            {
                releases.push(Hit {
                    target: Target::Release(root, first),
                    title,
                    detail: String::new(),
                    context: Default::default(),
                });
            }
            result.hits.push(Hit {
                target: Target::Disc(root, id),
                title,
                detail,
                context: Default::default(),
            });
        }
        result.hits.extend(releases);
        for (index, playlist) in [("playlists_fts", true), ("roots_fts", false)] {
            let sql = format!(
                "SELECT rowid,name FROM {index}(?1) ORDER BY rank,rowid LIMIT ?2 OFFSET ?3"
            );
            let names = self
                .db
                .prepare_cached(&sql)?
                .query_map(args, |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            result.more |= names.len() > limit;
            result
                .hits
                .extend(names.into_iter().take(limit).map(|(id, title)| Hit {
                    target: if playlist {
                        Target::Playlist(id)
                    } else {
                        Target::Collection(id)
                    },
                    title,
                    detail: String::new(),
                    context: Default::default(),
                }));
        }
        snapshot.commit()?;
        Ok(result)
    }
}
