//! Synthetic K13 contract tests through the real router and PostgreSQL.
use super::*;

async fn price(a: &App, manager: &str, version: i64, name: &str, amount: i64) -> i64 {
    a.post(
        manager,
        "billing/prices",
        json!({"version":version,"items":[
            {"code":"KHAM","name":"Khám bệnh","price":amount},
            {"code":"THU","name":name,"price":50}
        ]}),
    )
    .await["version"]
        .as_i64()
        .unwrap()
}

async fn active(a: &App, reception: &str, doctor: &str) -> i64 {
    let patient = a
        .post(
            reception,
            "patients",
            json!({"full_name":"K13 bệnh nhân giả"}),
        )
        .await;
    let visit = a
        .post(reception, "visits", json!({"patient_id":patient["id"]}))
        .await;
    let id = visit["id"].as_i64().unwrap();
    a.post(reception, "queue", json!({"visit_id":id,"version":1}))
        .await;
    a.send(
        doctor,
        "PATCH",
        "queue",
        "",
        json!({"visit_id":id,"version":2,"status":"in_progress"}),
        200,
    )
    .await;
    id
}

async fn finish(a: &App, doctor: &str, id: i64) {
    a.send(
        doctor,
        "PATCH",
        "queue",
        "",
        json!({"visit_id":id,"version":3,"status":"completed"}),
        200,
    )
    .await;
}

async fn bill(a: &App, actor: &str, id: i64) -> Value {
    a.get(actor, &format!("billing?visit_id={id}")).await
}

fn command(b: &Value, fields: Value) -> Value {
    let mut out =
        json!({"visit_id":b["visit_id"],"visit_version":b["visit_version"],"version":b["version"]});
    out.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    out
}

async fn select(a: &App, receptionist: &str, id: i64, prices: i64, codes: &[&str]) -> Value {
    let current = bill(a, receptionist, id).await;
    a.post(
        receptionist,
        "billing/select",
        command(&current, json!({"price_version":prices,"codes":codes})),
    )
    .await;
    bill(a, receptionist, id).await
}

