//! Cancelled-visit policy. All amounts, people and source documents are synthetic.
use super::*;

async fn fake_header(a: &App) {
    a.db.batch_execute(
        "INSERT INTO v2.clinic_profile(version,name,reason,actor_id)
         VALUES(1,'Phòng khám GIẢ K21 · Dữ liệu thử nghiệm','Kiểm thử GIẢ',1)",
    )
    .await
    .unwrap();
}

async fn cannot_issue(a: &App, user: &str, kind: &str, id: i64) {
    let e = a
        .send(user, "GET", &path(kind, id), "", Value::Null, 409)
        .await;
    assert_eq!(e["code"], "PRINT_NOT_READY");
    deny_issue(a, user, kind, id).await;
}

async fn copy(a: &App, user: &str, kind: &str, id: i64, prior: i64, cancelled: bool) -> String {
    let preview = a.get(user, &path(kind, id)).await;
    assert_eq!(preview["print_count"], prior);
    assert_eq!(preview["visit_cancelled"], cancelled);
    assert_eq!(preview["paper"], "A4");
    assert!(text_from_pdf(&preview).contains("XEM TRƯỚC"));
    let out = a
        .post(user, "printing/issue", issue(kind, id, &preview))
        .await;
    assert_eq!(out["visit_cancelled"], cancelled);
    assert_eq!(out["paper"], "A4");
    assert_eq!(out["print_count"], prior + 1);
    assert_eq!(out["reprint"], prior > 0);
    let logged =
        a.db.query_one(
            "SELECT d.paper,coalesce((d.snapshot->>'visit_cancelled')::boolean,false),l.action
         FROM v2.document_prints d JOIN v2.audit_log l ON l.document_print_id=d.id
         WHERE d.kind=$1 AND d.document_id=$2 AND d.print_number=$3",
            &[&kind, &id, &(prior + 1)],
        )
        .await
        .unwrap();
    assert_eq!(logged.get::<_, &str>(0), "A4");
    assert_eq!(logged.get::<_, bool>(1), cancelled);
    assert_eq!(
        logged.get::<_, &str>(2),
        if prior == 0 {
            "print.issue"
        } else {
            "print.reissue"
        }
    );
    let state = if cancelled { "cancelled" } else { "active" };
    save_evidence(&out, &format!("GIẢ-{kind}-{state}-A4-{}", prior + 1));
    text_from_pdf(&out)
}

async fn financial(a: &App, user: &str, kind: &str, id: i64, content: &str) {
    for prior in [0, 1] {
        let text = copy(a, user, kind, id, prior, true).await;
        assert!(text.contains(content), "{text}");
    }
}

async fn cancel(a: &App, manager: &str) {
    let result = a
        .send(
            manager,
            "PATCH",
            "visits",
            "",
            json!({"visit_id":1,"version":3,
        "status":"cancelled","reason":"Hủy lượt GIẢ K21"}),
            200,
        )
        .await;
    assert_eq!(result["status"], "cancelled");
}

// The clinical state machine intentionally forbids cancelling completed visits.
// Exercise the defensive printing rule for such historic records in this isolated
// fixture only, without introducing a new production transition.
async fn archived_cancellation(a: &App, id: i64) {
    let changed = a.db.execute(
        "UPDATE v2.visits SET status='cancelled',version=version+1 WHERE id=$1 AND status='completed'",
        &[&id],
    ).await.unwrap();
    assert_eq!(changed, 1);
}

#[tokio::test]
async fn exam_and_prescription_reprint_existing_snapshot_only_on_cancelled_visit() {
    let f = drug_sales::fixture().await;
    let a = &f.app;
    fake_header(a).await;
    let never = f.visit(true, true, 1).await;
    archived_cancellation(a, never).await;
    for kind in ["exam", "prescription"] {
        cannot_issue(a, &f.doctor, kind, never).await;
    }
    no_issues(a).await;
    let issued = f.visit(true, true, 1).await;
    let both = [("exam", "PHIẾU KHÁM"), ("prescription", "Cách dùng giả")];
    for (kind, content) in both {
        assert!(
            copy(a, &f.doctor, kind, issued, 0, false)
                .await
                .contains(content)
        );
    }
    let originals = "SELECT jsonb_agg(jsonb_build_array(to_jsonb(d),to_jsonb(l)) ORDER BY d.id)
     FROM v2.document_prints d JOIN v2.audit_log l ON d.id=l.document_print_id WHERE d.print_number=1";
    let frozen: Value = a.db.query_one(originals, &[]).await.unwrap().get(0);
    archived_cancellation(a, issued).await;
    let other = a.actor("doctor").await;
    for (kind, content) in both {
        a.send(&other, "GET", &path(kind, issued), "", Value::Null, 403)
            .await;
        assert!(
            copy(a, &f.doctor, kind, issued, 1, true)
                .await
                .contains(content)
        );
    }
    assert_eq!(
        frozen,
        a.db.query_one(originals, &[])
            .await
            .unwrap()
            .get::<_, Value>(0)
    );
}

