-- D0/L1: only source metadata and reference structures. No real data seeded.
CREATE TABLE v2.catalog_imports (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    kind text NOT NULL CHECK (kind IN ('province','commune','official_commune','ethnicity','occupation',
        'clinical_index','technical_pl01','technical_pl02')),
    document_number text NOT NULL CHECK (length(btrim(document_number)) BETWEEN 1 AND 100),
    document_date date,
    source text NOT NULL CHECK (length(btrim(source)) BETWEEN 1 AND 300),
    version text NOT NULL CHECK (length(btrim(version)) BETWEEN 1 AND 100),
    fingerprint text NOT NULL CHECK (fingerprint ~ '^[0-9a-f]{64}$'),
    imported_by bigint NOT NULL REFERENCES v2.users,
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    row_count integer NOT NULL CHECK (row_count BETWEEN 1 AND 20000),
    applied boolean NOT NULL,
    UNIQUE (kind,id)
);
CREATE INDEX catalog_preview_actor ON v2.catalog_imports(imported_by,fingerprint) WHERE NOT applied;
CREATE INDEX catalog_current ON v2.catalog_imports(kind,id DESC) WHERE applied;
CREATE TRIGGER catalog_imports_immutable BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.catalog_imports
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_audit_change();
ALTER TABLE v2.audit_log ADD COLUMN catalog_import_id bigint REFERENCES v2.catalog_imports;

CREATE TABLE v2.standard_catalog (
    kind text NOT NULL,
    code text NOT NULL CHECK (length(btrim(code)) BETWEEN 1 AND 80),
    name text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 300),
    parent_code text,
    aliases text NOT NULL DEFAULT '' CHECK (length(aliases)<=500),
    official_code text CHECK (official_code IS NULL OR (kind='commune' AND official_code ~ '^[0-9]{5}$')),
    active boolean NOT NULL DEFAULT true,
    details jsonb NOT NULL DEFAULT '{}' CHECK(jsonb_typeof(details)='object'),
    search_key text NOT NULL,
    import_id bigint NOT NULL,
    parent_kind text,
    PRIMARY KEY (kind,code),
    FOREIGN KEY (kind,import_id) REFERENCES v2.catalog_imports(kind,id),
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

-- L2: independent administrative history; permission and clinical documents are unchanged.
CREATE TABLE v2.practitioner_profiles (
    user_id bigint NOT NULL REFERENCES v2.users,
    version bigint NOT NULL CHECK (version>0),
    print_name text CHECK (length(btrim(print_name)) BETWEEN 1 AND 180),
    professional_title text CHECK (length(btrim(professional_title)) BETWEEN 1 AND 80),
    license_number text CHECK (length(btrim(license_number)) BETWEEN 1 AND 100),
    scopes text[] NOT NULL CHECK (
        cardinality(scopes)<=10 AND array_position(scopes,NULL) IS NULL
        AND scopes <@ ARRAY['Nội','Ngoại','Sản phụ khoa','Mắt','Tai mũi họng','Răng hàm mặt',
                            'Da liễu','Tâm thần','Chẩn đoán hình ảnh','Xét nghiệm']::text[]
    ),
    actor_id bigint NOT NULL REFERENCES v2.users,
    recorded_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    PRIMARY KEY(user_id,version)
);
CREATE TRIGGER practitioner_history_immutable BEFORE UPDATE OR DELETE OR TRUNCATE
    ON v2.practitioner_profiles FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();
-- L1 patient administrative extension. No backfill or guesses about existing patients.
CREATE TABLE v2.patient_administrative (
    patient_id bigint PRIMARY KEY REFERENCES v2.patients,
    version bigint NOT NULL CHECK (version>0),
    sex text CHECK (sex IN ('Nam','Nữ','Khác')),
    document_type text CHECK (document_type IN ('identity','passport','none')),
    document_number text COLLATE "C",
    ethnicity_code text, ethnicity text,
    province_code text, province text,
    commune_code text, commune text,
    official_commune_code text CHECK (official_commune_code ~ '^[0-9]{5}$'),
    occupation_code text, occupation text,
    workplace text CHECK (length(btrim(workplace)) BETWEEN 1 AND 300),
    address_detail text CHECK (length(btrim(address_detail)) BETWEEN 1 AND 300),
    ethnicity_kind text GENERATED ALWAYS AS ('ethnicity'::text) STORED,
    province_kind text GENERATED ALWAYS AS ('province'::text) STORED,
    commune_kind text GENERATED ALWAYS AS ('commune'::text) STORED,
    occupation_kind text GENERATED ALWAYS AS ('occupation'::text) STORED,
    FOREIGN KEY (ethnicity_kind,ethnicity_code) REFERENCES v2.standard_catalog(kind,code),
    FOREIGN KEY (province_kind,province_code) REFERENCES v2.standard_catalog(kind,code),
    FOREIGN KEY (commune_kind,commune_code) REFERENCES v2.standard_catalog(kind,code),
    FOREIGN KEY (occupation_kind,occupation_code) REFERENCES v2.standard_catalog(kind,code),
    CHECK (CASE document_type
        WHEN 'identity' THEN document_number IS NOT NULL AND document_number ~ '^[0-9]{12}$'
        WHEN 'passport' THEN document_number IS NOT NULL AND document_number ~ '^[A-Za-z0-9]{6,40}$'
        ELSE document_number IS NULL END),
    CHECK ((ethnicity_code IS NULL)=(ethnicity IS NULL)),
    CHECK ((province_code IS NULL)=(province IS NULL)),
    CHECK ((commune_code IS NULL)=(commune IS NULL)),
    CHECK (commune_code IS NULL OR province_code IS NOT NULL),
    CHECK (official_commune_code IS NULL OR commune_code IS NOT NULL),
    CHECK (occupation_code IS NULL OR occupation IS NOT NULL)
);
-- A document number shared with another file is a warning, not a uniqueness constraint.
CREATE INDEX administrative_document ON v2.patient_administrative(document_number)
    WHERE document_number IS NOT NULL;
CREATE TRIGGER keep_administrative BEFORE UPDATE OF patient_id OR DELETE OR TRUNCATE
    ON v2.patient_administrative FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

-- Audit only field names, never identity numbers, names, free text or request payloads.
ALTER TABLE v2.audit_log ADD COLUMN administrative_fields text[],
    ADD CONSTRAINT administrative_fields_valid CHECK (
        CASE WHEN action='patient_administrative_updated' THEN
            patient_id IS NOT NULL AND administrative_fields IS NOT NULL
            AND array_position(administrative_fields,NULL) IS NULL
            AND administrative_fields <@ ARRAY['sex','document_type','document_number',
              'ethnicity_code','ethnicity','province_code','province','commune_code','commune',
              'official_commune_code','occupation_code','occupation','workplace','address_detail']::text[]
        ELSE administrative_fields IS NULL END
    );