#[tokio::test]
async fn billing_catalog_version_and_no_partial_or_duplicate_payment() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let r2 = a.actor("reception").await;
    let m = a.actor("manager").await;
    let d = a.actor("doctor").await;
    let admin = a.actor("admin").await;
    let initial = a.get(&d, "billing/prices").await;
    assert_eq!(initial["version"], 0);
    let prices = price(&a, &m, 0, "Dịch vụ thử giả A", 200).await;
    let catalog = a.get(&d, "billing/prices").await;
    assert_eq!(catalog["items"][0]["code"], "KHAM");
    assert_eq!(catalog["items"][0]["name"], "Khám bệnh");
    assert!(catalog["effective_at"].is_string());
    assert!(!catalog["created_by"].is_null());
    for forbidden in [&r, &d, &admin] {
        a.send(
            forbidden,
            "POST",
            "billing/prices",
            &random(),
            json!({"version":prices,"items":[]}),
            403,
        )
        .await;
    }
    let id = active(&a, &r, &d).await;
    assert_eq!(
        a.get(&r, "billing?status=pending").await["items"],
        json!([])
    );
    let unfinished = bill(&a, &m, id).await;
    a.send(
        &r,
        "POST",
        "billing/select",
        &random(),
        command(
            &unfinished,
            json!({"price_version":prices,"codes":["KHAM"]}),
        ),
        409,
    )
    .await;
    finish(&a, &d, id).await;
    assert_eq!(
        a.get(&r, "billing?status=pending").await["items"][0]["visit_id"],
        id
    );
    let orig = select(&a, &r, id, prices, &["KHAM", "THU"]).await;
    assert_eq!(orig["total"], 250);
    assert_eq!(orig["status"], "pending");
    let newer = price(&a, &m, prices, "Dịch vụ thử giả B", 500).await;
    assert_ne!(prices, newer);
    let snapshot = bill(&a, &r, id).await;
    assert_eq!(snapshot["price_version"], prices);
    assert_eq!(snapshot["items"], orig["items"]);
    assert_eq!(snapshot["total"], 250);
    let pay = |amount: i64, method: &str, code: Value| {
        command(
            &snapshot,
            json!({"amount":amount,"method":method,"transaction_code":code}),
        )
    };
    for (amount, method, code) in [
        (249, "cash", Value::Null),
        (250, "transfer", json!("  ")),
        (250, "transfer", json!("\u{2060}\u{200e}\u{034f}")),
        (-1, "cash", Value::Null),
        (251, "cash", Value::Null),
    ] {
        a.send(
            &r,
            "POST",
            "billing/pay",
            &random(),
            pay(amount, method, code),
            422,
        )
        .await;
    }
    for forbidden in [&m, &d, &admin] {
        a.send(
            forbidden,
            "POST",
            "billing/pay",
            &random(),
            pay(250, "cash", Value::Null),
            403,
        )
        .await;
    }
    // Hold the real visit row until both independent sessions are waiting on
    // the same lock chain. No sleep and no assumption about the winning actor.
    a.db.batch_execute("BEGIN").await.unwrap();
    a.db.query_one("SELECT id FROM v2.visits WHERE id=$1 FOR UPDATE", &[&id])
        .await
        .unwrap();
    let anchor: i32 =
        a.db.query_one("SELECT pg_backend_pid()", &[])
            .await
            .unwrap()
            .get(0);
    let monitor = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let (k1, k2) = (random(), random());
    let b1 = pay(250, "cash", Value::Null);
    let b2 = b1.clone();
    let (x, y, ()) = tokio::join!(
        call(&a.router, &r, "POST", "billing/pay", &k1, b1),
        call(&a.router, &r2, "POST", "billing/pay", &k2, b2),
        async {
            let result = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let waiters: i64 = monitor
                        .query_one(
                            "WITH RECURSIVE waiting(pid) AS (
                            SELECT $1::int UNION
                            SELECT a.pid FROM pg_stat_activity a JOIN waiting w
                              ON w.pid=ANY(pg_blocking_pids(a.pid))
                            WHERE a.datname=current_database()
                        ) SELECT count(*)-1 FROM waiting",
                            &[&anchor],
                        )
                        .await
                        .unwrap()
                        .get(0);
                    if waiters >= 2 {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await;
            a.db.batch_execute("COMMIT").await.unwrap();
            result.expect("both payment transactions must wait for the locked visit row");
        }
    );
    assert!(matches!((x.0, y.0), (200, 409) | (409, 200)), "{x:?} {y:?}");
    let (winner, key, replay) = if x.0 == 200 {
        (&r, k1, x.1)
    } else {
        (&r2, k2, y.1)
    };
    assert_eq!(
        a.send(
            winner,
            "POST",
            "billing/pay",
            &key,
            pay(250, "cash", Value::Null),
            200
        )
        .await,
        replay
    );
    let paid = bill(&a, &r, id).await;
    assert_eq!(paid["paid"], 250);
    assert_eq!(paid["status"], "paid");
    assert_eq!(paid["method"], "cash");
    assert!(paid["transaction_code"].is_null());
    assert_eq!(
        a.get(&r, "billing?status=pending").await["items"],
        json!([])
    );
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action='billing.pay'")
        .await;
}

