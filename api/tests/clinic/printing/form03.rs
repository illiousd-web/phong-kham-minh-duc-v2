//! K26: real router + disposable PostgreSQL; ALL persons and names are fake.
use super::*;

const KIND: &str = "ksk_form03";
const ISSUE: &str = "printing/issue";
const WARNING: &str = "[CẦN ĐỐI CHIẾU] — bản tạm, chưa phải mẫu pháp lý đã duyệt";

async fn setup(a: &App, actor: &str) -> (i64, i64) {
    let batch = group_exam::admitted(a, actor, 100).await;
    let r =
        a.db.query_one(
            "SELECT id,visit_id FROM v2.ksk_members WHERE batch_id=$1 AND member_code='GIA01'",
            &[&batch],
        )
        .await
        .unwrap();
    a.db.batch_execute(
        "INSERT INTO v2.clinic_profile(version,name,reason,actor_id)
         VALUES(1,'Cơ sở GIẢ K26','Thiết lập GIẢ',1)",
    )
    .await
    .unwrap();
    (r.get(0), r.get(1))
}

async fn add_fake(a: &App, actor: &str, suffix: i64, name: &str) -> i64 {
    let id = a.db.query_one("INSERT INTO v2.ksk_members(batch_id,member_code,full_name,search_name,birth_date,amount)
      SELECT id,$1,$2,$1,'2000-02-29',amount FROM v2.ksk_batches RETURNING id",
      &[&format!("GIA{suffix}"),&name]).await.unwrap().get(0);
    a.post(
        actor,
        "group-exam/command",
        json!({"action":"admit","member_id":id}),
    )
    .await;
    id
}

