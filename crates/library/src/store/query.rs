//! Library views as SQL.
//!
//! A view is materialized as the ordered list of its row keys: track ids, or
//! playlist entry ids. Keys are a few bytes per row, so even a six-figure
//! collection costs one indexed scan and a sort per search or sort change.
//! The table then fetches only the pages it shows, selection follows keys
//! rather than positions, and counts are free.
use super::{DiscId, Mark, PlaylistId, RootId, Row, Store, TrackId, TrackLookup};
use crate::library::{CueSlice, Track};
use anyhow::Result;
use rusqlite::{OptionalExtension, ToSql, params, params_from_iter};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    /// One registered collection, or all of them.
    Library(Option<RootId>),
    Disc(DiscId),
    /// Every disc of the release whose first disc this is, in disc order.
    Release(DiscId),
    Liked,
    RecentlyPlayed,
    Playlist(PlaylistId),
    /// Recordings with this performer credit.
    Artist(super::ArtistId),
    /// Recordings on releases associated with the artist.
    ArtistReleases(super::ArtistId),
    /// Recordings on releases in the global catalog.
    Releases,
}
impl Scope {
    /// Playlist rows are entries, so one track can appear twice.
    pub fn keys_are_entries(self) -> bool {
        matches!(self, Self::Playlist(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Order {
    Number,
    Title,
    Artist,
    Album,
    Length,
    Format,
    Disc,
    Year,
    Path,
    Rating,
    Plays,
    LastPlayed,
    ListeningTime,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub scope: Scope,
    pub search: String,
    /// A column order, descending when true. `None` is the view's own order.
    pub order: Option<(Order, bool)>,
}

/// One search term. Plain words match titles, artist credits, albums and paths;
/// `artist:`, `album:`, `title:`, `format:`, `year:`, `rating:` and
/// `liked:` narrow to a field. `rating:4` means four stars or more and
/// `rating:0` unrated.
#[derive(Clone, Debug, PartialEq)]
pub enum Term {
    Any(String),
    Title(String),
    Artist(String),
    Album(String),
    Format(String),
    Year(u32),
    Rating(u8),
    Liked(bool),
}
impl Term {
    pub fn mark_matches(&self, mark: Mark) -> Option<bool> {
        match self {
            Self::Rating(0) => Some(mark.rating == 0),
            Self::Rating(n) => Some(mark.rating >= *n),
            Self::Liked(liked) => Some(mark.liked == *liked),
            _ => None,
        }
    }

    pub fn parse(search: &str) -> Vec<Self> {
        search
            .split_whitespace()
            .map(|word| {
                let lower = word.to_lowercase();
                let Some((field, value)) = lower.split_once(':') else {
                    return Self::Any(lower);
                };
                let value = value.to_owned();
                match field {
                    "title" => Self::Title(value),
                    "artist" => Self::Artist(value),
                    "album" => Self::Album(value),
                    "format" => Self::Format(value.to_uppercase()),
                    "year" => value.parse().map_or(Self::Any(lower.clone()), Self::Year),
                    "rating" => value
                        .trim_start_matches(">=")
                        .parse::<u8>()
                        .map_or(Self::Any(lower.clone()), |n| Self::Rating(n.min(5))),
                    "liked" | "is" if ["yes", "true", "liked"].contains(&value.as_str()) => {
                        Self::Liked(true)
                    }
                    "liked" if ["no", "false"].contains(&value.as_str()) => Self::Liked(false),
                    _ => Self::Any(lower),
                }
            })
            .collect()
    }
    /// Whether a track met while browsing matches. `mark` is only consulted
    /// for `rating:` and `liked:` terms.
    pub fn matches(&self, t: &Track, mark: impl Fn() -> Mark) -> bool {
        let has = |s: &str, v: &str| s.to_lowercase().contains(v);
        match self {
            Self::Any(v) => {
                [&t.title, &t.artist, &t.album].iter().any(|s| has(s, v))
                    || has(&t.source.to_string_lossy(), v)
            }
            Self::Title(v) => has(&t.title, v),
            Self::Artist(v) => has(&t.artist, v),
            Self::Album(v) => has(&t.album, v),
            Self::Format(v) => t.format() == *v,
            Self::Year(y) => t.year == Some(*y),
            Self::Rating(_) | Self::Liked(_) => self.mark_matches(mark()).unwrap_or_default(),
        }
    }
    fn sql(&self, args: &mut Vec<Box<dyn ToSql>>) -> String {
        let mut arg = |v: Box<dyn ToSql>| {
            args.push(v);
            format!("?{}", args.len())
        };
        match self {
            Self::Any(v) => {
                let p = arg(Box::new(v.clone()));
                format!("(instr(t.search, {p}) > 0 OR instr(s.path_key, {p}) > 0)")
            }
            Self::Title(v) => format!("instr(t.title_key, {}) > 0", arg(Box::new(v.clone()))),
            Self::Artist(v) => format!("instr(t.artist_key, {}) > 0", arg(Box::new(v.clone()))),
            Self::Album(v) => format!("instr(t.album_key, {}) > 0", arg(Box::new(v.clone()))),
            Self::Format(v) => format!("t.format = {}", arg(Box::new(v.clone()))),
            Self::Year(y) => format!("t.year = {}", arg(Box::new(*y))),
            Self::Rating(0) => "r.stars IS NULL".into(),
            Self::Rating(n) => format!("coalesce(r.stars, 0) >= {}", arg(Box::new(*n))),
            Self::Liked(true) => "l.track_id IS NOT NULL".into(),
            Self::Liked(false) => "l.track_id IS NULL".into(),
        }
    }
}

fn order_sql(order: Order) -> &'static str {
    match order {
        Order::Number => "t.number",
        Order::Title => "t.title_key",
        Order::Artist => "t.artist_key",
        Order::Album => "t.album_key",
        Order::Length => "t.duration",
        Order::Format => "t.format",
        Order::Disc => "t.disc_number",
        Order::Year => "t.year",
        Order::Path => "s.path_key",
        Order::Rating => "coalesce(r.stars, 0)",
        Order::Plays => "coalesce(lt.plays, 0)",
        Order::LastPlayed => "lt.last_played",
        Order::ListeningTime => "coalesce(lt.credited_us, 0)",
    }
}

/// An indexed disc of a collection view.
#[derive(Clone, Debug)]
pub struct DiscRow {
    pub id: DiscId,
    pub root: Option<RootId>,
    pub title: String,
    pub album_artist: Option<String>,
    pub year: Option<u32>,
    /// A release heading requires agreement across all members, even when filtered.
    pub heading_year: Option<u32>,
    pub disc_number: Option<u32>,
    /// The folder, relative to its collection.
    pub authored: bool,
    pub folder: PathBuf,
    /// A CUE program whose chapters all use the same audio image.
    pub cue_image: Option<PathBuf>,
    pub count: usize,
    pub duration: f64,
    /// Every included Track's duration is known, so `duration` is their whole
    /// total. Says nothing about whether the original release is complete.
    pub duration_complete: bool,
    pub format: String,
    /// Its place in a release of several discs.
    pub release: Option<ReleaseMembership>,
}

/// A disc's place in a release, as [`release_structure`] finds it among the
/// discs of its collection.
#[derive(Clone, Debug, PartialEq)]
pub struct ReleaseMembership {
    pub first: DiscId,
    pub title: String,
    pub number: u32,
    pub subtitle: String,
}

/// The unfiltered collection shelf, without track rows, covers or durations.
pub struct DiscStructure {
    pub id: DiscId,
    pub title: String,
    pub is_disc: bool,
    pub release: Option<ReleaseMembership>,
}

struct DiscCandidate {
    id: DiscId,
    folder: PathBuf,
    title: String,
    number: Option<u32>,
    authored: bool,
    release: Option<ReleaseMembership>,
}

impl DiscCandidate {
    fn is_release(&self) -> bool {
        self.authored
            || self.number.is_some_and(|number| number > 0)
            || self
                .folder
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(release_structure::disc_folder)
                .is_some()
    }
}

fn joined_release(r: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<Option<ReleaseMembership>> {
    Ok(match r.get(at)? {
        Some(first) => Some(ReleaseMembership {
            first,
            title: r.get(at + 1)?,
            number: r.get(at + 2)?,
            subtitle: r.get(at + 3)?,
        }),
        None => None,
    })
}

/// One page of the recordings a collection folder holds itself.
pub struct IndexedBranch {
    pub programs: Vec<DiscRow>,
    pub loose: Vec<Arc<Track>>,
    /// Where the next page starts when more recordings follow.
    pub next: Option<ContentsCursor>,
}

/// A position among a folder's discs and, within a loose disc, its Tracks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContentsCursor {
    pub disc: usize,
    pub track: usize,
}

/// Which discs a disc query reads.
#[derive(Clone)]
enum Discs<'a> {
    Disc(DiscId),
    Root(Option<RootId>),
    TreeFolders(RootId, &'a [PathBuf]),
    Release(&'a ReleaseContents),
    Artist(super::ArtistId),
    PerformedBy(super::ArtistId),
    Catalog,
}

struct ReleaseContents {
    discs: Vec<DiscId>,
}

// A release keeps the sort position of its first authored disc even when
// the track filter excludes every recording on that disc.
const FAMILY_JOIN: &str = "LEFT JOIN discs family ON family.id = coalesce(d.first_id, al.id)";
const FAMILY_ORDER: &str = "family.id IS NULL, coalesce(family.year, 4294967295),
    family.sort_key, family.id, d.number";
const TRACK_ORDER: &str = "t.ordinal, coalesce(t.number, 4294967295), s.path_key, t.id";

enum ListingContext<'a> {
    FlatTable {
        child: Option<Scope>,
        discs: &'a [DiscId],
    },
    Default,
    Release(&'a [DiscId]),
    Collection,
}

pub struct RegisteredDisc {
    pub root: RootId,
    pub disc: DiscId,
    pub title: String,
    pub track: TrackId,
    pub release: Option<ReleaseMembership>,
}

/// A materialized view: its ordered keys and their total duration.
#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub keys: Vec<i64>,
    pub duration: Option<f64>,
    /// Complete program metadata when the visible rows were filtered or sorted.
    pub page_discs: Option<Vec<DiscRow>>,
    /// Bytes in distinct source files across the complete disc or release page.
    pub page_source_bytes: Option<u64>,
    /// Every disc of the release a disc page belongs to, in authored order,
    /// for its disc navigator. A release page lists them already.
    pub release_discs: Option<Vec<DiscRow>>,
    /// Playlist occurrences have distinct keys. Keep their Track IDs in display order.
    pub playlist_tracks: Vec<TrackId>,
    /// Up to two distinct normalized performer credits for album track-list layout.
    pub page_performer_credits: Vec<String>,
    /// First matching row of an explicitly requested child in a flat table.
    pub child_row: Option<(Scope, i64)>,
}

impl Store {
    /// Resolve folder rows only when the catalog still names this source and CUE interval.
    pub fn preview_rows(&self, tracks: &[Arc<Track>]) -> Result<Vec<Option<Row>>> {
        let ids = tracks
            .iter()
            .map(|track| match track.library_id {
                Some(id) => Ok(Some(id)),
                None => self.find(&super::Locator::of(track)),
            })
            .collect::<Result<Vec<_>>>()?;
        let wanted = ids.iter().flatten().copied().collect::<Vec<_>>();
        let rows: HashMap<_, _> = self
            .rows(
                Scope::Library(None),
                &wanted.iter().map(|id| id.get()).collect::<Vec<_>>(),
            )?
            .into_iter()
            .map(|row| (row.id, row))
            .collect();
        Ok(ids
            .into_iter()
            .zip(tracks)
            .map(|(id, track)| {
                rows.get(&id?)
                    .filter(|row| super::Locator::of(&row.track) == super::Locator::of(track))
                    .cloned()
            })
            .collect())
    }

    /// The ordered keys of a view.
    #[cfg(any(test, feature = "test-support"))]
    pub fn keys(&self, q: &Query) -> Result<Vec<i64>> {
        Ok(self.listing(q)?.keys)
    }
    pub fn listing(&self, q: &Query) -> Result<Listing> {
        self.listing_in_order(q, ListingContext::Default)
    }

    /// Follow the same structural order as the collection shelf, retaining
    /// its search and including loose recordings in authored collection play.
    pub fn collection_keys(&self, scope: Scope, search: String) -> Result<Vec<i64>> {
        anyhow::ensure!(
            matches!(scope, Scope::Library(_)),
            "Expected a collection scope"
        );
        Ok(self
            .listing_in_order(
                &Query {
                    scope,
                    search,
                    order: None,
                },
                ListingContext::Collection,
            )?
            .keys)
    }

    fn listing_in_order(&self, q: &Query, context: ListingContext<'_>) -> Result<Listing> {
        if q.scope == Scope::RecentlyPlayed && q.search.trim().is_empty() && q.order.is_none() {
            let mut stmt = self.db.prepare_cached(
                "SELECT recent.track_id, t.duration FROM listening_totals recent
                 CROSS JOIN tracks t ON t.id = recent.track_id
                 WHERE recent.last_played IS NOT NULL
                 ORDER BY recent.last_played DESC, recent.track_id",
            )?;
            let mut listing = Listing {
                duration: Some(0.),
                ..Default::default()
            };
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                listing.keys.push(r.get(0)?);
                listing.duration = listing
                    .duration
                    .zip(r.get::<_, Option<f64>>(1)?)
                    .map(|(sum, d)| sum + d);
            }
            return Ok(listing);
        }
        let mut args: Vec<Box<dyn ToSql>> = vec![];
        let release_order;
        let (key, from, mut filter, default) = match q.scope {
            Scope::Release(first) => {
                // Album ids come from the database, so they are inlined.
                let resolved;
                let discs = if let ListingContext::Release(discs) = context {
                    discs
                } else {
                    resolved = self.release_discs(first)?;
                    &resolved
                };
                let ids = discs.iter().map(i64::to_string).collect::<Vec<_>>();
                release_order = format!(
                    "CASE t.disc_id {} END, t.ordinal, coalesce(t.number, 4294967295), s.path_key, t.id",
                    ids.iter()
                        .enumerate()
                        .map(|(i, id)| format!("WHEN {id} THEN {i}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
                (
                    "t.id",
                    "tracks t",
                    vec![format!(
                        "t.disc_id IN ({}) AND t.present = 1",
                        ids.join(",")
                    )],
                    release_order.as_str(),
                )
            }
            scope @ (Scope::Library(_)
            | Scope::Artist(_)
            | Scope::ArtistReleases(_)
            | Scope::Releases) => (
                "t.id",
                "tracks t LEFT JOIN discs al ON al.id = t.disc_id",
                vec![match scope {
                    Scope::Library(Some(root)) => {
                        args.push(Box::new(root));
                        format!("t.root_id = ?{} AND t.present = 1", args.len())
                    }
                    Scope::Library(None) => "t.root_id IS NOT NULL AND t.present = 1".into(),
                    Scope::Releases => {
                        "t.root_id IS NOT NULL AND t.present = 1 AND al.is_release = 1".into()
                    }
                    Scope::Artist(id) => {
                        args.push(Box::new(id.0));
                        super::artist_credits::tracks_of(args.len())
                    }
                    Scope::ArtistReleases(id) => {
                        args.push(Box::new(id.0));
                        let related = super::artist_credits::discs_of(args.len());
                        format!(
                            "t.root_id IS NOT NULL AND t.present = 1 AND t.disc_id IN ({related})"
                        )
                    }
                    _ => unreachable!(),
                }],
                "coalesce(al.year, 4294967295), al.sort_key, al.id, t.ordinal, coalesce(t.number, 4294967295), s.path_key, t.id",
            ),
            Scope::Disc(disc) => {
                args.push(Box::new(disc));
                (
                    "t.id",
                    "tracks t",
                    vec![format!("t.disc_id = ?{} AND t.present = 1", args.len())],
                    "t.ordinal, coalesce(t.number, 4294967295), s.path_key, t.id",
                )
            }
            Scope::Liked => (
                "t.id",
                "likes lk JOIN tracks t ON t.id = lk.track_id",
                vec![],
                "lk.liked_at DESC, t.id",
            ),
            Scope::RecentlyPlayed => (
                "t.id",
                "listening_totals recent JOIN tracks t ON t.id = recent.track_id",
                vec!["recent.last_played IS NOT NULL".into()],
                "recent.last_played DESC, recent.track_id",
            ),
            Scope::Playlist(p) => {
                args.push(Box::new(p));
                (
                    "e.id",
                    "playlist_entries e JOIN tracks t ON t.id = e.track_id",
                    vec![format!("e.playlist_id = ?{}", args.len())],
                    "e.position, e.id",
                )
            }
        };
        filter.extend(Term::parse(&q.search).iter().map(|t| t.sql(&mut args)));
        let (family_join, default) = if matches!(context, ListingContext::Collection) {
            (
                format!("LEFT JOIN release_discs d ON d.disc_id = al.id {FAMILY_JOIN}"),
                format!("{FAMILY_ORDER}, {TRACK_ORDER}"),
            )
        } else {
            (String::new(), default.to_owned())
        };
        let order = match q.order {
            Some((o, desc)) => format!(
                "{} {}, {default}",
                order_sql(o),
                if desc { "DESC" } else { "ASC" }
            ),
            None => default,
        };
        let page = matches!(q.scope, Scope::Disc(_) | Scope::Release(_));
        let artist = if page { ", t.artist_key" } else { "" };
        let sql = format!(
            "SELECT {key}, t.duration, t.disc_id, t.id{artist} FROM {from} {family_join}
             JOIN files s ON s.id = t.source
             LEFT JOIN ratings r ON r.track_id = t.id
             LEFT JOIN likes l ON l.track_id = t.id
             LEFT JOIN listening_totals lt ON lt.track_id = t.id
             {} ORDER BY {order}",
            where_clause(&filter)
        );
        let mut stmt = self.db.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(args.iter()))?;
        let mut listing = Listing {
            duration: Some(0.),
            ..Default::default()
        };
        while let Some(r) = rows.next()? {
            let key = r.get(0)?;
            if page && listing.page_performer_credits.len() < 2 {
                let performer_credit = r.get_ref(4)?.as_str()?;
                if !performer_credit.is_empty()
                    && listing
                        .page_performer_credits
                        .first()
                        .is_none_or(|credit| credit != performer_credit)
                {
                    listing
                        .page_performer_credits
                        .push(performer_credit.to_owned());
                }
            }
            if let ListingContext::FlatTable { child, discs } = context {
                if q.scope.keys_are_entries() {
                    listing.playlist_tracks.push(r.get(3)?);
                }
                if listing.child_row.is_none()
                    && let Some(child) = child
                    && let Some(disc) = r.get::<_, Option<DiscId>>(2)?
                    && discs.contains(&disc)
                {
                    listing.child_row = Some((child, key));
                }
            }
            listing.keys.push(key);
            listing.duration = listing
                .duration
                .zip(r.get::<_, Option<f64>>(1)?)
                .map(|(sum, d)| sum + d);
        }
        Ok(listing)
    }

    /// Read keys and section counts from the same SQLite snapshot during indexing.
    pub fn table_listing(
        &self,
        query: &Query,
        grouped: bool,
        child: Option<Scope>,
    ) -> Result<(Listing, Vec<DiscRow>)> {
        let snapshot = self.db.unchecked_transaction()?;
        let (mut listing, sections) = match query.scope {
            Scope::Library(root) if grouped => (
                self.listing_in_order(query, ListingContext::Collection)?,
                self.disc_rows(Discs::Root(root), &query.search)?,
            ),
            Scope::Artist(id) if grouped => (
                self.listing_in_order(query, ListingContext::Collection)?,
                self.disc_rows(Discs::PerformedBy(id), &query.search)?,
            ),
            Scope::Release(first) if grouped => {
                let release = self.release_contents(first)?;
                (
                    self.listing_in_order(query, ListingContext::Release(&release.discs))?,
                    self.disc_rows(Discs::Release(&release), &query.search)?,
                )
            }
            Scope::Disc(id) if grouped => (
                self.listing(query)?,
                self.disc_rows(Discs::Disc(id), &query.search)?,
            ),
            _ => {
                let discs = match child {
                    Some(Scope::Disc(id)) => vec![id],
                    Some(Scope::Release(id)) => self.release_discs(id)?,
                    _ => Vec::new(),
                };
                (
                    self.listing_in_order(
                        query,
                        ListingContext::FlatTable {
                            child,
                            discs: &discs,
                        },
                    )?,
                    vec![],
                )
            }
        };
        if !grouped || !query.search.is_empty() {
            listing.page_discs = match query.scope {
                Scope::Disc(id) => Some(self.disc_rows(Discs::Disc(id), "")?),
                Scope::Release(id) => {
                    Some(self.disc_rows(Discs::Release(&self.release_contents(id)?), "")?)
                }
                _ => None,
            };
        }
        if matches!(query.scope, Scope::Disc(_) | Scope::Release(_)) {
            let discs = listing.page_discs.as_deref().unwrap_or(&sections);
            let ids = discs
                .iter()
                .map(|disc| disc.id.to_string())
                .collect::<Vec<_>>()
                .join(",");
            listing.page_source_bytes = self
                .db
                .query_row(
                    &format!(
                        "SELECT sum(size) FROM files WHERE id IN (
                    SELECT source FROM tracks WHERE present = 1 AND disc_id IN ({ids})
                )"
                    ),
                    [],
                    |row| row.get::<_, Option<i64>>(0),
                )?
                .map(u64::try_from)
                .transpose()?;
        }
        // One indexed look-up of the few discs that share this disc's release.
        if let Scope::Disc(id) = query.scope {
            let release = self.release_contents(id)?;
            if release.discs.len() > 1 {
                listing.release_discs = Some(self.disc_rows(Discs::Release(&release), "")?);
            }
        }
        snapshot.commit()?;
        Ok((listing, sections))
    }

    pub fn registered_disc(&self, track: &Track) -> Result<Option<RegisteredDisc>> {
        self.registered_disc_for(&TrackLookup::from(track))
    }

    pub fn registered_disc_for(&self, lookup: &TrackLookup) -> Result<Option<RegisteredDisc>> {
        let key = match lookup {
            TrackLookup::Id(key) => Some(*key),
            TrackLookup::Locator(locator) => self.find(locator)?,
        };
        let Some(key) = key else { return Ok(None) };
        let disc = self
            .db
            .prepare_cached(
                "SELECT t.root_id, al.id, al.title, d.first_id, d.title, d.number, d.subtitle
             FROM tracks t JOIN discs al ON al.id = t.disc_id
             LEFT JOIN release_discs d ON d.disc_id = al.id
             WHERE t.id = ?1 AND t.present = 1",
            )?
            .query_row([key], |row| {
                let root: Option<RootId> = row.get(0)?;
                let disc = row.get(1)?;
                let title = row.get(2)?;
                let release = joined_release(row, 3)?;
                Ok(root.map(|root| RegisteredDisc {
                    root,
                    disc,
                    title,
                    track: key,
                    release,
                }))
            })
            .optional()?;
        anyhow::ensure!(
            !matches!(lookup, TrackLookup::Id(_)) || disc.is_some(),
            "The selected track is unavailable."
        );
        Ok(disc.flatten())
    }

    /// Resolve one recording against the unfiltered view. A playlist keeps
    /// its own occurrence identity, even when other entries play the same track.
    pub fn reveal_key(
        &self,
        scope: Scope,
        track: TrackId,
        occurrence: Option<crate::store::PlaylistOccurrence>,
    ) -> Result<Option<i64>> {
        if let Scope::Playlist(playlist) = scope {
            let exact = occurrence
                .filter(|entry| entry.playlist == playlist)
                .map(|entry| entry.entry);
            return Ok(self
                .db
                .prepare_cached(
                    "SELECT id FROM playlist_entries WHERE playlist_id = ?1 AND track_id = ?2
                   AND (?3 IS NULL OR id = ?3) ORDER BY position, id LIMIT 1",
                )?
                .query_row(params![playlist, track, exact], |r| r.get(0))
                .optional()?);
        }
        let (parameter, condition) = match scope {
            Scope::Library(None) => (0, "t.root_id IS NOT NULL".into()),
            Scope::Library(Some(root)) => (root, "t.root_id = ?1".into()),
            Scope::Disc(disc) => (disc, "t.disc_id = ?1".into()),
            Scope::Release(first) => (first, "coalesce(d.first_id, t.disc_id) = ?1".into()),
            Scope::ArtistReleases(artist) => (artist.0, format!("t.root_id IS NOT NULL AND t.disc_id IN ({})", super::artist_credits::discs_of(1))),
            Scope::Artist(artist) => (artist.0, super::artist_credits::tracks_of(1)),
            Scope::Releases => (0, "t.root_id IS NOT NULL AND al.is_release = 1".into()),
            Scope::Liked => (0, "EXISTS (SELECT 1 FROM likes WHERE track_id = t.id)".into()),
            Scope::RecentlyPlayed => (0, "EXISTS (SELECT 1 FROM listening_totals WHERE track_id = t.id AND last_played IS NOT NULL)".into()),
            Scope::Playlist(_) => unreachable!("playlists use entry identities"),
        };
        let query = format!(
            "SELECT t.id FROM tracks t
             LEFT JOIN discs al ON al.id = t.disc_id
             LEFT JOIN release_discs d ON d.disc_id = t.disc_id
             WHERE t.id = ?2 AND t.present = 1 AND {condition}"
        );
        Ok(self
            .db
            .prepare_cached(&query)?
            .query_row(params![parameter, track], |r| r.get(0))
            .optional()?)
    }

    pub fn tree_disc(&self, id: DiscId) -> Result<Option<DiscRow>> {
        Ok(self.disc_rows(Discs::Disc(id), "")?.pop())
    }

    pub fn root_location(&self, id: RootId) -> Result<(PathBuf, String)> {
        Ok(self
            .db
            .prepare_cached("SELECT path, name FROM roots WHERE id = ?1")?
            .query_row([id], |r| {
                Ok((PathBuf::from(r.get::<_, String>(0)?), r.get(1)?))
            })?)
    }

    /// The tracks of a disc, or with [`Scope::Release`] of every disc of a
    /// release, in authored order.
    pub fn disc_keys(&self, scope: Scope) -> Result<Vec<i64>> {
        Ok(self
            .listing(&Query {
                scope,
                search: String::new(),
                order: None,
            })?
            .keys)
    }

    pub fn disc_page(
        &self,
        id: DiscId,
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<Row>, Option<usize>)> {
        let mut stmt = self.db.prepare_cached(
            "SELECT t.id FROM tracks t JOIN files s ON s.id = t.source
             WHERE t.disc_id = ?1 AND t.present = 1
             ORDER BY t.ordinal, coalesce(t.number, 4294967295), s.path_key, t.id
             LIMIT ?2 OFFSET ?3",
        )?;
        let mut keys = stmt
            .query_map(params![id, limit as i64 + 1, offset as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let next = (keys.len() > limit).then_some(offset + limit);
        keys.truncate(limit);
        Ok((self.rows(Scope::Disc(id), &keys)?, next))
    }

    /// The rows for `keys`, in the same order. Keys that no longer exist are
    /// left out.
    pub fn rows(&self, scope: Scope, keys: &[i64]) -> Result<Vec<Row>> {
        let mut found: HashMap<i64, Row> = HashMap::with_capacity(keys.len());
        let (key, from, scope_filter) = if let Scope::Playlist(id) = scope {
            (
                "e.id",
                "playlist_entries e JOIN tracks t ON t.id = e.track_id",
                format!("AND e.playlist_id = {id}"),
            )
        } else {
            ("t.id", "tracks t", String::new())
        };
        for chunk in keys.chunks(500) {
            let marks = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT {key}, t.id, s.path, a.path, a.kind, t.part, t.start_tick, t.end_tick,
                    t.title, t.artist, t.album, t.number, t.disc_number, t.year, t.duration,
                    t.present AND s.present AND (a.present OR a.id = s.id), t.root_id, s.root_id,
                    s.verified_container, s.audio_scheme, s.verified_audio, t.disc_id, credit.name, t.format,
                    s.id, a.id, a.verified_container, coalesce(link.target,performer.artist), source_credit.tag_values, credit.tag_values
                 FROM {from} JOIN files s ON s.id = t.source JOIN files a ON a.id = t.anchor
                 LEFT JOIN artist_credits credit ON credit.id = t.album_artist_credit_id
                 LEFT JOIN artist_credits source_credit ON source_credit.id=t.performer_credit_id
                 LEFT JOIN artist_credit_members performer ON performer.credit=t.performer_credit_id AND performer.position=0 AND t.root_id IS NOT NULL
                    AND NOT EXISTS (SELECT 1 FROM artist_credit_members next WHERE next.credit=performer.credit AND next.position>0)
                 LEFT JOIN artist_links link ON link.source=performer.artist
                 WHERE {key} IN ({marks}) {scope_filter}"
            );
            let mut stmt = self.db.prepare_cached(&sql)?;
            let rows = stmt.query_map(params_from_iter(chunk.iter()), |r| {
                let source = PathBuf::from(r.get::<_, String>(2)?);
                let mut track = Track::file(source);
                let part: i64 = r.get(5)?;
                if r.get::<_, i64>(4)? == 1 {
                    track.cue = Some(CueSlice {
                        sheet: PathBuf::from(r.get::<_, String>(3)?),
                        number: part.max(0) as u8,
                        start_tick: r.get::<_, Option<i64>>(6)?.unwrap_or(0) as u64,
                        end_tick: r.get::<_, Option<i64>>(7)?.map(|v| v as u64),
                    });
                } else {
                    track.number = r.get(11)?;
                }
                track.library_id = Some(r.get(1)?);
                track.title = r.get(8)?;
                track.artist = r.get(9)?;
                track.album = r.get(10)?;
                track.disc_number = r.get(12)?;
                track.year = r.get(13)?;
                track.duration = r.get(14)?;
                track.album_artist = r.get(22)?;
                track.artist_values = super::artist_credits::tag_values(r, 28)?;
                track.album_artist_values = super::artist_credits::tag_values(r, 29)?;
                track.detected_format = r.get(23)?;
                Ok(Row {
                    key: r.get(0)?,
                    id: r.get(1)?,
                    track: Arc::new(track),
                    available: r.get(15)?,
                    disc: r.get(21)?,
                    root: r.get(16)?,
                    source_root: r.get(17)?,
                    performer_artist: r.get::<_, Option<i64>>(27)?.map(super::ArtistId),
                    source_id: r.get(24)?,
                    anchor_id: r.get(25)?,
                    part,
                    sheet_revision: r.get(26)?,
                    container: r.get(18)?,
                    audio_scheme: r.get(19)?,
                    audio: r.get(20)?,
                })
            })?;
            for row in rows {
                let row = row?;
                found.insert(row.key, row);
            }
        }
        Ok(keys.iter().filter_map(|k| found.remove(k)).collect())
    }

    /// The track ids behind view keys, in order.
    pub fn track_ids(&self, scope: Scope, keys: &[i64]) -> Result<Vec<TrackId>> {
        let Scope::Playlist(playlist) = scope else {
            return Ok(keys.iter().copied().map(TrackId::from_key).collect());
        };
        let mut lookup = self.db.prepare_cached(
            "SELECT track_id FROM playlist_entries WHERE playlist_id = ?1 AND id = ?2",
        )?;
        keys.iter()
            .map(|key| Ok(lookup.query_row(rusqlite::params![playlist, key], |row| row.get(0))?))
            .collect()
    }

    /// The discs of a collection view that hold matching tracks.
    pub fn discs(&self, root: Option<RootId>, search: &str) -> Result<Vec<DiscRow>> {
        self.disc_rows(Discs::Root(root), search)
    }

    pub fn collection_discs(&self, scope: Scope, search: &str) -> Result<Vec<DiscRow>> {
        match scope {
            Scope::Library(root) => self.discs(root, search),
            Scope::ArtistReleases(id) => self.disc_rows(Discs::Artist(id), search),
            Scope::Releases => self.disc_rows(Discs::Catalog, search),
            _ => anyhow::bail!("Expected a collection scope"),
        }
    }

    /// Whether an indexed disc belongs to a release of several discs.
    pub fn membership(&self, disc: DiscId) -> Result<Option<ReleaseMembership>> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT first_id, title, number, subtitle FROM release_discs WHERE disc_id = ?1",
            )?
            .query_row([disc], |r| joined_release(r, 0))
            .optional()?
            .flatten())
    }

    /// The discs of one release in disc order, or the album alone.
    pub fn release_discs(&self, disc: DiscId) -> Result<Vec<DiscId>> {
        Ok(self.release_contents(disc)?.discs)
    }

    fn release_contents(&self, disc: DiscId) -> Result<ReleaseContents> {
        let mut stmt = self.db.prepare_cached(
            "SELECT disc_id FROM release_discs
             WHERE first_id = (SELECT first_id FROM release_discs WHERE disc_id = ?1)
             ORDER BY number",
        )?;
        let mut discs = stmt
            .query_map([disc], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if discs.is_empty() {
            discs.push(disc);
        }
        Ok(ReleaseContents { discs })
    }

    pub(super) fn listening_release(
        &self,
        track: TrackId,
        disc: Option<DiscId>,
    ) -> Result<Option<(DiscId, String)>> {
        if let Some(release) = self
            .db
            .query_row(
                "SELECT release_id,title FROM listening_release_evidence WHERE track_id=?1",
                [track],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
        {
            return Ok(Some(release));
        }
        let Some(disc) = disc else { return Ok(None) };
        Ok((
            disc,
            self.db
                .query_row("SELECT title FROM discs WHERE id=?1", [disc], |r| r.get(0))?,
        )
            .into())
    }

    pub(super) fn remember_listening_releases(
        &self,
        tx: &rusqlite::Transaction<'_>,
        root: RootId,
    ) -> Result<()> {
        let mut releases = std::collections::BTreeMap::new();
        let mut stmt = tx.prepare_cached(
            "SELECT d.disc_id, d.first_id, d.title FROM release_discs d
             JOIN discs a ON a.id = d.disc_id WHERE a.root_id = ?1",
        )?;
        for member in stmt.query_map([root], |r| {
            Ok((
                r.get::<_, DiscId>(0)?,
                r.get::<_, DiscId>(1)?,
                r.get::<_, String>(2)?,
            ))
        })? {
            let (disc_id, first, title) = member?;
            releases
                .entry(first)
                .or_insert_with(Vec::new)
                .push((disc_id, title));
        }
        for (first, discs) in releases {
            let mut known = std::collections::BTreeSet::new();
            for (disc_id, _) in &discs {
                let mut stmt = tx.prepare_cached(
                    "SELECT DISTINCT e.release_id FROM tracks t
                     JOIN listening_release_evidence e ON e.track_id=t.id
                     WHERE t.disc_id=?1 AND t.root_id=?2 AND t.present",
                )?;
                for id in stmt.query_map(params![disc_id, root], |r| r.get::<_, DiscId>(0))? {
                    known.insert(id?);
                }
            }
            // Earlier distinct releases can coexist after tag edits. Keep the
            // established assignments when new evidence is ambiguous.
            if known.len() > 1 {
                continue;
            }
            let release = known.first().copied().unwrap_or(first);
            for (disc_id, title) in discs {
                tx.prepare_cached(
                    "INSERT INTO listening_release_evidence
                     SELECT id,?3,?4 FROM tracks WHERE disc_id=?1 AND root_id=?2 AND present
                     ON CONFLICT(track_id) DO NOTHING",
                )?
                .execute(params![disc_id, root, release, title])?;
                if disc_id != release {
                    // Repair earlier standalone attribution only for recordings
                    // with evidence in this specific authored disc.
                    tx.prepare_cached(
                        "UPDATE listening_occurrences SET release_key=?3
                         WHERE track_id IN (
                            SELECT id FROM tracks WHERE disc_id=?1 AND root_id=?2 AND present
                         ) AND release_key=?4",
                    )?
                    .execute(params![
                        disc_id,
                        root,
                        format!("release:{release}"),
                        format!("release:{disc_id}")
                    ])?;
                }
            }
        }
        Ok(())
    }

    pub fn navigation_discs(
        &self,
        root: Option<RootId>,
        disc: DiscId,
    ) -> Result<Option<(RootId, Vec<DiscStructure>)>> {
        let root = match root {
            Some(root) => Some(root),
            None => self.disc_root(disc)?,
        };
        root.map(|root| Ok((root, self.disc_structure(Some(root))?)))
            .transpose()
    }

    fn disc_structure(&self, root: Option<RootId>) -> Result<Vec<DiscStructure>> {
        Ok(Self::structure_candidates(&self.db, root)?
            .into_iter()
            .map(|disc| {
                let is_disc = disc.is_release();
                DiscStructure {
                    id: disc.id,
                    title: disc.title,
                    is_disc,
                    release: disc.release,
                }
            })
            .collect())
    }

    fn structure_candidates(
        db: &rusqlite::Connection,
        root: Option<RootId>,
    ) -> Result<Vec<DiscCandidate>> {
        let (filter, args): (&str, Vec<RootId>) = match root {
            Some(root) => ("al.root_id = ?1", vec![root]),
            None => ("al.root_id IS NOT NULL", vec![]),
        };
        // One indexed look-up per disc rather than a pass over every track.
        let sql = format!(
            "SELECT al.id, al.folder, al.title,
                (SELECT min(t.disc_number) FROM tracks t INDEXED BY tracks_disc
                 WHERE t.disc_id = al.id AND t.present = 1 AND t.root_id = al.root_id),
                al.key LIKE 'sheet:%' OR EXISTS(SELECT 1 FROM tracks t INDEXED BY tracks_disc
                 WHERE t.disc_id = al.id AND t.present = 1 AND t.root_id = al.root_id
                   AND trim(t.album) <> ''),
                d.first_id, d.title, d.number, d.subtitle
             FROM discs al LEFT JOIN release_discs d ON d.disc_id = al.id
             WHERE {filter} AND EXISTS(SELECT 1 FROM tracks t INDEXED BY tracks_disc
                 WHERE t.disc_id = al.id AND t.present = 1 AND t.root_id = al.root_id)
             ORDER BY coalesce(al.year, 4294967295), al.sort_key, al.id"
        );
        let mut stmt = db.prepare_cached(&sql)?;
        let discs = stmt
            .query_map(params_from_iter(args.iter()), |r| {
                Ok(DiscCandidate {
                    id: r.get(0)?,
                    folder: PathBuf::from(r.get::<_, String>(1)?),
                    title: r.get(2)?,
                    number: r.get(3)?,
                    authored: r.get(4)?,
                    release: joined_release(r, 5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(discs)
    }

    pub(super) fn refresh_release_index(
        tx: &rusqlite::Transaction<'_>,
        root: RootId,
    ) -> Result<()> {
        tx.execute(
            "UPDATE discs AS a SET is_release = 0, album_artist_credit_id = (
                SELECT min(t.album_artist_credit_id) FROM tracks t JOIN artist_credits c ON c.id=t.album_artist_credit_id
                WHERE t.disc_id = a.id AND t.root_id = a.root_id AND t.present = 1
                HAVING min(c.name_key) = max(c.name_key) AND min(c.tag_values) = max(c.tag_values)
             ) WHERE a.root_id = ?1",
            [root],
        )?;
        tx.execute(
            "DELETE FROM release_discs WHERE disc_id IN (SELECT id FROM discs WHERE root_id = ?1)",
            [root],
        )?;
        Self::publish_release_index(tx, root, |_| true)
    }

    // Only closed families have enough evidence for sibling exclusivity.
    // Previously published families retain their first-disc identity.
    pub(super) fn publish_release_index(
        tx: &rusqlite::Transaction<'_>,
        root: RootId,
        closed: impl Fn(&std::path::Path) -> bool,
    ) -> Result<()> {
        let discs = Self::structure_candidates(tx, Some(root))?;
        let mut mark = tx.prepare_cached("UPDATE discs SET is_release = 1 WHERE id = ?1")?;
        for disc in &discs {
            if disc.is_release() && closed(&disc.folder) {
                mark.execute([disc.id])?;
            }
        }
        let candidates: Vec<_> = discs
            .iter()
            .map(|disc| release_structure::Candidate {
                folder: &disc.folder,
                title: &disc.title,
                number: disc.number,
            })
            .collect();
        let mut insert = tx.prepare_cached(
            "INSERT INTO release_discs(disc_id,first_id,title,number,subtitle)
             VALUES(?1,?2,?3,?4,?5) ON CONFLICT(disc_id) DO NOTHING",
        )?;
        for g in release_structure::releases(&candidates) {
            if !g.discs.iter().all(|i| closed(&discs[*i].folder)) {
                continue;
            }
            let first = discs[g.discs[0]].id;
            for (n, &i) in g.discs.iter().enumerate() {
                insert.execute(params![
                    discs[i].id,
                    first,
                    g.title,
                    n as u32 + 1,
                    g.subtitles[n]
                ])?;
            }
        }
        Ok(())
    }

    /// The musical programs and loose recordings owned by this directory,
    /// at most `limit` of them from `at`. Named disc siblings can form a
    /// release when the catalog confirms they account for every program
    /// under the directory. Every statement is bounded by `limit`.
    pub fn tree_folder(
        &self,
        root: RootId,
        path: &Path,
        at: ContentsCursor,
        limit: usize,
    ) -> Result<IndexedBranch> {
        let limit = limit.max(1);
        let snapshot = self.db.unchecked_transaction()?;
        let mut folders = vec![path.to_owned()];
        let page = Some((limit + 1, at.disc));
        let mut discs = self.disc_row_page(Discs::TreeFolders(root, &folders), "", page)?;
        if at == ContentsCursor::default() && discs.is_empty() {
            let dirs = self.disc_candidates(root, path)?;
            if !dirs.is_empty() {
                folders = dirs;
                discs = self.disc_row_page(Discs::TreeFolders(root, &folders), "", page)?;
            }
        }
        let more_discs = discs.len() > limit;
        discs.truncate(limit);
        let mut programs = Vec::new();
        let mut loose = Vec::new();
        let mut next = None;
        for (index, disc) in discs.into_iter().enumerate() {
            let position = at.disc + index;
            if programs.len() + loose.len() >= limit {
                next = Some(ContentsCursor {
                    disc: position,
                    track: 0,
                });
                break;
            }
            if disc.authored
                || disc
                    .folder
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(release_structure::disc_folder)
                    .is_some()
            {
                programs.push(disc);
                continue;
            }
            let first = if position == at.disc { at.track } else { 0 };
            let room = limit - programs.len() - loose.len();
            let (rows, continuation) = self.disc_page(disc.id, first, room)?;
            loose.extend(
                rows.into_iter()
                    .filter(|row| row.available)
                    .map(|row| row.track),
            );
            if let Some(continuation) = continuation {
                next = Some(ContentsCursor {
                    disc: position,
                    track: continuation,
                });
                break;
            }
        }
        if next.is_none() && more_discs {
            next = Some(ContentsCursor {
                disc: at.disc + limit,
                track: 0,
            });
        }
        snapshot.commit()?;
        Ok(IndexedBranch {
            programs,
            loose,
            next,
        })
    }

    pub(crate) fn visit_matching_folders(
        &self,
        root: Option<RootId>,
        search: &str,
        mut visit: impl FnMut(PathBuf) -> Result<()>,
    ) -> Result<()> {
        let mut args: Vec<Box<dyn ToSql>> = vec![];
        let mut filter = vec!["t.present = 1".to_owned()];
        match root {
            Some(root) => {
                args.push(Box::new(root));
                filter.push(format!("t.root_id = ?{}", args.len()));
            }
            None => filter.push("t.root_id IS NOT NULL".into()),
        }
        let terms = Term::parse(search);
        if terms.is_empty() {
            return Ok(());
        }
        filter.extend(terms.iter().map(|t| t.sql(&mut args)));
        let sql = format!(
            "SELECT DISTINCT al.folder FROM tracks t JOIN discs al ON al.id = t.disc_id
             JOIN files s ON s.id = t.source
             LEFT JOIN ratings r ON r.track_id = t.id
             LEFT JOIN likes l ON l.track_id = t.id
             {}",
            where_clause(&filter)
        );
        let mut stmt = self.db.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(args.iter()))?;
        while let Some(row) = rows.next()? {
            visit(PathBuf::from(row.get::<_, String>(0)?))?;
        }
        Ok(())
    }

    /// Named disc folders directly below `path` that hold every indexed
    /// program under it, so they can form one release. At most 32 are read.
    fn disc_candidates(&self, root: RootId, path: &Path) -> Result<Vec<PathBuf>> {
        let sep = std::path::MAIN_SEPARATOR;
        let prefix = format!("{}{sep}", super::path_key(path).trim_end_matches(sep));
        let next = char::from_u32(u32::from(sep) + 1).expect("path separator");
        let upper = format!("{}{next}", prefix.trim_end_matches(sep));
        let mut statement = self.db.prepare_cached(
            "SELECT DISTINCT substr(al.folder, length(?2) + 1,
                        instr(substr(al.folder, length(?2) + 1) || ?4, ?4) - 1) AS child
             FROM discs al WHERE al.root_id = ?1 AND al.sort_key >= ?2 AND al.sort_key < ?3
               AND child <> '' AND EXISTS(SELECT 1 FROM tracks t
                   WHERE t.disc_id = al.id AND t.root_id = al.root_id AND t.present)
             ORDER BY child COLLATE NOCASE LIMIT 33",
        )?;
        let dirs: Vec<PathBuf> = statement
            .query_map(params![root, prefix, upper, sep.to_string()], |r| {
                Ok(path.join(r.get::<_, String>(0)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let named = (2..=32).contains(&dirs.len())
            && dirs.iter().all(|dir| {
                dir.file_name()
                    .and_then(|n| n.to_str())
                    .and_then(release_structure::disc_folder)
                    .is_some()
            });
        if !named {
            return Ok(Vec::new());
        }
        let count: i64 = self.db.query_row(
            "SELECT count(*) FROM discs al
             WHERE al.root_id = ?1 AND al.sort_key >= ?2 AND al.sort_key < ?3
               AND EXISTS(SELECT 1 FROM tracks t WHERE t.disc_id = al.id AND t.root_id = al.root_id AND t.present)",
            params![root, prefix, upper],
            |r| r.get(0),
        )?;
        Ok(if count == dirs.len() as i64 {
            dirs
        } else {
            Vec::new()
        })
    }

    fn disc_rows(&self, discs: Discs, search: &str) -> Result<Vec<DiscRow>> {
        self.disc_row_page(discs, search, None)
    }

    /// Disc rows, at most `page.0` of them after skipping `page.1`.
    fn disc_row_page(
        &self,
        discs: Discs,
        search: &str,
        page: Option<(usize, usize)>,
    ) -> Result<Vec<DiscRow>> {
        let mut rows = Vec::new();
        self.visit_discs(discs.clone(), search, page, |row| {
            rows.push(row);
            Ok(())
        })?;
        if matches!(discs, Discs::Release(_)) {
            rows.sort_by_key(|row| row.release.as_ref().map(|r| r.number));
        }
        Ok(rows)
    }

    pub fn visit_releases(
        &self,
        search: &str,
        visit: impl FnMut(DiscRow) -> Result<()>,
    ) -> Result<()> {
        self.visit_discs(Discs::Catalog, search, None, visit)
    }

    fn visit_discs(
        &self,
        discs: Discs,
        search: &str,
        page: Option<(usize, usize)>,
        mut visit: impl FnMut(DiscRow) -> Result<()>,
    ) -> Result<()> {
        let mut args: Vec<Box<dyn ToSql>> = vec![];
        let mut filter = vec![match &discs {
            Discs::Disc(id) => {
                args.push(Box::new(*id));
                format!("t.disc_id = ?{} AND t.present = 1", args.len())
            }
            Discs::Root(Some(root)) => {
                args.push(Box::new(*root));
                format!("t.root_id = ?{} AND t.present = 1", args.len())
            }
            Discs::Root(None) => "t.root_id IS NOT NULL AND t.present = 1".into(),
            Discs::Catalog => {
                "t.root_id IS NOT NULL AND t.present = 1 AND al.is_release = 1".into()
            }
            Discs::TreeFolders(root, folders) => {
                args.push(Box::new(*root));
                let values = folders
                    .iter()
                    .map(|path| {
                        args.push(Box::new(super::path_key(path)));
                        format!("?{}", args.len())
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    "t.root_id = ?1 AND al.root_id = ?1 AND t.present = 1 AND
                    substr(al.sort_key, 1, instr(al.sort_key, char(1)) - 1) IN ({values})"
                )
            }
            Discs::Release(release) => format!(
                "t.disc_id IN ({}) AND t.present = 1",
                release
                    .discs
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Discs::Artist(artist) => {
                args.push(Box::new(artist.0));
                let discs = super::artist_credits::discs_of(args.len());
                format!("t.present = 1 AND t.root_id IS NOT NULL AND t.disc_id IN ({discs})")
            }
            Discs::PerformedBy(artist) => {
                args.push(Box::new(artist.0));
                super::artist_credits::tracks_of(args.len())
            }
        }];
        filter.extend(Term::parse(search).iter().map(|t| t.sql(&mut args)));
        // Section artwork belongs to the complete CUE, independent of
        // which chapters pass the outer query's filter.
        let (family_join, order) = match discs {
            Discs::Root(_) | Discs::Catalog | Discs::Artist(_) | Discs::PerformedBy(_) => {
                (FAMILY_JOIN, FAMILY_ORDER)
            }
            _ => ("", "coalesce(al.year, 4294967295), al.sort_key, al.id"),
        };
        let sql = format!(
            "SELECT al.id, al.title, al.year, al.folder, count(t.id),
                total(t.duration), count(t.duration) = count(t.id),
                CASE WHEN min(t.format) = max(t.format) THEN min(t.format) ELSE 'Mixed' END,
                ro.path, min(t.disc_number), ro.id,
                CASE WHEN min(t.start_tick) IS NOT NULL THEN (
                    SELECT CASE WHEN min(ch.source) = max(ch.source) THEN min(audio.path) END
                    FROM tracks ch JOIN files audio ON audio.id = ch.source
                    WHERE ch.disc_id = al.id AND ch.present = 1
                ) END,
                al.key LIKE 'sheet:%' OR max(trim(t.album) <> '') OR max(coalesce(t.disc_number,0)) > 0,
                credit.name, d.first_id, d.title, d.number, d.subtitle,
                CASE WHEN d.first_id IS NULL THEN al.year ELSE (
                    SELECT min(member.year) FROM release_discs sibling
                    JOIN discs member ON member.id = sibling.disc_id
                    WHERE sibling.first_id = d.first_id
                    HAVING count(member.year) = count(*) AND min(member.year) = max(member.year)
                ) END
             FROM tracks t JOIN discs al ON al.id = t.disc_id
             LEFT JOIN release_discs d ON d.disc_id = al.id
             {family_join}
             LEFT JOIN artist_credits credit ON credit.id = al.album_artist_credit_id
             JOIN files s ON s.id = t.source
             LEFT JOIN roots ro ON ro.id = t.root_id
             LEFT JOIN ratings r ON r.track_id = t.id
             LEFT JOIN likes l ON l.track_id = t.id
             {} GROUP BY al.id
             ORDER BY {order}{}",
            where_clause(&filter),
            page.map_or_else(String::new, |(limit, offset)| format!(
                " LIMIT {limit} OFFSET {offset}"
            )),
        );
        let mut stmt = self.db.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(args.iter()), |r| {
            let folder = PathBuf::from(r.get::<_, String>(3)?);
            let root: Option<String> = r.get(8)?;
            let folder = root
                .filter(|_| !matches!(discs, Discs::TreeFolders(..)))
                .and_then(|root| folder.strip_prefix(root).ok().map(PathBuf::from))
                .unwrap_or(folder);
            Ok(DiscRow {
                id: r.get(0)?,
                root: r.get(10)?,
                title: r.get(1)?,
                album_artist: r.get::<_, Option<String>>(13)?.map(|s| s.trim().to_owned()),
                year: r.get(2)?,
                heading_year: r.get(18)?,
                folder,
                authored: r.get(12)?,
                disc_number: r.get(9)?,
                cue_image: r.get::<_, Option<String>>(11)?.map(PathBuf::from),
                count: r.get::<_, i64>(4)? as usize,
                duration: r.get(5)?,
                duration_complete: r.get(6)?,
                format: r.get(7)?,
                release: if matches!(discs, Discs::TreeFolders(..)) {
                    None
                } else {
                    joined_release(r, 14)?
                },
            })
        })?;
        for row in rows {
            visit(row?)?;
        }
        Ok(())
    }
    fn disc_root(&self, disc: DiscId) -> Result<Option<RootId>> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT t.root_id FROM tracks t WHERE t.disc_id = ?1 AND t.present = 1 LIMIT 1",
            )?
            .query_row([disc], |r| r.get(0))
            .optional()?
            .flatten())
    }
}

fn where_clause(filter: &[String]) -> String {
    if filter.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", filter.join(" AND "))
    }
}