#[tokio::test]
async fn billing_adjustments_printing_and_no_charge() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let m = a.actor("manager").await;
    let d = a.actor("doctor").await;
    let prices = price(&a, &m, 0, "Dịch vụ thử giả", 200).await;
    let id = active(&a, &r, &d).await;
    finish(&a, &d, id).await;
    let original = select(&a, &r, id, prices, &["KHAM"]).await;
    let percent = |n, reason: &str| command(&original, json!({"amount":n,"reason":reason}));
    a.send(
        &r,
        "POST",
        "billing/discount",
        &random(),
        percent(40, "Giả giảm"),
        403,
    )
    .await;
    for (n, reason) in [
        (40, "  "),
        (40, "\u{2060}\u{200e}\u{034f}"),
        (201, "Giả vượt"),
        (-1, "Giả âm"),
    ] {
        a.send(
            &m,
            "POST",
            "billing/discount",
            &random(),
            percent(n, reason),
            422,
        )
        .await;
    }
    a.post(&m, "billing/discount", percent(40, "Giả giảm"))
        .await;
    let discounted = bill(&a, &r, id).await;
    assert_eq!(discounted["items"], original["items"]);
    assert_eq!(discounted["total"], 200);
    assert_eq!(discounted["due"], 160);
    a.post(
        &r,
        "billing/pay",
        command(
            &discounted,
            json!({"amount":160,"method":"transfer","transaction_code":"K13-GIA-MA-THU"}),
        ),
    )
    .await;
    let paid = bill(&a, &r, id).await;
    assert_eq!(paid["paid"], 160);
    assert_eq!(paid["print_count"], 0);
    assert_eq!(paid["transaction_code"], "K13-GIA-MA-THU");
    assert!(paid["paid_at"].is_string());
    assert!(paid["collector"].is_string());
    for forbidden in [&d, &m] {
        a.send(
            forbidden,
            "POST",
            "billing/print",
            &random(),
            command(&paid, json!({})),
            403,
        )
        .await;
    }
    let key = random();
    let print_body = command(&paid, json!({}));
    let printed = a
        .send(&r, "POST", "billing/print", &key, print_body.clone(), 200)
        .await;
    assert_eq!(printed["print_count"], 1);
    assert!(printed["printed_at"].is_string());
    a.send(&r, "POST", "billing/print", &key, print_body, 409)
        .await;
    let after_print = bill(&a, &r, id).await;
    let again = a
        .post(&r, "billing/print", command(&after_print, json!({})))
        .await;
    assert_eq!(again["print_count"], 2);
    let current = bill(&a, &m, id).await;
    let reason = |s: &str| command(&current, json!({"reason":s}));
    let refund = |n, code: &str, s: &str| {
        command(
            &current,
            json!({"amount":n,"method":"transfer","transaction_code":code,"reason":s}),
        )
    };
    for operation in ["cancel", "no-charge"] {
        a.send(
            &r,
            "POST",
            &format!("billing/{operation}"),
            &random(),
            reason("Giả"),
            403,
        )
        .await;
    }
    a.send(
        &m,
        "POST",
        "billing/no-charge",
        &random(),
        reason("Giả"),
        409,
    )
    .await;
    a.send(
        &r,
        "POST",
        "billing/refund",
        &random(),
        refund(160, "GIA-HOAN", "Giả hoàn"),
        403,
    )
    .await;
    for (n, code, why) in [(161, "GIA", "Giả"), (160, "  ", "Giả"), (160, "GIA", " ")] {
        a.send(
            &m,
            "POST",
            "billing/refund",
            &random(),
            refund(n, code, why),
            422,
        )
        .await;
    }
    a.post(
        &m,
        "billing/refund",
        refund(160, "K13-GIA-MA-HOAN", "Giả hoàn"),
    )
    .await;
    let refunded = bill(&a, &r, id).await;
    assert_eq!(refunded["status"], "refunded");
    assert_eq!(refunded["paid"], 160);
    assert_eq!(refunded["refund"], 160);
    assert_eq!(refunded["items"], original["items"]);
    a.send(
        &m,
        "POST",
        "billing/refund",
        &random(),
        command(
            &refunded,
            json!({"amount":1,"method":"cash","reason":"Lần hai giả"}),
        ),
        409,
    )
    .await;
    let reprinted = a
        .post(&r, "billing/print", command(&refunded, json!({})))
        .await;
    assert_eq!(reprinted["print_count"], 3);
    assert_eq!(reprinted["status"], "refunded");

    let abandoned = active(&a, &r, &d).await;
    let b = bill(&a, &m, abandoned).await;
    a.send(
        &r,
        "POST",
        "billing/no-charge",
        &random(),
        command(&b, json!({"reason":"Giả bỏ về"})),
        403,
    )
    .await;
    a.send(
        &m,
        "POST",
        "billing/no-charge",
        &random(),
        command(&b, json!({"reason":"  "})),
        422,
    )
    .await;
    a.post(
        &m,
        "billing/no-charge",
        command(&b, json!({"reason":"Giả bỏ về"})),
    )
    .await;
    let b = bill(&a, &m, abandoned).await;
    assert_eq!(b["status"], "no_charge");
    assert_eq!(b["visit_status"], "cancelled");

    let void_id = active(&a, &r, &d).await;
    finish(&a, &d, void_id).await;
    let b = select(&a, &r, void_id, prices, &["KHAM"]).await;
    a.post(
        &r,
        "billing/pay",
        command(&b, json!({"amount":200,"method":"cash"})),
    )
    .await;
    let b = bill(&a, &r, void_id).await;
    a.send(
        &m,
        "POST",
        "billing/cancel",
        &random(),
        command(&b, json!({"reason":" "})),
        422,
    )
    .await;
    a.post(
        &m,
        "billing/cancel",
        command(&b, json!({"reason":"Giả hủy chứng từ"})),
    )
    .await;
    let b = bill(&a, &r, void_id).await;
    assert_eq!(b["status"], "cancelled");
    assert_eq!(b["paid"], 200);
    let copy = a.post(&r, "billing/print", command(&b, json!({}))).await;
    assert_eq!(copy["status"], "cancelled");
    a.check("SELECT count(*)=4 FROM v2.bill_prints").await;
    a.check("SELECT count(*)=1 FROM v2.audit_log a JOIN v2.bill_prints p USING (visit_id,bill_id,print_number)
       WHERE a.action='billing.print' AND a.actor_id=p.actor_id AND p.print_number=1 AND p.status='paid'").await;
    a.check("SELECT count(*)=3 FROM v2.audit_log a JOIN v2.bill_prints p USING (visit_id,bill_id,print_number)
       WHERE a.action='billing.reprint' AND a.actor_id=p.actor_id
         AND ((p.print_number=2 AND p.status='paid') OR (p.print_number=3 AND p.status='refunded')
              OR (p.print_number=1 AND p.status='cancelled'))").await;
    a.check(
        "SELECT count(*)=1 FROM v2.audit_log WHERE action='billing.discount'
       AND visit_id=1 AND bill_id IS NOT NULL AND billing_reason='Giả giảm'
       AND amount_before=200 AND amount_after=160",
    )
    .await;
    a.check("SELECT count(*)=4 FROM v2.audit_log WHERE action IN ('billing.discount','billing.refund','billing.no_charge','billing.cancel')").await;
    a.check("SELECT NOT EXISTS (SELECT FROM v2.audit_log a WHERE to_jsonb(a)::text LIKE '%K13-GIA-MA-%')").await;
    a.check("SELECT NOT EXISTS (SELECT FROM v2.request_receipts r WHERE r.receipt::text LIKE '%K13-GIA-MA-%')").await;
}

#[tokio::test]
async fn billing_exact_bigint_and_overflow_preserve_pending() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let m = a.actor("manager").await;
    let d = a.actor("doctor").await;
    let prices = price(&a, &m, 0, "Dịch vụ thử tràn", i64::MAX).await;
    let id = active(&a, &r, &d).await;
    finish(&a, &d, id).await;
    let before = bill(&a, &r, id).await;
    a.send(
        &r,
        "POST",
        "billing/select",
        &random(),
        command(
            &before,
            json!({"price_version":prices,"codes":["KHAM","THU"]}),
        ),
        422,
    )
    .await;
    assert_eq!(bill(&a, &r, id).await, before);
    let b = select(&a, &r, id, prices, &["KHAM"]).await;
    assert_eq!(b["due"].as_i64(), Some(i64::MAX));
    let invalid = a
        .send(
            &r,
            "POST",
            "billing/pay",
            &random(),
            command(&b, json!({"amount":200.5,"method":"cash"})),
            400,
        )
        .await;
    assert!(invalid["code"].is_string());
    a.post(
        &r,
        "billing/pay",
        command(&b, json!({"amount":i64::MAX,"method":"cash"})),
    )
    .await;
    assert_eq!(bill(&a, &r, id).await["paid"].as_i64(), Some(i64::MAX));
}