fn inspect_set(v: &Value) -> (String, &str) {
    assert_eq!(v["paper"], "A4");
    let code = v["form03_set_code"].as_str().unwrap();
    assert_eq!(code.len(), 32);
    assert!(code.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F')));
    let text = text_from_pdf(v);
    let mut tail = text.as_str();
    let label = format!("Mã bộ: {code}");
    for page in 1..=4 {
        let end = format!(
            "Trang {page}/4 · A4
"
        );
        let (stream, rest) = tail.split_once(&end).expect("next A4 page");
        assert_eq!(stream.matches("Mã bộ:").count(), 1);
        assert_eq!(stream.matches(&label).count(), 1);
        assert_eq!(stream.matches(WARNING).count(), 1);
        tail = rest;
    }
    assert!(tail.is_empty());
    (text, code)
}

fn inspect(v: &Value) -> String {
    assert_eq!(v["paper"], "A4");
    let (text, _) = inspect_set(v);
    // The verified opaque hex code may coincidentally contain strings
    // such as CCCD or a run of digits. Check all other rendered text.
    let non_code: String = text
        .lines()
        .filter(|line| !line.starts_with("Mã bộ: "))
        .collect::<Vec<_>>()
        .join("\n");
    for part in [
        "MẪU 03",
        "Họ và tên: Người GIẢ Một",
        "29/02/2000",
        "Đơn vị tổ chức: Đơn vị giả",
        "Cơ sở khám: Cơ sở GIẢ K26",
        "TIỀN SỬ",
        "THỂ LỰC",
        "KHÁM LÂM SÀNG",
        "CẬN LÂM SÀNG",
        "KẾT LUẬN",
        "Người kết luận (ký tay và ghi họ tên)",
        "Con dấu: [CẦN ĐỐI CHIẾU]",
        "Trang 4/4 · A4",
    ] {
        assert!(text.contains(part), "Thiếu {part}");
    }
    assert_eq!(
        non_code
            .lines()
            .filter(|l| l.contains("CCCD"))
            .collect::<Vec<_>>(),
        ["CCCD (ghi tay)"]
    );
    let bytes = STANDARD.decode(v["data_base64"].as_str().unwrap()).unwrap();
    let pdf = String::from_utf8_lossy(&bytes);
    // 12 blank 24x26 point rectangles, no interactive identifiers or signature objects.
    assert_eq!(pdf.matches(" 24 26 re").count(), 12);
    assert!(!pdf.contains("/AcroForm") && !pdf.contains("/Sig "));
    for forbidden in [
        "GIẢ HAI",
        "GIA01",
        "0000000",
        "example.invalid",
        "đồng",
        "012345678901",
    ] {
        assert!(
            !non_code.contains(forbidden),
            "Unexpected print data: {forbidden}"
        );
    }
    text
}

#[tokio::test]
async fn k26_admitted_member_a4_preview_issue_reprint_frozen_and_audited() {
    let a = App::start().await;
    let u = a.actor("ksk").await;
    let manager = a.actor("manager").await;
    let (member, visit) = setup(&a, &u).await;
    let url = path(KIND, member);
    let preview = a.get(&u, &url).await;
    assert_eq!(preview["print_count"], 0);
    assert!(inspect(&preview).contains("XEM TRƯỚC"));
    save_evidence(&preview, "K26-Mau03-GIA-xem-truoc");
    a.check("SELECT NOT EXISTS(SELECT FROM v2.document_prints)")
        .await;
    let mut req = issue(KIND, member, &preview);
    req["paper"] = json!("A4");
    let (left, right) = tokio::join!(
        call(&a.router, &u, "POST", ISSUE, "", req.clone()),
        call(&a.router, &u, "POST", ISSUE, "", req)
    );
    let first = winner(left, right, "PRINT_CHANGED");
    assert_eq!(first["print_count"], 1);
    assert!(!inspect(&first).contains("BẢN IN LẠI"));
    save_evidence(&first, "K26-Mau03-GIA-cap-dau");

    a.db.batch_execute("UPDATE v2.ksk_companies SET name='Tên mới GIẢ';
        INSERT INTO v2.clinic_profile(version,name,reason,actor_id) VALUES(2,'Cơ sở đổi GIẢ','Thử GIẢ',1)").await.unwrap();
    let preview = a.get(&manager, &url).await;
    let again = a.post(&manager, ISSUE, issue(KIND, member, &preview)).await;
    assert_eq!(again["print_count"], 2);
    assert_eq!(inspect(&again).matches("BẢN IN LẠI").count(), 4);
    save_evidence(&again, "K26-Mau03-GIA-in-lai");
    a.check(&format!("SELECT count(*)=2 AND count(DISTINCT d.actor_id)=2 AND
        bool_and(d.visit_id={visit} AND a.visit_id=d.visit_id AND d.document_id={member}
         AND d.paper='A4' AND d.actor_id=a.actor_id AND d.snapshot->>'provisional_ksk'='true'
         AND (d.snapshot-'form03_set_code')::text NOT ILIKE '%cccd%' AND a.action=CASE WHEN d.print_number=1 THEN 'print.issue' ELSE 'print.reissue' END)
        FROM v2.document_prints d JOIN v2.audit_log a ON a.document_print_id=d.id WHERE d.kind='ksk_form03'")).await;
    a.db.execute(
        "UPDATE v2.visits SET status='cancelled' WHERE id=$1",
        &[&visit],
    )
    .await
    .unwrap();
    let preview = a.get(&manager, &url).await;
    let cancelled = a.post(&manager, ISSUE, issue(KIND, member, &preview)).await;
    let out = inspect(&cancelled);
    assert_eq!(out.matches("LƯỢT ĐÃ HỦY").count(), 4);
    assert_eq!(out.matches("BẢN IN LẠI").count(), 4);
    save_evidence(&cancelled, "K26-Mau03-GIA-in-lai-da-huy");
}

#[tokio::test]
async fn k26_unauthorized_wrong_paper_unknown_identifiers_cancelled_first_issue_leave_no_copy() {
    let a = App::start().await;
    let u = a.actor("manager").await;
    let (member, visit) = setup(&a, &u).await;
    let url = path(KIND, member);
    let p = a.get(&u, &url).await;
    let req = issue(KIND, member, &p);
    for role in ["reception", "cashier", "doctor", "admin", "pharmacy"] {
        let actor = a.actor(role).await;
        a.send(&actor, "GET", &url, "", Value::Null, 403).await;
        a.send(&actor, "POST", ISSUE, "", req.clone(), 403).await;
    }
    for paper in ["A5", "F4", "A3"] {
        a.send(
            &u,
            "GET",
            &format!("{url}&paper={paper}"),
            "",
            Value::Null,
            400,
        )
        .await;
        let mut bad = req.clone();
        bad["paper"] = json!(paper);
        a.send(&u, "POST", ISSUE, "", bad, 400).await;
    }
    for field in [
        "cccd",
        "identity_number",
        "signature",
        "form03_set_code",
        "pages",
        "visit_id",
        "patient_id",
        "q",
    ] {
        let fake = "0".repeat(12);
        let mut bad = req.clone();
        bad[field] = json!(fake);
        let err = a.send(&u, "POST", ISSUE, "", bad, 400).await;
        assert!(!err.to_string().contains(&fake));
        let err = a
            .send(
                &u,
                "GET",
                &format!("{url}&{field}={fake}"),
                "",
                Value::Null,
                400,
            )
            .await;
        assert!(!err.to_string().contains(&fake));
    }
    a.db.execute("UPDATE v2.ksk_companies SET name=repeat('0',12)", &[])
        .await
        .unwrap();
    assert_eq!(
        a.send(&u, "GET", &url, "", Value::Null, 409).await["code"],
        "KSK_FORM03_SOURCE"
    );
    a.db.execute(
        "UPDATE v2.visits SET status='cancelled' WHERE id=$1",
        &[&visit],
    )
    .await
    .unwrap();
    assert_eq!(
        a.send(&u, "GET", &url, "", Value::Null, 409).await["code"],
        "PRINT_NOT_READY"
    );
    assert_eq!(
        a.send(&u, "POST", ISSUE, "", req, 409).await["code"],
        "PRINT_NOT_READY"
    );
    a.check("SELECT NOT EXISTS(SELECT FROM v2.document_prints) AND NOT EXISTS(
        SELECT FROM v2.audit_log a WHERE a.document_print_id IS NOT NULL OR to_jsonb(a)::text LIKE '%000000000000%')").await;
}

#[tokio::test]
async fn k26_pending_missing_birth_and_vietnam_visit_date_age_boundary() {
    let a = App::start().await;
    let u = a.actor("ksk").await;
    let (member, visit) = setup(&a, &u).await;
    let row =
        a.db.query_one(
            "SELECT id FROM v2.ksk_members WHERE member_code='GIA02'",
            &[],
        )
        .await
        .unwrap();
    let err = a
        .send(&u, "GET", &path(KIND, row.get(0)), "", Value::Null, 409)
        .await;
    assert_eq!(err["code"], "KSK_FORM03_AGE");
    a.db.batch_execute(
        "INSERT INTO v2.ksk_members(batch_id,member_code,full_name,search_name,amount)
        SELECT id,'GIA03','Người GIẢ Ba','nguoi gia ba',amount FROM v2.ksk_batches",
    )
    .await
    .unwrap();
    let row =
        a.db.query_one(
            "SELECT id FROM v2.ksk_members WHERE member_code='GIA03'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        a.send(&u, "GET", &path(KIND, row.get(0)), "", Value::Null, 409)
            .await["code"],
        "PRINT_NOT_READY"
    );
    let url = path(KIND, member);
    // 29/02/2000 -> not yet 18 at 23:59:59 VN on 28/02/2018. Next day is 01/03.
    a.db.execute(
        "UPDATE v2.visits SET registered_at='2018-02-28 16:59:59+00' WHERE id=$1",
        &[&visit],
    )
    .await
    .unwrap();
    assert_eq!(
        a.send(&u, "GET", &url, "", Value::Null, 409).await["code"],
        "KSK_FORM03_AGE"
    );
    a.db.execute(
        "UPDATE v2.visits SET registered_at='2018-02-28 17:00:00+00' WHERE id=$1",
        &[&visit],
    )
    .await
    .unwrap();
    let preview = a.get(&u, &url).await;
    let text = inspect(&preview);
    assert!(text.contains("Tuổi: 18") && text.contains("01/03/2018"));
    a.check("SELECT NOT EXISTS(SELECT FROM v2.document_prints)")
        .await;
}

#[tokio::test]
async fn k26_bad_print_name_rejected_before_reserving_an_issue_number() {
    let a = App::start().await;
    let u = a.actor("ksk").await;
    let (member, _) = setup(&a, &u).await;
    let prior_preview = a.get(&u, &path(KIND, member)).await;
    // 例 used to fall back to '?'; a zero-width space used to disappear.
    for (suffix, invalid) in [
        (3, "Người GIẢ 例"),
        (4, "Người GIẢ\u{200b} Bốn"),
        (5, "Người GIẢ\u{00ad} Năm"),
        (6, "Người GIẢ ﬃ"),
    ] {
        let id = add_fake(&a, &u, suffix, invalid).await;
        let url = path(KIND, id);
        let req = issue(KIND, id, &prior_preview);
        for (method, route, body) in [("GET", url.as_str(), Value::Null), ("POST", ISSUE, req)] {
            let error = a.send(&u, method, route, "", body, 409).await;
            assert_eq!(error["code"], "KSK_FORM03_PRINT_TEXT");
            assert!(error.get("data_base64").is_none());
            assert!(!error.to_string().contains(invalid));
        }
        a.check(
            "SELECT NOT EXISTS(SELECT FROM v2.document_prints)
          AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action IN ('print.issue','print.reissue'))
          AND NOT (SELECT is_called FROM v2.document_prints_id_seq)",
        )
        .await;
    }
    // Decomposed Vietnamese is equivalent to NFC and must not lose its accent.
    let id = add_fake(&a, &u, 7, "Người GIẢ Bảy?").await;
    let preview = a.get(&u, &path(KIND, id)).await;
    let first = a.post(&u, ISSUE, issue(KIND, id, &preview)).await;
    assert_eq!(first["print_count"], 1);
    let text = text_from_pdf(&first);
    assert_eq!(first["paper"], "A4");
    assert_eq!(text.matches(WARNING).count(), 4);
    assert!(text.contains("Họ và tên: Người GIẢ Bảy?"));
    a.check("SELECT count(*)=1 AND min(id)=1 FROM v2.document_prints")
        .await;
}

#[tokio::test]
async fn k26_frozen_bad_name_cannot_be_reprinted_using_current_source() {
    let a = App::start().await;
    let u = a.actor("manager").await;
    let (member, visit) = setup(&a, &u).await;
    let url = path(KIND, member);
    let preview = a.get(&u, &url).await;
    let snapshot = json!({"title":"MẪU 03", "lines":["Họ và tên: Người GIẢ 例"],
        "visit_cancelled":false,"self_approved":false,"appointment_cancelled":false,"provisional_ksk":true});
    a.db.execute("INSERT INTO v2.document_prints(kind,document_id,visit_id,revision,print_number,actor_id,snapshot,paper)
      VALUES('ksk_form03',$1,$2,$3,1,1,$4,'A4')", &[&member,&visit,&format!("k26-v1/{visit}"),&snapshot]).await.unwrap();
    let mut req = issue(KIND, member, &preview);
    req["expected_count"] = json!(1);
    req["reprint"] = json!(true);
    for cancelled in [false, true] {
        if cancelled {
            a.db.execute(
                "UPDATE v2.visits SET status='cancelled' WHERE id=$1",
                &[&visit],
            )
            .await
            .unwrap();
        }
        for (method, route, body) in [
            ("GET", url.as_str(), Value::Null),
            ("POST", ISSUE, req.clone()),
        ] {
            let error = a.send(&u, method, route, "", body, 409).await;
            assert_eq!(error["code"], "KSK_FORM03_PRINT_TEXT");
            assert!(error.get("data_base64").is_none());
        }
    }
    a.check(
        "SELECT (SELECT count(*)=1 FROM v2.document_prints)
      AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action IN ('print.issue','print.reissue'))
      AND (SELECT last_value=1 FROM v2.document_prints_id_seq)",
    )
    .await;
}

#[tokio::test]
async fn k26_two_fake_members_get_four_ordered_pages_and_distinct_preview_issue_reprint_codes() {
    let a = App::start().await;
    let u = a.actor("ksk").await;
    let (member_a, _) = setup(&a, &u).await;
    let member_b = add_fake(&a, &u, 3, "Người GIẢ Khác").await;
    let url_a = path(KIND, member_a);
    let url_b = path(KIND, member_b);
    let (p_a, p_b) = tokio::join!(a.get(&u, &url_a), a.get(&u, &url_b));
    let foreign_req = issue(KIND, member_b, &p_a);
    let e = a.send(&u, "POST", ISSUE, "", foreign_req, 409).await;
    assert_eq!(e["code"], "PRINT_CHANGED");
    assert!(e.get("data_base64").is_none());

    // Force the actual prepared-render failure at the authorized transaction
    // boundary (the renderer test supplies genuine foreign page streams).
    let target = serde_json::from_value(json!({"kind":KIND, "id":member_a})).unwrap();
    let command = serde_json::from_value(issue(KIND, member_a, &p_a)).unwrap();
    let mut db = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let session = store::auth::Session::begin(&mut db, &u, store::auth::Permission::GroupAdmin)
        .await
        .unwrap();
    let failure = session
        .document_print(
            target,
            Some(command),
            |_| Ok(()),
            |_, _, _, _, _| Err::<(), _>(store::auth::Error::Print("KSK_FORM03_PAGE_SET")),
        )
        .await;
    assert!(matches!(
        failure,
        Err(store::auth::Error::Print("KSK_FORM03_PAGE_SET"))
    ));
    // Even COMMIT here cannot record an issue or consume a sequence number.
    session.commit().await.unwrap();
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.document_prints)
          AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action IN ('print.issue','print.reissue'))
          AND NOT (SELECT is_called FROM v2.document_prints_id_seq)",
    )
    .await;

    let (first_a, first_b) = tokio::join!(
        a.post(&u, ISSUE, issue(KIND, member_a, &p_a)),
        a.post(&u, ISSUE, issue(KIND, member_b, &p_b))
    );
    let re_preview = a.get(&u, &url_a).await;
    let repeat_a = a.post(&u, ISSUE, issue(KIND, member_a, &re_preview)).await;
    let mut codes = std::collections::HashSet::new();
    for (v, own, foreign) in [
        (&p_a, "Người GIẢ Một", "Người GIẢ Khác"),
        (&p_b, "Người GIẢ Khác", "Người GIẢ Một"),
        (&first_a, "Người GIẢ Một", "Người GIẢ Khác"),
        (&first_b, "Người GIẢ Khác", "Người GIẢ Một"),
        (&re_preview, "Người GIẢ Một", "Người GIẢ Khác"),
        (&repeat_a, "Người GIẢ Một", "Người GIẢ Khác"),
    ] {
        let (text, code) = inspect_set(v);
        assert!(codes.insert(code));
        assert!(text.split_once("Trang 1/4").unwrap().0.contains(own));
        assert!(!text.split_once("Trang 1/4").unwrap().1.contains(own));
        assert!(!text.contains(foreign));
    }
    let rows =
        a.db.query(
            "SELECT document_id,print_number,snapshot->>'form03_set_code'
        FROM v2.document_prints ORDER BY document_id, print_number",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(rows.len(), 3);
    for (row, (member, num, packet)) in rows.iter().zip([
        (member_a, 1_i64, &first_a),
        (member_a, 2, &repeat_a),
        (member_b, 1, &first_b),
    ]) {
        assert_eq!(row.get::<_, i64>(0), member);
        assert_eq!(row.get::<_, i64>(1), num);
        assert_eq!(
            row.get::<_, &str>(2),
            packet["form03_set_code"].as_str().unwrap()
        );
    }
    a.check("SELECT count(*)=3 FROM v2.audit_log WHERE action IN ('print.issue','print.reissue')")
        .await;
}
