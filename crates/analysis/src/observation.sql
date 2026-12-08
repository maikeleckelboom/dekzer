-- Rebuild the executor's reverse lookup from authoritative membership. Keep
-- the catalog in the seek key so another catalog cannot enlarge a track read.
CREATE TEMP TABLE track_requests (
    catalog BLOB NOT NULL,
    recording INTEGER NOT NULL,
    request INTEGER NOT NULL,
    product INTEGER NOT NULL,
    declared INTEGER NOT NULL DEFAULT 0,
    rank INTEGER NOT NULL DEFAULT 5,
    PRIMARY KEY (catalog, recording, request)
) WITHOUT ROWID;
CREATE INDEX temp.track_requests_by_request ON track_requests(request, recording);
INSERT INTO track_requests(catalog,recording,request,product)
    SELECT r.catalog,m.recording,m.request,r.product FROM members m JOIN requests r ON r.id=m.request;

CREATE TEMP TRIGGER observe_member_added AFTER INSERT ON members BEGIN
    INSERT INTO track_requests(catalog,recording,request,product)
        SELECT catalog,new.recording,new.request,product FROM requests WHERE id=new.request
        ON CONFLICT(catalog,recording,request) DO NOTHING;
END;
CREATE TEMP TRIGGER observe_member_removed AFTER DELETE ON members BEGIN
    DELETE FROM track_requests WHERE request=old.request AND recording=old.recording AND NOT declared;
END;
CREATE TEMP TRIGGER observe_request_removed AFTER DELETE ON requests BEGIN
    DELETE FROM track_requests WHERE request=old.id;
END;

-- Keep a separate indexed lead for the live cell. Historical pages remain
-- chronological. Progress writes do not maintain this index.
CREATE INDEX temp.product_activity ON track_requests(catalog,recording,product,rank,request DESC);
CREATE INDEX temp.track_activity ON track_requests(catalog,recording,rank,request DESC);
CREATE TEMP VIEW track_ranks AS
    SELECT t.request,t.recording,CASE
        WHEN NOT r.sealed THEN CASE
            WHEN r.control='canceled' THEN 6
            WHEN r.resolution_error IS NOT NULL THEN 3
            WHEN r.control='paused' THEN 2
            ELSE 1 END
        ELSE CASE (SELECT s.state FROM member_status s WHERE s.request=t.request AND s.recording=t.recording)
            WHEN 'running' THEN 0 WHEN 'resolving' THEN 1 WHEN 'queued' THEN 1 WHEN 'paused' THEN 2
            WHEN 'fulfilled' THEN 5 WHEN 'canceled' THEN 6 ELSE 3 END
        END AS rank
    FROM track_requests t JOIN requests r ON r.id=t.request;
UPDATE track_requests AS t SET rank=(SELECT v.rank FROM track_ranks v WHERE v.request=t.request AND v.recording=t.recording);

CREATE TEMP TABLE request_ids(last INTEGER NOT NULL) STRICT;
INSERT INTO request_ids SELECT max(
    coalesce((SELECT seq FROM sqlite_sequence WHERE name='requests'),0),
    coalesce((SELECT max(id) FROM requests),0));