#[tokio::test]
async fn billing_receipt_links_exam_and_freezes_patient_and_collector() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let m = a.actor("manager").await;
    let d = a.actor("doctor").await;
    let prices = price(&a, &m, 0, "Dịch vụ giả", 300).await;
    let id = active(&a, &r, &d).await;
    a.db.batch_execute("INSERT INTO v2.icd VALUES ('FAKE00','Chẩn đoán giả','chan doan gia',NULL)")
        .await
        .unwrap();
    a.send(
        &d,
        "PATCH",
        "exams",
        "",
        json!({"visit_id":id,"version":0,"content":{"primary":"FAKE00"}}),
        200,
    )
    .await;
    a.post(
        &d,
        "exams/finish",
        json!({"visit_id":id,"visit_version":3,"version":1}),
    )
    .await;
    let selected = select(&a, &r, id, prices, &["KHAM"]).await;
    assert_eq!(selected["exam_revision"], 1);
    a.post(
        &r,
        "billing/pay",
        command(&selected, json!({"amount":300,"method":"cash"})),
    )
    .await;
    let paid = bill(&a, &r, id).await;
    let original = a.post(&r, "billing/print", command(&paid, json!({}))).await;
    a.db.batch_execute("UPDATE v2.patients SET full_name='Tên giả mới'; UPDATE v2.users SET display_name='Người giả mới' WHERE display_name='Giả lập'").await.unwrap();
    let latest = bill(&a, &r, id).await;
    let copy = a
        .post(&r, "billing/print", command(&latest, json!({})))
        .await;
    assert_eq!(copy["print_count"], 2);
    for name in [
        "full_name",
        "code",
        "patient_id",
        "visit_id",
        "exam_revision",
        "receipt_id",
        "items",
        "collector",
        "paid_at",
        "paid",
        "method",
    ] {
        assert_eq!(original[name], copy[name], "{name}");
    }
    a.check("SELECT EXISTS(SELECT FROM v2.bills b JOIN v2.visits v ON (v.id,v.patient_id)=(b.visit_id,b.patient_id) JOIN v2.exam_snapshots e ON (e.visit_id,e.revision)=(b.visit_id,b.exam_revision))").await;
    for operation in [
        "UPDATE v2.bills SET total=1",
        "DELETE FROM v2.payments",
        "DELETE FROM v2.service_prices",
        "DELETE FROM v2.bill_prints",
    ] {
        assert_eq!(
            a.db.batch_execute(operation)
                .await
                .unwrap_err()
                .code()
                .unwrap()
                .code(),
            "42501"
        );
    }
}

