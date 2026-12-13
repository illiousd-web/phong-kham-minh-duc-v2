//! K18: real router + PostgreSQL; synthetic people, indices and amounts only.
use super::*;

const CSV: &str = include_str!("../../../docs/qd1227.fake.csv");
const AVAILABLE: &str = "cls/available";
const ORDERS: &str = "cls/orders";
const VISIT: &str = "cls/orders?visit_id=1";
const PAY: &str = "cls/payments";
const PERFORM: &str = "cls/perform";

fn order() -> Value {
    json!({"visit_id":1,"code":"0000001"})
}

fn payment(id: i64, remaining: i64, amount: i64, transfer: Option<&str>) -> Value {
    let method = if transfer.is_some() {
        "transfer"
    } else {
        "cash"
    };
    json!({"order_id":id,"expected_remaining":remaining,"amount":amount,
           "method":method,"transaction_code":transfer})
}

async fn prices(a: &App, m: &str, version: i64, price: i64) {
    let book = a
        .post(
            m,
            "billing/prices",
            json!({"version":version,"items":[
                {"code":"KHAM","name":"Khám bệnh","price":100},
                {"code":"CLS_0000001","name":"Giá giả A","price":price},
                {"code":"CLS_0000002","name":"Mã chỉ có trong bảng giá giả","price":300}
            ]}),
        )
        .await;
    assert_eq!(book["version"], version + 1);
}

async fn fixture() -> (App, String, String, String) {
    let a = App::start().await;
    // Keep payments, visits and the K16 daily projection on the same VN day.
    a.db.batch_execute(
        "CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz
         LANGUAGE sql STABLE AS $$ SELECT TIMESTAMPTZ '2030-01-01 12:00+07' $$",
    )
    .await
    .unwrap();
    let m = a.actor("manager").await;
    let r = a.actor("reception").await;
    let d = a.actor("doctor").await;
    catalogs::seed(&a, &m, "import-qd1227", CSV).await;
    prices(&a, &m, 0, 200).await;
    a.post(&r, "patients", json!({"full_name":"Bệnh nhân giả K18"}))
        .await;
    a.post(&r, "visits", json!({"patient_id":1})).await;
    a.post(&r, "queue", json!({"visit_id":1,"version":1})).await;
    a.send(
        &d,
        "PATCH",
        "queue",
        "",
        json!({"visit_id":1,"version":2,"status":"in_progress"}),
        200,
    )
    .await;
    (a, m, r, d)
}

async fn reject(a: &App, user: &str, route: &str, body: Value, status: u16, code: &str) {
    assert_eq!(
        a.send(user, "POST", route, &random(), body, status).await["code"],
        code
    );
}

async fn finish(a: &App, d: &str) {
    a.send(
        d,
        "PATCH",
        "queue",
        "",
        json!({"visit_id":1,"version":3,"status":"completed"}),
        200,
    )
    .await;
}

fn service_request(bill: &Value, mut body: Value) -> Value {
    for key in ["visit_id", "visit_version", "version"] {
        body[key] = bill[key].clone();
    }
    body
}

