//! Catalog-local identities for a disc program or complete local release.
//! Navigation album IDs can change independently of these logical owners.
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OwnerKind {
    Disc,
    Release,
}
impl OwnerKind {
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Disc => "disc",
            Self::Release => "release",
        }
    }
}

/// Snapshot membership, ordered by the caller. A dormant/conflicted owner has
/// no live membership. Keep the read transaction alive through the final page.
pub(crate) const CURRENT_MEMBERS: &str =
    "SELECT o.id AS owner_id,o.kind AS kind,o.album AS album_id,w.track AS track_id
    FROM artwork_owners o JOIN roots r ON r.id=o.root_id AND r.generation=o.generation
    JOIN artwork_witnesses w ON w.owner=o.id
    JOIN tracks t ON t.id=w.track AND t.root_id=r.id AND t.present=1
    WHERE o.album IS NOT NULL AND o.conflict=0";

pub(crate) fn current_album(
    connection: &Connection,
    owner: i64,
    kind: OwnerKind,
) -> Result<Option<i64>> {
    Ok(connection
        .prepare_cached(&format!(
            "SELECT album_id FROM ({CURRENT_MEMBERS}) WHERE owner_id=?1 AND kind=?2 LIMIT 1"
        ))?
        .query_row(params![owner, kind.sql()], |r| r.get(0))
        .optional()?)
}
pub(crate) fn current_owner(
    connection: &Connection,
    member_album: i64,
    kind: OwnerKind,
) -> Result<Option<i64>> {
    Ok(connection
        .prepare_cached(
            "SELECT o.id FROM albums a JOIN roots r ON r.id=a.root_id
        LEFT JOIN release_discs d ON d.album_id=a.id JOIN artwork_owners o ON o.root_id=r.id
        AND o.generation=r.generation AND o.kind=?2 AND o.conflict=0
        AND o.album=CASE WHEN ?2='release' THEN coalesce(d.first_id,a.id) ELSE a.id END
        WHERE a.id=?1",
        )?
        .query_row(params![member_album, kind.sql()], |r| r.get(0))
        .optional()?)
}
