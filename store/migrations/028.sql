-- K26: Mẫu 03 [CẦN ĐỐI CHIẾU]. Reuse K21's immutable issue/audit ledger.
-- document_id is the admitted K25 member; document_prints_visit_scope already
-- requires visit_id for this kind. No form data or identifier input table.
ALTER TABLE v2.document_prints
    DROP CONSTRAINT document_prints_kind_check,
    ADD CONSTRAINT document_prints_kind_check CHECK(kind IN (
        'exam','prescription','lab','imaging','service_receipt','drug_receipt',
        'cls_order','cls_receipt','refund','service_refund','drug_refund','settlement',
        'appointment','ksk_receipt','ksk_form03'
    )),
    ADD CONSTRAINT document_prints_form03_paper CHECK(kind <> 'ksk_form03' OR paper = 'A4');
