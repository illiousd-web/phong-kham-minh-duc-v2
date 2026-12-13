-- Supersede the unmerged K18 installment prototype without rewriting receipts.
DO $$
BEGIN
  IF EXISTS (SELECT FROM v2.cls_payments p JOIN v2.cls_orders o ON o.id=p.order_id WHERE p.amount<>o.total)
     OR EXISTS (SELECT FROM v2.cls_payments GROUP BY order_id HAVING count(*)>1) THEN
    RAISE EXCEPTION 'K18: pre-release installment receipts require reconciliation before upgrade';
  END IF;
END;
$$;
ALTER TABLE v2.cls_payments ADD UNIQUE(order_id);

CREATE TABLE v2.cls_adjustment_requests (
 id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
 order_id bigint NOT NULL REFERENCES v2.cls_orders,
 kind text NOT NULL CHECK(kind IN ('cancel','no_charge','discount','refund')),
 reason text NOT NULL CHECK(length(btrim(reason)) BETWEEN 1 AND 500),
 before_amount bigint NOT NULL CHECK(before_amount>0),
 after_amount bigint NOT NULL CHECK(after_amount>=0 AND after_amount<before_amount),
 method text CHECK(method IN ('cash','transfer')),
 transaction_code text CHECK(length(btrim(transaction_code)) BETWEEN 1 AND 100),
 requester_id bigint NOT NULL REFERENCES v2.users,
 requested_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
 CHECK((kind='refund')=(method IS NOT NULL)),
 CHECK((method IS NOT DISTINCT FROM 'transfer')=(transaction_code IS NOT NULL)),
 CHECK(kind NOT IN ('cancel','no_charge') OR after_amount=0),
 CHECK(kind<>'discount' OR after_amount>0)
);
CREATE INDEX cls_adjustment_order ON v2.cls_adjustment_requests(order_id,id DESC);
CREATE TABLE v2.cls_adjustment_decisions (
 request_id bigint PRIMARY KEY REFERENCES v2.cls_adjustment_requests,
 decision text NOT NULL CHECK(decision IN ('approve','reject')),
 reason text CHECK(length(btrim(reason)) BETWEEN 1 AND 500),
 decider_id bigint NOT NULL REFERENCES v2.users,
 decided_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
 CHECK(decision<>'reject' OR reason IS NOT NULL)
);
CREATE TRIGGER keep_cls_requests BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.cls_adjustment_requests
 FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();
CREATE TRIGGER keep_cls_decisions BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.cls_adjustment_decisions
 FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

ALTER TABLE v2.transfer_references DROP CONSTRAINT transfer_references_source_check,
 ADD CHECK(source IN ('service_payment','service_refund','drug_sale','drug_refund','cls_payment','cls_refund'));

-- Immediate order locking and end-of-transaction verification permit K10 to
-- replay the immutable tables in FK order without disabling any guard.
CREATE OR REPLACE FUNCTION v2.guard_cls_payment() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$
BEGIN
 IF current_setting('transaction_isolation') <> 'read committed' THEN
    RAISE EXCEPTION 'CLS collection requires READ COMMITTED' USING ERRCODE='25000';
 END IF;
 PERFORM pg_advisory_xact_lock_shared(20261212,16);
 PERFORM 1 FROM v2.cls_orders WHERE id=NEW.order_id FOR UPDATE;
 RETURN NEW;
END;
$$;

CREATE FUNCTION v2.guard_cls_adjustment_decision() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$
DECLARE target bigint;
        original_total bigint;
        effective_due bigint;
        collected bigint;
        collected_at timestamptz;
        disc record;
        terminal record;
        refund record;
