-- The same order drives both the screen and locked allocation. A reversed
-- receipt may not keep an erroneous arrival date at the front of the queue.
-- If all receipts were reversed, a count correction can still leave stock:
-- use the first effective positive posting (empty lots are not allocated).
SELECT l.id AS lot_id,l.drug_code,d.name,u.unit,l.lot_number,l.expires_on,
       COALESCE(
           (SELECT b.received_on FROM v2.stock_documents b
            JOIN v2.stock_entries p ON p.document_id=b.id AND p.lot_id=l.id
            WHERE b.lot_id=l.id AND b.kind='receive'
              AND NOT EXISTS (SELECT FROM v2.stock_entries x WHERE x.original_id=p.id)
            ORDER BY b.received_on LIMIT 1),
           (SELECT (p.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date
            FROM v2.stock_entries p WHERE p.lot_id=l.id AND p.delta>0 AND p.original_id IS NULL
              AND NOT EXISTS (SELECT FROM v2.stock_entries x WHERE x.original_id=p.id)
            ORDER BY p.id LIMIT 1),
           (e.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date
       ) AS received_on,
       e.balance,e.id AS version,
       l.expires_on-(v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date AS days_left
FROM v2.stock_lots l
JOIN v2.drugs d ON d.code=l.drug_code
JOIN v2.stock_units u ON u.drug_code=l.drug_code
CROSS JOIN LATERAL (SELECT id,balance,created_at FROM v2.stock_entries
                    WHERE lot_id=l.id ORDER BY id DESC LIMIT 1) e
WHERE ($1::text IS NULL OR l.drug_code=$1)
ORDER BY l.expires_on,received_on,l.id
