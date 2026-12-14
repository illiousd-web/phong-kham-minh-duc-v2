-- K21. Immutable issue log; failed/preview requests do not reserve a number.
CREATE TABLE v2.document_prints (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    kind text NOT NULL CHECK(kind IN ('exam','prescription','lab','imaging','service_receipt','drug_receipt','cls_order','cls_receipt','refund','service_refund','drug_refund','settlement')),
    document_id bigint NOT NULL CHECK(document_id > 0),
    visit_id bigint REFERENCES v2.visits,
    CHECK ((visit_id IS NULL) = (kind = 'settlement')),
    paper text NOT NULL DEFAULT 'F4' CHECK(paper IN ('A4','A5','F4')),
    revision text NOT NULL CHECK(length(revision) BETWEEN 1 AND 1024),
    print_number bigint NOT NULL CHECK(print_number > 0),
    actor_id bigint NOT NULL REFERENCES v2.users,
    printed_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    snapshot jsonb NOT NULL CHECK(jsonb_typeof(snapshot)='object' AND octet_length(snapshot::text)<=1048576),
    UNIQUE(kind,document_id,print_number)
);
CREATE INDEX document_prints_revision ON v2.document_prints(kind,document_id,revision,print_number);
CREATE TRIGGER keep_document_prints BEFORE UPDATE OR DELETE OR TRUNCATE
    ON v2.document_prints FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();
ALTER TABLE v2.audit_log ADD COLUMN document_print_id bigint REFERENCES v2.document_prints,
    ADD CONSTRAINT audit_document_print CHECK(
        (document_print_id IS NOT NULL) = (action IN ('print.issue','print.reissue')));
