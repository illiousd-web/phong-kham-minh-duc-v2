-- The identity sequence is non-cycling. Padding must never truncate larger IDs.
CREATE TABLE v2.patients (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY CHECK (id > 0),
    code text GENERATED ALWAYS AS
        ('BN' || lpad(id::text, greatest(8, length(id::text)), '0')) STORED UNIQUE,
    full_name text NOT NULL CHECK (length(btrim(full_name)) BETWEEN 1 AND 120),
    search_name text NOT NULL CHECK (search_name <> ''),
    birth_date date,
    phone text CHECK (phone ~ '^[+]?[0-9]{7,15}$'),
    version bigint NOT NULL DEFAULT 1 CHECK (version > 0)
);
CREATE INDEX patients_search ON v2.patients(search_name text_pattern_ops);
CREATE INDEX patients_phone ON v2.patients(phone) WHERE phone IS NOT NULL;

CREATE FUNCTION v2.reject_record_change() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Không được thay đổi bản ghi này' USING ERRCODE = '42501';
END;
$$;
CREATE TRIGGER keep_patient_code BEFORE UPDATE OF id OR DELETE OR TRUNCATE ON v2.patients
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

CREATE TABLE v2.allergy_history (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    patient_id bigint NOT NULL REFERENCES v2.patients,
    actor_id bigint NOT NULL REFERENCES v2.users,
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    state text NOT NULL CHECK (state IN ('unknown','none','present')),
    details text,
    CHECK (CASE WHEN state = 'present' THEN details IS NOT NULL
        AND length(btrim(details)) BETWEEN 1 AND 1000 ELSE details IS NULL END)
);
CREATE INDEX allergy_latest ON v2.allergy_history(patient_id, id DESC);
CREATE TRIGGER allergy_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.allergy_history
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

-- A queue entry is a projection of a visit. One version covers both.
CREATE TABLE v2.visits (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    patient_id bigint NOT NULL REFERENCES v2.patients,
    registered_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    service_date date GENERATED ALWAYS AS
        ((registered_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date) STORED,
    status text NOT NULL DEFAULT 'registered'
        CHECK (status IN ('registered','waiting','in_progress','completed','cancelled')),
    queue_number bigint CHECK (queue_number > 0),
    version bigint NOT NULL DEFAULT 1 CHECK (version > 0),
    CHECK (status = 'cancelled' OR (status = 'registered') = (queue_number IS NULL)),
    UNIQUE (service_date, queue_number)
);
CREATE UNIQUE INDEX one_active_visit ON v2.visits(patient_id)
    WHERE status IN ('registered','waiting','in_progress');
CREATE INDEX visit_history ON v2.visits(patient_id, id DESC);
CREATE INDEX queue_status ON v2.visits(service_date, status, queue_number)
    WHERE queue_number IS NOT NULL;
CREATE TABLE v2.queue_counters (
    service_date date PRIMARY KEY,
    last_number bigint NOT NULL CHECK (last_number > 0)
);

ALTER TABLE v2.audit_log
    ADD COLUMN patient_id bigint REFERENCES v2.patients,
    ADD COLUMN visit_id bigint REFERENCES v2.visits,
    ADD CHECK (num_nonnulls(target_id,patient_id,visit_id) <= 1);
CREATE INDEX audit_patient ON v2.audit_log(patient_id, occurred_at) WHERE patient_id IS NOT NULL;
CREATE INDEX audit_visit ON v2.audit_log(visit_id, occurred_at) WHERE visit_id IS NOT NULL;

CREATE TABLE v2.request_receipts (
    actor_id bigint NOT NULL REFERENCES v2.users,
    operation text NOT NULL CHECK (operation IN ('patients','patients/allergies','visits','queue')),
    key_hash bytea NOT NULL CHECK (octet_length(key_hash) = 32),
    payload_mac bytea NOT NULL CHECK (octet_length(payload_mac) = 32),
    receipt jsonb NOT NULL CHECK (jsonb_typeof(receipt) = 'object'),
    PRIMARY KEY (actor_id, operation, key_hash)
);