#[tokio::test]
async fn k18_active_catalog_and_price_intersection_order_snapshot_and_no_k13_rebilling() {
    let (a, m, r, d) = fixture().await;
    // The index name comes from K17, not the display label in the price book.
    let offered = a.get(&d, AVAILABLE).await;
    assert_eq!(offered["items"].as_array().unwrap().len(), 1);
    assert_eq!(offered["items"][0]["code"], "0000001");
    assert_eq!(offered["items"][0]["name"], "Chỉ số giả A");
    assert_eq!(offered["items"][0]["price"], 200);
    assert_eq!(a.get(&d, "cls/available?q=chi%20so%20gia").await, offered);
    for code in ["KHAM", "0000002", "CLS_0000001"] {
        reject(
            &a,
            &d,
            ORDERS,
            json!({"visit_id":1,"code":code}),
            422,
            "BILL_SERVICE_INVALID",
        )
        .await;
    }
    for extra in ["price", "total", "patient_id"] {
        let mut body = order();
        body[extra] = json!(1);
        a.send(&d, "POST", ORDERS, &random(), body, 400).await;
    }
    // A live index without a price in the latest book is not orderable.
    a.post(
        &m,
        "billing/prices",
        json!({"version":1,"items":[{"code":"KHAM","name":"Khám bệnh","price":100}]}),
    )
    .await;
    assert_eq!(a.get(&d, AVAILABLE).await["items"], json!([]));
    reject(&a, &d, ORDERS, order(), 422, "BILL_SERVICE_INVALID").await;
    prices(&a, &m, 2, 220).await;
    let key = random();
    let (first, same) = tokio::join!(
        a.send(&d, "POST", ORDERS, &key, order(), 200),
        a.send(&d, "POST", ORDERS, &key, order(), 200)
    );
    assert_eq!(first, same);
    reject(&a, &d, ORDERS, order(), 409, "STALE_VERSION").await;
    let id = first["id"].as_i64().unwrap();
    let snapshot = a.get(&d, VISIT).await;
    let row = &snapshot["items"][0];
    assert_eq!(row["visit_id"], 1);
    assert_eq!(row["id"], id);
    assert_eq!(row["patient_code"], "BN00000001");
    assert_eq!(row["patient_name"], "Bệnh nhân giả K18");
    assert_eq!(row["code"], "0000001");
    assert_eq!(row["name"], "Chỉ số giả A");
    assert_eq!(row["total"], 220);
    assert_eq!(row["paid"], 0);
    assert_eq!(row["remaining"], 220);
    assert_eq!(row["performed"], false);
    prices(&a, &m, 3, 500).await;
    assert_eq!(a.get(&d, AVAILABLE).await["items"][0]["price"], 500);
    let changed = CSV.replace("0000001", "0000003").replace("giả A", "giả C");
    catalogs::seed(&a, &m, "import-qd1227", &changed).await;
    assert_eq!(a.get(&d, AVAILABLE).await["items"], json!([]));
    assert_eq!(a.get(&d, VISIT).await, snapshot);
    assert_eq!(a.send(&d, "POST", ORDERS, &key, order(), 200).await, first);
    assert_eq!(
        a.get(&r, &format!("cls/orders?after={id}")).await["items"],
        json!([])
    );
    finish(&a, &d).await;
    assert_eq!(
        a.send(&d, "GET", VISIT, "", Value::Null, 403).await["code"],
        "FORBIDDEN"
    );
    reject(&a, &d, PERFORM, json!({"order_id":id}), 409, "EXAM_LOCKED").await;
    reject(&a, &d, ORDERS, order(), 409, "EXAM_LOCKED").await;
    let bill = a.get(&r, "billing?visit_id=1").await;
    reject(
        &a,
        &r,
        "billing/select",
        service_request(
            &bill,
            json!({"price_version":4,"codes":["KHAM","CLS_0000001"]}),
        ),
        422,
        "BILL_SERVICE_INVALID",
    )
    .await;
    a.check(
        "SELECT (SELECT count(*) FROM v2.cls_orders)=1
        AND (SELECT count(*) FROM v2.audit_log WHERE action='cls.order')=1
        AND NOT EXISTS(SELECT FROM v2.bills)",
    )
    .await;
}

