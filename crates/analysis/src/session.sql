-- Executor-local leases and indexed admission. Durable members survive reopening the profile.
CREATE TEMP TABLE leases(id INTEGER PRIMARY KEY, job INTEGER NOT NULL, product INTEGER NOT NULL);
CREATE INDEX temp.lease_jobs ON leases(job,product);
CREATE TEMP TABLE incoming(recording INTEGER PRIMARY KEY, job INTEGER NOT NULL);
-- Only roots with an unfinished product need their prerequisite bytes. A
-- paused request keeps a retention interest, but supplies no execution demand.
CREATE TEMP VIEW owners(job,product,active) AS
    SELECT m.job,r.product,r.control='active' AND r.sealed FROM members m JOIN requests r ON r.id=m.request
    WHERE m.canceled=0 AND m.job IS NOT NULL
    UNION ALL SELECT job,product,1 FROM leases;

-- A ready job has finished an attempt. A different product of that job
-- can still require inputs when an owner activates its demand.
CREATE TEMP VIEW eligible_consumers AS SELECT id FROM jobs WHERE state IN ('queued','running','ready');

-- For one prerequisite, walk its indexed consumers up to the nearest actual
-- owner. An already committed intermediate output cuts off that path.
CREATE TEMP VIEW prerequisite_owners(job,product,active) AS
    SELECT d.prerequisite,d.product,interest.active FROM job_dependencies d
    CROSS JOIN (SELECT 1 AS active UNION ALL SELECT 0) interest
    WHERE (NOT interest.active OR EXISTS(SELECT 1 FROM eligible_consumers j WHERE j.id=d.job))
      AND EXISTS (
        WITH RECURSIVE consumers(job) AS (
            SELECT d.job
            UNION
            SELECT parent.job FROM consumers c JOIN job_dependencies parent ON parent.prerequisite=c.job
            WHERE (NOT interest.active OR EXISTS(SELECT 1 FROM eligible_consumers j WHERE j.id=parent.job))
              AND NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=c.job AND a.product=parent.product)
        )
        SELECT 1 FROM consumers c WHERE EXISTS (
            SELECT 1 FROM owners o WHERE o.job=c.job AND (NOT interest.active OR o.active)
            AND NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=o.job AND a.product=o.product))
    );
CREATE TEMP VIEW interests AS SELECT * FROM owners UNION ALL SELECT * FROM prerequisite_owners;
CREATE TEMP VIEW pinned AS SELECT job,product FROM interests;
CREATE TEMP VIEW needed AS SELECT job,product FROM interests i WHERE active
    AND NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=i.job AND a.product=i.product);
CREATE TEMP VIEW missing_inputs AS SELECT d.job FROM job_dependencies d WHERE NOT EXISTS(
    SELECT 1 FROM artifacts a WHERE a.job=d.prerequisite AND a.product=d.product);
CREATE TEMP VIEW runnable AS SELECT n.* FROM needed n
    WHERE NOT EXISTS(SELECT 1 FROM missing_inputs m WHERE m.job=n.job);

-- The foreground queue starts only at the bounded set of actual view leases.
-- A full-library background submission cannot enlarge this traversal.
CREATE TEMP VIEW visible_runnable(job,product) AS
    WITH RECURSIVE visible(job,product) AS (
        SELECT l.job,l.product FROM leases l
        UNION
        SELECT d.prerequisite,d.product FROM visible v JOIN job_dependencies d ON d.job=v.job
        WHERE EXISTS(SELECT 1 FROM eligible_consumers j WHERE j.id=v.job)
          AND NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=v.job AND a.product=v.product)
    )
    SELECT v.job,v.product FROM visible v
    WHERE NOT EXISTS(SELECT 1 FROM artifacts a WHERE a.job=v.job AND a.product=v.product)
        AND NOT EXISTS(SELECT 1 FROM missing_inputs m WHERE m.job=v.job);

-- Rebuild executor accounting once on open. Mutations refresh only the affected
-- jobs. Installing the next track never scans every retained artifact or member.
CREATE TEMP TABLE usage(bytes INTEGER NOT NULL);
INSERT INTO usage SELECT coalesce((SELECT sum(length(data)) FROM artifacts),0)
                       + coalesce((SELECT sum(length(data)) FROM stem_chunks),0);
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
CREATE TEMP TRIGGER chunk_installed AFTER INSERT ON stem_chunks BEGIN
    UPDATE usage SET bytes=bytes+length(new.data);
    INSERT OR IGNORE INTO dirty VALUES(new.job);
END;
CREATE TEMP TRIGGER chunk_removed AFTER DELETE ON stem_chunks BEGIN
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
