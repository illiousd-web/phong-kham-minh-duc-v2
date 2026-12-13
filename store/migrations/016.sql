-- K17: explicit local imports only. No built-in reference data.
CREATE TABLE v2.catalog_versions (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    kind text NOT NULL CHECK (kind IN ('province','commune','ethnicity','occupation',
        'clinical_index','technical_pl01','technical_pl02')),
    source_doc text NOT NULL CHECK (length(btrim(source_doc)) BETWEEN 1 AND 300),
    effective_from date NOT NULL,
    imported_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    imported_by bigint NOT NULL REFERENCES v2.users,
    row_count integer NOT NULL CHECK (row_count BETWEEN 1 AND 20000),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    UNIQUE(kind,sha256),
    UNIQUE(kind,id)
);
CREATE TRIGGER catalog_versions_immutable BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.catalog_versions
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_audit_change();
ALTER TABLE v2.audit_log ADD COLUMN catalog_import_id bigint REFERENCES v2.catalog_versions;
CREATE TABLE v2.standard_catalog (
    kind text NOT NULL,
    code text NOT NULL CHECK (length(btrim(code)) BETWEEN 1 AND 80),
    name text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 300),
    parent_code text,
    aliases text NOT NULL DEFAULT '' CHECK (length(aliases)<=4000),
    official_code text CHECK (official_code IS NULL OR (kind='commune' AND official_code ~ '^[0-9]{5}$')),
    active boolean NOT NULL DEFAULT true,
    details jsonb NOT NULL DEFAULT '{}' CHECK(jsonb_typeof(details)='object'),
    search_key text NOT NULL,
    import_id bigint NOT NULL,
    parent_kind text,
    PRIMARY KEY (kind,code),
    CHECK (kind <> 'province' OR code ~ '^[0-9]{2}$'),
    CHECK (kind <> 'commune' OR (code ~ '^[0-9]{5}$' AND official_code IS NOT DISTINCT FROM code)),
    CHECK (kind <> 'clinical_index' OR code ~ '^[0-9]{7}$'),
    FOREIGN KEY (kind,import_id) REFERENCES v2.catalog_versions(kind,id),
    CHECK (CASE WHEN kind='commune' THEN parent_kind IS NOT DISTINCT FROM 'province' AND parent_code IS NOT NULL
                ELSE parent_kind IS NULL AND parent_code IS NULL END),
    FOREIGN KEY (parent_kind,parent_code) REFERENCES v2.standard_catalog(kind,code)
        DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX catalog_active ON v2.standard_catalog(kind,parent_code,code) WHERE active;
CREATE UNIQUE INDEX catalog_commune_official ON v2.standard_catalog(official_code)
    WHERE active AND official_code IS NOT NULL;
CREATE TRIGGER catalog_keep_references BEFORE DELETE OR TRUNCATE ON v2.standard_catalog
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_audit_change();

-- Preserve every supplied label and mapping, including entries since retired.
CREATE TABLE v2.catalog_version_items (
    import_id bigint NOT NULL,
    kind text NOT NULL,
    code text NOT NULL,
    name text NOT NULL,
    parent_code text,
    aliases text NOT NULL,
    official_code text,
    details jsonb NOT NULL CHECK(jsonb_typeof(details)='object'),
    PRIMARY KEY(import_id,code),
    FOREIGN KEY(kind,import_id) REFERENCES v2.catalog_versions(kind,id),
    FOREIGN KEY(kind,code) REFERENCES v2.standard_catalog(kind,code)
);
CREATE TRIGGER catalog_items_immutable BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.catalog_version_items
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_audit_change();

-- One current clinic profile (highest version); all previous versions are retained.
CREATE TABLE v2.clinic_profile (
    version bigint PRIMARY KEY CHECK (version > 0),
    name text NOT NULL CHECK(length(btrim(name)) BETWEEN 1 AND 300),
    address text CHECK(length(btrim(address)) BETWEEN 1 AND 300),
    phone text CHECK(length(btrim(phone)) BETWEEN 1 AND 40),
    license_number text CHECK(length(btrim(license_number)) BETWEEN 1 AND 100),
    medical_lead text CHECK(length(btrim(medical_lead)) BETWEEN 1 AND 180),
    logo_path text CHECK(length(btrim(logo_path)) BETWEEN 1 AND 300),
    reason text NOT NULL CHECK(length(btrim(reason)) BETWEEN 1 AND 500),
    actor_id bigint NOT NULL REFERENCES v2.users,
    recorded_at timestamptz NOT NULL DEFAULT v2.clinic_now()
);
CREATE TRIGGER clinic_profile_immutable BEFORE UPDATE OR DELETE OR TRUNCATE
    ON v2.clinic_profile FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

