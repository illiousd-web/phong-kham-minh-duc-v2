-- K25: an admission incurs a debt at the agreed package price.
-- Every payment/return is a new receipt. Never edit a prior receipt or reuse
-- its bank reference. Pre/post balances and display labels are snapshots.
CREATE TABLE v2.ksk_postings (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY CHECK(id>0),
    batch_id bigint NOT NULL REFERENCES v2.ksk_batches,
    kind text NOT NULL CHECK(kind IN ('pay','refund','cancel')),
    original_id bigint,
    amount bigint NOT NULL CHECK(amount>0),
    method text CHECK(method IN ('cash','transfer')),
    transaction_code text CHECK(length(btrim(transaction_code)) BETWEEN 1 AND 100),
    note text CHECK(length(btrim(note)) BETWEEN 1 AND 500),
    actor_id bigint NOT NULL REFERENCES v2.users,
    actor_name text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    due bigint NOT NULL CHECK(due>0),
    paid_before bigint NOT NULL CHECK(paid_before BETWEEN 0 AND due),
    paid_after bigint NOT NULL CHECK(paid_after BETWEEN 0 AND due),
    company_name text NOT NULL,
    contract_number text NOT NULL,
    batch_name text NOT NULL,
    UNIQUE(batch_id,id),
    FOREIGN KEY(batch_id,original_id) REFERENCES v2.ksk_postings(batch_id,id),
    CHECK((kind='pay')=(original_id IS NULL)),
    CHECK(kind='pay' OR (note IS NOT NULL AND original_id<id)),
    CHECK((kind='cancel')=(method IS NULL)),
    CHECK((method IS NOT DISTINCT FROM 'transfer')=(transaction_code IS NOT NULL)),
    CHECK(CASE WHEN kind='pay' THEN paid_after-paid_before=amount
               ELSE paid_before-paid_after=amount END)
);
CREATE INDEX ksk_postings_original ON v2.ksk_postings(original_id) WHERE original_id IS NOT NULL;
CREATE INDEX ksk_postings_day ON v2.ksk_postings(created_at);
CREATE TRIGGER keep_ksk_postings BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.ksk_postings
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();
ALTER TABLE v2.audit_log ADD COLUMN ksk_posting_id bigint REFERENCES v2.ksk_postings;
ALTER TABLE v2.transfer_references DROP CONSTRAINT transfer_references_source_check,
    ADD CHECK(source IN ('service_payment','service_refund','drug_sale','drug_refund',
                         'cls_payment','cls_refund','ksk_payment','ksk_refund'));
CREATE CONSTRAINT TRIGGER ksk_payment_code AFTER INSERT ON v2.ksk_postings
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
    WHEN (NEW.kind='pay' AND NEW.transaction_code IS NOT NULL)
    EXECUTE FUNCTION v2.require_transfer('ksk_payment','id');
CREATE CONSTRAINT TRIGGER ksk_refund_code AFTER INSERT ON v2.ksk_postings
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
    WHEN (NEW.kind='refund' AND NEW.transaction_code IS NOT NULL)
    EXECUTE FUNCTION v2.require_transfer('ksk_refund','id');

-- K16 shared transaction fence & closed-day guard precede the batch lock.
CREATE TRIGGER guard_settlement BEFORE INSERT ON v2.ksk_postings
    FOR EACH ROW EXECUTE FUNCTION v2.guard_settlement_write();
CREATE FUNCTION v2.guard_ksk_posting() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$
DECLARE prior v2.ksk_postings%ROWTYPE;
        original bigint;
        returned numeric;
BEGIN
    PERFORM 1 FROM v2.ksk_batches WHERE id=NEW.batch_id FOR UPDATE;
    SELECT * INTO prior FROM v2.ksk_postings WHERE batch_id=NEW.batch_id ORDER BY id DESC LIMIT 1;
    -- K10 replays in ID order with ALL admissions already present, including
    -- those after the original posting. Historical due may therefore be less.
    IF NEW.id<=coalesce(prior.id,0) OR NEW.paid_before<>coalesce(prior.paid_after,0)
       OR NEW.due<coalesce(prior.due,0)
       OR NEW.due>(SELECT coalesce(sum(amount),0) FROM v2.ksk_members
                   WHERE batch_id=NEW.batch_id AND visit_id IS NOT NULL)
    THEN RAISE EXCEPTION 'Invalid KSK balance' USING ERRCODE='23514'; END IF;
    IF NEW.original_id IS NOT NULL THEN
        SELECT amount INTO original FROM v2.ksk_postings
            WHERE batch_id=NEW.batch_id AND id=NEW.original_id AND kind='pay';
        SELECT coalesce(sum(amount),0) INTO returned FROM v2.ksk_postings WHERE original_id=NEW.original_id;
        IF original IS NULL OR NEW.amount+returned>original
            OR (NEW.kind='cancel' AND NEW.amount<>original)
        THEN RAISE EXCEPTION 'Invalid KSK reversal' USING ERRCODE='23514'; END IF;
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER ksk_guard_posting BEFORE INSERT ON v2.ksk_postings
    FOR EACH ROW EXECUTE FUNCTION v2.guard_ksk_posting();

-- Isolate the K16 bank-match dispatch so unrelated guards stay untouched.
CREATE FUNCTION v2.guard_settlement_match() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$
DECLARE posted_at timestamptz;
BEGIN
    PERFORM v2.settlement_gate(NEW.day);
    SELECT CASE t.source
        WHEN 'service_payment' THEN (SELECT paid_at FROM v2.payments WHERE bill_id=t.record_id)
        WHEN 'service_refund' THEN (SELECT created_at FROM v2.bill_adjustments
            WHERE bill_id=t.record_id AND kind='refund')
        WHEN 'drug_sale' THEN (SELECT paid_at FROM v2.drug_sales WHERE id=t.record_id)
        WHEN 'drug_refund' THEN (SELECT created_at FROM v2.drug_refunds WHERE id=t.record_id)
        WHEN 'cls_payment' THEN (SELECT paid_at FROM v2.cls_payments WHERE id=t.record_id)
        WHEN 'cls_refund' THEN (SELECT d.decided_at FROM v2.cls_adjustment_decisions d
            JOIN v2.cls_adjustment_requests r ON r.id=d.request_id
            WHERE r.id=t.record_id AND r.kind='refund' AND d.decision='approve')
        WHEN 'ksk_payment' THEN (SELECT created_at FROM v2.ksk_postings WHERE id=t.record_id AND kind='pay')
        WHEN 'ksk_refund' THEN (SELECT created_at FROM v2.ksk_postings WHERE id=t.record_id AND kind='refund')
    END INTO posted_at FROM v2.transfer_references t WHERE t.code_key=NEW.code_key;
    IF (posted_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date IS DISTINCT FROM NEW.day THEN
        RAISE EXCEPTION 'Wrong transfer day' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END;
$$;
DROP TRIGGER guard_settlement ON v2.settlement_matches;
CREATE TRIGGER guard_settlement BEFORE INSERT ON v2.settlement_matches
    FOR EACH ROW EXECUTE FUNCTION v2.guard_settlement_match();
