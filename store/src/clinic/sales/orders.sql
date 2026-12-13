-- Same representation for pagination and the locked recheck. K3 alone
-- permits a completed visit without an exam; never sell from such a visit.
SELECT to_jsonb(o) FROM (
    SELECT v.id AS visit_id,p.id AS patient_id,p.full_name AS patient_name,
           p.code AS patient_code,rx.version AS rx_version,ex.revision AS exam_revision,
           COALESCE((SELECT max(version) FROM v2.drug_price_books),0) AS price_version,
           data.lines
    FROM v2.visits v
    JOIN v2.patients p ON p.id=v.patient_id
    JOIN v2.prescriptions rx ON rx.visit_id=v.id
    JOIN LATERAL (SELECT revision FROM v2.exam_snapshots
                  WHERE visit_id=v.id ORDER BY revision DESC LIMIT 1) ex ON true
    CROSS JOIN LATERAL (
        SELECT jsonb_agg(jsonb_build_object(
            'drug_code',i->>'drug_code','name',i->>'name','unit',u.unit,
            'prescribed',(i->>'quantity')::bigint,'sold',s.sold,
            'catalog_revision',(i->>'catalog_revision')::bigint,
            'price', (SELECT price FROM v2.drug_prices
                      WHERE drug_code=i->>'drug_code' AND catalog_revision=(i->>'catalog_revision')::bigint
                      ORDER BY version DESC LIMIT 1),
            'available',COALESCE((SELECT sum(e.balance)::bigint FROM v2.stock_lots l
                     CROSS JOIN LATERAL (SELECT balance FROM v2.stock_entries
                         WHERE lot_id=l.id ORDER BY id DESC LIMIT 1) e
                     WHERE l.drug_code=u.drug_code AND l.expires_on >=
                         (v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date),0)
        ) ORDER BY pos) AS lines,
        bool_or((i->>'quantity')::bigint > s.sold) AS remaining
        FROM jsonb_array_elements(rx.items) WITH ORDINALITY input(i,pos)
        LEFT JOIN v2.stock_units u ON u.drug_code=i->>'drug_code'
            AND u.catalog_revision=(i->>'catalog_revision')::bigint
        CROSS JOIN LATERAL (
            SELECT COALESCE(sum((line->>'quantity')::bigint)::bigint,0) AS sold
            FROM v2.drug_sales a, jsonb_array_elements(a.lines) line
            WHERE a.visit_id=v.id AND line->>'drug_code'=i->>'drug_code'
        ) s
    ) data
    WHERE v.status='completed' AND ($1::bigint IS NULL OR v.id<$1)
      AND CASE WHEN $3::bigint IS NULL THEN data.remaining ELSE v.id=$3 END
    ORDER BY v.id DESC LIMIT $2
) o
