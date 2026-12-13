-- K15: manual migration, deliberately no catalogue prices or seed data.
-- Price versions contain only changes. Resolve the most recent matching
-- version per drug at/before the current book, never across a K8 revision.
CREATE TABLE v2.drug_price_books (
    version bigint PRIMARY KEY CHECK (version>0),
    effective_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    actor_id bigint NOT NULL REFERENCES v2.users
);
CREATE TABLE v2.drug_prices (
    version bigint REFERENCES v2.drug_price_books,
    drug_code text REFERENCES v2.drugs,
    catalog_revision bigint NOT NULL CHECK (catalog_revision>0),
    price bigint NOT NULL CHECK (price>0),
    PRIMARY KEY(version,drug_code)
);
CREATE INDEX drug_prices_current ON v2.drug_prices(drug_code,catalog_revision,version DESC);

-- A completed K8 prescription is already immutable via the visit lock.
-- A FK pins its version even if the prescription writer changes later.
ALTER TABLE v2.prescriptions ADD UNIQUE (visit_id,version);
CREATE TABLE v2.drug_discounts (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    visit_id bigint NOT NULL REFERENCES v2.prescriptions,
    cart_hash bytea NOT NULL CHECK (octet_length(cart_hash)=32),
    lines jsonb NOT NULL CHECK (jsonb_array_length(lines)>0),
    gross bigint NOT NULL CHECK (gross>0),
    amount bigint NOT NULL CHECK (amount BETWEEN 0 AND gross),
    actor_id bigint NOT NULL REFERENCES v2.users,
    reason text NOT NULL CHECK (length(btrim(reason)) BETWEEN 1 AND 500),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(id,visit_id,cart_hash,gross,amount)
);
CREATE INDEX drug_discount_lookup ON v2.drug_discounts(visit_id,cart_hash,id DESC);
CREATE TABLE v2.drug_sales (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    visit_id bigint NOT NULL,
    patient_id bigint NOT NULL,
    patient_name text NOT NULL,
    patient_code text NOT NULL,
    rx_version bigint NOT NULL,
    exam_revision bigint NOT NULL,
    price_version bigint NOT NULL REFERENCES v2.drug_price_books,
    cart_hash bytea NOT NULL UNIQUE CHECK (octet_length(cart_hash)=32),
    discount_id bigint UNIQUE,
    lines jsonb NOT NULL CHECK (jsonb_array_length(lines)>0),
    gross bigint NOT NULL CHECK (gross>0),
    discount bigint NOT NULL CHECK (discount BETWEEN 0 AND gross),
    total bigint NOT NULL CHECK (total=gross-discount),
    actor_id bigint NOT NULL REFERENCES v2.users,
    seller text NOT NULL,
    paid_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    method text NOT NULL CHECK (method IN ('cash','transfer')),
    transaction_code text,
    CHECK (CASE WHEN method='cash' THEN transaction_code IS NULL ELSE
      total>0 AND transaction_code IS NOT NULL AND length(transaction_code) BETWEEN 1 AND 100 END),
    CHECK (discount=0 OR discount_id IS NOT NULL),
    FOREIGN KEY(visit_id,patient_id) REFERENCES v2.visits(id,patient_id),
    FOREIGN KEY(visit_id,exam_revision) REFERENCES v2.exam_snapshots(visit_id,revision),
    FOREIGN KEY(visit_id,rx_version) REFERENCES v2.prescriptions(visit_id,version),
    FOREIGN KEY(discount_id,visit_id,cart_hash,gross,discount)
        REFERENCES v2.drug_discounts(id,visit_id,cart_hash,gross,amount)
);
CREATE INDEX drug_sales_visit ON v2.drug_sales(visit_id);
CREATE TABLE v2.drug_return_requests (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    sale_id bigint NOT NULL REFERENCES v2.drug_sales,
    actor_id bigint NOT NULL REFERENCES v2.users,
    reason text NOT NULL CHECK (length(btrim(reason)) BETWEEN 1 AND 500),
    lines jsonb NOT NULL CHECK (jsonb_array_length(lines)>0),
    amount bigint NOT NULL CHECK (amount>=0),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(id,sale_id,amount)
);
CREATE INDEX drug_return_sale ON v2.drug_return_requests(sale_id);
CREATE TABLE v2.drug_refunds (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    request_id bigint NOT NULL UNIQUE,
    sale_id bigint NOT NULL REFERENCES v2.drug_sales,
    actor_id bigint NOT NULL REFERENCES v2.users,
    lines jsonb NOT NULL CHECK (jsonb_array_length(lines)>0),
    amount bigint NOT NULL CHECK (amount>=0),
    reason text NOT NULL CHECK (length(btrim(reason)) BETWEEN 1 AND 500),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    method text NOT NULL CHECK (method IN ('cash','transfer')),
    transaction_code text,
    CHECK (CASE WHEN method='cash' THEN transaction_code IS NULL ELSE
      amount>0 AND transaction_code IS NOT NULL AND length(transaction_code) BETWEEN 1 AND 100 END),
    FOREIGN KEY (request_id,sale_id,amount) REFERENCES v2.drug_return_requests(id,sale_id,amount)
);
CREATE INDEX drug_refunded_sale ON v2.drug_refunds(sale_id);
CREATE TABLE v2.drug_rejections (
    request_id bigint PRIMARY KEY REFERENCES v2.drug_return_requests,
    actor_id bigint NOT NULL REFERENCES v2.users,
    reason text NOT NULL CHECK (length(btrim(reason)) BETWEEN 1 AND 500),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE v2.drug_cancellations (
    sale_id bigint PRIMARY KEY REFERENCES v2.drug_sales,
    actor_id bigint NOT NULL REFERENCES v2.users,
    reason text NOT NULL CHECK (length(btrim(reason)) BETWEEN 1 AND 500),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE v2.drug_prints (
    sale_id bigint REFERENCES v2.drug_sales,
    print_count bigint CHECK (print_count>0),
    actor_id bigint NOT NULL REFERENCES v2.users,
    status text NOT NULL CHECK (status IN ('paid','cancelled','partial_return','returned')),
    refunded bigint NOT NULL CHECK (refunded>=0),
    printed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(sale_id,print_count)
);
ALTER TABLE v2.audit_log
    ADD COLUMN drug_sale_id bigint REFERENCES v2.drug_sales,
    ADD COLUMN drug_refund_id bigint REFERENCES v2.drug_refunds,
    ADD COLUMN drug_price_version bigint REFERENCES v2.drug_price_books,
    ADD COLUMN drug_discount_id bigint REFERENCES v2.drug_discounts,
    ADD COLUMN drug_request_id bigint REFERENCES v2.drug_return_requests,
    ADD COLUMN drug_print_count bigint,
    ADD FOREIGN KEY(drug_sale_id,drug_print_count) REFERENCES v2.drug_prints(sale_id,print_count);
ALTER TABLE v2.request_receipts DROP CONSTRAINT request_receipts_operation_check,
    ADD CHECK(operation IN ('patients','patients/allergies','visits','queue','exam.finish','exam.correct',
         'billing.prices','billing.select','billing.pay','billing.discount','billing.cancel',
         'billing.refund','billing.no_charge','billing.print',
         'stock.receive','stock.issue','stock.request','stock.approve',
         'sale.prices','sale.pay','sale.discount','sale.cancel','sale.print',
         'sale.request','sale.approve','sale.reject','sale.dispose'));

DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['drug_price_books','drug_prices','drug_discounts','drug_sales',
        'drug_return_requests','drug_refunds','drug_rejections','drug_cancellations','drug_prints'] LOOP
        EXECUTE format('CREATE TRIGGER keep_sale BEFORE UPDATE OR DELETE OR TRUNCATE
            ON v2.%I FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change()', t);
    END LOOP;
END;
$$;
CREATE CONSTRAINT TRIGGER require_transfer AFTER INSERT ON v2.drug_sales
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.transaction_code IS NOT NULL)
    EXECUTE FUNCTION v2.require_transfer('drug_sale','id');
CREATE CONSTRAINT TRIGGER require_transfer AFTER INSERT ON v2.drug_refunds
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.transaction_code IS NOT NULL)
    EXECUTE FUNCTION v2.require_transfer('drug_refund','id');
