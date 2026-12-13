-- K16. Explicit upgrade only. The application never supplies a posting day
-- for a sale/refund: use the same server statement clock as K14. Historical
-- timestamps are not rewritten. The operational time zone is not the
-- connection time zone.
ALTER TABLE v2.audit_log ALTER occurred_at SET DEFAULT v2.clinic_now(),
    ADD COLUMN settlement_id bigint;
ALTER TABLE v2.bills ALTER created_at SET DEFAULT v2.clinic_now();
ALTER TABLE v2.payments ALTER paid_at SET DEFAULT v2.clinic_now();
ALTER TABLE v2.bill_adjustments ALTER created_at SET DEFAULT v2.clinic_now();
ALTER TABLE v2.drug_discounts ALTER created_at SET DEFAULT v2.clinic_now();
ALTER TABLE v2.drug_sales ALTER paid_at SET DEFAULT v2.clinic_now();
ALTER TABLE v2.drug_return_requests ALTER created_at SET DEFAULT v2.clinic_now();
ALTER TABLE v2.drug_refunds ALTER created_at SET DEFAULT v2.clinic_now();
ALTER TABLE v2.drug_cancellations ALTER created_at SET DEFAULT v2.clinic_now();
CREATE INDEX settlement_payments ON v2.payments(paid_at);
CREATE INDEX settlement_bills ON v2.bill_adjustments(created_at);
CREATE INDEX settlement_bill_source ON v2.bill_adjustments(bill_id,kind);
CREATE INDEX settlement_sales ON v2.drug_sales(paid_at);
CREATE INDEX settlement_refunds ON v2.drug_refunds(created_at);
CREATE INDEX settlement_cancels ON v2.drug_cancellations(created_at);
CREATE INDEX settlement_completed ON v2.audit_log(occurred_at,visit_id) WHERE action='queue.complete';

CREATE TABLE v2.settlement_assignments (
    id bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    day date PRIMARY KEY,
    receptionist_id bigint NOT NULL REFERENCES v2.users,
    actor_id bigint NOT NULL REFERENCES v2.users CHECK (actor_id<>receptionist_id),
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 500 AND reason ~ '[^[:space:]]'),
    CHECK (day <= (created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date)
);

