-- Replay the per-lot K24 invariants against immutable K14 source records.
-- An opening row anchors an existing K14 tip, not another receipt.
WITH chain AS (
    SELECT k.*, lag(coalesce(k.entry_id,k.opening_entry_id))
        OVER (PARTITION BY k.lot_id ORDER BY k.id) AS previous
    FROM v2.controlled_ledger k
)
SELECT EXISTS (
    SELECT FROM v2.controlled_policies GROUP BY drug_code HAVING count(*) <> max(version)
) OR EXISTS (
    SELECT FROM chain k
      LEFT JOIN v2.controlled_policies p
          ON (p.drug_code,p.version)=(k.drug_code,k.policy_version)
      LEFT JOIN v2.stock_entries e ON e.id=coalesce(k.entry_id,k.opening_entry_id)
      LEFT JOIN v2.stock_documents d ON d.id=e.document_id
      LEFT JOIN v2.stock_approvals a ON a.document_id=d.id
     WHERE p.version IS NULL OR d.id IS NULL
        OR (e.drug_code,e.lot_id,e.balance) IS DISTINCT FROM (k.drug_code,k.lot_id,k.balance)
        OR CASE WHEN k.kind='opening' THEN
            k.previous IS NOT NULL OR (k.actor_id,k.created_at) IS DISTINCT FROM (p.actor_id,p.created_at)
        ELSE
            (e.previous_id,e.delta,e.prior_balance,e.created_at,d.kind,coalesce(a.manager_id,d.actor_id))
                IS DISTINCT FROM (k.previous,k.delta,k.prior_balance,k.created_at,k.kind,k.actor_id)
            OR (d.kind NOT IN ('receive','issue') AND a.manager_id IS NULL)
            OR (d.kind='issue' AND (p.max_quantity IS NULL OR -d.delta::numeric>p.max_quantity))
        END
)
