-- 003 already stores the accent-folded search_name and separator-free phone.
-- Keep the original display value and index both old and new rows non-uniquely.
CREATE FUNCTION v2.phone_key(p text) RETURNS text
    LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT CASE WHEN p ~ '^[+]?84[0-9]+$'
        THEN regexp_replace(p, '^[+]?840?', '0')
        ELSE p END
$$;
ALTER TABLE v2.patients ADD COLUMN phone_key text
    GENERATED ALWAYS AS (v2.phone_key(phone)) STORED;
CREATE INDEX patients_name_birth ON v2.patients(search_name,birth_date);
CREATE INDEX patients_name_phone ON v2.patients(search_name,phone_key);

-- One time source for admission and the current queue, constant within a statement.
CREATE FUNCTION v2.clinic_now() RETURNS timestamptz
    LANGUAGE sql STABLE AS $$ SELECT statement_timestamp() $$;
ALTER TABLE v2.visits ALTER COLUMN registered_at SET DEFAULT v2.clinic_now();
CREATE INDEX active_queue ON v2.visits(service_date,queue_number,registered_at,id)
    WHERE status IN ('registered','waiting','in_progress');

ALTER TABLE v2.audit_log
    ADD COLUMN reviewed_patient_ids bigint[],
    ADD COLUMN cancel_role text REFERENCES v2.roles(code),
    ADD COLUMN from_status text,
    ADD COLUMN to_status text,
    ADD COLUMN cancel_reason text,
    ADD CHECK (reviewed_patient_ids IS NULL OR
        (cardinality(reviewed_patient_ids)>0 AND patient_id IS NOT NULL
         AND action IN ('patient.create','patient.edit'))),
    ADD CHECK (cancel_reason IS NULL OR length(btrim(cancel_reason)) BETWEEN 1 AND 500),
    ADD CHECK (cancel_role IS NULL OR
        (action='visit.cancel' AND visit_id IS NOT NULL AND from_status IS NOT NULL
         AND to_status IS NOT DISTINCT FROM 'cancelled' AND
         ((cancel_role='reception' AND from_status IN ('registered','waiting'))
           OR (cancel_role='doctor' AND from_status='in_progress' AND cancel_reason IS NOT NULL))));