-- K10 encodes each row as an array of strings, with a hard limit of 8 MiB.
-- Reserve space for the other fields including a JSON-escaped reason.
CREATE TABLE v2.settlement_handovers (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    day date NOT NULL,
    actor_id bigint NOT NULL REFERENCES v2.users,
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    counted_cash bigint NOT NULL CHECK (counted_cash >= 0),
    snapshot jsonb NOT NULL CHECK (jsonb_typeof(snapshot)='object'
        AND octet_length(to_json(snapshot::text)::text) <= 8300000),
    UNIQUE(day,id),
    CHECK (day <= (created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date)
);
CREATE TABLE v2.settlement_returns (
    handover_id bigint PRIMARY KEY REFERENCES v2.settlement_handovers,
    actor_id bigint NOT NULL REFERENCES v2.users,
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 500 AND reason ~ '[^[:space:]]')
);
CREATE TABLE v2.settlement_matches (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    day date NOT NULL,
    code_key text COLLATE "C" NOT NULL REFERENCES v2.transfer_references,
    matched boolean NOT NULL,
    actor_id bigint NOT NULL REFERENCES v2.users,
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    CHECK (day <= (created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date)
);
CREATE INDEX settlement_match_history ON v2.settlement_matches(day,code_key,id DESC);

-- Closing is one immutable insert. A foreign key pins the *same day's*
-- submission; neither an edited handover nor a second close is possible.
CREATE TABLE v2.settlement_closures (
    day date PRIMARY KEY,
    handover_id bigint NOT NULL UNIQUE,
    actor_id bigint NOT NULL REFERENCES v2.users,
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    cash_difference bigint NOT NULL,
    unmatched bigint NOT NULL CHECK (unmatched >= 0),
    reason text CHECK (length(reason) BETWEEN 1 AND 500 AND reason ~ '[^[:space:]]'),
    snapshot jsonb NOT NULL CHECK (jsonb_typeof(snapshot)='object'
        AND octet_length(to_json(snapshot::text)::text) <= 8300000),
    FOREIGN KEY (day,handover_id) REFERENCES v2.settlement_handovers(day,id),
    CHECK (day < (created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date),
    CHECK ((cash_difference=0 AND unmatched=0) OR reason IS NOT NULL)
);
CREATE TABLE v2.settlement_corrections (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    day date NOT NULL,
    -- Restore the original ledgers and K16 entries before their closures.
    -- The FK remains active, validated by SET CONSTRAINTS ALL IMMEDIATE.
    original_day date NOT NULL REFERENCES v2.settlement_closures DEFERRABLE INITIALLY DEFERRED,
    source text NOT NULL CHECK (source IN ('service','drug')),
    record_id bigint NOT NULL CHECK (record_id>0),
    amount bigint NOT NULL CHECK (amount<>0),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 500 AND reason ~ '[^[:space:]]'),
    actor_id bigint NOT NULL REFERENCES v2.users,
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    CHECK (original_day < day AND day=(created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date)
);
CREATE INDEX settlement_source ON v2.settlement_corrections(source,record_id);
CREATE INDEX settlement_correction_day ON v2.settlement_corrections(day);

ALTER TABLE v2.request_receipts DROP CONSTRAINT request_receipts_operation_check,
    ADD CHECK(operation IN ('patients','patients/allergies','visits','queue','exam.finish','exam.correct',
         'billing.prices','billing.select','billing.pay','billing.discount','billing.cancel',
         'billing.refund','billing.no_charge','billing.print',
         'stock.receive','stock.issue','stock.request','stock.approve',
         'sale.prices','sale.pay','sale.discount','sale.cancel','sale.print',
         'sale.request','sale.approve','sale.reject','sale.dispose',
         'settlement.assign','settlement.handover','settlement.return','settlement.close','settlement.match','settlement.correct'));

-- One short exclusive transaction fence per settlement operation, shared by
-- concurrent tills (not a mutex between tills). The Rust flow calls this in
-- a standalone statement BEFORE constructing a snapshot, not just here at
-- INSERT. READ COMMITTED + separate statements inside VOLATILE functions
-- guarantee a fresh snapshot after waiting. Do not accept a pinned snapshot.
CREATE FUNCTION v2.settlement_gate(target_day date) RETURNS void LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'Settlement requires READ COMMITTED' USING ERRCODE='25000';
    END IF;
    PERFORM pg_advisory_xact_lock(20261212,16);
    IF EXISTS (SELECT FROM v2.settlement_closures WHERE day=target_day) THEN
        RAISE EXCEPTION 'Settlement closed' USING ERRCODE='MD016';
    END IF;
END;
$$;

CREATE FUNCTION v2.guard_settlement_write() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$
DECLARE
    posted_at timestamptz;
    target_day date;
    receipt_type text;
    receipt_id bigint;
BEGIN
    IF TG_TABLE_NAME='settlement_assignments' THEN
        PERFORM v2.settlement_gate(NEW.day);
        IF EXISTS (SELECT FROM v2.settlement_handovers WHERE day=NEW.day) THEN
            RAISE EXCEPTION 'Day already handed over' USING ERRCODE='23514';
        END IF;
        RETURN NEW;
    ELSIF TG_TABLE_NAME='settlement_returns' THEN
        SELECT day INTO STRICT target_day FROM v2.settlement_handovers WHERE id=NEW.handover_id;
        PERFORM v2.settlement_gate(target_day);
        RETURN NEW;
    ELSIF TG_TABLE_NAME='settlement_closures' THEN
        PERFORM v2.settlement_gate(NEW.day);
        IF EXISTS (SELECT FROM v2.settlement_returns WHERE handover_id=NEW.handover_id) THEN
            RAISE EXCEPTION 'Returned handover' USING ERRCODE='23514';
        END IF;
        RETURN NEW;
    ELSIF TG_TABLE_NAME='settlement_corrections' THEN
        PERFORM v2.settlement_gate(NEW.day);
        -- The composite reference to the original closed day and immutable
        -- payment is validated even during restoration.
        IF NEW.source='service' THEN
            SELECT paid_at INTO posted_at FROM v2.payments WHERE bill_id=NEW.record_id;
        ELSE
            SELECT paid_at INTO posted_at FROM v2.drug_sales WHERE id=NEW.record_id;
        END IF;
        IF (posted_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date IS DISTINCT FROM NEW.original_day THEN
            RAISE EXCEPTION 'Wrong original receipt' USING ERRCODE='MD017';
        END IF;
        RETURN NEW;
    ELSIF TG_TABLE_NAME='settlement_matches' THEN
        PERFORM v2.settlement_gate(NEW.day);
        SELECT CASE t.source
            WHEN 'service_payment' THEN (SELECT paid_at FROM v2.payments WHERE bill_id=t.record_id)
            WHEN 'service_refund' THEN (SELECT created_at FROM v2.bill_adjustments
                WHERE bill_id=t.record_id AND kind='refund')
            WHEN 'drug_sale' THEN (SELECT paid_at FROM v2.drug_sales WHERE id=t.record_id)
            WHEN 'drug_refund' THEN (SELECT created_at FROM v2.drug_refunds WHERE id=t.record_id)
        END INTO posted_at FROM v2.transfer_references t WHERE t.code_key=NEW.code_key;
        IF (posted_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date IS DISTINCT FROM NEW.day THEN
            RAISE EXCEPTION 'Wrong transfer day' USING ERRCODE='23514';
        END IF;
        RETURN NEW;
    ELSIF TG_TABLE_NAME='settlement_handovers' THEN
        PERFORM v2.settlement_gate(NEW.day);
        RETURN NEW;
    END IF;

    -- A stale application, or a statement that started waiting before
    -- midnight, must not insert into an already frozen business day.
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'Ledger requires READ COMMITTED' USING ERRCODE='25000';
    END IF;
    PERFORM pg_advisory_xact_lock_shared(20261212,16);
    CASE TG_TABLE_NAME
        WHEN 'audit_log' THEN posted_at := NEW.occurred_at;
        WHEN 'bills' THEN
            IF EXISTS (SELECT FROM v2.payments WHERE visit_id=NEW.visit_id) THEN
                RAISE EXCEPTION 'Already paid' USING ERRCODE='MD016';
            END IF;
            posted_at := NEW.created_at;
        WHEN 'bill_items' THEN
            SELECT created_at INTO STRICT posted_at FROM v2.bills WHERE id=NEW.bill_id;
            IF EXISTS (SELECT FROM v2.payments WHERE bill_id=NEW.bill_id) THEN
                RAISE EXCEPTION 'Already paid' USING ERRCODE='MD016';
            END IF;
        WHEN 'stock_sale_issues' THEN
            SELECT paid_at INTO STRICT posted_at FROM v2.drug_sales WHERE id=NEW.sale_id;
        WHEN 'stock_return_disposals' THEN
            SELECT created_at INTO STRICT posted_at FROM v2.drug_refunds WHERE id=NEW.refund_id;
        WHEN 'stock_entries' THEN
            -- All issue entries precede their immutable K15 sale link,
            -- including during K10 restore. Never extend an issued receipt.
            IF EXISTS (SELECT FROM v2.stock_sale_issues WHERE document_id=NEW.document_id) THEN
                RAISE EXCEPTION 'Already issued' USING ERRCODE='MD016';
            END IF;
            posted_at := NEW.created_at;
        WHEN 'payments','drug_sales' THEN posted_at := NEW.paid_at;
        WHEN 'transfer_references' THEN
            -- Claimed before payment for K13 or after for K15: lock before
            -- competing on the unique index; the posting checks its own day.
            RETURN NEW;
        ELSE posted_at := NEW.created_at;
    END CASE;
    target_day := (posted_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date;
    IF EXISTS (SELECT FROM v2.settlement_closures WHERE day=target_day) THEN
        RAISE EXCEPTION 'Settlement closed' USING ERRCODE='MD016';
    END IF;

    -- A linked, reasoned manager refund/cancellation is a new document
    -- posted TODAY, never an edit to the closed origin. But a separate K16
    -- accounting correction must not also be reversed by a K13/K15 action.
    IF TG_TABLE_NAME='bill_adjustments' THEN
        IF NEW.kind IN ('refund','cancel') THEN
            receipt_type := 'service';
            receipt_id := NEW.bill_id;
        ELSIF EXISTS (
            SELECT FROM v2.payments p JOIN v2.settlement_closures c
              ON c.day=(p.paid_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date
            WHERE p.visit_id=NEW.visit_id
        ) THEN
            RAISE EXCEPTION 'Cannot reprice a settled payment' USING ERRCODE='MD016';
        END IF;
    ELSIF TG_TABLE_NAME IN ('drug_return_requests','drug_refunds','drug_cancellations') THEN
        receipt_type := 'drug';
        receipt_id := NEW.sale_id;
    END IF;
    IF receipt_id IS NOT NULL AND EXISTS (
        SELECT FROM v2.settlement_corrections WHERE source=receipt_type AND record_id=receipt_id
        HAVING sum(amount)<>0
    ) THEN
        RAISE EXCEPTION 'Receipt has an open correction' USING ERRCODE='MD017';
    END IF;
    RETURN NEW;
END;
$$;

DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['settlement_assignments','settlement_handovers','settlement_returns','settlement_matches',
                             'settlement_closures','settlement_corrections'] LOOP
        EXECUTE format('CREATE TRIGGER keep_settlement BEFORE UPDATE OR DELETE OR TRUNCATE
            ON v2.%I FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change()', t);
        EXECUTE format('CREATE TRIGGER guard_settlement BEFORE INSERT ON v2.%I
            FOR EACH ROW EXECUTE FUNCTION v2.guard_settlement_write()', t);
    END LOOP;
    FOREACH t IN ARRAY ARRAY['bills','bill_items','payments','bill_adjustments','transfer_references',
            'drug_sales','drug_discounts','drug_return_requests','drug_refunds','drug_cancellations',
            'stock_entries','stock_sale_issues','stock_return_disposals','stock_disposal_acknowledgments'] LOOP
        EXECUTE format('CREATE TRIGGER guard_settlement BEFORE INSERT ON v2.%I
            FOR EACH ROW EXECUTE FUNCTION v2.guard_settlement_write()', t);
    END LOOP;
END;
$$;
-- Both the K3 completion and K4 finish use this event to enter pending.
CREATE TRIGGER guard_settlement BEFORE INSERT ON v2.audit_log FOR EACH ROW
    WHEN (NEW.action='queue.complete') EXECUTE FUNCTION v2.guard_settlement_write();