#[tokio::test]
async fn order_and_approved_results_cancelled_visit_only_reprints_even_across_pages() {
    let Results {
        a,
        manager,
        reception,
        doctor,
        order,
        ..
    } = approved_results().await;
    fake_header(&a).await;
    for (user, kind) in [
        (&doctor, "cls_order"),
        (&reception, "lab"),
        (&reception, "imaging"),
    ] {
        copy(&a, user, kind, order, 0, false).await;
    }
    let other = cls::second_order(&a, &manager, &doctor).await;
    cancel(&a, &manager).await;
    cannot_issue(&a, &doctor, "cls_order", other).await;
    result_buttons(&a, &reception, true).await;
    let outsider = a.actor("doctor").await;
    a.send(
        &outsider,
        "GET",
        &path("cls_order", order),
        "",
        Value::Null,
        403,
    )
    .await;
    assert!(
        copy(&a, &doctor, "cls_order", order, 1, true)
            .await
            .contains("Chỉ số giả A")
    );
    let lab = copy(&a, &reception, "lab", order, 1, true).await;
    assert!(lab.contains("819999.99") && !lab.contains("840000.00"));
    let imaging = copy(&a, &reception, "imaging", order, 1, true).await;
    assert_eq!(imaging.matches("Minh họa GIẢ").count(), 65);
    assert!(imaging.matches("LƯỢT ĐÃ HỦY").count() > 1);
    a.check("SELECT count(*)=6 FROM v2.document_prints").await;
    a.check("SELECT count(*)=6 FROM v2.audit_log WHERE document_print_id IS NOT NULL")
        .await;
}

#[tokio::test]
async fn cancelled_visit_service_and_drug_receipts_and_both_refunds_keep_independent_rights() {
    let f = drug_sales::fixture().await;
    let a = &f.app;
    fake_header(a).await;
    f.stock("LO-GIA", "2030-02-01", 8).await;
    f.prices(0, 150).await;
    let v = f.visit(true, true, 2).await;
    f.service(v, "cash", Value::Null, 200).await;
    let sale = a
        .post(
            &f.reception,
            "drug-sales/pay",
            drug_sales::payment(&f.preview(v, 1).await, 1, "cash", Value::Null),
        )
        .await["sale_id"]
        .as_i64()
        .unwrap();
    archived_cancellation(a, v).await;
    financial(
        a,
        &f.reception,
        "service_receipt",
        v,
        "Tổng đã thu (đồng): 250",
    )
    .await;
    financial(a, &f.reception, "drug_receipt", sale, "LO-GIA").await;
    a.check("SELECT (SELECT count(*) FROM v2.bill_prints)=2 AND (SELECT count(*) FROM v2.drug_prints)=2").await;

    let v = f.visit(true, true, 2).await;
    f.service(v, "cash", Value::Null, 200).await;
    let b = a.get(&f.manager, &format!("billing?visit_id={v}")).await;
    let bill = b["receipt_id"].as_i64().unwrap();
    a.post(
        &f.manager,
        "billing/refund",
        json!({"visit_id":v,"visit_version":b["visit_version"],
        "version":b["version"],"amount":250,"method":"cash","reason":"Hoàn dịch vụ GIẢ K21"}),
    )
    .await;
    let sale = a
        .post(
            &f.reception,
            "drug-sales/pay",
            drug_sales::payment(&f.preview(v, 1).await, 1, "cash", Value::Null),
        )
        .await;
    let req = a
        .post(
            &f.reception,
            "drug-sales/request",
            json!({"sale_id":sale["sale_id"],
        "items":[{"drug_code":"FAKE01","quantity":1,"returned":0}],"reason":"Trả thuốc GIẢ K21"}),
        )
        .await;
    let refund = a
        .post(
            &f.manager,
            "drug-sales/approve",
            json!({"request_id":req["request_id"],"reason":"Hoàn thuốc GIẢ K21","method":"cash"}),
        )
        .await["refund_id"]
        .as_i64()
        .unwrap();
    archived_cancellation(a, v).await;
    for (kind, id, value) in [
        ("service_refund", bill, "Số tiền hoàn: 250 đồng"),
        ("drug_refund", refund, "Số tiền hoàn: 150 đồng"),
    ] {
        a.send(&f.reception, "GET", &path(kind, id), "", Value::Null, 403)
            .await;
        financial(a, &f.manager, kind, id, value).await;
    }
}

