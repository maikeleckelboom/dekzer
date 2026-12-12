CREATE TEMP VIEW pinned AS SELECT job,product FROM interests;
CREATE TEMP VIEW needed AS SELECT job,product FROM interests i WHERE active
    AND NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=i.job AND a.product=i.product);
CREATE TEMP VIEW missing_inputs AS SELECT d.job FROM job_dependencies d WHERE NOT EXISTS(
    SELECT 1 FROM artifacts a WHERE a.job=d.prerequisite AND a.product=d.product);
CREATE TEMP VIEW runnable AS SELECT n.* FROM needed n
    WHERE NOT EXISTS(SELECT 1 FROM missing_inputs m WHERE m.job=n.job)
    AND (NOT (SELECT paused FROM execution_policy)
         OR EXISTS(SELECT 1 FROM visible_runnable v WHERE v.job=n.job));

-- The foreground queue starts only at the bounded set of actual view leases.
-- A full-library background submission cannot enlarge this traversal.
CREATE TEMP VIEW visible_runnable(job,product) AS
    WITH RECURSIVE visible(job,product) AS (
        SELECT l.job,l.product FROM leases l CROSS JOIN execution_policy p
        WHERE p.paused=0 OR (l.interactive AND p.paused=2)
        UNION
        SELECT d.prerequisite,d.product FROM visible v JOIN job_dependencies d ON d.job=v.job
        WHERE EXISTS(SELECT 1 FROM eligible_consumers j WHERE j.id=v.job)
          AND NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=v.job AND a.product=v.product)
    )
    SELECT v.job,v.product FROM visible v
    WHERE NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=v.job AND a.product=v.product)
        AND NOT EXISTS(SELECT 1 FROM missing_inputs m WHERE m.job=v.job);

-- Priorities follow the selected request through missing prerequisites. A
-- committed intermediate cuts off the traversal under the same ownership.
CREATE TEMP VIEW preferred_runnable(job,product) AS
    WITH RECURSIVE preferred(job,product) AS (
        SELECT m.job,r.product FROM execution_policy p JOIN requests r ON r.id IN (SELECT p.next_request UNION ALL SELECT request FROM request_batches WHERE batch=p.next_request AND request<>batch)
        JOIN members m ON m.request=r.id WHERE r.sealed AND r.control='active' AND NOT EXISTS(SELECT 1 FROM request_retries WHERE request=r.id)
        AND NOT m.canceled AND m.job IS NOT NULL
        AND NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=m.job AND a.product=r.product)
        UNION
        SELECT d.prerequisite,d.product FROM preferred v JOIN job_dependencies d ON d.job=v.job
        WHERE EXISTS(SELECT 1 FROM eligible_consumers j WHERE j.id=v.job)
          AND NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=v.job AND a.product=v.product)
    )
    SELECT v.job,v.product FROM preferred v
    WHERE NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=v.job AND a.product=v.product)
        AND NOT EXISTS(SELECT 1 FROM missing_inputs m WHERE m.job=v.job);

-- Rebuild executor accounting once on open. Mutations refresh only the affected
-- jobs. Installing the next track never scans every retained artifact or member.
CREATE TEMP TABLE usage(bytes INTEGER NOT NULL);
INSERT INTO usage SELECT coalesce((SELECT sum(length(data)) FROM artifacts),0)
                       + coalesce((SELECT sum(length(data)) FROM center_residual_chunks),0);
CREATE TEMP TABLE dirty(job INTEGER PRIMARY KEY);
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
CREATE TEMP TRIGGER chunk_installed AFTER INSERT ON center_residual_chunks BEGIN
    UPDATE usage SET bytes=bytes+length(new.data);
    INSERT OR IGNORE INTO dirty VALUES(new.job);
END;
CREATE TEMP TRIGGER chunk_removed AFTER DELETE ON center_residual_chunks BEGIN
    UPDATE usage SET bytes=bytes-length(old.data);
    INSERT OR IGNORE INTO dirty VALUES(old.job);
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

-- A job can finish one product while another owner is paused. Reconsider
-- missing active products on each ownership/availability change, even when
-- the job is already dirty for eviction. Follow only its prerequisite edges.
CREATE TEMP TRIGGER refresh_interest BEFORE INSERT ON dirty BEGIN
    UPDATE jobs SET state='queued' WHERE id=new.job AND state='ready'
        AND EXISTS(SELECT 1 FROM needed WHERE job=new.job);
    INSERT OR IGNORE INTO dirty SELECT prerequisite FROM job_dependencies WHERE job=new.job;
END;
CREATE TEMP TRIGGER edge_removed AFTER DELETE ON job_dependencies BEGIN
    INSERT OR IGNORE INTO dirty VALUES(old.prerequisite);
END;
CREATE TEMP TRIGGER request_sealed AFTER UPDATE OF sealed ON requests WHEN new.sealed AND NOT old.sealed BEGIN
    INSERT OR IGNORE INTO dirty SELECT job FROM members WHERE request=new.id AND job IS NOT NULL;
END;
CREATE TEMP TRIGGER job_retried AFTER UPDATE OF state ON jobs
WHEN new.state='queued' AND old.state IN ('failed','unavailable','outdated') BEGIN
    INSERT OR IGNORE INTO dirty VALUES(new.id);
END;

-- Bootstraps eviction accounting and repairs any previously stranded demand.
INSERT OR IGNORE INTO dirty SELECT id FROM jobs ORDER BY id;
