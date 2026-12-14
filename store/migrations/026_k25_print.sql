-- Reuse the K21 immutable print ledger. This internal receipt is not a Mẫu 03.
ALTER TABLE v2.document_prints
    DROP CONSTRAINT document_prints_kind_check,
    DROP CONSTRAINT document_prints_visit_scope,
    ADD CONSTRAINT document_prints_kind_check CHECK(kind IN (
        'exam','prescription','lab','imaging','service_receipt','drug_receipt',
        'cls_order','cls_receipt','refund','service_refund','drug_refund','settlement','appointment','ksk_receipt'
    )),
    ADD CONSTRAINT document_prints_visit_scope CHECK(
        kind = 'appointment' OR (visit_id IS NULL) = (kind IN ('settlement','ksk_receipt'))
    ),
    ADD CONSTRAINT document_prints_ksk_paper CHECK(kind <> 'ksk_receipt' OR paper = 'A4');
