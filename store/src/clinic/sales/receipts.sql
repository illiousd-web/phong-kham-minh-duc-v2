-- Keep historical patient / seller / price / lot snapshots even after
-- corrections to the live catalogue or account.
SELECT to_jsonb(r) FROM (
    SELECT s.id AS sale_id,s.visit_id,s.patient_id,patient_name,patient_code,rx_version,v.status AS visit_status,
           price_version,gross,discount,total,method,transaction_code,seller,paid_at,
           COALESCE((SELECT sum(amount)::bigint FROM v2.drug_refunds f WHERE f.sale_id=s.id),0) AS refunded,
           CASE WHEN c.sale_id IS NOT NULL THEN 'cancelled'
                WHEN d.all_returned THEN 'returned'
                WHEN d.any_returned THEN 'partial_return' ELSE 'paid' END AS status,
           COALESCE(pr.print_count,0) AS print_count,pr.printed_at,d.lines,
           (pr.print_count>1 OR c.sale_id IS NOT NULL OR d.any_returned) IS TRUE AS reprint,
           (SELECT a.id FROM v2.drug_return_requests a
              WHERE a.sale_id=s.id AND NOT EXISTS(SELECT FROM v2.drug_refunds f WHERE f.request_id=a.id)
                AND NOT EXISTS(SELECT FROM v2.drug_rejections j WHERE j.request_id=a.id)) AS pending_id
    FROM v2.drug_sales s JOIN v2.visits v ON v.id=s.visit_id
    LEFT JOIN v2.drug_cancellations c ON c.sale_id=s.id
    LEFT JOIN LATERAL (SELECT print_count,printed_at FROM v2.drug_prints
                       WHERE sale_id=s.id ORDER BY print_count DESC LIMIT 1) pr ON true
    CROSS JOIN LATERAL (
        SELECT jsonb_agg(i || jsonb_build_object('returned',n) ORDER BY pos) AS lines,
               bool_and((i->>'quantity')::bigint=n) AS all_returned,
               bool_or(n>0) AS any_returned
        FROM jsonb_array_elements(s.lines) WITH ORDINALITY input(i,pos)
        CROSS JOIN LATERAL (
            SELECT COALESCE(sum((line->>'quantity')::bigint)::bigint,0) AS n
            FROM v2.drug_refunds f,jsonb_array_elements(f.lines) line
            WHERE f.sale_id=s.id AND line->>'drug_code'=i->>'drug_code'
        ) q
    ) d
    WHERE ($1::bigint IS NULL OR s.id<$1) AND ($3::bigint IS NULL OR s.id=$3)
    ORDER BY s.id DESC LIMIT $2
) r
