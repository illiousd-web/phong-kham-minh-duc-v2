-- K13. No prices are installed by migration. The test-only example is
-- published separately by a manager, never by setup or by service startup.
CREATE TABLE v2.price_books (
    version bigint PRIMARY KEY CHECK (version > 0),
    effective_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    created_by bigint NOT NULL REFERENCES v2.users
);
CREATE TABLE v2.service_prices (
    version bigint REFERENCES v2.price_books,
    code text CHECK (code ~ '^[A-Z0-9_-]{1,24}$'),
    name text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 80),
    price bigint NOT NULL CHECK (price > 0),
    PRIMARY KEY (version, code)
);

-- A new selection appends a new snapshot, not an update of a previous one.
-- K3 permits completion without an exam. Never manufacture an exam for it.
-- Historical completions have no trustworthy information about collection
-- outside K13. Do not silently turn them into new pending charges. This
-- applies only to the upgrade snapshot; already open visits can finish later.
ALTER TABLE v2.visits ADD UNIQUE (id, patient_id),
    ADD COLUMN completed_before_k13 boolean NOT NULL DEFAULT false,
    ADD CHECK (NOT completed_before_k13 OR status='completed');
UPDATE v2.visits SET completed_before_k13=true WHERE status='completed';
CREATE TABLE v2.bills (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    visit_id bigint NOT NULL,
    patient_id bigint NOT NULL,
    patient_code text NOT NULL,
    patient_name text NOT NULL,
    exam_revision bigint,
    price_version bigint REFERENCES v2.price_books,
    version bigint NOT NULL CHECK (version >= 0),
    total bigint NOT NULL CHECK (total >= 0),
    actor_id bigint NOT NULL REFERENCES v2.users,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY (visit_id, patient_id) REFERENCES v2.visits(id, patient_id),
    FOREIGN KEY (visit_id, exam_revision) REFERENCES v2.exam_snapshots(visit_id, revision),
    UNIQUE (visit_id, version),
    UNIQUE (visit_id, id),
    -- An empty header is used only for no-charge without prior selection.
    CHECK ((price_version IS NULL AND version=0 AND total=0)
        OR (price_version IS NOT NULL AND version>0 AND total>0))
);
CREATE TABLE v2.bill_items (
    bill_id bigint REFERENCES v2.bills,
    position integer CHECK (position BETWEEN 1 AND 20),
    code text NOT NULL,
    name text NOT NULL,
    price bigint NOT NULL CHECK (price > 0),
    PRIMARY KEY (bill_id, position),
    UNIQUE (bill_id, code)
);

-- Independent of HTTP retries, the database cannot record two collections
-- for one visit (even against two different selection snapshots).
CREATE TABLE v2.payments (
    visit_id bigint PRIMARY KEY,
    bill_id bigint NOT NULL UNIQUE,
    amount bigint NOT NULL CHECK (amount >= 0),
    method text NOT NULL CHECK (method IN ('cash','transfer')),
    transaction_code text,
    collector_id bigint NOT NULL REFERENCES v2.users,
    collector_name text NOT NULL,
    paid_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY (visit_id, bill_id) REFERENCES v2.bills(visit_id, id),
    UNIQUE (visit_id, bill_id),
    CHECK (CASE WHEN method='cash' THEN transaction_code IS NULL ELSE
      amount>0 AND transaction_code IS NOT NULL AND length(btrim(transaction_code)) BETWEEN 1 AND 100 END)
);
CREATE TABLE v2.bill_adjustments (
    visit_id bigint,
    bill_id bigint NOT NULL,
    kind text CHECK (kind IN ('discount','cancel','refund','no_charge')),
    actor_id bigint NOT NULL REFERENCES v2.users,
    amount_before bigint NOT NULL CHECK (amount_before >= 0),
    amount_after bigint NOT NULL CHECK (amount_after BETWEEN 0 AND amount_before),
    reason text NOT NULL CHECK (length(btrim(reason)) BETWEEN 1 AND 500),
    method text,
    transaction_code text,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (visit_id, kind),
    FOREIGN KEY (visit_id,bill_id) REFERENCES v2.bills(visit_id,id),
    CHECK (CASE WHEN kind IN ('discount','refund') THEN amount_after<amount_before
        ELSE amount_after=0 END),
    CHECK (CASE WHEN kind='refund' THEN method IS NOT NULL AND method IN ('cash','transfer')
        ELSE method IS NULL END),
    CHECK (CASE WHEN method='transfer' THEN transaction_code IS NOT NULL
        AND length(btrim(transaction_code)) BETWEEN 1 AND 100 ELSE transaction_code IS NULL END)
);
CREATE UNIQUE INDEX bill_one_terminal ON v2.bill_adjustments(visit_id) WHERE kind <> 'discount';
CREATE TABLE v2.bill_prints (
    visit_id bigint,
    bill_id bigint NOT NULL,
    print_number bigint CHECK (print_number > 0),
    actor_id bigint NOT NULL REFERENCES v2.users,
    status text NOT NULL CHECK (status IN ('paid','cancelled','refunded')),
    printed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (visit_id, print_number),
    FOREIGN KEY (visit_id,bill_id) REFERENCES v2.payments(visit_id,bill_id)
);

DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['price_books','service_prices','bills','bill_items','payments',
                             'bill_adjustments','bill_prints'] LOOP
        EXECUTE format('CREATE TRIGGER keep_receipt BEFORE UPDATE OR DELETE OR TRUNCATE
            ON v2.%I FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change()', t);
    END LOOP;
END;
$$;

ALTER TABLE v2.audit_log
    ADD COLUMN bill_id bigint,
    ADD COLUMN amount_before bigint,
    ADD COLUMN amount_after bigint,
    ADD COLUMN billing_reason text,
    ADD COLUMN price_version bigint REFERENCES v2.price_books,
    ADD COLUMN print_number bigint,
    ADD FOREIGN KEY (visit_id,bill_id) REFERENCES v2.bills(visit_id,id),
    ADD FOREIGN KEY (visit_id,print_number) REFERENCES v2.bill_prints(visit_id,print_number),
    ADD CHECK (action NOT IN ('billing.discount','billing.cancel','billing.refund','billing.no_charge')
        OR (visit_id IS NOT NULL AND bill_id IS NOT NULL AND billing_reason IS NOT NULL
        AND length(btrim(billing_reason)) BETWEEN 1 AND 500 AND amount_before IS NOT NULL
        AND amount_after IS NOT NULL AND amount_after BETWEEN 0 AND amount_before));
ALTER TABLE v2.request_receipts DROP CONSTRAINT request_receipts_operation_check,
    ADD CHECK(operation IN ('patients','patients/allergies','visits','queue','exam.finish','exam.correct',
         'billing.prices','billing.select','billing.pay','billing.discount','billing.cancel',
         'billing.refund','billing.no_charge','billing.print'));
