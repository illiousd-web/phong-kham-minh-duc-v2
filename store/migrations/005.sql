CREATE TABLE v2.icd (
    code text PRIMARY KEY CHECK (code ~ '^[A-Z0-9][A-Z0-9.-]{0,19}$'),
    name text NOT NULL CHECK (length(name) BETWEEN 1 AND 300),
    search_name text NOT NULL,
    parent text REFERENCES v2.icd(code) DEFERRABLE INITIALLY DEFERRED,
    CHECK (parent <> code)
);
CREATE INDEX icd_parent ON v2.icd(parent,code);
CREATE TABLE v2.exam_drafts (
    visit_id bigint PRIMARY KEY REFERENCES v2.visits,
    version bigint NOT NULL CHECK (version>0),
    content jsonb NOT NULL
);
CREATE TABLE v2.exam_snapshots (
    visit_id bigint REFERENCES v2.visits,
    revision bigint CHECK (revision>0),
    doctor_id bigint NOT NULL REFERENCES v2.users,
    recorded_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    reason text,
    content jsonb NOT NULL,
    PRIMARY KEY (visit_id,revision),
    CHECK ((revision=1 AND reason IS NULL) OR
           (revision>1 AND reason IS NOT NULL AND length(btrim(reason)) BETWEEN 1 AND 500))
);
CREATE TRIGGER immutable_exam BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.exam_snapshots
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();
ALTER TABLE v2.request_receipts DROP CONSTRAINT request_receipts_operation_check,
    ADD CHECK(operation IN ('patients','patients/allergies','visits','queue','exam.finish','exam.correct'));
