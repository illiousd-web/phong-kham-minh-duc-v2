-- One physical store: no selectable warehouse or movement between stores.
INSERT INTO v2.roles(code,title) VALUES ('stockkeeper','Thủ kho');
-- K8 increases revision on any material CSV change. Once a code has
-- identified a physical lot it must not silently refer to a different product.
ALTER TABLE v2.drugs ADD UNIQUE (code,revision);
CREATE TABLE v2.stock_units (
    drug_code text PRIMARY KEY,
    unit text NOT NULL CHECK (length(btrim(unit)) BETWEEN 1 AND 32),
    catalog_revision bigint NOT NULL,
    CONSTRAINT stock_catalog_identity FOREIGN KEY (drug_code,catalog_revision)
        REFERENCES v2.drugs(code,revision)
);
CREATE TABLE v2.stock_lots (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    drug_code text NOT NULL REFERENCES v2.stock_units,
    lot_number text NOT NULL CHECK (length(btrim(lot_number)) BETWEEN 1 AND 64),
    expires_on date NOT NULL,
    UNIQUE (drug_code,lot_number,expires_on),
    UNIQUE (id,drug_code)
);

-- Every document, including a request not yet approved, is permanent.
-- A document can consume multiple FEFO lots but only one drug.
CREATE TABLE v2.stock_documents (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    document text NOT NULL CHECK (length(btrim(document)) BETWEEN 1 AND 100),
    document_key text NOT NULL UNIQUE CHECK (document_key <> ''),
    kind text NOT NULL CHECK (kind IN ('receive','issue','dispose','adjust','reverse')),
    actor_id bigint NOT NULL REFERENCES v2.users,
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    drug_code text NOT NULL REFERENCES v2.stock_units,
    name text NOT NULL,
    lot_id bigint,
    version bigint,
    delta bigint NOT NULL CHECK (delta <> 0),
    original_id bigint,
    reason text,
    received_on date,
    source text,
    pack_unit text,
    pack_count bigint,
    units_per_pack bigint,
    UNIQUE (id,actor_id),
    UNIQUE (id,drug_code),
    FOREIGN KEY (lot_id,drug_code) REFERENCES v2.stock_lots(id,drug_code),
    CHECK ((kind='issue')=(lot_id IS NULL)),
    CHECK ((kind='reverse')=(original_id IS NOT NULL)),
    CHECK ((kind IN ('receive','issue'))=(version IS NULL)),
    CHECK ((kind IN ('receive','issue'))=(reason IS NULL)),
    CHECK (length(btrim(reason)) BETWEEN 1 AND 500),
    CHECK (kind NOT IN ('issue','dispose') OR delta<0),
    CHECK (CASE WHEN kind='receive' THEN
        num_nonnulls(received_on,source,pack_unit,pack_count,units_per_pack)=5
        AND length(btrim(source)) BETWEEN 1 AND 200 AND length(btrim(pack_unit)) BETWEEN 1 AND 32
        AND pack_count>0 AND units_per_pack>0 AND delta=pack_count*units_per_pack
        ELSE num_nonnulls(received_on,source,pack_unit,pack_count,units_per_pack)=0 END)
);
CREATE INDEX stock_first_receipt ON v2.stock_documents(lot_id,received_on) WHERE kind='receive';
CREATE TABLE v2.stock_approvals (
    document_id bigint PRIMARY KEY,
    requester_id bigint NOT NULL,
    manager_id bigint NOT NULL REFERENCES v2.users,
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    FOREIGN KEY (document_id,requester_id) REFERENCES v2.stock_documents(id,actor_id),
    CHECK (requester_id<>manager_id)
);

-- The newest entry IS the balance, not a second mutable counter. Each lot
-- has exactly one chain, no branching and no repeated reversal. Deferred
-- FKs allow K10 to restore rows in any physical order.
CREATE TABLE v2.stock_entries (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    document_id bigint NOT NULL,
    drug_code text NOT NULL,
    lot_id bigint NOT NULL,
    delta bigint NOT NULL CHECK (delta <> 0),
    balance bigint NOT NULL CHECK (balance >= 0),
    original_id bigint UNIQUE,
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    previous_id bigint UNIQUE,
    prior_balance bigint NOT NULL CHECK (prior_balance >= 0),
    CHECK (balance = prior_balance + delta),
    CHECK ((previous_id IS NOT NULL AND previous_id < id)
        OR (previous_id IS NULL AND prior_balance=0)),
    UNIQUE (document_id,lot_id),
    UNIQUE (id,lot_id),
    UNIQUE (id,lot_id,balance),
    FOREIGN KEY (document_id,drug_code) REFERENCES v2.stock_documents(id,drug_code),
    FOREIGN KEY (lot_id,drug_code) REFERENCES v2.stock_lots(id,drug_code),
    FOREIGN KEY (previous_id,lot_id,prior_balance)
        REFERENCES v2.stock_entries(id,lot_id,balance) DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY (original_id,lot_id)
        REFERENCES v2.stock_entries(id,lot_id) DEFERRABLE INITIALLY DEFERRED
);
CREATE UNIQUE INDEX stock_first_entry ON v2.stock_entries(lot_id) WHERE previous_id IS NULL;
CREATE INDEX stock_current ON v2.stock_entries(lot_id,id DESC) INCLUDE(balance);
ALTER TABLE v2.stock_documents
    ADD FOREIGN KEY (original_id,lot_id) REFERENCES v2.stock_entries(id,lot_id)
        DEFERRABLE INITIALLY DEFERRED,
    ADD FOREIGN KEY (version,lot_id) REFERENCES v2.stock_entries(id,lot_id)
        DEFERRABLE INITIALLY DEFERRED;
ALTER TABLE v2.audit_log ADD COLUMN stock_document_id bigint REFERENCES v2.stock_documents;
DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['stock_units','stock_lots','stock_documents','stock_approvals','stock_entries'] LOOP
        EXECUTE format('CREATE TRIGGER keep_stock BEFORE UPDATE OR DELETE OR TRUNCATE
            ON v2.%I FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change()', t);
    END LOOP;
END;
$$;
ALTER TABLE v2.request_receipts DROP CONSTRAINT request_receipts_operation_check,
    ADD CHECK(operation IN ('patients','patients/allergies','visits','queue','exam.finish','exam.correct',
         'billing.prices','billing.select','billing.pay','billing.discount','billing.cancel',
         'billing.refund','billing.no_charge','billing.print',
         'stock.receive','stock.issue','stock.request','stock.approve'));
