-- A single statement snapshot for the billing list, detail, preview or write
-- check. Callers that mutate have already locked the visit in a prior statement.
WITH ledger AS (
    SELECT v.id AS visit_id, v.version AS visit_version, v.status AS visit_status,
        v.patient_id, v.service_date, coalesce(b.patient_code,p.code) AS code,
        coalesce(b.patient_name,p.full_name) AS full_name,
        CASE WHEN b.id IS NULL THEN (SELECT max(revision) FROM v2.exam_snapshots WHERE visit_id=v.id)
            ELSE b.exam_revision END AS exam_revision,
        b.id AS receipt_id, b.price_version, b.total, b.version AS selected_version,
        d.amount_before AS discount_before, d.amount_after AS discount_after,
        t.kind, t.amount_before AS terminal_before, t.amount_after AS terminal_after,
        pay.amount AS paid, pay.method, pay.collector_name AS collector,
        CASE WHEN $1::bigint IS NOT NULL THEN pay.transaction_code END AS transaction_code,
        t.method AS refund_method,
        CASE WHEN $1 IS NOT NULL THEN t.transaction_code END AS refund_transaction_code,
        to_char(pay.paid_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS paid_at,
        coalesce(pr.print_number,0) AS print_count,
        to_char(pr.printed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS printed_at,
        CASE WHEN t.kind='no_charge' THEN 'no_charge'
             WHEN t.kind='refund' THEN 'refunded'
             WHEN t.kind='cancel' THEN 'cancelled'
             WHEN pay.visit_id IS NOT NULL THEN 'paid'
             WHEN v.status='completed' THEN 'pending'
             WHEN v.status IN ('waiting','in_progress') THEN 'active' END AS status,
        (pay.bill_id IS NULL OR pay.bill_id=b.id)
         AND (d.bill_id IS NULL OR d.bill_id=b.id)
         AND (t.bill_id IS NULL OR t.bill_id=b.id) AS same_bill
    FROM v2.visits v
    JOIN v2.patients p ON p.id=v.patient_id
    LEFT JOIN LATERAL (SELECT * FROM v2.bills WHERE visit_id=v.id ORDER BY version DESC LIMIT 1) b ON true
    LEFT JOIN v2.payments pay ON pay.visit_id=v.id
    LEFT JOIN v2.bill_adjustments d ON d.visit_id=v.id AND d.kind='discount'
    LEFT JOIN v2.bill_adjustments t ON t.visit_id=v.id AND t.kind<>'discount'
    LEFT JOIN LATERAL (SELECT * FROM v2.bill_prints WHERE visit_id=v.id ORDER BY print_number DESC LIMIT 1) pr ON true
    -- K25 admissions are invoiced to the company, never also via K13.
    WHERE NOT EXISTS (SELECT FROM v2.ksk_members m WHERE m.visit_id=v.id)
      AND NOT v.completed_before_k13 AND ($1::bigint IS NULL OR v.id=$1) AND v.id>$2
)
SELECT ledger.*,
    coalesce((SELECT jsonb_agg(jsonb_build_object('code',i.code,'name',i.name,'price',i.price)
            ORDER BY i.position) FROM v2.bill_items i WHERE i.bill_id=ledger.receipt_id),'[]') AS items
FROM ledger
WHERE status IS NOT NULL AND ($3::text IS NULL OR status=$3)
ORDER BY visit_id LIMIT $4
