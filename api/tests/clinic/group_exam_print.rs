//! K25 A4 receipt uses the K21 authority; synthetic records only.
use super::{
    group_exam_money::paid,
    printing::{issue, text_from_pdf},
    *,
};

#[tokio::test]
async fn k25_internal_receipt_a4_permission_preview_and_reprint() {
    let a = App::start().await;
    let manager = a.actor("manager").await;
    let cashier = a.actor("cashier").await;
    let ksk = a.actor("ksk").await;
    let reception = a.actor("reception").await;
    let id = paid(&a, &manager).await;
    let url = format!("printing/preview?kind=ksk_receipt&id={id}");
    for actor in [&ksk, &reception] {
        a.send(actor, "GET", &url, "", Value::Null, 403).await;
    }
    for paper in ["A5", "F4"] {
        a.send(
            &cashier,
            "GET",
            &format!("{url}&paper={paper}"),
            "",
            Value::Null,
            400,
        )
        .await;
    }
    let preview = a.get(&cashier, &url).await;
    assert_eq!(preview["paper"], "A4");
    assert_eq!(preview["print_count"], 0);
    assert!(text_from_pdf(&preview).contains("BIÊN NHẬN THU TIỀN"));
    a.check("SELECT NOT EXISTS(SELECT FROM v2.document_prints WHERE kind='ksk_receipt')")
        .await;
    let first = a
        .post(
            &cashier,
            "printing/issue",
            issue("ksk_receipt", id, &preview),
        )
        .await;
    let signed = text_from_pdf(&first);
    assert!(signed.contains("Số tiền chứng từ: 80 đồng"));
    assert!(!signed.contains("BẢN IN LẠI"));
    let newer = a.get(&cashier, &url).await;
    let again = a
        .post(&cashier, "printing/issue", issue("ksk_receipt", id, &newer))
        .await;
    assert!(text_from_pdf(&again).contains("BẢN IN LẠI"));
    a.check(
        "SELECT count(*)=2 AND bool_and(d.paper='A4' AND d.visit_id IS NULL)
        FROM v2.document_prints d JOIN v2.audit_log a ON a.document_print_id=d.id
        WHERE d.kind='ksk_receipt' AND a.action IN ('print.issue','print.reissue')",
    )
    .await;
}
