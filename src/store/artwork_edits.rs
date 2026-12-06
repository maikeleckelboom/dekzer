//! Optimistically serialized artwork edits. Snapshot reads and file verification
//! run before the short write transaction. The transaction fences both the scan
//! generation and the editor's expected revision, including the catalog instance.
use super::{AlbumId, Store};
use crate::artwork::picture::VerifiedImage;
use crate::release::artwork::Role;
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(crate) use super::musical_owners::OwnerKind;
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    pub catalog: String,
    pub owner: i64,
    pub kind: OwnerKind,
    pub generation: i64,
    pub edit: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Edit {
    pub path: PathBuf,
    pub digest: String,
    pub role: Option<Role>,
    #[serde(rename = "primary")]
    pub is_cover: bool,
    pub booklet_order: Option<u32>,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PinState {
    Missing,
    IncompleteInventory,
    PendingPictures,
    Changed,
    Ambiguous,
    Unavailable,
}

impl std::fmt::Display for PinState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Missing => "Occurrence is missing from this inventory",
            Self::IncompleteInventory => "Occurrence was not observed during a partial inventory",
            Self::PendingPictures => "Embedded picture source has not been enumerated",
            Self::Changed => "Edited artwork content changed",
            Self::Ambiguous => "Several occurrences or saved edits match",
            Self::Unavailable => "Artwork is unavailable",
        })
    }
}
impl std::error::Error for PinState {}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Change {
    #[serde(rename = "select")]
    SetCover {
        path: PathBuf,
        digest: String,
    },
    #[serde(rename = "clear_primary")]
    ResetCover,
    SetRole {
        path: PathBuf,
        digest: String,
        role: Role,
    },
    ClearRole {
        path: PathBuf,
        digest: String,
    },
    SetBookletOrder {
        path: PathBuf,
        digest: String,
        position: u32,
    },
    ClearBookletOrder {
        path: PathBuf,
        digest: String,
    },
}
impl Change {
    pub(crate) fn edit_location(&mut self) -> Option<(&mut PathBuf, &str)> {
        match self {
            Self::SetCover { path, digest }
            | Self::SetRole { path, digest, .. }
            | Self::ClearRole { path, digest }
            | Self::SetBookletOrder { path, digest, .. }
            | Self::ClearBookletOrder { path, digest } => Some((path, digest)),
            Self::ResetCover => None,
        }
    }
    pub fn location(&self) -> Option<(&Path, &str)> {
        match self {
            Self::SetCover { path, digest }
            | Self::SetRole { path, digest, .. }
            | Self::SetBookletOrder { path, digest, .. } => Some((path, digest)),
            Self::ResetCover | Self::ClearRole { .. } | Self::ClearBookletOrder { .. } => None,
        }
    }
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditRequest {
    pub binding: Binding,
    pub change: Change,
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(text, "{b:02x}").expect("String writes cannot fail");
    }
    text
}

