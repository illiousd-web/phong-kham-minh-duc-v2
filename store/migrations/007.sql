-- K8: synthetic drug catalog and a single versioned prescription per logical exam.
-- K4 identifies the logical exam by visit_id; draft/snapshot identities share it.
CREATE TABLE v2.drugs (
    code text PRIMARY KEY CHECK (code ~ '^[A-Z0-9][A-Z0-9.-]{0,63}$'),
    name text NOT NULL CHECK (length(name) BETWEEN 1 AND 300),
    name_key text NOT NULL UNIQUE CHECK (octet_length(name_key) BETWEEN 1 AND 1024),
    ingredient text NOT NULL CHECK (length(ingredient) BETWEEN 1 AND 300),
    ingredient_key text NOT NULL CHECK (octet_length(ingredient_key) BETWEEN 1 AND 1024),
    strength text NOT NULL CHECK (length(strength) BETWEEN 1 AND 300),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0)
);

-- Patient and author are intentionally not duplicated in the prescription.
-- All API writes lock the visit, require its draft, and derive the patient from it.
CREATE TABLE v2.prescriptions (
    visit_id bigint PRIMARY KEY REFERENCES v2.visits(id),
    version bigint NOT NULL CHECK (version > 0),
    items jsonb NOT NULL CHECK (
        CASE WHEN jsonb_typeof(items) = 'array' THEN jsonb_array_length(items) > 0 ELSE false END
    )
);

ALTER TABLE v2.audit_log
    ADD COLUMN prescription_id bigint REFERENCES v2.prescriptions(visit_id),
    ADD COLUMN rx_override jsonb,
    ADD CONSTRAINT audit_prescription CHECK (
        CASE WHEN action IN ('rx.view','rx.save','rx.override') THEN
            prescription_id IS NOT NULL AND visit_id IS NOT NULL AND prescription_id = visit_id
            AND actor_id IS NOT NULL AND patient_id IS NULL AND target_id IS NULL
            AND CASE WHEN action = 'rx.override' THEN
                rx_override IS NOT NULL
                AND jsonb_typeof(rx_override) = 'object'
                AND rx_override ?& ARRAY['block_code','blocking_lines','allergy','reason','prescription_version','confirmed_lines']
                AND (rx_override->>'block_code') IN ('RX_ALLERGY_UNKNOWN','RX_ALLERGY_MATCH')
                AND length(btrim(rx_override->>'reason')) BETWEEN 1 AND 500
            ELSE rx_override IS NULL END
        ELSE prescription_id IS NULL AND rx_override IS NULL END
    );
