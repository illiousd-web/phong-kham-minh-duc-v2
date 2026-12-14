-- Appointment prints share the existing immutable issuance and audit ledger.
-- The linked prior visit is optional, and the appointment remains its own source.
ALTER TABLE v2.document_prints
    DROP CONSTRAINT document_prints_kind_check,
    DROP CONSTRAINT document_prints_check,
    ADD CONSTRAINT document_prints_kind_check CHECK(kind IN (
        'exam','prescription','lab','imaging','service_receipt','drug_receipt',
        'cls_order','cls_receipt','refund','service_refund','drug_refund','settlement','appointment'
    )),
    ADD CONSTRAINT document_prints_visit_scope CHECK(
        kind = 'appointment' OR (visit_id IS NULL) = (kind = 'settlement')
    ),
    ADD CONSTRAINT document_prints_appointment_paper CHECK(kind <> 'appointment' OR paper = 'A4');