#[tokio::test]
async fn k18_roles_owner_handoff_and_cancelled_visit() {
    let (a, m, r, d) = fixture().await;
    let other = a.actor("doctor").await;
    let order_id = a.post(&d, ORDERS, order()).await["id"].as_i64().unwrap();
    let perform = json!({"order_id":order_id});
    let pay = payment(order_id, 200, 100, None);
    let mut extra = pay.clone();
    extra["code"] = json!("0000002");
    a.send(&r, "POST", PAY, &random(), extra, 400).await;
    for (actor, route, body) in [
        (&d, ORDERS, order()),
        (&r, PAY, pay.clone()),
        (&d, PERFORM, perform.clone()),
    ] {
        assert_eq!(
            a.send(actor, "POST", route, "", body.clone(), 400).await["code"],
            "IDEMPOTENCY_KEY_REQUIRED"
        );
        let mut urgent = body;
        urgent["urgent"] = json!(true);
        a.send(actor, "POST", route, &random(), urgent, 400).await;
    }
    for role in [
        "lab",
        "nurse",
        "stockkeeper",
        "admin",
        "cashier",
        "ksk",
        "pharmacy",
    ] {
        let u = a.actor(role).await;
        for path in [ORDERS, VISIT, AVAILABLE] {
            a.send(&u, "GET", path, "", Value::Null, 403).await;
        }
        for (route, body) in [
            (ORDERS, order()),
            (PERFORM, perform.clone()),
            (PAY, pay.clone()),
        ] {
            reject(&a, &u, route, body, 403, "FORBIDDEN").await;
        }
    }
    for u in [&m, &r] {
        assert_eq!(a.get(u, ORDERS).await["items"][0]["id"], order_id);
        a.send(u, "GET", AVAILABLE, "", Value::Null, 403).await;
        reject(&a, u, ORDERS, order(), 403, "FORBIDDEN").await;
        reject(&a, u, PERFORM, perform.clone(), 403, "FORBIDDEN").await;
    }
    for u in [&m, &d] {
        reject(&a, u, PAY, pay.clone(), 403, "FORBIDDEN").await;
    }
    a.send(&d, "GET", ORDERS, "", Value::Null, 400).await;
    let next = a.get(&other, "session").await["id"].clone();
    for non_owner in [&other, &d] {
        assert_eq!(
            a.send(non_owner, "GET", VISIT, "", Value::Null, 403).await["code"],
            "khong_phai_chu_luot"
        );
        reject(&a, non_owner, ORDERS, order(), 403, "khong_phai_chu_luot").await;
        reject(
            &a,
            non_owner,
            PERFORM,
            perform.clone(),
            403,
            "khong_phai_chu_luot",
        )
        .await;
        if non_owner == &other {
            a.send(
                &m,
                "POST",
                "visits/transfer",
                "",
                json!({"visit_id":1,"version":3,"doctor_id":next,"reason":"Đổi bác sĩ giả K18"}),
                200,
            )
            .await;
        }
    }
    assert_eq!(a.get(&other, VISIT).await["items"][0]["id"], order_id);
    a.send(
        &m,
        "PATCH",
        "visits",
        "",
        json!({"visit_id":1,"version":4,"status":"cancelled","reason":"Hủy giả K18"}),
        200,
    )
    .await;
    assert_eq!(
        a.send(&other, "GET", VISIT, "", Value::Null, 403).await["code"],
        "FORBIDDEN"
    );
    reject(&a, &r, PAY, pay, 409, "BILL_LOCKED").await;
    a.send(&other, "POST", PERFORM, &random(), perform, 409)
        .await;
    a.send(&other, "POST", ORDERS, &random(), order(), 409)
        .await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.cls_payments) AND NOT EXISTS(SELECT FROM v2.cls_performed)").await;
}

