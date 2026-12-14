-- K25: add-only upgrade. Group visits still use the K3 patient and visit ids.
CREATE TABLE v2.ksk_companies (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    code text UNIQUE NOT NULL CHECK (code ~ '^[A-Z0-9_-]{1,32}$'),
    name text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 180),
    tax_code text UNIQUE CHECK (tax_code ~ '^[0-9]{10}([0-9]{3})?$'),
    address text CHECK (length(address) BETWEEN 1 AND 300),
    contact text CHECK (length(contact) BETWEEN 1 AND 120),
    phone text CHECK (phone ~ '^[+]?[0-9]{7,15}$'),
    email text CHECK (length(email) BETWEEN 3 AND 254),
    active boolean NOT NULL,
    search text NOT NULL,
    version bigint NOT NULL DEFAULT 1 CHECK (version>0)
);
CREATE INDEX ksk_companies_state ON v2.ksk_companies(active,id);
CREATE TRIGGER ksk_company_keep BEFORE DELETE OR TRUNCATE ON v2.ksk_companies
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

CREATE TABLE v2.ksk_packages (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    code text UNIQUE NOT NULL CHECK (code ~ '^[A-Z0-9_-]{1,32}$'),
    name text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 180),
    items jsonb NOT NULL CHECK (jsonb_typeof(items)='array' AND jsonb_array_length(items) BETWEEN 1 AND 100),
    amount bigint NOT NULL CHECK (amount>0),
    active boolean NOT NULL,
    search text NOT NULL,
    version bigint NOT NULL DEFAULT 1 CHECK (version>0)
);
CREATE TRIGGER ksk_package_keep BEFORE DELETE OR TRUNCATE ON v2.ksk_packages
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

-- Snapshot once per contract, then pin the immutable snapshot and unit amount by
-- composite foreign keys through every batch and admission. No live-price join.
CREATE TABLE v2.ksk_contracts (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    company_id bigint NOT NULL REFERENCES v2.ksk_companies(id),
    package_id bigint NOT NULL REFERENCES v2.ksk_packages(id),
    package_version bigint NOT NULL CHECK(package_version>0),
    number text NOT NULL CHECK(length(btrim(number)) BETWEEN 1 AND 64),
    signed_on date NOT NULL,
    valid_from date NOT NULL,
    valid_to date NOT NULL,
    value bigint NOT NULL CHECK (value>0),
    terms text CHECK (length(terms) BETWEEN 1 AND 500),
    status text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','active','closed','cancelled')),
    snapshot jsonb NOT NULL CHECK (jsonb_typeof(snapshot)='object' AND snapshot ? 'items'),
    amount bigint NOT NULL CHECK (amount>0),
    version bigint NOT NULL DEFAULT 1 CHECK(version>0),
    CHECK (signed_on BETWEEN DATE '1900-01-01' AND valid_from AND valid_from<=valid_to AND valid_to<=DATE '9999-12-31'),
    UNIQUE(id,amount)
);
CREATE UNIQUE INDEX ksk_contract_number ON v2.ksk_contracts(company_id,upper(number));
CREATE INDEX ksk_contract_state ON v2.ksk_contracts(company_id,status,id);
CREATE TRIGGER ksk_contract_keep BEFORE UPDATE OF id,company_id,package_id,package_version,number,signed_on,
    valid_from,valid_to,value,terms,snapshot,amount OR DELETE OR TRUNCATE ON v2.ksk_contracts
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

CREATE TABLE v2.ksk_batches (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    contract_id bigint NOT NULL,
    name text NOT NULL CHECK(length(btrim(name)) BETWEEN 1 AND 180),
    exam_date date NOT NULL CHECK (exam_date BETWEEN DATE '1900-01-01' AND DATE '9999-12-31'),
    amount bigint NOT NULL CHECK(amount>0),
    FOREIGN KEY (contract_id,amount) REFERENCES v2.ksk_contracts(id,amount),
    UNIQUE(id,amount)
);
CREATE UNIQUE INDEX ksk_batch_name ON v2.ksk_batches(contract_id,exam_date,upper(name));
CREATE INDEX ksk_batch_day ON v2.ksk_batches(exam_date,id);
CREATE TRIGGER ksk_batch_keep BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.ksk_batches
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