impl Store {
    pub(crate) fn artwork_revision(&self) -> Result<i64> {
        Ok(self.db.query_row(
            "SELECT revision FROM artwork_publication WHERE id=1",
            [],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn artwork_binding(&self, member: AlbumId, kind: OwnerKind) -> Result<Binding> {
        self.observed_artwork_binding(member, kind)?
            .context("A complete collection scan is required to bind this artwork owner")
    }

    pub(crate) fn observed_artwork_binding(
        &self,
        member: AlbumId,
        kind: OwnerKind,
    ) -> Result<Option<Binding>> {
        use rusqlite::OptionalExtension;
        let Some(owner) = super::musical_owners::current_owner(&self.db, member, kind)? else {
            return Ok(None);
        };
        Ok(self
            .db
            .query_row(
                "SELECT lower(hex(c.instance)),o.generation,o.edit FROM artwork_owners o
             JOIN roots r ON r.id=o.root_id AND r.generation=o.generation
             CROSS JOIN catalog_identity c WHERE o.id=?1 AND o.album IS NOT NULL AND o.conflict=0",
                [owner],
                |r| {
                    Ok(Binding {
                        catalog: r.get(0)?,
                        owner,
                        kind,
                        generation: r.get(1)?,
                        edit: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    pub(crate) fn artwork_edits(&self, binding: &Binding) -> Result<Vec<Edit>> {
        Self::read_edits(&self.db, binding)
    }

    fn read_edits(db: &rusqlite::Connection, binding: &Binding) -> Result<Vec<Edit>> {
        let mut stmt = db.prepare(
            "WITH occurrences AS (
            SELECT path,digest FROM artwork_edits WHERE owner=?1
            UNION SELECT path,digest FROM artwork_booklet_order WHERE owner=?1)
            SELECT o.path,lower(hex(o.digest)),e.role,coalesce(e.chosen,0),b.position
            FROM occurrences o
            LEFT JOIN artwork_edits e ON e.owner=?1 AND e.path=o.path AND e.digest=o.digest
            LEFT JOIN artwork_booklet_order b ON b.owner=?1 AND b.path=o.path AND b.digest=o.digest
            ORDER BY o.path,o.digest",
        )?;
        let rows = stmt.query_map([binding.owner], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get(3)?,
                r.get(4)?,
            ))
        })?;
        rows.map(|row| {
            let (path, digest, role, is_cover, booklet_order) = row?;
            Ok(Edit {
                path: path.into(),
                digest,
                role: role.map(|json| serde_json::from_str(&json)).transpose()?,
                is_cover,
                booklet_order,
            })
        })
        .collect()
    }

    fn begin_artwork_edit(
        &mut self,
        member: AlbumId,
        b: &Binding,
    ) -> Result<rusqlite::Transaction<'_>> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ensure!(
            super::musical_owners::current_album(&tx, b.owner, b.kind)?.is_some(),
            "Artwork owner is unavailable"
        );
        let changed = tx.execute(
            "UPDATE artwork_owners SET edit=edit+1
             WHERE id=?1 AND kind=?2 AND edit=?3 AND generation=?4 AND root_id=(
               SELECT root_id FROM albums WHERE id=?5) AND generation=(
               SELECT generation FROM roots WHERE id=artwork_owners.root_id)
             AND album=CASE WHEN ?2='release' THEN coalesce((
                 SELECT first_id FROM release_discs WHERE album_id=?5),?5) ELSE ?5 END
             AND ?6=(SELECT lower(hex(instance)) FROM catalog_identity WHERE id=1)",
            params![
                b.owner,
                b.kind.sql(),
                b.edit,
                b.generation,
                member,
                b.catalog
            ],
        )?;
        ensure!(
            changed == 1,
            "Artwork owner changed. Refresh its inventory before editing."
        );
        Ok(tx)
    }

    fn finish_artwork_edit(
        tx: rusqlite::Transaction<'_>,
        binding: &Binding,
        before: Vec<Edit>,
    ) -> Result<Option<ArtworkDelta>> {
        let after = Self::read_edits(&tx, binding)?;
        if after == before {
            return Ok(None);
        }
        let old = by_key(before);
        let new = by_key(after);
        let mut delta = ArtworkDelta {
            before: Vec::new(),
            after: Vec::new(),
            bytes: 0,
        };
        for (key, row) in &old {
            if new.get(key) != Some(row) {
                delta.before.push(row.clone());
            }
        }
        for (key, row) in new {
            if old.get(&key) != Some(&row) {
                delta.after.push(row);
            }
        }
        delta.bytes = delta
            .before
            .iter()
            .chain(&delta.after)
            .map(|row| row.path.as_os_str().len() * 2 + row.digest.len() + 192)
            .sum();
        ensure!(
            delta.bytes <= crate::editing::MAX_BYTES,
            "The artwork edit is too large to undo."
        );
        Self::publish_artwork_edit(tx)?;
        Ok(Some(delta))
    }

    pub(crate) fn restore_artwork(
        &mut self,
        member: AlbumId,
        binding: &Binding,
        delta: &ArtworkDelta,
        dir: crate::editing::Direction,
        images: &[VerifiedImage],
    ) -> Result<()> {
        let (expected, target) = dir.values(&delta.before, &delta.after);
        ensure!(target.len() == images.len(), "Missing verified artwork");
        let tx = self.begin_artwork_edit(member, binding)?;
        let current = by_key(Self::read_edits(&tx, binding)?);
        for row in expected {
            ensure!(
                current.get(&(row.path.clone(), row.digest.clone())) == Some(row),
                "The artwork choice has changed."
            );
            let args = params![binding.owner, row.path.to_str(), row.digest];
            tx.execute(
                "DELETE FROM artwork_edits WHERE owner=?1 AND path=?2 AND digest=unhex(?3)",
                args,
            )?;
            tx.execute(
                "DELETE FROM artwork_booklet_order WHERE owner=?1 AND path=?2 AND digest=unhex(?3)",
                args,
            )?;
        }
        for (row, image) in target.iter().zip(images) {
            let path = row
                .path
                .to_str()
                .context("Unsupported artwork path encoding")?;
            ensure!(hex(image.digest()) == row.digest, "Artwork content changed");
            if let Some(locator) = crate::artwork::picture::PictureLocator::parse(&row.path)? {
                super::artwork::check_picture_source(
                    &tx,
                    member,
                    binding.kind,
                    locator.file,
                    image.source(),
                )?;
            }
            ensure!(!tx.prepare_cached("SELECT 1 FROM artwork_edits WHERE owner=?1 AND path=?2 AND digest=unhex(?3) UNION ALL SELECT 1 FROM artwork_booklet_order WHERE owner=?1 AND path=?2 AND digest=unhex(?3)")?.exists(params![binding.owner,path,row.digest])?,"The artwork choice has changed.");
            if row.is_cover || row.role.is_some() {
                let role = row.role.as_ref().map(serde_json::to_string).transpose()?;
                tx.execute("INSERT INTO artwork_edits(owner,path,digest,role,chosen) VALUES(?1,?2,unhex(?3),?4,?5)",params![binding.owner,path,row.digest,role,row.is_cover])?;
            }
            if let Some(position) = row.booklet_order {
                tx.execute("INSERT INTO artwork_booklet_order(owner,path,digest,position) VALUES(?1,?2,unhex(?3),?4)",params![binding.owner,path,row.digest,position])?;
            }
            image.revalidate()?;
        }
        Self::publish_artwork_edit(tx)
    }

    fn publish_artwork_edit(tx: rusqlite::Transaction<'_>) -> Result<()> {
        tx.execute(
            "UPDATE artwork_publication SET revision=revision+1 WHERE id=1",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Replace the owner's sequence as one revision. A printed-order reset also
    /// releases ranks on pages that have since been reclassified or detached.
    pub(crate) fn replace_booklet_order(
        &mut self,
        member: AlbumId,
        binding: &Binding,
        pages: &[(PathBuf, VerifiedImage)],
    ) -> Result<Option<ArtworkDelta>> {
        let tx = self.begin_artwork_edit(member, binding)?;
        let before = Self::read_edits(&tx, binding)?;
        if pages.is_empty() {
            tx.execute(
                "DELETE FROM artwork_booklet_order WHERE owner=?1",
                [binding.owner],
            )?;
        }
        for (position, (path, image)) in pages.iter().enumerate() {
            if let Some(locator) = crate::artwork::picture::PictureLocator::parse(path)? {
                super::artwork::check_picture_source(
                    &tx,
                    member,
                    binding.kind,
                    locator.file,
                    image.source(),
                )?;
            }
            image.revalidate()?;
            tx.execute(
                "INSERT INTO artwork_booklet_order(owner,path,digest,position) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(owner,path,digest) DO UPDATE SET position=excluded.position",
                params![
                    binding.owner,
                    path.to_str().context("Unsupported artwork path encoding")?,
                    image.digest().as_slice(),
                    u32::try_from(position)?
                ],
            )?;
        }
        Self::finish_artwork_edit(tx, binding, before)
    }

    /// The caller derived the location from this owner's current inventory and
    /// keeps the verified reader alive until this transaction commits.
    pub(crate) fn apply_artwork_change(
        &mut self,
        member: AlbumId,
        request: &EditRequest,
        source: Option<&VerifiedImage>,
    ) -> Result<Option<ArtworkDelta>> {
        if let Change::SetRole {
            role: Role::BookletPage { first, last },
            ..
        } = &request.change
        {
            ensure!(
                *first > 0 && last >= first,
                "Invalid printed booklet page span"
            );
        }
        let b = &request.binding;
        let tx = self.begin_artwork_edit(member, b)?;
        let before = Self::read_edits(&tx, b)?;
        if matches!(request.change, Change::SetCover { .. } | Change::ResetCover) {
            tx.execute(
                "DELETE FROM artwork_edits WHERE owner=?1 AND chosen=1 AND role IS NULL",
                [b.owner],
            )?;
            tx.execute(
                "UPDATE artwork_edits SET chosen=0 WHERE owner=?1 AND chosen=1",
                [b.owner],
            )?;
        }
        if let Change::ClearRole { path, digest } = &request.change {
            let path = path.to_str().context("Unsupported artwork path encoding")?;
            let args = params![b.owner, path, digest];
            tx.execute("DELETE FROM artwork_edits WHERE owner=?1 AND path=?2 AND lower(hex(digest))=?3 AND chosen=0",args)?;
            tx.execute("UPDATE artwork_edits SET role=NULL WHERE owner=?1 AND path=?2 AND lower(hex(digest))=?3 AND chosen=1",args)?;
        }
        if let Change::ClearBookletOrder { path, digest } = &request.change {
            tx.execute("DELETE FROM artwork_booklet_order WHERE owner=?1 AND path=?2 AND lower(hex(digest))=?3",
                params![b.owner,path.to_str().context("Unsupported artwork path encoding")?,digest])?;
        }
        if let Some((path, digest)) = request.change.location() {
            if let Some(locator) = crate::artwork::picture::PictureLocator::parse(path)? {
                super::artwork::check_picture_source(
                    &tx,
                    member,
                    b.kind,
                    locator.file,
                    source.context("Missing verified picture")?.source(),
                )?;
            }
            let path = path.to_str().context("Unsupported artwork path encoding")?;
            let src = source.context("Missing verified artwork source")?;
            let revision = src.digest();
            ensure!(digest == hex(revision), "Selected artwork content changed");
            let args = params![b.owner, path, revision.as_slice()];
            match &request.change {
                Change::SetCover { .. } => {
                    tx.execute(
                        "INSERT INTO artwork_edits(owner,path,digest,chosen) VALUES(?1,?2,?3,1)
                        ON CONFLICT(owner,path,digest) DO UPDATE SET chosen=1",
                        args,
                    )?;
                }
                Change::SetRole { role, .. } => {
                    tx.execute("INSERT INTO artwork_edits(owner,path,digest,role,chosen) VALUES(?1,?2,?3,?4,0)
                        ON CONFLICT(owner,path,digest) DO UPDATE SET role=excluded.role",
                        params![b.owner,path,revision.as_slice(),serde_json::to_string(role)?])?;
                }
                Change::SetBookletOrder { position, .. } => {
                    tx.execute("INSERT INTO artwork_booklet_order(owner,path,digest,position) VALUES(?1,?2,?3,?4)
                        ON CONFLICT(owner,path,digest) DO UPDATE SET position=excluded.position",
                        params![b.owner,path,revision.as_slice(),position])?;
                }
                Change::ClearRole { .. }
                | Change::ClearBookletOrder { .. }
                | Change::ResetCover => unreachable!(),
            }
            src.revalidate()?;
        }
        Self::finish_artwork_edit(tx, b, before)
    }
}

#[derive(Debug)]
pub(crate) struct ArtworkDelta {
    pub before: Vec<Edit>,
    pub after: Vec<Edit>,
    pub bytes: usize,
}

fn by_key(rows: Vec<Edit>) -> std::collections::BTreeMap<(PathBuf, String), Edit> {
    rows.into_iter()
        .map(|r| ((r.path.clone(), r.digest.clone()), r))
        .collect()
}
