-- K20: one immutable imaging allowlist per full import, with zero or more
-- templates per imaging service. No fuzzy matching of K17's free-text groups.
CREATE TABLE v2.imaging_imports (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    source_doc text NOT NULL CHECK (length(btrim(source_doc)) BETWEEN 1 AND 300),
    effective_from date NOT NULL,
    imported_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    imported_by bigint NOT NULL REFERENCES v2.users,
    row_count integer NOT NULL CHECK (row_count BETWEEN 1 AND 20000),
    sha256 text NOT NULL UNIQUE CHECK (sha256 ~ '^[0-9a-f]{64}$')
);
CREATE INDEX imaging_effective ON v2.imaging_imports(effective_from DESC,id DESC);
CREATE TABLE v2.imaging_services (
    import_id bigint NOT NULL REFERENCES v2.imaging_imports,
    service_kind text NOT NULL DEFAULT 'clinical_index' CHECK (service_kind='clinical_index'),
    service_code text NOT NULL CHECK (service_code ~ '^[0-9]{7}$'),
    PRIMARY KEY(import_id,service_code),
    FOREIGN KEY(service_kind,service_code) REFERENCES v2.standard_catalog(kind,code)
);
CREATE TABLE v2.imaging_templates (
    import_id bigint NOT NULL,
    service_code text NOT NULL,
    code text NOT NULL CHECK (code ~ '^[A-Z0-9_.-]{1,40}$'),
    name text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 300),
    sections jsonb NOT NULL CHECK (jsonb_typeof(sections)='array'
        AND jsonb_array_length(sections) BETWEEN 1 AND 32
        AND sections @> '[{"key":"conclusion","required":true}]'),
    PRIMARY KEY(import_id,service_code,code),
    FOREIGN KEY(import_id,service_code) REFERENCES v2.imaging_services
);
ALTER TABLE v2.audit_log ADD COLUMN imaging_import_id bigint REFERENCES v2.imaging_imports;
DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['imaging_imports','imaging_services','imaging_templates'] LOOP
        EXECUTE format('CREATE TRIGGER keep_imaging_catalog BEFORE UPDATE OR DELETE OR TRUNCATE
            ON v2.%I FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change()', t);
    END LOOP;
END;
$$;
-- K20: private bytes are stored separately from immutable metadata.
-- The UUID-like 128-bit public identifier is generated without filenames.
INSERT INTO v2.roles VALUES ('imaging_tech','Kỹ thuật viên chẩn đoán hình ảnh');
CREATE TABLE v2.imaging_cases (
    order_id bigint PRIMARY KEY REFERENCES v2.cls_performed(order_id),
    import_id bigint NOT NULL,
    service_code text NOT NULL,
    FOREIGN KEY (order_id,service_code) REFERENCES v2.cls_orders(id,code),
    FOREIGN KEY (import_id,service_code) REFERENCES v2.imaging_services(import_id,service_code)
);
CREATE TABLE v2.imaging_images (
    id text PRIMARY KEY CHECK (id ~ '^[0-9a-f]{32}$'),
    order_id bigint NOT NULL REFERENCES v2.imaging_cases,
    position integer NOT NULL CHECK (position BETWEEN 1 AND 16),
    mime text NOT NULL CHECK (mime='image/png'),
    width integer NOT NULL CHECK (width BETWEEN 1 AND 8192),
    height integer NOT NULL CHECK (height BETWEEN 1 AND 8192 AND width::bigint*height<=16777216),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    uploaded_by bigint NOT NULL REFERENCES v2.users,
    uploaded_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    UNIQUE (order_id,id),
    UNIQUE (order_id,position),
    UNIQUE (order_id,sha256)
);
CREATE TABLE v2.imaging_blobs (
    image_id text PRIMARY KEY REFERENCES v2.imaging_images,
    bytes bytea NOT NULL CHECK (octet_length(bytes) BETWEEN 1 AND 3145728)
);
CREATE TABLE v2.imaging_reports (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    order_id bigint NOT NULL REFERENCES v2.imaging_cases,
    template jsonb NOT NULL CHECK (jsonb_typeof(template)='object'),
    fields jsonb NOT NULL CHECK (jsonb_typeof(fields)='object'),
    stage text NOT NULL CHECK (stage IN ('draft','submitted')),
    reason text CHECK (reason IS NULL OR length(btrim(reason)) BETWEEN 1 AND 500),
    entered_by bigint NOT NULL REFERENCES v2.users,
    entered_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    UNIQUE (order_id,id),
    UNIQUE (id,entered_by)
);
CREATE INDEX imaging_report_latest ON v2.imaging_reports(order_id,id DESC);
CREATE TABLE v2.imaging_report_images (
    version_id bigint NOT NULL,
    order_id bigint NOT NULL,
    image_id text NOT NULL,
    position integer NOT NULL CHECK (position BETWEEN 1 AND 16),
    PRIMARY KEY (version_id,position),
    UNIQUE (version_id,image_id),
    FOREIGN KEY (order_id,version_id) REFERENCES v2.imaging_reports(order_id,id),
    FOREIGN KEY (order_id,image_id) REFERENCES v2.imaging_images(order_id,id)
);
CREATE TABLE v2.imaging_approvals (
    version_id bigint PRIMARY KEY,
    entered_by bigint NOT NULL,
    approved_by bigint NOT NULL REFERENCES v2.users,
    approved_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    snapshot jsonb NOT NULL CHECK (jsonb_typeof(snapshot)='object'),
    FOREIGN KEY (version_id,entered_by) REFERENCES v2.imaging_reports(id,entered_by),
    CHECK (entered_by<>approved_by)
);

ALTER TABLE v2.audit_log ADD COLUMN imaging_image_id text REFERENCES v2.imaging_images;
DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['imaging_cases','imaging_images','imaging_blobs',
        'imaging_reports','imaging_report_images','imaging_approvals'] LOOP
        EXECUTE format('CREATE TRIGGER keep_imaging BEFORE UPDATE OR DELETE OR TRUNCATE
            ON v2.%I FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change()',t);
    END LOOP;
END;
$$;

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
         'imaging.upload','imaging.save','imaging.approve'));
