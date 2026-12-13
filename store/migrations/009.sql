-- An explicit no-match human review is not an allergy override.
ALTER TABLE v2.audit_log
    ADD COLUMN rx_review jsonb,
    DROP CONSTRAINT audit_prescription,
    ADD CONSTRAINT audit_prescription CHECK (
        CASE WHEN action IN ('rx.view','rx.save','rx.override','rx.review') THEN
            prescription_id IS NOT NULL AND visit_id IS NOT NULL AND prescription_id = visit_id
            AND actor_id IS NOT NULL AND patient_id IS NULL AND target_id IS NULL
            AND CASE
                WHEN action = 'rx.override' THEN
                    rx_review IS NULL AND rx_override IS NOT NULL
                    AND jsonb_typeof(rx_override) = 'object'
                    AND rx_override ?& ARRAY['block_code','blocking_lines','allergy','reason','prescription_version','confirmed_lines']
                    AND (rx_override->>'block_code') IN ('RX_ALLERGY_UNKNOWN','RX_ALLERGY_MATCH')
                    AND length(btrim(rx_override->>'reason')) BETWEEN 1 AND 500
                WHEN action = 'rx.review' THEN
                    rx_override IS NULL AND rx_review IS NOT NULL
                    AND jsonb_typeof(rx_review) = 'object'
                    AND rx_review ?& ARRAY['result','allergy','prescription_version','review_items']
                    AND (rx_review->>'result') IS NOT DISTINCT FROM 'NO_AUTOMATIC_MATCH'
                    AND (rx_review#>>'{allergy,state}') IS NOT DISTINCT FROM 'present'
                    AND jsonb_typeof(rx_review->'prescription_version') IS NOT DISTINCT FROM 'number'
                    AND CASE WHEN jsonb_typeof(rx_review->'review_items') = 'array'
                             THEN jsonb_array_length(rx_review->'review_items') > 0 ELSE false END
                ELSE rx_override IS NULL AND rx_review IS NULL
            END
        ELSE prescription_id IS NULL AND rx_override IS NULL AND rx_review IS NULL END
    );
