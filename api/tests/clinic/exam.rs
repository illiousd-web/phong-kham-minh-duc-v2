use super::*;
use store::auth::{Permission, Session};

#[tokio::test]
async fn exam_workflow() {
    let mut a = App::start().await;
    let admin = a.actor("admin").await;
    let doctor = a.actor("doctor").await;
    let second = a.session(3).await;
    let other = a.actor("doctor").await;
    let r = a.actor("reception").await;
    // Entirely synthetic, generated here. No ICD source file.
    let mut csv = "code,name,parent\nFAKE00,Nhóm giả,\n".to_owned();
    for i in 1..30 {
        csv.push_str(&format!("FAKE{i:02},Đau giả lập {i},FAKE00\n"))
    }
    let s = Session::begin(&mut a.db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_icd(csv.as_bytes()).await.unwrap();
    s.commit().await.unwrap();
    let s = Session::begin(&mut a.db, &admin, Permission::Admin)
        .await
        .unwrap();
    assert!(
        s.import_icd(b"code,name,parent\nFAKE00,loop,FAKE01\n")
            .await
            .is_err()
    );
    drop(s);
    for url in ["icd?q=dau+gia", "icd?parent=FAKE00"] {
        assert_eq!(
            a.get(&doctor, url).await["items"].as_array().unwrap().len(),
            29
        );
    }
    assert_eq!(
        a.get(&doctor, "icd?q=fake01").await["items"][0]["name"],
        "Đau giả lập 1"
    );
    a.post(&r, "patients", json!({"full_name":"Giả lập"})).await;
    a.send(
        &r,
        "PATCH",
        "patients/administrative",
        &random(),
        json!({
            "id":1,"version":0,"patient":{"sex":"Khác","address_detail":"Địa chỉ giả khi khám","emergency_name":"Người liên hệ giả khi khám"}
        }),
        200,
    )
    .await;
    a.post(&r, "visits", json!({"patient_id":1})).await;
    a.post(&r, "queue", json!({"visit_id":1,"version":1})).await;
    a.send(
        &doctor,
        "PATCH",
        "queue",
        "",
        json!({"visit_id":1,"version":2,"status":"in_progress"}),
        200,
    )
    .await;
    let draft = |version, content: Value| json!({"visit_id":1,"version":version,"content":content});
    for (key, n) in [
        ("pulse", 19),
        ("systolic", 301),
        ("diastolic", 0),
        ("temperature_c", 49),
        ("weight_kg", -1),
        ("height_cm", 0),
        ("spo2", 101),
    ] {
        let error = a
            .send(&doctor, "PATCH", "exams", "", draft(0, json!({key:n})), 400)
            .await;
        assert_eq!(error["field"], key);
    }
    let data = json!({"weight_kg":80.2,"height_cm":200,"primary":"FAKE01","secondary":["FAKE02"],"clinical":"Thử","conclusion":"Mẫu"});
    for denied in [&other, &admin, &r] {
        a.send(denied, "PATCH", "exams", "", draft(0, data.clone()), 403)
            .await;
    }
    assert_eq!(
        a.send(&doctor, "PATCH", "exams", "", draft(0, data.clone()), 200)
            .await["bmi"],
        20.1
    );
    let (x, y) = tokio::join!(
        call(
            &a.router,
            &doctor,
            "PATCH",
            "exams",
            "",
            draft(1, data.clone())
        ),
        call(
            &a.router,
            &second,
            "PATCH",
            "exams",
            "",
            draft(1, data.clone())
        )
    );
    assert_eq!(winner(x, y, "STALE_VERSION")["version"], 2);
    a.send(
        &doctor,
        "PATCH",
        "queue",
        "",
        json!({"visit_id":1,"version":3,"status":"completed"}),
        409,
    )
    .await;
    let finish = json!({"visit_id":1,"visit_version":3,"version":2});
    let k = random();
    a.send(&other, "POST", "exams/finish", &k, finish.clone(), 403)
        .await;
    a.db.batch_execute(
        "CREATE TRIGGER fail_exam BEFORE INSERT ON v2.audit_log FOR EACH ROW
        WHEN (NEW.action='exam.finish') EXECUTE FUNCTION v2.reject_record_change()",
    )
    .await
    .unwrap();
    a.send(&doctor, "POST", "exams/finish", &k, finish.clone(), 503)
        .await;
    a.check("SELECT status='in_progress' AND version=3 FROM v2.visits WHERE id=1")
        .await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.exam_snapshots) AND EXISTS(SELECT FROM v2.exam_drafts WHERE version=2)").await;
    a.db.batch_execute("DROP TRIGGER fail_exam ON v2.audit_log")
        .await
        .unwrap();
    let (x, y) = tokio::join!(
        a.send(&doctor, "POST", "exams/finish", &k, finish.clone(), 200),
        a.send(&second, "POST", "exams/finish", &k, finish.clone(), 200)
    );
    assert_eq!(x, y);
    assert_eq!(x["visit"]["status"], "completed");
    a.send(&doctor, "PATCH", "exams", "", draft(2, data.clone()), 409)
        .await;
    let original = a.get(&doctor, "exams?visit_id=1").await;
    assert_eq!(
        original["data"]["patient"]["administrative"]["address_detail"],
        "Địa chỉ giả khi khám"
    );
    assert_eq!(
        original["data"]["patient"]["administrative"]["emergency_name"],
        "Người liên hệ giả khi khám"
    );
    a.send(
        &r,
        "PATCH",
        "patients/administrative",
        &random(),
        json!({
            "id":1,"version":1,"patient":{"address_detail":"Địa chỉ giả sau khám","emergency_name":"Người liên hệ giả sau khám"}
        }),
        200,
    )
    .await;
    a.send(
        &r,
        "PATCH",
        "patients",
        "",
        json!({
            "id":1,"version":1,"patient":{"full_name":"Đổi tên giả sau khám"}
        }),
        200,
    )
    .await;
    assert_eq!(a.get(&doctor, "exams?visit_id=1").await, original);
    assert_eq!(
        a.get(&doctor, "exams?visit_id=1&revision=1").await,
        original
    );
    for path in ["exams?visit_id=1", "exams?visit_id=1&revision=1"] {
        assert_eq!(
            a.send(&other, "GET", path, "", Value::Null, 403).await["code"],
            "FORBIDDEN"
        );
    }
    let s = Session::begin(&mut a.db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_icd("code,name,parent\nFAKE01,Tên mới,FAKE00\n".as_bytes())
        .await
        .unwrap();
    s.commit().await.unwrap();
    assert_eq!(original["data"]["diagnoses"][0]["name"], "Đau giả lập 1");
    let mut correction = json!({"visit_id":1,"revision":1,"content":data,"reason":"  "});
    a.send(
        &doctor,
        "POST",
        "exams/corrections",
        &random(),
        correction.clone(),
        400,
    )
    .await;
    correction["reason"] = json!("Đính chính giả lập");
    a.send(
        &other,
        "POST",
        "exams/corrections",
        &random(),
        correction.clone(),
        403,
    )
    .await;
    a.post(&doctor, "exams/corrections", correction).await;
    assert_eq!(
        a.get(&doctor, "exams?visit_id=1").await["data"]["patient"],
        original["data"]["patient"]
    );
    assert_eq!(
        a.get(&doctor, "exams?visit_id=1&revision=1").await,
        original
    );
    assert_eq!(
        a.get(&doctor, "exams?visit_id=1").await["data"]["diagnoses"][0]["name"],
        "Tên mới"
    );
    for sql in [
        "UPDATE v2.exam_snapshots SET reason='x'",
        "DELETE FROM v2.exam_snapshots",
        "TRUNCATE v2.exam_snapshots",
    ] {
        assert!(a.db.batch_execute(sql).await.is_err())
    }
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action='exam.finish' AND visit_id=1")
        .await;
}

#[tokio::test]
async fn k17_exam_draft_reads_live_administrative_data_only_for_active_owner() {
    let a = App::start().await;
    let reception = a.actor("reception").await;
    let doctor = a.actor("doctor").await;
    let other = a.actor("doctor").await;
    a.post(
        &reception,
        "patients",
        json!({"full_name":"Bệnh nhân giả K17"}),
    )
    .await;
    a.send(
        &reception,
        "PATCH",
        "patients/administrative",
        &random(),
        json!({"id":1,"version":0,"patient":{"emergency_name":"Người liên hệ giả K17"}}),
        200,
    )
    .await;
    a.post(&reception, "visits", json!({"patient_id":1})).await;
    a.post(&reception, "queue", json!({"visit_id":1,"version":1}))
        .await;
    a.send(
        &doctor,
        "PATCH",
        "queue",
        "",
        json!({"visit_id":1,"version":2,"status":"in_progress"}),
        200,
    )
    .await;
    a.send(
        &doctor,
        "PATCH",
        "exams",
        "",
        json!({"visit_id":1,"version":0,"content":{"clinical":"Ghi chú giả K17"}}),
        200,
    )
    .await;
    // Seed the two pre-exam states with an assigned owner and a retained draft
    // to prove the read policy; the API needs in_progress to create the draft.
    let path = "exams?visit_id=1";
    for (state, number) in [
        ("registered", None),
        ("waiting", Some(1_i64)),
        ("in_progress", Some(1_i64)),
    ] {
        a.db.execute(
            "UPDATE v2.visits SET status=$1,queue_number=$2 WHERE id=1",
            &[&state, &number],
        )
        .await
        .unwrap();
        let data = a.get(&doctor, path).await;
        assert_eq!(data["state"], "draft");
        assert_eq!(
            data["data"]["patient"]["administrative"]["emergency_name"], "Người liên hệ giả K17",
            "{state}"
        );
        assert_eq!(
            a.send(&other, "GET", path, "", Value::Null, 403).await["code"],
            "FORBIDDEN",
            "{state}"
        );
    }
    // A completed legacy row with a lingering draft must never re-render the
    // live profile; the normal immutable snapshot path is tested separately.
    a.db.execute("UPDATE v2.visits SET status='completed' WHERE id=1", &[])
        .await
        .unwrap();
    assert_eq!(
        a.send(&doctor, "GET", path, "", Value::Null, 403).await["code"],
        "FORBIDDEN"
    );
    a.db.execute("UPDATE v2.visits SET status='in_progress' WHERE id=1", &[])
        .await
        .unwrap();
    a.send(
        &doctor,
        "PATCH",
        "visits",
        "",
        json!({"visit_id":1,"version":3,"status":"cancelled","reason":"Hủy lượt giả K17"}),
        200,
    )
    .await;
    a.check("SELECT EXISTS(SELECT FROM v2.exam_drafts WHERE visit_id=1)")
        .await;
    assert_eq!(
        a.send(&doctor, "GET", path, "", Value::Null, 403).await["code"],
        "FORBIDDEN"
    );
}

#[tokio::test]
async fn icd_dry_run_checks_installed_parents_without_writes_or_audit() {
    let mut a = App::start().await;
    let admin = a.actor("admin").await;
    let s = Session::begin(&mut a.db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_icd("code,name,parent\nFAKE0,Nhóm GIẢ,\n".as_bytes())
        .await
        .unwrap();
    s.commit().await.unwrap();

    let s = Session::begin(&mut a.db, &admin, Permission::Session)
        .await
        .unwrap();
    let report = s
        .stage_icd_csv("code,name,parent\nFAKE1,Chẩn đoán GIẢ,FAKE0\n".as_bytes())
        .await
        .unwrap();
    assert_eq!(report.input_rows, 1);
    assert!(report.issues.is_empty());
    s.rollback().await.unwrap();
    a.check(
        "SELECT (SELECT count(*) FROM v2.icd)=1 AND
            (SELECT count(*) FROM v2.audit_log WHERE action='icd.import')=1",
    )
    .await;

    let s = Session::begin(&mut a.db, &admin, Permission::Session)
        .await
        .unwrap();
    let report = s
        .stage_icd_csv("code,name,parent\nFAKE1,GIẢ,FAKE0\nFAKE2,GIẢ,MISSING\n".as_bytes())
        .await
        .unwrap();
    assert_eq!(report.issues.len(), 1);
    let issue = &report.issues[0];
    assert_eq!(
        (issue.line, issue.column, issue.code),
        (3, "parent", "missing_parent")
    );
    s.rollback().await.unwrap();
    a.check(
        "SELECT (SELECT count(*) FROM v2.icd)=1 AND
            (SELECT count(*) FROM v2.audit_log WHERE action='icd.import')=1",
    )
    .await;
}
