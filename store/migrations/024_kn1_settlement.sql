-- KN1 / K16.1. The whole assignment history is still append-only. An old
-- installation has exactly one row per day; changing the key rewrites none.
ALTER TABLE v2.settlement_assignments
    DROP CONSTRAINT settlement_assignments_pkey,
    DROP CONSTRAINT settlement_assignments_id_key,
    ADD PRIMARY KEY (id),
    ADD COLUMN previous_receptionist_id bigint REFERENCES v2.users(id)
        CHECK(previous_receptionist_id <> receptionist_id);
CREATE INDEX settlement_assignment_latest ON v2.settlement_assignments(day,id DESC);

-- A submitted count must be returned before responsibility can move.
-- K10 replays assignments in id order before handovers, then closures;
-- current account roles/locks must not retroactively invalidate that history.
CREATE FUNCTION v2.guard_settlement_assignment() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$
DECLARE
    prior bigint;
    last_submission bigint;
BEGIN
    PERFORM v2.settlement_gate(NEW.day);
    SELECT receptionist_id INTO prior FROM v2.settlement_assignments
        WHERE day=NEW.day ORDER BY id DESC LIMIT 1;
    IF prior IS NOT NULL AND prior IS DISTINCT FROM NEW.previous_receptionist_id THEN
        RAISE EXCEPTION 'Assignment changed' USING ERRCODE='MD017';
    END IF;
    SELECT id INTO last_submission FROM v2.settlement_handovers
        WHERE day=NEW.day ORDER BY id DESC LIMIT 1;
    IF last_submission IS NOT NULL AND NOT EXISTS (
        SELECT FROM v2.settlement_returns WHERE handover_id=last_submission
    ) THEN
        RAISE EXCEPTION 'Return current handover first' USING ERRCODE='MD017';
    END IF;
    RETURN NEW;
END;
$$;
DROP TRIGGER guard_settlement ON v2.settlement_assignments;
CREATE TRIGGER guard_settlement BEFORE INSERT ON v2.settlement_assignments
    FOR EACH ROW EXECUTE FUNCTION v2.guard_settlement_assignment();

-- Receipt history, chronological corrections (the old index is a prefix).
CREATE INDEX settlement_receipt_history ON v2.settlement_corrections(source,record_id,id);
DROP INDEX v2.settlement_source;
-- Time-window filters in settlement/report.sql not covered by migration 015.
CREATE INDEX settlement_discounts ON v2.drug_discounts(created_at);
CREATE INDEX settlement_stock_entries ON v2.stock_entries(created_at);
CREATE INDEX settlement_disposals ON v2.stock_disposal_acknowledgments(created_at);
CREATE INDEX settlement_cls_orders ON v2.cls_orders(created_at);
CREATE INDEX settlement_cls_approved ON v2.cls_adjustment_decisions(decided_at) WHERE decision='approve';
