-- Executor-local leases and indexed admission. Durable members survive reopening the profile.
CREATE TEMP TABLE leases(id INTEGER PRIMARY KEY, job INTEGER NOT NULL, product INTEGER NOT NULL);
CREATE INDEX temp.lease_jobs ON leases(job,product);
CREATE TEMP TABLE incoming(recording INTEGER PRIMARY KEY, job INTEGER NOT NULL);
CREATE TEMP VIEW demands AS
    SELECT m.job,r.product,0 AS visible FROM members m JOIN requests r ON r.id=m.request
    WHERE r.control='active' AND r.sealed=1 AND m.canceled=0 AND m.job IS NOT NULL
    UNION ALL SELECT job,product,1 FROM leases;
CREATE TEMP VIEW needed AS SELECT d.* FROM demands d
    WHERE NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=d.job AND a.product=d.product);
CREATE TEMP VIEW pinned AS SELECT m.job,r.product FROM members m JOIN requests r ON r.id=m.request
    WHERE m.canceled=0;

-- Rebuild executor accounting once on open. Mutations refresh only the affected
-- jobs. Installing the next track never scans every retained artifact or member.
CREATE TEMP TABLE usage(bytes INTEGER NOT NULL);
INSERT INTO usage SELECT coalesce((SELECT sum(length(data)) FROM artifacts),0)
                       + coalesce((SELECT sum(length(data)) FROM stem_chunks),0);
CREATE TEMP TABLE dirty(job INTEGER PRIMARY KEY);
INSERT INTO dirty SELECT id FROM jobs;
CREATE TEMP TABLE reclaimable(artifact INTEGER PRIMARY KEY, job INTEGER NOT NULL, bytes INTEGER NOT NULL);
CREATE INDEX temp.reclaimable_jobs ON reclaimable(job);
CREATE TEMP TRIGGER artifact_installed AFTER INSERT ON artifacts BEGIN
    UPDATE usage SET bytes=bytes+length(new.data);
    INSERT OR IGNORE INTO dirty VALUES(new.job);
END;
CREATE TEMP TRIGGER artifact_removed AFTER DELETE ON artifacts BEGIN
    UPDATE usage SET bytes=bytes-length(old.data);
    DELETE FROM reclaimable WHERE artifact=old.id;
    INSERT OR IGNORE INTO dirty VALUES(old.job);
END;
CREATE TEMP TRIGGER chunk_installed AFTER INSERT ON stem_chunks BEGIN
    UPDATE usage SET bytes=bytes+length(new.data);
END;
CREATE TEMP TRIGGER chunk_removed AFTER DELETE ON stem_chunks BEGIN
    UPDATE usage SET bytes=bytes-length(old.data);
END;
CREATE TEMP TRIGGER member_added AFTER INSERT ON members WHEN new.job IS NOT NULL BEGIN
    INSERT OR IGNORE INTO dirty VALUES(new.job);
END;
CREATE TEMP TRIGGER member_removed AFTER DELETE ON members WHEN old.job IS NOT NULL BEGIN
    INSERT OR IGNORE INTO dirty VALUES(old.job);
END;
CREATE TEMP TRIGGER pin_changed AFTER UPDATE OF canceled ON members WHEN new.job IS NOT NULL BEGIN
    INSERT OR IGNORE INTO dirty VALUES(new.job);
END;
CREATE TEMP TRIGGER lease_added AFTER INSERT ON leases BEGIN
    INSERT OR IGNORE INTO dirty VALUES(new.job);
END;
CREATE TEMP TRIGGER lease_removed AFTER DELETE ON leases BEGIN
    INSERT OR IGNORE INTO dirty VALUES(old.job);
END;
CREATE TEMP TRIGGER job_removed AFTER DELETE ON jobs BEGIN
    DELETE FROM locations WHERE source=old.source AND NOT EXISTS(SELECT 1 FROM jobs WHERE source=old.source);
END;

CREATE TEMP TRIGGER binding_changed AFTER UPDATE OF job ON members BEGIN
    INSERT OR IGNORE INTO dirty SELECT old.job WHERE old.job IS NOT NULL;
    INSERT OR IGNORE INTO dirty SELECT new.job WHERE new.job IS NOT NULL;
END;
CREATE TEMP VIEW member_status AS
    SELECT m.request,m.recording,m.job IS NOT NULL AS bound,
      CASE
        WHEN m.canceled=1 OR (r.control='canceled' AND a.id IS NULL) THEN 'canceled'
        WHEN r.sealed=0 THEN 'resolving'
        WHEN j.state='outdated' THEN 'outdated'
        WHEN a.id IS NOT NULL THEN 'fulfilled'
        WHEN r.control='paused' THEN 'paused'
        ELSE coalesce(m.binding_state,j.state)
      END AS state,
      j.state AS work_state,coalesce(j.attempt,0) AS attempt,coalesce(j.completed,0) AS completed,j.total,
      a.id IS NOT NULL AS available,coalesce(m.binding_detail,j.detail) AS detail
    FROM members m JOIN requests r ON m.request=r.id LEFT JOIN jobs j ON m.job=j.id
    LEFT JOIN artifacts a ON a.job=m.job AND a.product=r.product;
