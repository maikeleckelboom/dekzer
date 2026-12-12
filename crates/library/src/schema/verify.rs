//! `verify_personal`: a canonical, ordered, hashed view of everything the
//! library must never lose.
//!
//! Each [`Section`] reads one kind of personal datum in a fixed order and
//! hashes its values, so two stores compare by meaning rather than by
//! layout: Favorites, ratings, playlists with entries in `playlist_id,
//! position, id` order, listening occurrences and their minutes, registered
//! collections, the Track and file identities personal data refers to,
//! authored identities and the digests of their images, authored release
//! artwork, cue points, booklet order and `catalog_identity`.
use anyhow::{Context, Result};
use rusqlite::Connection;
pub use schema_migrations::view::{Section, View};
use std::path::Path;

/// Each section's canonical query. Columns are the meaning of the datum;
/// rows are ordered completely, so equal data hashes equally.
const SECTIONS: &[(&str, &str)] = &[
    (
        "catalog identity",
        "SELECT instance FROM catalog_identity ORDER BY id",
    ),
    (
        "registered collections",
        "SELECT id, path, path_key, name, added_at FROM roots ORDER BY id",
    ),
    ("library organization", "SELECT arrangement FROM personal_organization WHERE id=1"),
    (
        "favorites",
        "SELECT track_id, liked_at FROM likes ORDER BY track_id",
    ),
    (
        "ratings",
        "SELECT track_id, stars, rated_at FROM ratings ORDER BY track_id",
    ),
    (
        "playlists",
        "SELECT id, name, created_at, modified_at FROM playlists ORDER BY id",
    ),
    (
        "playlist entries",
        "SELECT playlist_id, position, id, track_id, added_at FROM playlist_entries
         ORDER BY playlist_id, position, id",
    ),
    (
        "listening occurrences",
        "SELECT id, token, track_id, title, artist, artist_key, album, release_key, search,
            snapshot, started_at, activity_at, ended_at, reason, credited_us, qualified_at, checkpoint
         FROM listening_occurrences ORDER BY id",
    ),
    (
        "listening minutes",
        "SELECT occurrence_id, minute, credited_us FROM listening_minutes
         ORDER BY occurrence_id, minute",
    ),
    (
        "referenced tracks",
        "SELECT t.id, t.anchor, t.part, t.source, t.start_tick, t.end_tick,
            a.path_key, a.kind, s.path_key, s.audio_scheme, s.verified_audio, s.verified_container
         FROM tracks t JOIN files a ON a.id = t.anchor JOIN files s ON s.id = t.source
         WHERE t.id IN (SELECT track_id FROM likes UNION SELECT track_id FROM ratings
             UNION SELECT track_id FROM playlist_entries UNION SELECT track_id FROM listening_occurrences
             UNION SELECT track_id FROM musical_markers UNION SELECT track_id FROM musical_corrections
             UNION SELECT track FROM catalog_owner_witnesses UNION SELECT track FROM track_artist_edits)
         ORDER BY t.id",
    ),
    (
        "cue points",
        "SELECT id, track_id, audio_scheme, audio_digest, stream_id, sample_rate, source_frames,
            first_frame, end_frame, frame, name, color, revision
         FROM musical_markers ORDER BY id",
    ),
    (
        "musical corrections",
        "SELECT track_id,binding,interpretation FROM musical_corrections ORDER BY track_id,binding",
    ),
    (
        "catalog owners",
        "SELECT id, root_id, kind, disc, edit, conflict FROM catalog_owners ORDER BY id",
    ),
    (
        "catalog owner witnesses",
        "SELECT owner, track FROM catalog_owner_witnesses ORDER BY owner, track",
    ),
    (
        "release artwork choices",
        "SELECT owner, path, digest, role, chosen FROM artwork_edits ORDER BY owner, path, digest",
    ),
    (
        "booklet order",
        "SELECT owner, path, digest, position FROM artwork_booklet_order
         ORDER BY owner, path, digest",
    ),
    (
        "authored identities",
        "SELECT i.kind, i.subject, i.identity, i.image, m.digest, m.reclaimed FROM identities i
         LEFT JOIN images m ON m.file = i.image ORDER BY i.kind, i.subject",
    ),
    (
        "linked artists",
        "SELECT l.source,s.name,l.target,t.name FROM artist_links l JOIN artists s ON s.id=l.source JOIN artists t ON t.id=l.target ORDER BY l.source",
    ),
    (
        "confirmed artists",
        "SELECT id,name FROM artists WHERE provisional_key IS NULL ORDER BY id",
    ),
    (
        "artist aliases",
        "SELECT n.artist,n.name,n.key FROM artist_aliases n JOIN artists a ON a.id=n.artist
         WHERE a.provisional_key IS NULL ORDER BY n.artist,n.name",
    ),
    (
        "authored credits",
        "SELECT t.id,t.anchor,t.part,t.source,t.start_tick,t.end_tick,o.name,o.tag_values,
                m.position,m.artist,m.credited_name,m.join_phrase
         FROM track_artist_edits e JOIN tracks t ON t.id=e.track JOIN artist_credits o ON o.id=e.observed
         JOIN artist_credit_members m ON m.credit=e.credit ORDER BY t.id,o.name,o.tag_values,m.position",
    ),
];

/// Reads the canonical view of `db`'s personal data.
pub fn verify_personal(db: &Connection) -> Result<View> {
    View::read(db, SECTIONS)
}

/// Every image an authored identity names is registered, not reclaimed, and
/// present in `artwork` with the content its row records.
pub fn verify_artwork(db: &Connection, artwork: &Path) -> Result<()> {
    let mut stmt = db.prepare(
        "SELECT DISTINCT i.image, m.digest, m.reclaimed FROM identities i
         LEFT JOIN images m ON m.file = i.image WHERE i.image IS NOT NULL ORDER BY i.image",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<bool>>(2)?,
        ))
    })?;
    for row in rows {
        let (file, recorded, reclaimed) = row?;
        let recorded =
            recorded.with_context(|| format!("The authored image {file} has no registration"))?;
        anyhow::ensure!(
            reclaimed == Some(false),
            "The authored image {file} was reclaimed while an identity names it"
        );
        let bytes = std::fs::read(artwork.join(&file))
            .with_context(|| format!("The authored image {file} is missing"))?;
        let actual = crate::identities::store::digest(&bytes);
        anyhow::ensure!(
            actual == recorded,
            "The authored image {file} does not match its recorded digest"
        );
    }
    Ok(())
}