BEGIN
 IF TG_TABLE_NAME='cls_adjustment_decisions' THEN
    IF NEW.decision='reject' THEN RETURN NULL; END IF;
    SELECT order_id INTO STRICT target FROM v2.cls_adjustment_requests WHERE id=NEW.request_id;
 ELSE
    target := NEW.order_id;
 END IF;
 SELECT total INTO STRICT original_total FROM v2.cls_orders WHERE id=target FOR UPDATE;
 IF EXISTS (
    SELECT FROM v2.cls_adjustment_requests r JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id
    WHERE r.order_id=target AND d.decision='approve'
    GROUP BY CASE WHEN r.kind IN ('cancel','no_charge') THEN 'terminal' ELSE r.kind END
    HAVING count(*)>1
 ) THEN RAISE EXCEPTION 'Repeated CLS financial approval' USING ERRCODE='23514'; END IF;
 SELECT r.*,d.decided_at INTO disc FROM v2.cls_adjustment_requests r
    JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id
    WHERE r.order_id=target AND r.kind='discount' AND d.decision='approve';
 SELECT r.*,d.decided_at INTO terminal FROM v2.cls_adjustment_requests r
    JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id
    WHERE r.order_id=target AND r.kind IN ('cancel','no_charge') AND d.decision='approve';
 SELECT r.*,d.decided_at INTO refund FROM v2.cls_adjustment_requests r
    JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id
    WHERE r.order_id=target AND r.kind='refund' AND d.decision='approve';
 SELECT amount,paid_at INTO collected,collected_at FROM v2.cls_payments WHERE order_id=target;
 effective_due := coalesce(disc.after_amount,original_total);
 IF (disc.id IS NOT NULL AND (disc.before_amount<>original_total
       OR disc.decided_at>coalesce(collected_at,terminal.decided_at,disc.decided_at)))
    OR (terminal.id IS NOT NULL AND (terminal.before_amount<>effective_due OR collected IS NOT NULL
        OR (terminal.kind='cancel' AND EXISTS(SELECT FROM v2.cls_performed WHERE order_id=target))))
    OR (collected IS NOT NULL AND collected<>effective_due)
    OR (refund.id IS NOT NULL AND (collected IS NULL OR refund.before_amount<>collected OR refund.decided_at<collected_at
         OR EXISTS(SELECT FROM v2.cls_performed f WHERE f.order_id=target AND f.created_at>refund.decided_at)))
 THEN RAISE EXCEPTION 'Invalid CLS posting sequence or amount' USING ERRCODE='23514'; END IF;
 IF refund.id IS NOT NULL AND refund.method='transfer' AND NOT EXISTS (
    SELECT FROM v2.transfer_references t WHERE t.source='cls_refund' AND t.record_id=refund.id
     AND t.original=refund.transaction_code COLLATE "C"
 ) THEN RAISE EXCEPTION 'Missing CLS refund reference' USING ERRCODE='23503'; END IF;
 RETURN NULL;
END;
$$;
CREATE CONSTRAINT TRIGGER check_cls_financial_decision AFTER INSERT ON v2.cls_adjustment_decisions
 DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION v2.guard_cls_adjustment_decision();
CREATE CONSTRAINT TRIGGER check_cls_financial_payment AFTER INSERT ON v2.cls_payments
 DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION v2.guard_cls_adjustment_decision();
CREATE CONSTRAINT TRIGGER check_cls_financial_performed AFTER INSERT ON v2.cls_performed
 DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION v2.guard_cls_adjustment_decision();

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
            WHEN 'cls_refund' THEN (SELECT d.decided_at FROM v2.cls_adjustment_decisions d
                JOIN v2.cls_adjustment_requests r ON r.id=d.request_id
                WHERE r.id=t.record_id AND r.kind='refund' AND d.decision='approve')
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
        WHEN 'cls_adjustment_decisions' THEN
            IF NEW.decision<>'approve' THEN RETURN NEW; END IF;
            posted_at := NEW.decided_at;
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

CREATE TRIGGER guard_settlement BEFORE INSERT ON v2.cls_adjustment_decisions
 FOR EACH ROW EXECUTE FUNCTION v2.guard_settlement_write();

ALTER TABLE v2.request_receipts DROP CONSTRAINT request_receipts_operation_check,
    ADD CHECK(operation IN ('patients','patients/allergies','visits','queue','exam.finish','exam.correct',
         'billing.prices','billing.select','billing.pay','billing.discount','billing.cancel',
         'billing.refund','billing.no_charge','billing.print',
         'stock.receive','stock.issue','stock.request','stock.approve',
         'sale.prices','sale.pay','sale.discount','sale.cancel','sale.print',
         'sale.request','sale.approve','sale.reject','sale.dispose',
         'settlement.assign','settlement.handover','settlement.return','settlement.close','settlement.match','settlement.correct',
         'patient.administrative','practitioner.update','clinic_profile.update','cls.order','cls.pay','cls.perform','cls.adjustment.request','cls.adjustment.decide'));