#[tokio::test]
async fn k18_unpaid_performance_partial_receipts_and_global_transfer_code() {
    let (a, m, r, d) = fixture().await;
    let id = a.post(&d, ORDERS, order()).await["id"].as_i64().unwrap();
    let perform = json!({"order_id":id});
    let key = random();
    let done = a
        .send(&d, "POST", PERFORM, &key, perform.clone(), 200)
        .await;
    assert_eq!(
        a.send(&d, "POST", PERFORM, &key, perform.clone(), 200)
            .await,
        done
    );
    a.send(&d, "POST", PERFORM, &random(), perform, 409).await;
    let unpaid = a.get(&r, ORDERS).await;
    assert_eq!(unpaid["items"][0]["performed"], true);
    assert_eq!(unpaid["items"][0]["remaining"], 200);
    for n in [-1, 0, 201, i64::MAX] {
        reject(
            &a,
            &r,
            PAY,
            payment(id, 200, n, None),
            422,
            "BILL_AMOUNT_INVALID",
        )
        .await;
    }
    reject(
        &a,
        &r,
        PAY,
        payment(id, 200, 1, Some("   ")),
        422,
        "BILL_TRANSACTION_REQUIRED",
    )
    .await;
    let partial = payment(id, 200, 50, None);
    let key = random();
    let receipt = a.send(&r, "POST", PAY, &key, partial.clone(), 200).await;
    assert_eq!(receipt["order_id"], id);
    assert_eq!(receipt["remaining"], 150);
    assert_eq!(
        a.send(&r, "POST", PAY, &key, payment(id, 200, 51, None), 409)
            .await["code"],
        "IDEMPOTENCY_CONFLICT"
    );
    reject(&a, &r, PAY, partial.clone(), 409, "STALE_VERSION").await;
    reject(
        &a,
        &r,
        PAY,
        payment(id, 150, 151, None),
        422,
        "BILL_AMOUNT_INVALID",
    )
    .await;
    finish(&a, &d).await;
    let b = a.get(&r, "billing?visit_id=1").await;
    a.post(
        &r,
        "billing/select",
        service_request(&b, json!({"price_version":1,"codes":["KHAM"]})),
    )
    .await;
    let b = a.get(&r, "billing?visit_id=1").await;
    a.post(
        &r,
        "billing/pay",
        service_request(
            &b,
            json!({"amount":100,"method":"transfer","transaction_code":"K18-GIẢ-01"}),
        ),
    )
    .await;
    reject(
        &a,
        &r,
        PAY,
        payment(id, 150, 150, Some("k18_gia 01")),
        409,
        "TRANSFER_CODE_DUPLICATE",
    )
    .await;
    assert_eq!(a.get(&r, ORDERS).await["items"][0]["remaining"], 150);
    let last = a
        .post(&r, PAY, payment(id, 150, 150, Some("K18-GIẢ-02")))
        .await;
    assert_eq!(last["remaining"], 0);
    assert_ne!(last["id"], receipt["id"]);
    assert_eq!(a.send(&r, "POST", PAY, &key, partial, 200).await, receipt);
    let paid = a.get(&m, ORDERS).await;
    assert_eq!(paid["items"].as_array().unwrap().len(), 1);
    assert_eq!(paid["items"][0]["paid"], 200);
    assert_eq!(paid["items"][0]["remaining"], 0);
    assert!(paid["items"][0].get("transaction_code").is_none());
    reject(
        &a,
        &r,
        PAY,
        payment(id, 0, 1, None),
        422,
        "BILL_AMOUNT_INVALID",
    )
    .await;
    let day = a.get(&m, "settlement").await;
    assert_eq!(day["cash"], 50);
    assert_eq!(day["transfer"], 250);
    assert_eq!(day["service_revenue"], 300);
    assert_eq!(day["pending"], 0);
    assert_eq!(day["unmatched"], 2);
    a.check(
        "SELECT (SELECT count(*) FROM v2.cls_performed)=1
        AND (SELECT count(*) FROM v2.audit_log WHERE action='cls.perform')=1
        AND (SELECT count(*) FROM v2.audit_log WHERE action='cls.pay')=2
        AND (SELECT count(*) FROM v2.cls_payments)=2
        AND (SELECT count(*) FROM v2.transfer_references)=2",
    )
    .await;
    for sql in [
        "UPDATE v2.cls_orders SET total=1",
        "DELETE FROM v2.cls_performed",
        "TRUNCATE v2.cls_payments",
    ] {
        assert!(a.db.batch_execute(sql).await.is_err());
    }
}

