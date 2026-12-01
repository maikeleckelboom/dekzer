//! Reconcile accepted musical owners against committed musical evidence.
//! A partial scan can confirm unchanged membership but cannot regroup owners.
use super::RootId;
use anyhow::Result;
use rusqlite::{Transaction, params};

pub(super) fn reconcile(
    tx: &Transaction,
    root: RootId,
    generation: i64,
    complete: bool,
) -> Result<()> {
    // All candidate edges live in SQLite; memory is independent of root size.
    tx.execute_batch(
        "
        CREATE TEMP TABLE art_candidates(kind TEXT, album INTEGER, track INTEGER,
            PRIMARY KEY(kind,track)) WITHOUT ROWID;
        CREATE INDEX temp.art_candidate_album ON art_candidates(kind,album);
        CREATE TEMP TABLE art_overlap(owner INTEGER, kind TEXT, album INTEGER,
            PRIMARY KEY(owner,album)) WITHOUT ROWID;
        CREATE INDEX temp.art_overlap_album ON art_overlap(kind,album);
        CREATE TEMP TABLE art_matches(owner INTEGER PRIMARY KEY, kind TEXT, album INTEGER,
            UNIQUE(kind,album));
    ",
    )?;
    tx.execute(
        "INSERT INTO art_candidates
        SELECT 'disc', t.album_id,t.id FROM tracks t JOIN albums a ON a.id=t.album_id
        WHERE t.root_id=?1 AND t.present=1 AND a.is_release=1",
        [root],
    )?;
    tx.execute(
        "INSERT INTO art_candidates
        SELECT 'release',coalesce(d.first_id,c.album),c.track
        FROM art_candidates c LEFT JOIN release_discs d ON d.album_id=c.album
        WHERE c.kind='disc'",
        [],
    )?;
    tx.execute(
        "INSERT INTO art_overlap
        SELECT DISTINCT o.id,c.kind,c.album FROM artwork_owners o
        JOIN artwork_witnesses w ON w.owner=o.id
        JOIN art_candidates c ON c.track=w.track AND c.kind=o.kind
        WHERE o.root_id=?1 AND o.conflict=0",
        [root],
    )?;
    tx.execute_batch("INSERT INTO art_matches
        SELECT o.owner,o.kind,o.album FROM art_overlap o
        WHERE NOT EXISTS(SELECT 1 FROM art_overlap other WHERE other.owner=o.owner AND other.album<>o.album)
          AND NOT EXISTS(SELECT 1 FROM art_overlap other WHERE other.album=o.album AND other.kind=o.kind AND other.owner<>o.owner);")?;
    if complete {
        replace_members(tx, root, generation)?;
    } else {
        // Both directions matter: an unknown or newly added member prevents
        // confirmation, even when the candidate still has its original album ID.
        tx.execute(
            "UPDATE artwork_owners AS o SET generation=?1 FROM art_matches m
             WHERE o.id=m.owner AND o.album=m.album AND o.conflict=0
               AND NOT EXISTS(SELECT 1 FROM artwork_witnesses w WHERE w.owner=o.id
                   AND NOT EXISTS(SELECT 1 FROM art_candidates c
                       WHERE c.kind=m.kind AND c.album=m.album AND c.track=w.track))
               AND NOT EXISTS(SELECT 1 FROM art_candidates c JOIN tracks t ON t.id=c.track
                   WHERE c.kind=m.kind AND c.album=m.album AND (t.seen<>?1 OR NOT EXISTS(
                       SELECT 1 FROM artwork_witnesses w WHERE w.owner=o.id AND w.track=c.track)))",
            [generation],
        )?;
    }
    tx.execute_batch("DROP TABLE art_matches; DROP TABLE art_overlap; DROP TABLE art_candidates;")?;
    Ok(())
}
fn replace_members(tx: &Transaction, root: RootId, generation: i64) -> Result<()> {
    tx.execute(
        "UPDATE artwork_owners SET album=NULL, conflict=conflict OR (
        id IN (SELECT owner FROM art_overlap) AND id NOT IN (SELECT owner FROM art_matches))
        WHERE root_id=?1",
        [root],
    )?;
    tx.execute(
        "UPDATE artwork_owners SET album=m.album,generation=?1 FROM art_matches m
        WHERE artwork_owners.id=m.owner",
        [generation],
    )?;
    tx.execute(
        "INSERT INTO artwork_owners(root_id,kind,album,generation)
        SELECT DISTINCT ?1,c.kind,c.album,?2 FROM art_candidates c
        WHERE NOT EXISTS (SELECT 1 FROM art_matches m WHERE m.kind=c.kind AND m.album=c.album)",
        params![root, generation],
    )?;
    // Withdraw departed members on an unambiguous current owner. Dormant owners
    // retain evidence across disconnection. Never revive a conflicted association.
    tx.execute("DELETE FROM artwork_witnesses AS w WHERE EXISTS(
          SELECT 1 FROM artwork_owners o WHERE o.id=w.owner AND o.root_id=?1 AND o.album IS NOT NULL
          AND NOT EXISTS(SELECT 1 FROM art_candidates c WHERE c.kind=o.kind AND c.album=o.album AND c.track=w.track))",[root])?;
    tx.execute(
        "INSERT OR IGNORE INTO artwork_witnesses(owner,track)
        SELECT o.id,c.track FROM art_candidates c JOIN artwork_owners o
          ON o.root_id=?1 AND o.kind=c.kind AND o.album=c.album",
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
            INSERT INTO albums(id,key,root_id,title,is_release,folder,sort_key) VALUES
            (1,'a',1,'a',1,'cd1','a'), (2,'b',1,'b',1,'cd2','b');
            INSERT INTO files(id,path,path_key,name,kind,root_id,size,modified) VALUES
            (1,'a','a','a',0,1,1,1),(2,'b','b','b',0,1,1,1);
            INSERT INTO tracks(anchor,part,source,root_id,album_id,title,artist,album,format,title_key,artist_key,album_key,search,added_at)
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
        let source =
            crate::artwork::picture::VerifiedImage::external(VerifiedSource::open(&path).unwrap());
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
                    "SELECT conflict FROM artwork_owners WHERE id=?1",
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
