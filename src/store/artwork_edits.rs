//! Optimistically serialized artwork edits. Snapshot reads and file verification
//! run before the short write transaction. The transaction fences both the scan
//! generation and the editor's expected revision, including the catalog instance.
use super::{AlbumId, Store};
use crate::release::artwork::Role;
use anyhow::{Context, Result, ensure};
use media_core::VerifiedSource;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OwnerKind {
    Disc,
    Release,
}
impl OwnerKind {
    fn sql(self) -> &'static str {
        match self {
            Self::Disc => "disc",
            Self::Release => "release",
        }
    }
}

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    pub catalog: String,
    pub owner: i64,
    pub kind: OwnerKind,
    pub generation: i64,
    pub edit: i64,
}
#[derive(Debug, Serialize)]
pub(crate) struct Edit {
    pub path: PathBuf,
    pub digest: String,
    pub role: Option<Role>,
    pub primary: bool,
}
#[derive(Debug, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Change {
    Select {
        path: PathBuf,
        digest: String,
    },
    ClearPrimary,
    SetRole {
        path: PathBuf,
        digest: String,
        role: Role,
    },
    ClearRole {
        path: PathBuf,
        digest: String,
    },
}
impl Change {
    pub fn location(&self) -> Option<(&Path, &str)> {
        match self {
            Self::Select { path, digest }
            | Self::SetRole { path, digest, .. }
            | Self::ClearRole { path, digest } => Some((path, digest)),
            Self::ClearPrimary => None,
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
    pub(crate) fn artwork_binding(&self, member: AlbumId, kind: OwnerKind) -> Result<Binding> {
        self.db.query_row("SELECT lower(hex(c.instance)), o.id,o.generation,o.edit
            FROM artwork_owners o JOIN roots r ON r.id=o.root_id AND r.generation=o.generation
            CROSS JOIN catalog_identity c JOIN albums a ON a.id=?1 AND a.root_id=r.id
            LEFT JOIN release_discs d ON d.album_id=a.id
            WHERE o.kind=?2 AND o.album=CASE WHEN ?2='release' THEN coalesce(d.first_id,a.id) ELSE a.id END",
            params![member,kind.sql()],|r|Ok(Binding{catalog:r.get(0)?,owner:r.get(1)?,kind,generation:r.get(2)?,edit:r.get(3)?}))
            .optional()?.context("A complete collection scan is required to bind this artwork owner")
    }

    pub(crate) fn artwork_edits(&self, binding: &Binding) -> Result<Vec<Edit>> {
        let mut stmt=self.db.prepare("SELECT path, lower(hex(digest)),role,chosen FROM artwork_edits WHERE owner=?1 ORDER BY path,digest")?;
        let rows = stmt.query_map([binding.owner], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get(3)?,
            ))
        })?;
        rows.map(|row| {
            let (path, digest, role, primary) = row?;
            Ok(Edit {
                path: path.into(),
                digest,
                role: role.map(|json| serde_json::from_str(&json)).transpose()?,
                primary,
            })
        })
        .collect()
    }

    /// The caller derived the location from this owner's current inventory and
    /// keeps the verified reader alive until this transaction commits.
    pub(crate) fn apply_artwork_change(
        &mut self,
        member: AlbumId,
        request: &EditRequest,
        source: Option<&VerifiedSource>,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let b = &request.binding;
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
        if matches!(request.change, Change::Select { .. } | Change::ClearPrimary) {
            tx.execute(
                "DELETE FROM artwork_edits WHERE owner=?1 AND chosen=1 AND role IS NULL",
                [b.owner],
            )?;
            tx.execute(
                "UPDATE artwork_edits SET chosen=0 WHERE owner=?1 AND chosen=1",
                [b.owner],
            )?;
        }
        if let Some((path, digest)) = request.change.location() {
            let path = path.to_str().context("Unsupported artwork path encoding")?;
            let src = source.context("Missing verified artwork source")?;
            let revision = src.revision();
            ensure!(
                digest == hex(revision.as_bytes()),
                "Selected artwork content changed"
            );
            let args = params![b.owner, path, revision.as_bytes().as_slice()];
            match &request.change {
                Change::Select { .. } => {
                    tx.execute(
                        "INSERT INTO artwork_edits(owner,path,digest,chosen) VALUES(?1,?2,?3,1)
                        ON CONFLICT(owner,path,digest) DO UPDATE SET chosen=1",
                        args,
                    )?;
                }
                Change::SetRole { role, .. } => {
                    tx.execute("INSERT INTO artwork_edits(owner,path,digest,role,chosen) VALUES(?1,?2,?3,?4,0)
                        ON CONFLICT(owner,path,digest) DO UPDATE SET role=excluded.role",
                        params![b.owner,path,revision.as_bytes().as_slice(),serde_json::to_string(role)?])?;
                }
                Change::ClearRole { .. } => {
                    tx.execute("DELETE FROM artwork_edits WHERE owner=?1 AND path=?2 AND digest=?3 AND chosen=0",args)?;
                    tx.execute("UPDATE artwork_edits SET role=NULL WHERE owner=?1 AND path=?2 AND digest=?3 AND chosen=1",args)?;
                }
                Change::ClearPrimary => unreachable!(),
            }
            src.revalidate()?;
        }
        tx.commit()?;
        Ok(())
    }
}
