-- Rebuild the executor's reverse lookup from authoritative membership. Keep
-- the catalog in the seek key so another catalog cannot enlarge a track read.
CREATE TEMP TABLE track_requests (
    catalog BLOB NOT NULL,
    recording INTEGER NOT NULL,
    request INTEGER NOT NULL,
    declared INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (catalog, recording, request)
) WITHOUT ROWID;
CREATE INDEX temp.track_requests_by_request ON track_requests(request, recording);
INSERT INTO track_requests(catalog,recording,request)
    SELECT r.catalog,m.recording,m.request FROM members m JOIN requests r ON r.id=m.request;

CREATE TEMP TRIGGER observe_member_added AFTER INSERT ON members BEGIN
    INSERT INTO track_requests(catalog,recording,request)
        SELECT catalog,new.recording,new.request FROM requests WHERE id=new.request
        ON CONFLICT(catalog,recording,request) DO NOTHING;
END;
CREATE TEMP TRIGGER observe_member_removed AFTER DELETE ON members BEGIN
    DELETE FROM track_requests WHERE request=old.request AND recording=old.recording AND NOT declared;
END;
CREATE TEMP TRIGGER observe_request_removed AFTER DELETE ON requests BEGIN
    DELETE FROM track_requests WHERE request=old.id;
END;

CREATE TEMP TABLE request_ids(last INTEGER NOT NULL) STRICT;
INSERT INTO request_ids SELECT coalesce(max(id),0) FROM requests;
