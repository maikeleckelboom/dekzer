-- Ephemeral presentation demand. An observation transaction copies this bounded
-- table from the executor before releasing the writer to make progress.
CREATE TEMP TABLE leases(id INTEGER PRIMARY KEY AUTOINCREMENT, job INTEGER NOT NULL, product INTEGER NOT NULL, interactive INTEGER NOT NULL DEFAULT 0, path BLOB);
CREATE INDEX temp.lease_paths ON leases(path);
CREATE INDEX temp.lease_jobs ON leases(job,product);

-- Only roots with an unfinished product need their prerequisite bytes. A
-- paused request keeps a retention interest, but supplies no execution demand.
CREATE TEMP VIEW owners(job,product,active) AS
    SELECT m.job,r.product,r.control='active' AND r.sealed AND NOT EXISTS(SELECT 1 FROM request_retries WHERE request=r.id) FROM members m JOIN requests r ON r.id=m.request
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