#[tokio::test]
async fn billing_audit_failure_rolls_back_money_and_retry_marker() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let d = a.actor("doctor").await;
    let m = a.actor("manager").await;
    let fake = serde_json::from_str(include_str!("../../src/prices.fake.json")).unwrap();
    let prices = a.post(&m, "billing/prices", fake).await["version"]
        .as_i64()
        .unwrap();
    let id = active(&a, &r, &d).await;
    finish(&a, &d, id).await;
    let original = select(&a, &r, id, prices, &["KHAM"]).await;
    a.db.batch_execute("CREATE TRIGGER fail_k13_pay BEFORE INSERT ON v2.audit_log FOR EACH ROW WHEN (NEW.action='billing.pay') EXECUTE FUNCTION v2.reject_record_change()").await.unwrap();
    let key = random();
    let pay = command(&original, json!({"amount":original["due"],"method":"cash"}));
    a.send(&r, "POST", "billing/pay", &key, pay.clone(), 503)
        .await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.payments) AND NOT EXISTS(SELECT FROM v2.request_receipts WHERE operation='billing.pay')").await;
    assert_eq!(bill(&a, &r, id).await, original);
    a.db.batch_execute("DROP TRIGGER fail_k13_pay ON v2.audit_log")
        .await
        .unwrap();
    a.send(&r, "POST", "billing/pay", &key, pay, 200).await;
    a.check("SELECT (SELECT count(*) FROM v2.payments)=1 AND (SELECT count(*) FROM v2.audit_log WHERE action='billing.pay')=1").await;
}

