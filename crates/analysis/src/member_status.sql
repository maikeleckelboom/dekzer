-- Propagate a terminal prerequisite only across missing products. A
-- previously published dependent result remains usable without its inputs.
CREATE TEMP VIEW dependency_blocks AS
    SELECT j.id AS job, (
        WITH RECURSIVE missing(id) AS (
            SELECT d.prerequisite FROM job_dependencies d WHERE d.job=j.id AND NOT EXISTS (
                SELECT 1 FROM artifacts a WHERE a.job=d.prerequisite AND a.product=d.product)
            UNION
            SELECT d.prerequisite FROM missing m JOIN job_dependencies d ON d.job=m.id
            WHERE NOT EXISTS (SELECT 1 FROM artifacts a WHERE a.job=d.prerequisite AND a.product=d.product)
        ) SELECT p.id FROM missing m JOIN jobs p ON m.id=p.id
        WHERE p.state IN ('failed','unavailable','outdated') ORDER BY CASE p.state WHEN 'outdated' THEN 0 WHEN 'unavailable' THEN 1 ELSE 2 END,p.id LIMIT 1
    ) AS cause FROM jobs j;
CREATE TEMP VIEW member_status AS
    SELECT m.request,m.recording,m.job,r.product,m.job IS NOT NULL AS bound,
      CASE
        WHEN retry.request IS NOT NULL AND (a.id IS NULL OR j.state='outdated') THEN
          CASE WHEN r.resolution_error IS NOT NULL THEN 'failed' WHEN r.control='paused' THEN 'paused' ELSE 'resolving' END
        WHEN m.canceled=1 OR (r.control='canceled' AND a.id IS NULL) THEN 'canceled'
        WHEN r.sealed=0 THEN 'resolving'
        WHEN j.state='outdated' THEN 'outdated'
        WHEN a.id IS NOT NULL THEN 'fulfilled'
        WHEN r.control='paused' THEN 'paused'
        ELSE coalesce(m.binding_state,c.state,j.state)
      END AS state,
      (m.job IS NULL OR j.state='outdated' OR (a.id IS NULL AND
          (j.state='unavailable' OR c.state IN ('outdated','unavailable')))) IS TRUE AS needs_reconciliation,
      j.state AS work_state,coalesce(j.attempt,0) AS attempt,coalesce(j.completed,0) AS completed,j.total,
      a.id IS NOT NULL AS available,coalesce(m.binding_detail,'Prerequisite ' || c.engine || ': ' || coalesce(c.detail,c.state),j.detail) AS detail
    FROM members m JOIN requests r ON m.request=r.id LEFT JOIN jobs j ON m.job=j.id
    LEFT JOIN request_retries retry ON retry.request=r.id
    LEFT JOIN artifacts a ON a.job=m.job AND a.product=r.product
    LEFT JOIN dependency_blocks b ON b.job=m.job AND a.id IS NULL AND j.state='queued'
    LEFT JOIN jobs c ON c.id=b.cause;
