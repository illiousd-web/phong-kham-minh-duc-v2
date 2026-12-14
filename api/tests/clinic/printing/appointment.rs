//! K22 PDF evidence uses synthetic content and the real router/PostgreSQL.
use super::*;

async fn fake_appointment(a: &App, reception: &str) -> (i64, String) {
    let patient = a
        .post(
            reception,
            "patients",
            json!({"full_name":"Bệnh nhân GIẢ K22","birth_date":"2000-02-29","phone":"000000001"}),
        )
        .await;
    let appointment = a
        .post(
            reception,
            "appointments",
            json!({
                "patient_id": patient["id"], "scheduled_at":"2032-01-05T18:30:00Z",
                "reason":"Khám lại GIẢ", "preparation":"Mang hồ sơ GIẢ để đối chiếu"
            }),
        )
        .await;
    (
        appointment["id"].as_i64().unwrap(),
        patient["code"].as_str().unwrap().to_owned(),
    )
}

#[tokio::test]
async fn appointment_print_a4_vietnamese_permissions_and_cancelled_reprint() {
    let a = App::start().await;
    let reception = a.actor("reception").await;
    let manager = a.actor("manager").await;
    let doctor = a.actor("doctor").await;
    let (id, code) = fake_appointment(&a, &reception).await;
    a.db.batch_execute(
        "INSERT INTO v2.clinic_profile(version,name,reason,actor_id)
         VALUES(1,'Cơ sở GIẢ K22','Thiết lập giả',1)",
    )
    .await
    .unwrap();
    let url = path("appointment", id);
    for paper in ["A5", "F4"] {
        a.send(
            &reception,
            "GET",
            &format!("{url}&paper={paper}"),
            "",
            Value::Null,
            400,
        )
        .await;
    }
    a.send(&doctor, "GET", &url, "", Value::Null, 403).await;
    let preview = a.get(&reception, &url).await;
    assert_eq!(preview["paper"], "A4");
    assert_eq!(preview["print_count"], 0);
    assert_eq!(preview["appointment_cancelled"], false);
    let text = text_from_pdf(&preview);
    for expected in [
        "GIẤY HẸN",
        "Cơ sở GIẢ K22",
        "Bệnh nhân GIẢ K22",
        &code,
        "Thứ ba, 06/01/2032 lúc 01:30",
        "Khám lại GIẢ",
        "Mang hồ sơ GIẢ để đối chiếu",
        "Người lập giấy hẹn (Ký, ghi rõ họ tên)",
        "Ngày cấp dự kiến",
        "Trang 1/1 · A4",
    ] {
        assert!(text.contains(expected), "Thiếu {expected}: {text}");
    }
    assert!(!text.contains("000000001") && !text.contains("29/02/2000"));
    a.check("SELECT NOT EXISTS(SELECT FROM v2.document_prints)")
        .await;
    let mut req = issue("appointment", id, &preview);
    req["paper"] = json!("F4");
    a.send(
        &reception,
        "POST",
        "printing/issue",
        &random(),
        req.clone(),
        400,
    )
    .await;
    req["paper"] = json!("A4");
    let first = a.post(&reception, "printing/issue", req).await;
    let text = text_from_pdf(&first);
    assert!(text.contains("Ngày cấp giấy:") && !text.contains("ĐÃ HỦY"));
    save_evidence(&first, "K22-giay-hen-A4-GIA-cap-dau");

    let history = a.get(&manager, &url).await;
    assert_eq!(history["print_count"], 1);
    let app = a.get(&manager, &format!("appointments/{id}")).await;
    a.post(
        &manager,
        &format!("appointments/{id}/cancel"),
        json!({
            "version":app["version"], "reason":"Lý do hủy GIẢ"
        }),
    )
    .await;
    let error = a
        .send(
            &manager,
            "POST",
            "printing/issue",
            &random(),
            issue("appointment", id, &history),
            409,
        )
        .await;
    assert_eq!(error["code"], "PRINT_CHANGED");
    let cancelled_preview = a.get(&manager, &url).await;
    assert_eq!(cancelled_preview["print_count"], 1);
    assert_eq!(cancelled_preview["appointment_cancelled"], true);
    assert!(text_from_pdf(&cancelled_preview).contains("LỊCH HẸN ĐÃ HỦY"));
    let again = a
        .post(
            &manager,
            "printing/issue",
            issue("appointment", id, &cancelled_preview),
        )
        .await;
    assert_eq!(again["print_count"], 2);
    assert_eq!(again["reprint"], true);
    let text = text_from_pdf(&again);
    assert!(text.contains("BẢN IN LẠI") && text.contains("LỊCH HẸN ĐÃ HỦY"));
    save_evidence(&again, "K22-giay-hen-A4-GIA-in-lai-da-huy");
    a.check("SELECT count(*)=2 AND bool_and(d.paper='A4' AND d.visit_id IS NULL)
      AND count(*) FILTER(WHERE d.print_number=1 AND NOT(d.snapshot ? 'appointment_cancelled') AND l.action='print.issue')=1
      AND count(*) FILTER(WHERE d.print_number=2 AND d.snapshot->>'appointment_cancelled'='true' AND l.action='print.reissue')=1
      FROM v2.document_prints d JOIN v2.audit_log l ON l.document_print_id=d.id
      WHERE d.kind='appointment'").await;
}

#[tokio::test]
async fn cancelled_appointment_first_issue_is_already_marked_and_racing_copy_is_rejected() {
    let a = App::start().await;
    let reception = a.actor("reception").await;
    let (id, _) = fake_appointment(&a, &reception).await;
    let route = path("appointment", id);
    let before = a.get(&reception, &route).await;
    let cancelled = a
        .post(
            &reception,
            &format!("appointments/{id}/cancel"),
            json!({
                "version":1, "reason":"Hủy mẫu GIẢ"
            }),
        )
        .await;
    assert_eq!(cancelled["status"], "cancelled");
    let stale = a
        .send(
            &reception,
            "POST",
            "printing/issue",
            &random(),
            issue("appointment", id, &before),
            409,
        )
        .await;
    assert_eq!(stale["code"], "PRINT_CHANGED");
    let current = a.get(&reception, &route).await;
    let req = issue("appointment", id, &current);
    let k1 = random();
    let k2 = random();
    let (x, y) = tokio::join!(
        call(
            &a.router,
            &reception,
            "POST",
            "printing/issue",
            &k1,
            req.clone()
        ),
        call(&a.router, &reception, "POST", "printing/issue", &k2, req)
    );
    let issued = winner(x, y, "PRINT_CHANGED");
    assert_eq!(issued["print_count"], 1);
    assert_eq!(issued["reprint"], false);
    let text = text_from_pdf(&issued);
    assert!(text.contains("Chưa cấu hình hồ sơ cơ sở") && text.contains("LỊCH HẸN ĐÃ HỦY"));
    a.check(
        "SELECT count(*)=1 AND bool_and(snapshot->>'appointment_cancelled'='true')
        FROM v2.document_prints WHERE kind='appointment'",
    )
    .await;
}

#[tokio::test]
async fn appointment_print_wraps_long_synthetic_notes_without_losing_text_or_signature() {
    let a = App::start().await;
    let reception = a.actor("reception").await;
    let patient = a
        .post(
            &reception,
            "patients",
            json!({"full_name":"Bệnh nhân GIẢ dài"}),
        )
        .await;
    let reason_end = " CUỐI NỘI DUNG GIẢ";
    let prep_end = " CUỐI CHUẨN BỊ GIẢ";
    let reason = format!(
        "{}{reason_end}",
        "ắ".repeat(500 - reason_end.chars().count())
    );
    let prep_compounding = "a\u{306}\u{301}";
    let preparation = format!(
        "{prep_compounding}{}{prep_end}",
        "ể".repeat(1000 - prep_end.chars().count() - prep_compounding.chars().count())
    );
    let app = a
        .post(
            &reception,
            "appointments",
            json!({"patient_id":patient["id"],"scheduled_at":"2032-01-05T18:30:00Z",
                "reason":reason,"preparation":preparation}),
        )
        .await;
    let id = app["id"].as_i64().unwrap();
    let preview = a.get(&reception, &path("appointment", id)).await;
    assert_eq!(preview["paper"], "A4");
    // The shared runtime PDF reader checks MediaBox dimensions in mm.
    let text = text_from_pdf(&preview);
    let continuous = text.replace('\n', "");
    assert!(continuous.contains(&reason));
    assert!(continuous.contains(&preparation.replacen(prep_compounding, "ắ", 1)));
    assert!(text.contains("Người lập giấy hẹn (Ký, ghi rõ họ tên)"));
    assert!(text.contains("Trang 1/1 · A4"));
}

#[tokio::test]
async fn appointment_legacy_min_date_is_marked_unusable_and_never_printed() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let (id, _) = fake_appointment(&a, &r).await;
    let route = path("appointment", id);
    let before = a.get(&r, &route).await;
    // A synthetic pre-fix record: PostgreSQL accepts the timestamp, but it is
    // outside the range the K22 client can safely use.
    a.db.execute(
        "UPDATE v2.appointments SET scheduled_at='0001-01-01T00:00:00Z' WHERE id=$1",
        &[&id],
    )
    .await
    .unwrap();
    let row = a.get(&r, &format!("appointments/{id}")).await;
    assert_eq!(row["scheduled_at"], Value::Null);
    for (method, target, body) in [
        ("GET", route, Value::Null),
        (
            "POST",
            "printing/issue".into(),
            issue("appointment", id, &before),
        ),
    ] {
        let error = a.send(&r, method, &target, &random(), body, 422).await;
        assert_eq!(error["code"], "APPOINTMENT_FIELD");
        assert_eq!(error["field"], "scheduled_at");
    }
    let error = a
        .send(
            &r,
            "POST",
            &format!("appointments/{id}/cancel"),
            &random(),
            json!({"version":1,"reason":"Kiểm tra GIẢ"}),
            422,
        )
        .await;
    assert_eq!(error["field"], "scheduled_at");
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.document_prints)
        AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action IN ('print.issue','print.reissue'))",
    )
    .await;
}
