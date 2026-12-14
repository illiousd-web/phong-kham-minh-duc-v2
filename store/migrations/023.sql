-- K21: the current seed. Serialize with the manager PATCH and check history
-- after taking the lock. Migration 022 remains the original, deployed seed.
SELECT pg_advisory_xact_lock(20261212,22);

INSERT INTO v2.print_paper_defaults(kind,paper) VALUES
    ('exam','A4'), ('prescription','A4'), ('lab','A4'), ('imaging','A4'),
    ('service_receipt','A4'), ('drug_receipt','A4'), ('cls_order','A4'),
    ('cls_receipt','A4'), ('refund','A4'), ('settlement','A4')
ON CONFLICT(kind) DO NOTHING;

-- Only the two historical A5 seeds can be upgraded. A manager may have
-- changed away from A5 and then deliberately back to it; preserve that too.
UPDATE v2.print_paper_defaults AS d SET paper='A4'
WHERE d.kind IN ('prescription','cls_order') AND d.paper='A5'
  AND NOT EXISTS (SELECT FROM v2.print_paper_changes c WHERE c.kind=d.kind);