#[tokio::test]
async fn k18_two_cls_only_cashiers_require_explicit_settlement_assignment() {
    let (a, m, r, d) = fixture().await;
    let other = a.actor("reception").await;
    let id = a.post(&d, ORDERS, order()).await["id"].as_i64().unwrap();
    a.post(&r, PAY, payment(id, 200, 30, None)).await;
    let day = a.get(&r, "settlement").await;
    assert_eq!(day["cash"], 30);
    assert_eq!(day["pending"], 170);
    assert!(day.get("service_revenue").is_none());
    a.send(&other, "GET", "settlement", "", Value::Null, 403)
        .await;
    a.post(&d, PERFORM, json!({"order_id":id})).await;
    a.post(&other, PAY, payment(id, 170, 50, None)).await;
    for actor in [&r, &other] {
        a.send(actor, "GET", "settlement", "", Value::Null, 403)
            .await;
    }
    let review = a.get(&m, "settlement").await;
    assert_eq!(review["service_revenue"], 80);
    assert_eq!(review["pending"], 120);
    a.post(&m,"settlement/assign",json!({
        "day":review["day"],"version":review["version"],"receptionist_id":a.get(&r,"session").await["id"],
        "reason":"Giao quầy giả K18"
    })).await;
    assert_eq!(a.get(&r, "settlement").await["cash"], 80);
    a.send(&other, "GET", "settlement", "", Value::Null, 403)
        .await;
}

// Hold a real PostgreSQL lock until both requests are waiting, including
// transitively via a session/visit lock. No sleep or assumed winning cashier.
async fn release_when_blocked(a: &App, gate: tokio_postgres::Transaction<'_>, pid: i32) {
    let result = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            let n: i64 =
                a.db.query_one(
                    "WITH RECURSIVE waiting(pid) AS (
                 SELECT $1::int UNION
                 SELECT s.pid FROM pg_stat_activity s JOIN waiting w
                 ON w.pid=ANY(pg_blocking_pids(s.pid)) WHERE s.datname=current_database()
                ) SELECT count(*)-1 FROM waiting",
                    &[&pid],
                )
                .await
                .unwrap()
                .get(0);
            if n >= 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    gate.commit().await.unwrap();
    result.expect("both cashiers must wait on the order lock");
}

#[tokio::test]
async fn k18_audit_failure_rolls_back_and_two_cashiers_cannot_collect_one_balance_twice() {
    let (a, _, r, d) = fixture().await;
    let other = a.actor("reception").await;
    let id = a.post(&d, ORDERS, order()).await["id"].as_i64().unwrap();
    a.db.batch_execute(
        "CREATE TRIGGER fail_cls BEFORE INSERT ON v2.audit_log
        FOR EACH ROW WHEN (NEW.action='cls.pay') EXECUTE FUNCTION v2.reject_record_change()",
    )
    .await
    .unwrap();
    let key = random();
    let body = payment(id, 200, 40, Some("K18-GIẢ-03"));
    a.send(&r, "POST", PAY, &key, body.clone(), 503).await;
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.cls_payments)
        AND NOT EXISTS(SELECT FROM v2.transfer_references)
        AND NOT EXISTS(SELECT FROM v2.request_receipts WHERE operation='cls.pay')",
    )
    .await;
    a.db.batch_execute("DROP TRIGGER fail_cls ON v2.audit_log")
        .await
        .unwrap();
    let (x, y) = tokio::join!(
        a.send(&r, "POST", PAY, &key, body.clone(), 200),
        a.send(&r, "POST", PAY, &key, body.clone(), 200)
    );
    assert_eq!(x, y);
    assert_eq!(x["remaining"], 160);
    let mut db = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let gate = db.transaction().await.unwrap();
    let pid = gate
        .query_one(
            "SELECT pg_backend_pid() FROM v2.cls_orders WHERE id=$1 FOR UPDATE",
            &[&id],
        )
        .await
        .unwrap()
        .get(0);
    let (k1, k2) = (random(), random());
    let small = payment(id, 160, 30, None);
    let (x, y, ()) = tokio::join!(
        call(&a.router, &r, "POST", PAY, &k1, small.clone()),
        call(&a.router, &other, "POST", PAY, &k2, small),
        release_when_blocked(&a, gate, pid)
    );
    assert_eq!(winner(x, y, "STALE_VERSION")["remaining"], 130);
    a.check("SELECT count(*)=2 AND sum(amount)=70 FROM v2.cls_payments")
        .await;
    a.check("SELECT count(*)=2 FROM v2.audit_log WHERE action='cls.pay'")
        .await;
}