CREATE TABLE v2.practitioner_profiles (
    user_id bigint NOT NULL REFERENCES v2.users,
    version bigint NOT NULL CHECK(version > 0),
    print_name text CHECK(length(btrim(print_name)) BETWEEN 1 AND 180),
    professional_title text CHECK(length(btrim(professional_title)) BETWEEN 1 AND 100),
    license_number text CHECK(length(btrim(license_number)) BETWEEN 1 AND 100),
    scope text CHECK(length(btrim(scope)) BETWEEN 1 AND 500),
    issued_on date,
    issued_at text CHECK(length(btrim(issued_at)) BETWEEN 1 AND 180),
    actor_id bigint NOT NULL REFERENCES v2.users,
    recorded_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    PRIMARY KEY(user_id,version)
);
CREATE TRIGGER practitioner_history_immutable BEFORE UPDATE OR DELETE OR TRUNCATE
    ON v2.practitioner_profiles FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();
-- K17 B. Keep the existing patient ID/code and K3/allergy version.
-- A legacy patient has an empty optional profile, never a guessed one.
ALTER TABLE v2.patients
    ADD COLUMN administrative_version bigint NOT NULL DEFAULT 0 CHECK (administrative_version>=0),
    ADD COLUMN sex text CHECK (sex IN ('Nam','Nữ','Khác','Không rõ')),
    ADD COLUMN ethnicity_code text, ADD COLUMN ethnicity text,
    ADD COLUMN occupation_code text, ADD COLUMN occupation text,
    ADD COLUMN province_code text, ADD COLUMN province text,
    ADD COLUMN commune_code text, ADD COLUMN commune text,
    ADD COLUMN address_detail text CHECK (length(btrim(address_detail)) BETWEEN 1 AND 300),
    ADD COLUMN emergency_name text CHECK (length(btrim(emergency_name)) BETWEEN 1 AND 120),
    ADD COLUMN emergency_relationship text CHECK (length(btrim(emergency_relationship)) BETWEEN 1 AND 100),
    ADD COLUMN emergency_phone text CHECK (emergency_phone ~ '^[+]?[0-9]{7,15}$'),
    ADD COLUMN ethnicity_kind text GENERATED ALWAYS AS ('ethnicity'::text) STORED,
    ADD COLUMN occupation_kind text GENERATED ALWAYS AS ('occupation'::text) STORED,
    ADD COLUMN province_kind text GENERATED ALWAYS AS ('province'::text) STORED,
    ADD COLUMN commune_kind text GENERATED ALWAYS AS ('commune'::text) STORED,
    ADD FOREIGN KEY (ethnicity_kind,ethnicity_code) REFERENCES v2.standard_catalog(kind,code),
    ADD FOREIGN KEY (occupation_kind,occupation_code) REFERENCES v2.standard_catalog(kind,code),
    ADD FOREIGN KEY (province_kind,province_code) REFERENCES v2.standard_catalog(kind,code),
    ADD FOREIGN KEY (commune_kind,commune_code) REFERENCES v2.standard_catalog(kind,code),
    ADD CHECK ((ethnicity_code IS NULL)=(ethnicity IS NULL)),
    ADD CHECK ((occupation_code IS NULL)=(occupation IS NULL)),
    ADD CHECK ((province_code IS NULL)=(province IS NULL)),
    ADD CHECK ((commune_code IS NULL)=(commune IS NULL)),
    ADD CHECK (commune_code IS NULL OR province_code IS NOT NULL);

-- Explicit projection: no future columns escape through a wildcard.
CREATE FUNCTION v2.patient_profile(p v2.patients) RETURNS jsonb
    LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT jsonb_build_object(
        'id',p.id,'version',p.administrative_version,'sex',p.sex,
        'ethnicity_code',p.ethnicity_code,'ethnicity',p.ethnicity,
        'occupation_code',p.occupation_code,'occupation',p.occupation,
        'province_code',p.province_code,'province',p.province,
        'commune_code',p.commune_code,'commune',p.commune,
        'address_detail',p.address_detail,'emergency_name',p.emergency_name,
        'emergency_relationship',p.emergency_relationship,'emergency_phone',p.emergency_phone)
$$;

-- The typed history is part of the protected patient record, never a log payload.
CREATE TABLE v2.patient_administrative_history (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    patient_id bigint NOT NULL REFERENCES v2.patients,
    actor_id bigint NOT NULL REFERENCES v2.users,
    recorded_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    before_profile jsonb NOT NULL CHECK (jsonb_typeof(before_profile)='object'),
    after_profile jsonb NOT NULL CHECK (jsonb_typeof(after_profile)='object')
);
CREATE INDEX patient_admin_history_order ON v2.patient_administrative_history(patient_id,id);
CREATE TRIGGER keep_patient_history BEFORE UPDATE OR DELETE OR TRUNCATE
    ON v2.patient_administrative_history FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

ALTER TABLE v2.request_receipts DROP CONSTRAINT request_receipts_operation_check,
    ADD CHECK(operation IN ('patients','patients/allergies','visits','queue','exam.finish','exam.correct',
         'billing.prices','billing.select','billing.pay','billing.discount','billing.cancel',
         'billing.refund','billing.no_charge','billing.print',
         'stock.receive','stock.issue','stock.request','stock.approve',
         'sale.prices','sale.pay','sale.discount','sale.cancel','sale.print',
         'sale.request','sale.approve','sale.reject','sale.dispose',
         'settlement.assign','settlement.handover','settlement.return','settlement.close','settlement.match','settlement.correct',
         'patient.administrative','practitioner.update','clinic_profile.update'));
