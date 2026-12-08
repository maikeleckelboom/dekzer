//! Reconcile catalog owners against the Track membership committed by a scan.
//! A partial scan can confirm unchanged membership but cannot regroup owners.
use crate::store::RootId;
use anyhow::Result;
use rusqlite::{Transaction, params};

pub(in crate::store) fn reconcile(
    tx: &Transaction,
    root: RootId,
    generation: i64,
    complete: bool,
) -> Result<()> {
    // All candidate edges live in SQLite; memory is independent of root size.
    tx.execute_batch(
        "
        CREATE TEMP TABLE owner_candidates(kind TEXT, disc INTEGER, track INTEGER,
            PRIMARY KEY(kind,track)) WITHOUT ROWID;
        CREATE INDEX temp.owner_candidate_disc ON owner_candidates(kind,disc);
        CREATE TEMP TABLE owner_overlap(owner INTEGER, kind TEXT, disc INTEGER,
            PRIMARY KEY(owner,disc)) WITHOUT ROWID;
        CREATE INDEX temp.owner_overlap_disc ON owner_overlap(kind,disc);
        CREATE TEMP TABLE owner_matches(owner INTEGER PRIMARY KEY, kind TEXT, disc INTEGER,
            UNIQUE(kind,disc));
    ",
    )?;
    tx.execute(
        "INSERT INTO owner_candidates
        SELECT 'disc', t.disc_id,t.id FROM tracks t JOIN discs a ON a.id=t.disc_id
        WHERE t.root_id=?1 AND t.present=1 AND a.is_release=1",
        [root],
    )?;
    tx.execute(
        "INSERT INTO owner_candidates
        SELECT 'release',coalesce(d.first_id,c.disc),c.track
        FROM owner_candidates c LEFT JOIN release_discs d ON d.disc_id=c.disc
        WHERE c.kind='disc'",
        [],
    )?;
    tx.execute(
        "INSERT INTO owner_overlap
        SELECT DISTINCT o.id,c.kind,c.disc FROM catalog_owners o
        JOIN catalog_owner_witnesses w ON w.owner=o.id
        JOIN owner_candidates c ON c.track=w.track AND c.kind=o.kind
        WHERE o.root_id=?1 AND o.conflict=0",
        [root],
    )?;
    tx.execute_batch("INSERT INTO owner_matches
        SELECT o.owner,o.kind,o.disc FROM owner_overlap o
        WHERE NOT EXISTS(SELECT 1 FROM owner_overlap other WHERE other.owner=o.owner AND other.disc<>o.disc)
          AND NOT EXISTS(SELECT 1 FROM owner_overlap other WHERE other.disc=o.disc AND other.kind=o.kind AND other.owner<>o.owner);")?;
    if complete {
        replace_members(tx, root, generation)?;
    } else {
        // Both directions matter: an unknown or newly added member prevents
        // confirmation, even when the candidate still has its original disc ID.
        tx.execute(
            "UPDATE catalog_owners AS o SET generation=?1 FROM owner_matches m
             WHERE o.id=m.owner AND o.disc=m.disc AND o.conflict=0
               AND NOT EXISTS(SELECT 1 FROM catalog_owner_witnesses w WHERE w.owner=o.id
                   AND NOT EXISTS(SELECT 1 FROM owner_candidates c
                       WHERE c.kind=m.kind AND c.disc=m.disc AND c.track=w.track))
               AND NOT EXISTS(SELECT 1 FROM owner_candidates c JOIN tracks t ON t.id=c.track
                   WHERE c.kind=m.kind AND c.disc=m.disc AND (t.seen<>?1 OR NOT EXISTS(
                       SELECT 1 FROM catalog_owner_witnesses w WHERE w.owner=o.id AND w.track=c.track)))",
            [generation],
        )?;
    }
    tx.execute_batch(
        "DROP TABLE owner_matches; DROP TABLE owner_overlap; DROP TABLE owner_candidates;",
    )?;
    Ok(())
}
fn replace_members(tx: &Transaction, root: RootId, generation: i64) -> Result<()> {
    tx.execute(
        "UPDATE catalog_owners SET disc=NULL, conflict=conflict OR (
        id IN (SELECT owner FROM owner_overlap) AND id NOT IN (SELECT owner FROM owner_matches))
        WHERE root_id=?1",
        [root],
    )?;
    tx.execute(
        "UPDATE catalog_owners SET disc=m.disc,generation=?1 FROM owner_matches m
        WHERE catalog_owners.id=m.owner",
        [generation],
    )?;
    tx.execute(
        "INSERT INTO catalog_owners(root_id,kind,disc,generation)
        SELECT DISTINCT ?1,c.kind,c.disc,?2 FROM owner_candidates c
        WHERE NOT EXISTS (SELECT 1 FROM owner_matches m WHERE m.kind=c.kind AND m.disc=c.disc)",
        params![root, generation],
    )?;
    // Withdraw departed members on an unambiguous current owner. Dormant owners
    // retain evidence across disconnection. Never revive a conflicted association.
    tx.execute("DELETE FROM catalog_owner_witnesses AS w WHERE EXISTS(
          SELECT 1 FROM catalog_owners o WHERE o.id=w.owner AND o.root_id=?1 AND o.disc IS NOT NULL
          AND NOT EXISTS(SELECT 1 FROM owner_candidates c WHERE c.kind=o.kind AND c.disc=o.disc AND c.track=w.track))",[root])?;
    tx.execute(
        "INSERT OR IGNORE INTO catalog_owner_witnesses(owner,track)
        SELECT o.id,c.track FROM owner_candidates c JOIN catalog_owners o
          ON o.root_id=?1 AND o.kind=c.kind AND o.disc=c.disc",
        [root],
    )?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{
        Store,
        artwork_edits::{Change, EditRequest, OwnerKind, hex},
    };
    use media_core::VerifiedSource;
    #[test]
    fn first_disc_reordering_preserves_choices_and_a_split_retires_them() {
        let mut store = Store::memory();
        let db = &store.db;
        db.execute_batch("INSERT INTO roots(id,path,path_key,name,added_at,generation) VALUES(1,'root','root','root',0,1);
            INSERT INTO discs(id,key,root_id,title,is_release,folder,sort_key) VALUES
            (1,'a',1,'a',1,'cd1','a'), (2,'b',1,'b',1,'cd2','b');
            INSERT INTO files(id,path,path_key,name,kind,root_id,size,modified) VALUES
            (1,'a','a','a',0,1,1,1),(2,'b','b','b',0,1,1,1);
            INSERT INTO tracks(anchor,part,source,root_id,disc_id,title,artist,album,format,title_key,artist_key,album_key,search,added_at)
            VALUES(1,0,1,1,1,'a','','a','WAV','a','','a','a',0),(2,0,2,1,2,'b','','b','WAV','b','','b','b',0);
            INSERT INTO release_discs VALUES(1,1,'ab',1,''),(2,1,'ab',2,'');").unwrap();
        let reconcile_scan = |store: &mut Store, generation, complete| {
            let tx = store.db.transaction().unwrap();
            tx.execute("UPDATE roots SET generation=?1", [generation])
                .unwrap();
            reconcile(&tx, 1, generation, complete).unwrap();
            tx.commit().unwrap();
        };
        reconcile_scan(&mut store, 1, true);
        let release = store.artwork_binding(1, OwnerKind::Release).unwrap();
        let disc = store.artwork_binding(1, OwnerKind::Disc).unwrap();
        assert_ne!(release.owner, disc.owner);
        let original = release.owner;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("custom.jpg");
        std::fs::write(&path, "image").unwrap();
        let source = crate::store::VerifiedImage::external(VerifiedSource::open(&path).unwrap());
        let req = EditRequest {
            binding: release,
            change: Change::SetCover {
                path: "custom.jpg".into(),
                digest: hex(source.digest()),
            },
        };
        store.apply_artwork_change(1, &req, Some(&source)).unwrap();
        assert!(store.apply_artwork_change(1, &req, Some(&source)).is_err());
        let release = store.artwork_binding(1, OwnerKind::Release).unwrap();
        assert!(store.artwork_edits(&release).unwrap()[0].is_cover);
        assert!(store.artwork_edits(&disc).unwrap().is_empty());
        // CD 1 was observed, CD 2 was unavailable. The release choice survives,
        // but only the first disc has sufficient evidence for a new binding.
        store
            .db
            .execute("UPDATE tracks SET seen=2 WHERE id=1", [])
            .unwrap();
        reconcile_scan(&mut store, 2, false);
        assert_eq!(
            store.artwork_binding(1, OwnerKind::Disc).unwrap().owner,
            disc.owner
        );
        assert!(store.artwork_binding(2, OwnerKind::Disc).is_err());
        assert!(store.artwork_binding(1, OwnerKind::Release).is_err());
        assert!(store.artwork_edits(&release).unwrap()[0].is_cover);
        store
            .db
            .execute("UPDATE release_discs SET first_id=2,number=3-number", [])
            .unwrap();
        reconcile_scan(&mut store, 3, true);
        let next = store.artwork_binding(2, OwnerKind::Release).unwrap();
        assert_eq!((original, 1), (next.owner, next.edit));
        assert!(store.artwork_edits(&next).unwrap()[0].is_cover);
        store.db.execute("DELETE FROM release_discs", []).unwrap();
        reconcile_scan(&mut store, 4, true);
        assert_ne!(
            original,
            store.artwork_binding(1, OwnerKind::Release).unwrap().owner
        );
        assert_ne!(
            original,
            store.artwork_binding(2, OwnerKind::Release).unwrap().owner
        );
        assert!(store.artwork_edits(&next).unwrap()[0].is_cover);
        assert!(
            store
                .db
                .query_row(
                    "SELECT conflict FROM catalog_owners WHERE id=?1",
                    [original],
                    |r| r.get::<_, bool>(0)
                )
                .unwrap()
        );
        assert_eq!(
            disc.owner,
            store.artwork_binding(1, OwnerKind::Disc).unwrap().owner
        );
    }
}
