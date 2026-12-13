-- K21. Server-side paper defaults and immutable change details.
CREATE TABLE v2.print_paper_defaults (
    kind text PRIMARY KEY CHECK(kind IN ('exam','prescription','lab','imaging',
        'service_receipt','drug_receipt','cls_order','cls_receipt','refund','settlement')),
    paper text NOT NULL CHECK(paper IN ('A4','A5','F4'))
);

CREATE TABLE v2.print_paper_changes (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    actor_id bigint NOT NULL REFERENCES v2.users,
    changed_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    kind text NOT NULL REFERENCES v2.print_paper_defaults,
    old_paper text NOT NULL CHECK(old_paper IN ('A4','A5','F4')),
    new_paper text NOT NULL CHECK(new_paper IN ('A4','A5','F4')),
    CHECK(old_paper <> new_paper)
);
CREATE TRIGGER keep_print_paper_changes BEFORE UPDATE OR DELETE OR TRUNCATE
    ON v2.print_paper_changes FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

ALTER TABLE v2.audit_log ADD COLUMN print_paper_change_id bigint UNIQUE REFERENCES v2.print_paper_changes,
    ADD CONSTRAINT audit_print_paper_change CHECK(
        (print_paper_change_id IS NOT NULL) = (action = 'print.paper_change'));

-- Issuance must persist the resolved paper explicitly; no global F4 fallback.
ALTER TABLE v2.document_prints ALTER COLUMN paper DROP DEFAULT;