CREATE TABLE v2.ksk_members (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    batch_id bigint NOT NULL,
    member_code text NOT NULL CHECK(member_code ~ '^[A-Z0-9_-]{1,32}$'),
    full_name text NOT NULL CHECK(length(btrim(full_name)) BETWEEN 1 AND 120),
    search_name text NOT NULL CHECK(search_name<>''),
    birth_date date CHECK (birth_date BETWEEN DATE '1900-01-01' AND DATE '9999-12-31'),
    patient_id bigint REFERENCES v2.patients(id),
    visit_id bigint UNIQUE,
    amount bigint NOT NULL CHECK (amount>0),
    admitted_at timestamptz,
    admitted_by bigint REFERENCES v2.users(id),
    FOREIGN KEY (visit_id,patient_id) REFERENCES v2.visits(id,patient_id),
    FOREIGN KEY (batch_id,amount) REFERENCES v2.ksk_batches(id,amount),
    CHECK ((visit_id IS NULL AND admitted_at IS NULL AND admitted_by IS NULL)
        OR (visit_id IS NOT NULL AND patient_id IS NOT NULL AND admitted_at IS NOT NULL AND admitted_by IS NOT NULL)),
    UNIQUE(batch_id,member_code),
    UNIQUE(batch_id,patient_id)
);
CREATE INDEX ksk_member_identity ON v2.ksk_members(batch_id,search_name,birth_date);
CREATE INDEX ksk_member_admitted ON v2.ksk_members(batch_id,admitted_at,id);
CREATE TRIGGER ksk_member_keep BEFORE UPDATE OF id,batch_id,member_code,full_name,search_name,birth_date,amount
    OR DELETE OR TRUNCATE ON v2.ksk_members
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();
CREATE TRIGGER ksk_admission_final BEFORE UPDATE ON v2.ksk_members FOR EACH ROW
    WHEN (OLD.visit_id IS NOT NULL OR (OLD.patient_id IS NOT NULL AND OLD.patient_id IS DISTINCT FROM NEW.patient_id))
    EXECUTE FUNCTION v2.reject_record_change();

CREATE TABLE v2.ksk_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    actor_id bigint NOT NULL REFERENCES v2.users(id),
    occurred_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    action text NOT NULL CHECK(action IN ('ksk.company','ksk.package','ksk.contract','ksk.transition','ksk.batch','ksk.import','ksk.admit','ksk.link_patient')),
    entity_id bigint NOT NULL CHECK(entity_id>0),
    details jsonb NOT NULL CHECK (jsonb_typeof(details)='object')
);
CREATE INDEX ksk_event_history ON v2.ksk_events(action,entity_id,id);
CREATE TRIGGER ksk_event_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.ksk_events
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();
ALTER TABLE v2.request_receipts DROP CONSTRAINT request_receipts_operation_check,
    ADD CHECK(operation IN ('patients','patients/allergies','visits','queue','exam.finish','exam.correct',
         'billing.prices','billing.select','billing.pay','billing.discount','billing.cancel',
         'billing.refund','billing.no_charge','billing.print',
         'stock.receive','stock.issue','stock.request','stock.approve',
         'sale.prices','sale.pay','sale.discount','sale.cancel','sale.print',
         'sale.request','sale.approve','sale.reject','sale.dispose',
         'settlement.assign','settlement.handover','settlement.return','settlement.close','settlement.match','settlement.correct',
         'patient.administrative','practitioner.update','clinic_profile.update','cls.order','cls.pay','cls.perform',
         'cls.adjustment.request','cls.adjustment.decide','lab.enter','lab.approve',
         'imaging.upload','imaging.save','imaging.approve','imaging.settings','imaging.ecg',
         'appointments.create','appointments.reschedule','appointments.cancel','appointments.status',
         'ksk.company','ksk.package','ksk.contract','ksk.transition','ksk.batch','ksk.import','ksk.admit','ksk.link_patient','ksk.pay','ksk.adjust'));
