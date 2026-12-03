use crate::{Coordinator, Member, Output, RequestId, store};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

pub const MEMBER_PAGE: usize = 256;
pub const SELECTION_LIMIT: usize = 4096;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Track(i64),
    /// Half-open source-rate frames relative to this logical recording.
    Region {
        recording: i64,
        first: u64,
        end: u64,
    },
    Selection(Vec<i64>),
    Disc(i64),
    Release(i64),
    Playlist(i64),
    Collection(i64),
    Library,
    /// Already-bound members supplied in one transaction through Coordinator::submit.
    BoundMembers,
}
impl Scope {
    fn normalize(&mut self) -> Result<()> {
        match self {
            Scope::Selection(ids) => {
                ids.sort_unstable();
                ids.dedup();
                ensure!(
                    !ids.is_empty() && ids.len() <= SELECTION_LIMIT,
                    "Selection must contain 1 to 4096 distinct tracks"
                );
            }
            Scope::Region { first, end, .. } => ensure!(
                *first < *end && *end <= i64::MAX as u64,
                "Invalid track region"
            ),
            Scope::BoundMembers => anyhow::bail!("Direct membership uses submit"),
            _ => {}
        }
        Ok(())
    }
    fn admits(&self, recording: i64) -> bool {
        match self {
            Self::Track(id) | Self::Region { recording: id, .. } => *id == recording,
            Self::Selection(ids) => ids.binary_search(&recording).is_ok(),
            _ => true,
        }
    }
    pub(crate) fn explicit_tracks(&self) -> Option<&[i64]> {
        match self {
            Self::Track(id) | Self::Region { recording: id, .. } => Some(std::slice::from_ref(id)),
            Self::Selection(ids) => Some(ids),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Submission {
    pub id: RequestId,
    pub generation: i64,
    pub sealed: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct RequestInfo {
    pub id: RequestId,
    pub token: String,
    pub catalog: [u8; 16],
    pub scope: Scope,
    pub output: Output,
    pub sealed: bool,
    pub generation: i64,
    pub control: String,
    pub snapshot_millis: i64,
    pub resolution_error: Option<String>,
}

pub enum ResolvedMember {
    Bound(Member),
    Unavailable { recording: i64, detail: String },
    Outdated { recording: i64, detail: String },
    Failed { recording: i64, detail: String },
}

struct Binding<'a> {
    recording: i64,
    job: Option<i64>,
    state: Option<&'static str>,
    detail: Option<&'a str>,
}
impl ResolvedMember {
    fn binding(&self, tx: &rusqlite::Transaction<'_>, output: Output) -> Result<Binding<'_>> {
        let (recording, state, detail) = match self {
            Self::Bound(m) => {
                return Ok(Binding {
                    recording: m.recording,
                    job: Some(store::job(tx, &m.target, output)?),
                    state: None,
                    detail: None,
                });
            }
            Self::Unavailable { recording, detail } => (*recording, "unavailable", detail),
            Self::Outdated { recording, detail } => (*recording, "outdated", detail),
            Self::Failed { recording, detail } => (*recording, "failed", detail),
        };
        ensure!(
            !detail.is_empty() && detail.len() <= 4096,
            "Invalid source binding diagnostic"
        );
        Ok(Binding {
            recording,
            job: None,
            state: Some(state),
            detail: Some(detail),
        })
    }
}

const COLUMNS: &str =
    "id,token,catalog,scope,product,sealed,generation,control,snapshot_millis,resolution_error";
fn from_row(r: &Row<'_>) -> rusqlite::Result<RequestInfo> {
    let stored: String = r.get(3)?;
    let scope = serde_json::from_str(&stored).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let product = r.get(4)?;
    let output =
        Output::from_stored(product).ok_or(rusqlite::Error::IntegralValueOutOfRange(4, product))?;
    Ok(RequestInfo {
        id: RequestId(r.get(0)?),
        token: r.get(1)?,
        catalog: r.get(2)?,
        scope,
        output,
        sealed: r.get(5)?,
        generation: r.get(6)?,
        control: r.get(7)?,
        snapshot_millis: r.get(8)?,
        resolution_error: r.get(9)?,
    })
}
pub(crate) fn info(db: &Connection, id: RequestId) -> Result<RequestInfo> {
    db.query_row(
        &format!("SELECT {COLUMNS} FROM requests WHERE id=?"),
        [id.0],
        from_row,
    )
    .optional()?
    .context("Unknown request")
}

impl Coordinator {
    pub fn request(&self, id: RequestId) -> Result<RequestInfo> {
        info(&self.inner().db(), id)
    }
    pub fn requests(&self, after: Option<RequestId>, limit: usize) -> Result<Vec<RequestInfo>> {
        list(&self.inner().db(), after, limit)
    }
    /// One outstanding scope for the desktop resolver. Preference changes
    /// affect admission without moving or dropping any earlier request.
    pub fn pending_scope(
        &self,
        catalog: [u8; 16],
        preferred_only: bool,
        excluded: Option<RequestId>,
    ) -> Result<Option<RequestInfo>> {
        let db = self.inner().db();
        Ok(db.query_row(&format!("SELECT {COLUMNS} FROM requests WHERE catalog=?1 AND NOT sealed AND id IS NOT ?3
            AND (NOT ?2 OR id=(SELECT next_request FROM execution_policy)) AND control='active' AND resolution_error IS NULL
            ORDER BY id IS (SELECT next_request FROM execution_policy) DESC,id LIMIT 1"),
            params![catalog,preferred_only,excluded.map(|id|id.0)], from_row).optional()?)
    }

    pub fn label_request(&self, id: RequestId, label: &str) -> Result<()> {
        let label = &label[..label.floor_char_boundary(label.len().min(1024))];
        self.inner().db().execute(
            "INSERT OR IGNORE INTO request_labels VALUES(?,?)",
            params![id.0, label],
        )?;
        self.inner().notify();
        Ok(())
    }

    /// Start a fresh resolution generation or return the sealed request. A new
    /// resolver for the same unsealed token fences an older catalog snapshot.
    pub fn begin_scope(
        &self,
        token: &str,
        catalog: [u8; 16],
        mut scope: Scope,
        output: Output,
    ) -> Result<Submission> {
        ensure!(
            !token.is_empty() && token.len() <= 1024,
            "Invalid request token"
        );
        scope.normalize()?;
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM requests WHERE token=? AND catalog=?",
                params![token, catalog],
                |r| r.get(0),
            )
            .optional()?;
        let submission = if let Some(id) = existing {
            let record = info(&tx, RequestId(id))?;
            ensure!(
                record.scope == scope && record.output == output,
                "Request token already names a different scope or output"
            );
            if record.sealed {
                Submission {
                    id: record.id,
                    generation: record.generation,
                    sealed: true,
                }
            } else {
                ensure!(record.control != "canceled", "Request was canceled");
                tx.execute("DELETE FROM members WHERE request=?", [id])?;
                tx.execute("UPDATE requests SET generation=generation+1,resolution_error=NULL,snapshot_millis=CAST(unixepoch('subsec')*1000 AS INTEGER) WHERE id=?",[id])?;
                Submission {
                    id: record.id,
                    generation: record.generation + 1,
                    sealed: false,
                }
            }
        } else {
            let id = store::next_request_id(&tx)?;
            tx.execute("INSERT INTO requests(id,token,catalog,product,scope,sealed,generation) VALUES(?,?,?,?,?,0,1)",params![id,token,catalog,output as i64,serde_json::to_string(&scope)?])?;
            crate::observation::declare_tracks(&tx, catalog, RequestId(id), &scope)?;
            Submission {
                id: RequestId(id),
                generation: 1,
                sealed: false,
            }
        };
        tx.commit()?;
        self.inner().notify();
        Ok(submission)
    }

    /// Keep a failed scope lookup visible without sealing its partial membership.
    pub fn resolution_error(&self, submission: Submission, detail: &str) -> Result<()> {
        ensure!(
            !detail.is_empty() && detail.len() <= 4096,
            "Invalid resolver diagnostic"
        );
        ensure!(
            self.inner().db().execute(
                "UPDATE requests SET resolution_error=? WHERE id=? AND generation=? AND sealed=0",
                params![detail, submission.id.0, submission.generation]
            )? == 1,
            "Scope resolution was superseded"
        );
        self.inner().notify();
        Ok(())
    }

    pub fn append_page(&self, submission: Submission, members: &[ResolvedMember]) -> Result<()> {
        ensure!(
            members.len() <= MEMBER_PAGE,
            "Membership page exceeds the page limit"
        );
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let r = info(&tx, submission.id)?;
        ensure!(
            !r.sealed
                && r.generation == submission.generation
                && r.control != "canceled"
                && r.resolution_error.is_none(),
            "Scope resolution was superseded"
        );
        for member in members {
            let item = member.binding(&tx, r.output)?;
            ensure!(
                r.scope.admits(item.recording),
                "Track falls outside the explicit selection"
            );
            let changed=tx.execute("INSERT INTO members(request,recording,job,binding_state,binding_detail) VALUES(?,?,?,?,?)
                ON CONFLICT(request,recording) DO UPDATE SET recording=excluded.recording
                WHERE members.job IS excluded.job AND members.binding_state IS excluded.binding_state
                  AND members.binding_detail IS excluded.binding_detail",
                params![r.id.0,item.recording,item.job,item.state,item.detail])?;
            ensure!(
                changed == 1,
                "Conflicting track observations in one snapshot"
            );
        }
        tx.commit()?;
        self.inner().notify();
        Ok(())
    }

    pub fn seal(&self, submission: Submission) -> Result<()> {
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let r = info(&tx, submission.id)?;
        ensure!(
            r.generation == submission.generation
                && r.control != "canceled"
                && r.resolution_error.is_none(),
            "Scope resolution was superseded"
        );
        if !r.sealed {
            if let Some(tracks) = r.scope.explicit_tracks() {
                let count: i64 = tx.query_row(
                    "SELECT count(*) FROM members WHERE request=?",
                    [r.id.0],
                    |row| row.get(0),
                )?;
                ensure!(
                    count == tracks.len() as i64,
                    "Explicit selection has unresolved membership"
                );
            }
            tx.execute("UPDATE requests SET sealed=1 WHERE id=?", [r.id.0])?;
        }
        tx.commit()?;
        self.inner().notify();
        Ok(())
    }

    /// Refresh unresolved members and replace an obsolete binding on explicit retry.
    /// The catalog adapter rechecks the recording identity and chapter binding.
    pub fn reconcile_page(
        &self,
        id: RequestId,
        catalog: [u8; 16],
        members: &[ResolvedMember],
    ) -> Result<()> {
        self.reconcile(id, catalog, members, None)
    }

    pub fn reconcile_if_current(
        &self,
        id: RequestId,
        catalog: [u8; 16],
        members: &[ResolvedMember],
        generation: i64,
    ) -> Result<()> {
        self.reconcile(id, catalog, members, Some(generation))
    }

    fn reconcile(
        &self,
        id: RequestId,
        catalog: [u8; 16],
        members: &[ResolvedMember],
        generation: Option<i64>,
    ) -> Result<()> {
        ensure!(
            members.len() <= MEMBER_PAGE,
            "Reconciliation page exceeds the page limit"
        );
        let mut db = self.inner().db();
        let tx = db.transaction()?;
        let r = info(&tx, id)?;
        ensure!(
            r.sealed && r.catalog == catalog && generation.is_none_or(|g| g == r.generation),
            "Request belongs to another catalog, is unsealed, or was superseded"
        );
        for member in members {
            // Read eligibility before registering a newly observed path. A bind
            // can requeue the very unavailable job we are trying to reconcile.
            let recording = match member {
                ResolvedMember::Bound(m) => m.recording,
                ResolvedMember::Failed { recording, .. }
                | ResolvedMember::Unavailable { recording, .. }
                | ResolvedMember::Outdated { recording, .. } => *recording,
            };
            let eligible: bool = tx.query_row(
                "SELECT needs_reconciliation FROM member_status WHERE request=? AND recording=?",
                params![id.0,recording], |row| row.get(0)
            ).optional()?.context("Track is outside sealed membership")?;
            if !eligible {
                continue;
            }
            let item = member.binding(&tx, r.output)?;
            tx.execute("UPDATE members SET job=?,binding_state=?,binding_detail=? WHERE request=? AND recording=?",
                params![item.job,item.state,item.detail,id.0,recording])?;
        }
        store::reclaim(&tx, self.inner().limits.cache_bytes)?;
        tx.commit()?;
        self.inner().update_interest(&db)
    }
}

pub(crate) fn list(
    db: &Connection,
    after: Option<RequestId>,
    limit: usize,
) -> Result<Vec<RequestInfo>> {
    page(db, after, limit, false)
}

pub(crate) fn page(
    db: &Connection,
    cursor: Option<RequestId>,
    limit: usize,
    newest: bool,
) -> Result<Vec<RequestInfo>> {
    ensure!(
        (1..=MEMBER_PAGE).contains(&limit),
        "Invalid request page size"
    );
    let (comparison, order, initial) = if newest {
        ("<", "DESC", i64::MAX)
    } else {
        (">", "ASC", 0)
    };
    let mut stmt = db.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM requests WHERE id{comparison}? ORDER BY id {order} LIMIT ?"
    ))?;
    Ok(stmt
        .query_map(
            params![cursor.map_or(initial, |v| v.0), limit as i64],
            from_row,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}
