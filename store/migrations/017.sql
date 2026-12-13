-- K18: append-only CLS orders, individual collections and performance.
-- K13 remains single-pay; CLS prices live in its versioned book under CLS_<code>.
-- Do not silently reinterpret a K13 price code already in use at upgrade.
DO $$
BEGIN
    IF EXISTS (SELECT FROM v2.service_prices WHERE left(code,4)='CLS_') THEN
        RAISE EXCEPTION 'K18: namespace CLS_ already used in a K13 price book'
            USING ERRCODE='23514';
    END IF;
END;
$$;
CREATE TABLE v2.cls_orders (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    visit_id bigint NOT NULL REFERENCES v2.visits,
    code text NOT NULL CHECK (code ~ '^[0-9]{7}$'),
    name text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 300),
    price_version bigint NOT NULL,
    price_key text NOT NULL CHECK (price_key='CLS_'||code),
    total bigint NOT NULL CHECK (total>0),
    actor_id bigint NOT NULL REFERENCES v2.users,
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    UNIQUE(visit_id,code),
    FOREIGN KEY(price_version,price_key) REFERENCES v2.service_prices(version,code)
);
CREATE TABLE v2.cls_payments (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    order_id bigint NOT NULL REFERENCES v2.cls_orders,
    amount bigint NOT NULL CHECK (amount>0),
    method text NOT NULL CHECK (method IN ('cash','transfer')),
    transaction_code text CHECK (length(btrim(transaction_code)) BETWEEN 1 AND 100),
    actor_id bigint NOT NULL REFERENCES v2.users,
    paid_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    CHECK ((method='transfer')=(transaction_code IS NOT NULL))
);
CREATE INDEX cls_payments_order ON v2.cls_payments(order_id,id);
CREATE INDEX cls_payments_day ON v2.cls_payments(paid_at);
CREATE TABLE v2.cls_performed (
    order_id bigint PRIMARY KEY REFERENCES v2.cls_orders,
    actor_id bigint NOT NULL REFERENCES v2.users,
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now()
);
DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['cls_orders','cls_payments','cls_performed'] LOOP
        EXECUTE format('CREATE TRIGGER keep_cls BEFORE UPDATE OR DELETE OR TRUNCATE
            ON v2.%I FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change()', t);
    END LOOP;
END;
$$;

ALTER TABLE v2.transfer_references DROP CONSTRAINT transfer_references_source_check,
    ADD CHECK(source IN ('service_payment','service_refund','drug_sale','drug_refund','cls_payment'));
CREATE CONSTRAINT TRIGGER require_transfer AFTER INSERT ON v2.cls_payments
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.transaction_code IS NOT NULL)
    EXECUTE FUNCTION v2.require_transfer('cls_payment','id');

-- Defense in depth for non-API writers. Serializing by immutable order
-- avoids overruns, even when two independently keyed payments overlap.
CREATE FUNCTION v2.guard_cls_payment() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$
DECLARE original_total bigint;
        collected numeric;
BEGIN
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'CLS collection requires READ COMMITTED' USING ERRCODE='25000';
    END IF;
    PERFORM pg_advisory_xact_lock_shared(20261212,16);
    SELECT total INTO STRICT original_total FROM v2.cls_orders WHERE id=NEW.order_id FOR UPDATE;
    SELECT coalesce(sum(amount),0) INTO collected FROM v2.cls_payments WHERE order_id=NEW.order_id;
    IF NEW.amount > original_total-collected THEN
        RAISE EXCEPTION 'CLS collection exceeds the order total' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER guard_cls_payment BEFORE INSERT ON v2.cls_payments
    FOR EACH ROW EXECUTE FUNCTION v2.guard_cls_payment();

CREATE OR REPLACE FUNCTION v2.guard_settlement_write() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$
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
            WHEN 'cls_payment' THEN (SELECT paid_at FROM v2.cls_payments WHERE id=t.record_id)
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
        WHEN 'payments','drug_sales','cls_payments' THEN posted_at := NEW.paid_at;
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

CREATE TRIGGER guard_settlement BEFORE INSERT ON v2.cls_orders
    FOR EACH ROW EXECUTE FUNCTION v2.guard_settlement_write();
CREATE TRIGGER guard_settlement BEFORE INSERT ON v2.cls_payments
    FOR EACH ROW EXECUTE FUNCTION v2.guard_settlement_write();

ALTER TABLE v2.request_receipts DROP CONSTRAINT request_receipts_operation_check,
    ADD CHECK(operation IN ('patients','patients/allergies','visits','queue','exam.finish','exam.correct',
         'billing.prices','billing.select','billing.pay','billing.discount','billing.cancel',
         'billing.refund','billing.no_charge','billing.print',
         'stock.receive','stock.issue','stock.request','stock.approve',
         'sale.prices','sale.pay','sale.discount','sale.cancel','sale.print',
         'sale.request','sale.approve','sale.reject','sale.dispose',
         'settlement.assign','settlement.handover','settlement.return','settlement.close','settlement.match','settlement.correct',
         'patient.administrative','practitioner.update','clinic_profile.update','cls.order','cls.pay','cls.perform'));
