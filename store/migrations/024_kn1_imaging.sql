-- KN1. Older K20 imports do not prove a modality. Keep them on the
-- independent-review path; only a manager's explicit new import can opt in.
ALTER TABLE v2.imaging_services
    ADD COLUMN IF NOT EXISTS modality text NOT NULL DEFAULT 'imaging'
    CHECK (modality IN ('imaging','ultrasound','ecg'));

CREATE TABLE IF NOT EXISTS v2.ultrasound_settings (
    id smallint PRIMARY KEY CHECK (id=1),
    enabled boolean NOT NULL,
    version bigint NOT NULL CHECK (version>0)
);
INSERT INTO v2.ultrasound_settings(id,enabled,version) VALUES(1,true,1)
    ON CONFLICT(id) DO NOTHING;

-- This CHECK is archive-safe: it attests to immutable state at the time of
-- approval. Neither a later settings change nor a new import rewrites history.
ALTER TABLE v2.imaging_approvals DROP CONSTRAINT IF EXISTS imaging_approvals_check,
    ADD CONSTRAINT imaging_approvals_check CHECK (
        CASE WHEN entered_by=approved_by THEN
            snapshot @> '{"modality":"ultrasound","self_approved":true,"ultrasound_self_approval_enabled":true}'
        ELSE NOT (snapshot @> '{"self_approved":true}') END
    );
ALTER TABLE v2.audit_log ADD COLUMN IF NOT EXISTS ultrasound_event jsonb,
    DROP CONSTRAINT IF EXISTS ultrasound_event_action,
    ADD CONSTRAINT ultrasound_event_action CHECK (
       (ultrasound_event IS NOT NULL) = (action IN ('imaging.self_approve','imaging.settings'))
    );