async fn paid_order(a: &App, doctor: &str, reception: &str) -> i64 {
    let order = a
        .post(doctor, "cls/orders", json!({"visit_id":1,"code":"0000001"}))
        .await["id"]
        .as_i64()
        .unwrap();
    a.post(
        reception,
        "cls/payments",
        json!({"order_id":order,"expected_remaining":200,"amount":200,"method":"cash"}),
    )
    .await;
    order
}

#[tokio::test]
async fn cancelled_visit_cls_payment_approved_refund_and_closed_day_get_labels() {
    let (a, m, r, d) = cls::fixture().await;
    fake_header(&a).await;
    let id = paid_order(&a, &d, &r).await;
    let refund = a
        .post(
            &r,
            "cls/adjustments",
            json!({"order_id":id,"kind":"refund","amount":40,
            "method":"cash","reason":"Hoàn GIẢ K21"}),
        )
        .await["id"]
        .as_i64()
        .unwrap();
    a.post(
        &m,
        "cls/adjustments/decide",
        json!({"request_id":refund,"decision":"approve"}),
    )
    .await;
    let day = a.get(&r, "settlement").await;
    let handover = a
        .post(
            &r,
            "settlement/handover",
            json!({"day":day["day"],"version":day["version"],"counted_cash":160}),
        )
        .await["id"]
        .as_i64()
        .unwrap();
    a.db.batch_execute(
        "CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz
        LANGUAGE sql STABLE AS $$ SELECT TIMESTAMPTZ '2030-01-02 01:00+07' $$",
    )
    .await
    .unwrap();
    let review = a.get(&m, "settlement?day=2030-01-01").await;
    a.post(
        &m,
        "settlement/close",
        json!({"day":day["day"],"version":review["version"],"handover_id":handover}),
    )
    .await;
    let before = a.get(&m, &path("settlement", handover)).await;
    assert_eq!(before["visit_cancelled"], false);
    cancel(&a, &m).await;
    financial(&a, &r, "cls_receipt", id, "Đã thu: 200 đồng").await;
    financial(&a, &m, "refund", refund, "Số tiền hoàn: 40 đồng").await;
    financial(&a, &m, "settlement", handover, "Doanh thu thuần: 160 đồng").await;
    a.check("SELECT count(*)=6 FROM v2.document_prints").await;
}

#[tokio::test]
async fn cancellation_committed_while_issuing_cls_receipt_is_visible_in_issued_pdf() {
    let (a, m, r, d) = cls::fixture().await;
    fake_header(&a).await;
    let order = paid_order(&a, &d, &r).await;
    let preview = a.get(&r, &path("cls_receipt", order)).await;
    assert_eq!(preview["visit_cancelled"], false);
    let request = issue("cls_receipt", order, &preview);
    let mut forged = request.clone();
    forged["visit_cancelled"] = json!(false);
    a.send(&r, "POST", "printing/issue", "", forged, 400).await;
    no_issues(&a).await;
    let out = issue_after_cancel_wins(&a, &m, &r, order, request, 200).await;
    assert_eq!(out["visit_cancelled"], true);
    assert_eq!(out["print_count"], 1);
    assert!(text_from_pdf(&out).contains("LƯỢT ĐÃ HỦY"));
    a.check("SELECT count(*)=1 AND bool_and(d.snapshot->>'visit_cancelled'='true') FROM v2.document_prints d
        JOIN v2.audit_log l ON l.document_print_id=d.id WHERE l.action='print.issue'").await;
    let mut stale = issue("cls_receipt", order, &preview);
    stale["reprint"] = json!(true);
    stale["expected_count"] = json!(1);
    let err = a.send(&r, "POST", "printing/issue", "", stale, 409).await;
    assert_eq!(err["code"], "PRINT_CHANGED");
    a.check("SELECT count(*)=1 FROM v2.document_prints").await;
}

#[tokio::test]
async fn void_source_stays_blocked_on_cancelled_visit_even_with_prior_print() {
    let (a, m, r, d) = cls::fixture().await;
    fake_header(&a).await;
    let id = a
        .post(&d, "cls/orders", json!({"visit_id":1,"code":"0000001"}))
        .await["id"]
        .as_i64()
        .unwrap();
    let preview = a.get(&d, &path("cls_order", id)).await;
    a.post(&d, "printing/issue", issue("cls_order", id, &preview))
        .await;
    let req = a
        .post(
            &r,
            "cls/adjustments",
            json!({"order_id":id,"kind":"cancel","reason":"Hủy nguồn GIẢ"}),
        )
        .await;
    a.post(
        &m,
        "cls/adjustments/decide",
        json!({"request_id":req["id"],"decision":"approve"}),
    )
    .await;
    cancel(&a, &m).await;
    cannot_issue(&a, &d, "cls_order", id).await;
    cannot_issue(&a, &r, "cls_receipt", id).await;
    a.check("SELECT count(*)=1 FROM v2.document_prints").await;
}
