-- K19: one immutable import is a complete laboratory catalogue.
-- Existing results keep their original version. No embedded reference values.
CREATE TABLE v2.lab_imports (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    source_doc text NOT NULL CHECK (length(btrim(source_doc)) BETWEEN 1 AND 300),
    effective_from date NOT NULL,
    imported_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    imported_by bigint NOT NULL REFERENCES v2.users,
    row_count integer NOT NULL CHECK (row_count BETWEEN 1 AND 20000),
    sha256 text NOT NULL UNIQUE CHECK (sha256 ~ '^[0-9a-f]{64}$')
);
CREATE INDEX lab_effective ON v2.lab_imports(effective_from DESC,id DESC);
CREATE TABLE v2.lab_indicators (
    import_id bigint NOT NULL REFERENCES v2.lab_imports,
    service_kind text NOT NULL DEFAULT 'clinical_index' CHECK (service_kind='clinical_index'),
    service_code text NOT NULL CHECK (service_code ~ '^[0-9]{7}$'),
    code text NOT NULL CHECK (code ~ '^[A-Z0-9_.-]{1,40}$'),
    name text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 300),
    unit text NOT NULL CHECK (length(btrim(unit)) BETWEEN 1 AND 80),
    value_type text NOT NULL CHECK (value_type IN ('number','text')),
    decimals integer,
    display_order integer NOT NULL CHECK (display_order>=0),
    active boolean NOT NULL,
    PRIMARY KEY(import_id,service_code,code),
    FOREIGN KEY(service_kind,service_code) REFERENCES v2.standard_catalog(kind,code),
    CHECK (CASE WHEN value_type='number' THEN decimals IS NOT NULL AND decimals BETWEEN 0 AND 9
           ELSE decimals IS NULL END)
);
CREATE TABLE v2.lab_ranges (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    import_id bigint NOT NULL,
    service_code text NOT NULL,
    code text NOT NULL,
    sex text CHECK (sex IN ('Nam','Nữ','Khác')),
    min_age_days integer CHECK (min_age_days>=0),
    max_age_days integer CHECK (max_age_days>=0),
    low numeric NOT NULL,
    high numeric NOT NULL,
    critical_low numeric,
    critical_high numeric,
    FOREIGN KEY(import_id,service_code,code) REFERENCES v2.lab_indicators,
    CHECK (min_age_days<=max_age_days),
    CHECK (low<=high AND low>'-Infinity'::numeric AND high<'Infinity'::numeric),
    CHECK (critical_low<low AND critical_low>'-Infinity'::numeric),
    CHECK (critical_high>high AND critical_high<'Infinity'::numeric)
);
CREATE INDEX lab_range_lookup ON v2.lab_ranges(import_id,service_code,code,sex);
ALTER TABLE v2.audit_log ADD COLUMN lab_import_id bigint REFERENCES v2.lab_imports;
DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['lab_imports','lab_indicators','lab_ranges'] LOOP
        EXECUTE format('CREATE TRIGGER keep_lab_catalog BEFORE UPDATE OR DELETE OR TRUNCATE
            ON v2.%I FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change()', t);
    END LOOP;
END;
$$;


-- K19 roles do not give the legacy 'lab' role new clinical access.
INSERT INTO v2.roles VALUES ('lab_tech','Kỹ thuật viên xét nghiệm (K19)');

ALTER TABLE v2.cls_orders ADD UNIQUE(id,code);

CREATE TABLE v2.lab_result_versions (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    order_id bigint NOT NULL REFERENCES v2.cls_performed(order_id),
    import_id bigint NOT NULL,
    service_code text NOT NULL,
    code text NOT NULL,
    name text NOT NULL,
    unit text NOT NULL,
    value text NOT NULL CHECK (length(value) BETWEEN 1 AND 2000),
    flag text NOT NULL CHECK (flag IN ('normal','low','high','critical','reference_missing')),
    reference jsonb CHECK (reference IS NULL OR jsonb_typeof(reference)='object'),
    reason text CHECK (reason IS NULL OR length(btrim(reason)) BETWEEN 1 AND 500),
    entered_by bigint NOT NULL REFERENCES v2.users,
    entered_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    FOREIGN KEY (import_id,service_code,code) REFERENCES v2.lab_indicators(import_id,service_code,code),
    FOREIGN KEY (order_id,service_code) REFERENCES v2.cls_orders(id,code),
    CHECK ((flag='reference_missing')=(reference IS NULL)),
    UNIQUE(id,entered_by)
);
CREATE INDEX lab_results_order ON v2.lab_result_versions(order_id,code,id DESC);

CREATE TABLE v2.lab_result_approvals (
    version_id bigint PRIMARY KEY,
    entered_by bigint NOT NULL,
    approved_by bigint NOT NULL REFERENCES v2.users,
    approved_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    FOREIGN KEY (version_id,entered_by) REFERENCES v2.lab_result_versions(id,entered_by),
    CHECK (entered_by<>approved_by)
);
CREATE TRIGGER keep_lab_result_version BEFORE UPDATE OR DELETE OR TRUNCATE
    ON v2.lab_result_versions FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();
CREATE TRIGGER keep_lab_result_approval BEFORE UPDATE OR DELETE OR TRUNCATE
    ON v2.lab_result_approvals FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

ALTER TABLE v2.request_receipts DROP CONSTRAINT request_receipts_operation_check,
    ADD CHECK(operation IN ('patients','patients/allergies','visits','queue','exam.finish','exam.correct',
         'billing.prices','billing.select','billing.pay','billing.discount','billing.cancel',
         'billing.refund','billing.no_charge','billing.print',
         'stock.receive','stock.issue','stock.request','stock.approve',
         'sale.prices','sale.pay','sale.discount','sale.cancel','sale.print',
         'sale.request','sale.approve','sale.reject','sale.dispose',
         'settlement.assign','settlement.handover','settlement.return','settlement.close','settlement.match','settlement.correct',
         'patient.administrative','practitioner.update','clinic_profile.update','cls.order','cls.pay','cls.perform',
         'cls.adjustment.request','cls.adjustment.decide','lab.enter','lab.approve'));
