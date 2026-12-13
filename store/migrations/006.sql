-- Materialize the owner under the same row lock as the visit transition.
ALTER TABLE v2.visits ADD COLUMN doctor_id bigint REFERENCES v2.users(id);
UPDATE v2.visits AS v
SET doctor_id = previous.actor_id
FROM (
    SELECT DISTINCT ON (visit_id) visit_id, actor_id
    FROM v2.audit_log
    WHERE action = 'queue.start' AND visit_id IS NOT NULL
    ORDER BY visit_id, id DESC
) AS previous
WHERE v.id = previous.visit_id;

-- Preserve the historical reception/registered audit rows from K3.
DO $$
DECLARE old_rule name;
BEGIN
    SELECT conname INTO STRICT old_rule
    FROM pg_constraint
    WHERE conrelid = 'v2.audit_log'::regclass AND contype = 'c'
      AND pg_get_constraintdef(oid) LIKE '%cancel_role%';
    EXECUTE format('ALTER TABLE v2.audit_log DROP CONSTRAINT %I', old_rule);
END;
$$;
ALTER TABLE v2.audit_log
    ADD COLUMN transfer_from_id bigint REFERENCES v2.users(id),
    ADD COLUMN transfer_to_id bigint REFERENCES v2.users(id),
    ADD COLUMN transfer_reason text,
    ADD CONSTRAINT audit_visit_cancel_roles CHECK (
        cancel_role IS NULL OR (
            action = 'visit.cancel' AND visit_id IS NOT NULL AND from_status IS NOT NULL
            AND to_status IS NOT DISTINCT FROM 'cancelled'
            AND (
                (cancel_role = 'reception' AND from_status IN ('registered','waiting'))
                OR (cancel_role IN ('doctor','manager') AND (
                    from_status = 'waiting' OR (from_status = 'in_progress' AND cancel_reason IS NOT NULL)
                ))
            )
        )
    ),
    ADD CONSTRAINT audit_visit_transfer CHECK (
        CASE WHEN action = 'queue.transfer' THEN
            visit_id IS NOT NULL AND actor_id IS NOT NULL
            AND target_id IS NULL AND patient_id IS NULL AND transfer_to_id IS NOT NULL
            AND transfer_from_id IS DISTINCT FROM transfer_to_id
            AND transfer_reason IS NOT NULL AND length(btrim(transfer_reason)) BETWEEN 1 AND 500
        ELSE transfer_from_id IS NULL AND transfer_to_id IS NULL AND transfer_reason IS NULL END
    );
