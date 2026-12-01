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