#[tokio::test]
async fn billing_anomaly_keeps_queue_row_but_hides_amounts() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let m = a.actor("manager").await;
    let d = a.actor("doctor").await;
    let prices = price(&a, &m, 0, "Giá thử", 300).await;
    let id = active(&a, &r, &d).await;
    finish(&a, &d, id).await;
    // Inject a malformed migrated/imported snapshot in the disposable DB.
    // Its header and detail do not match. Never manufacture a revenue number.
    a.db.execute("INSERT INTO v2.bills(visit_id,patient_id,patient_code,patient_name,price_version,version,total,actor_id)
       SELECT v.id,p.id,p.code,p.full_name,$2,1,7,1 FROM v2.visits v JOIN v2.patients p ON p.id=v.patient_id WHERE v.id=$1",
       &[&id,&prices]).await.unwrap();
    let page = a.get(&r, "billing?status=pending").await;
    assert_eq!(page["items"][0]["visit_id"], id);
    let b = bill(&a, &r, id).await;
    assert_eq!(b["status"], "anomaly");
    for name in ["total", "due", "paid", "discount", "refund"] {
        assert!(b[name].is_null());
        assert!(page["items"][0][name].is_null());
    }
    let blocked = a
        .send(
            &r,
            "POST",
            "billing/pay",
            &random(),
            command(&b, json!({"amount":7,"method":"cash"})),
            409,
        )
        .await;
    assert_eq!(blocked["code"], "BILL_CHECK_REQUIRED");
    a.check("SELECT NOT EXISTS(SELECT FROM v2.payments)").await;
}

#[tokio::test]
async fn billing_completed_before_upgrade_is_not_assumed_unpaid() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let d = a.actor("doctor").await;
    let m = a.actor("manager").await;
    let prices = price(&a, &m, 0, "Dịch vụ giả", 300).await;
    let historic = active(&a, &r, &d).await;
    finish(&a, &d, historic).await;
    // The store migration test verifies how the cutoff flag is populated.
    a.db.execute(
        "UPDATE v2.visits SET completed_before_k13=true WHERE id=$1",
        &[&historic],
    )
    .await
    .unwrap();
    let current = active(&a, &r, &d).await;
    finish(&a, &d, current).await;
    let page = a.get(&r, "billing?status=pending").await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["visit_id"], current);
    a.send(
        &r,
        "GET",
        &format!("billing?visit_id={historic}"),
        "",
        Value::Null,
        409,
    )
    .await;
    a.send(&r,"POST","billing/select",&random(),json!({"visit_id":historic,"visit_version":4,"version":0,"price_version":prices,"codes":["KHAM"]}),409).await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.bills)").await;
}

#[path = "transfer.rs"]
mod transfer;

#[path = "settlement.rs"]
mod settlement;

#[tokio::test]
async fn kn2_price_fence_serializes_app_publishers_without_update_grants() {
    let a = App::start().await;
    let first = a.actor("manager").await;
    let second = a.actor("manager").await;
    let book = json!({"version":0,"items":[{"code":"KHAM","name":"Khám bệnh","price":123}]});
    let first_key = random();
    let second_key = random();
    let (left, right) = tokio::join!(
        call(
            &a.router,
            &first,
            "POST",
            "billing/prices",
            &first_key,
            book.clone()
        ),
        call(
            &a.router,
            &second,
            "POST",
            "billing/prices",
            &second_key,
            book
        ),
    );
    assert_eq!(winner(left, right, "STALE_VERSION")["version"], 1);
    a.check("SELECT count(*)=1 FROM v2.price_books").await;
}
