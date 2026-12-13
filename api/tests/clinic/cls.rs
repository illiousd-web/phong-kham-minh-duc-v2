//! K18: real router + PostgreSQL; synthetic people, indices and amounts only.
use super::*;

const CSV: &str = include_str!("../../../docs/qd1227.fake.csv");
const AVAILABLE: &str = "cls/available";
const ORDERS: &str = "cls/orders";
const VISIT: &str = "cls/orders?visit_id=1";
const PAY: &str = "cls/payments";
const PERFORM: &str = "cls/perform";
const ADJUST: &str = "cls/adjustments";
const DECIDE: &str = "cls/adjustments/decide";

fn request(id: i64, kind: &str) -> Value {
    json!({"order_id":id,"kind":kind,"reason":"Lý do giả K18"})
}

fn approval(request: &Value) -> Value {
    json!({"request_id":request["id"],"decision":"approve"})
}

pub(super) async fn second_order(a: &App, manager: &str, doctor: &str) -> i64 {
    let csv = format!(
        "{}\nNhóm GIẢ,2,0000002,Chỉ số giả B,FAKE_B.2,Kỹ thuật GIẢ B,FAKE-B,Tên GIẢ B,Thành phần GIẢ B,,,,,\n",
        CSV.trim_end()
    );
    catalogs::seed(a, manager, "import-qd1227", &csv).await;
    a.post(doctor, ORDERS, json!({"visit_id":1,"code":"0000002"}))
        .await["id"]
        .as_i64()
        .unwrap()
}

async fn current(a: &App, actor: &str, id: i64) -> Value {
    let rows = a.get(actor, VISIT).await;
    rows["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap()
        .clone()
}

async fn history(a: &App, actor: &str, id: i64) -> Vec<Value> {
    a.get(actor, &format!("{ADJUST}?order_id={id}")).await["items"]
        .as_array()
        .unwrap()
        .clone()
}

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

pub(super) async fn fixture() -> (App, String, String, String) {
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
    assert_eq!(row["due"], 220);
    assert_eq!(row["status"], "open");
    assert_eq!(row["refunded"], 0);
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
    let pay = payment(order_id, 200, 200, None);
    let adjust = request(order_id, "no_charge");
    let decide = json!({"request_id":1,"decision":"approve"});
    let log = format!("{ADJUST}?order_id={order_id}");
    let mut extra = pay.clone();
    extra["code"] = json!("0000002");
    a.send(&r, "POST", PAY, &random(), extra, 400).await;
    for (actor, route, body) in [
        (&d, ORDERS, order()),
        (&r, PAY, pay.clone()),
        (&d, PERFORM, perform.clone()),
        (&r, ADJUST, adjust.clone()),
        (&m, DECIDE, decide.clone()),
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
        for path in [ORDERS, VISIT, AVAILABLE, &log] {
            a.send(&u, "GET", path, "", Value::Null, 403).await;
        }
        for (route, body) in [
            (ORDERS, order()),
            (PERFORM, perform.clone()),
            (PAY, pay.clone()),
            (ADJUST, adjust.clone()),
            (DECIDE, decide.clone()),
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
        a.send(non_owner, "GET", &log, "", Value::Null, 403).await;
        reject(
            &a,
            non_owner,
            ADJUST,
            adjust.clone(),
            403,
            "khong_phai_chu_luot",
        )
        .await;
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
    a.send(&other, "GET", &log, "", Value::Null, 403).await;
    a.send(&other, "POST", ADJUST, &random(), adjust, 403).await;
    a.send(&other, "POST", PERFORM, &random(), perform, 409)
        .await;
    a.send(&other, "POST", ORDERS, &random(), order(), 409)
        .await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.cls_payments) AND NOT EXISTS(SELECT FROM v2.cls_performed)").await;
}

#[tokio::test]
async fn k18_unpaid_performance_full_collection_only_and_global_transfer_code() {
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
    for n in [1, 199, 201, i64::MAX] {
        reject(
            &a,
            &r,
            PAY,
            payment(id, 200, n, None),
            422,
            "BILL_FULL_AMOUNT_REQUIRED",
        )
        .await;
    }
    for n in [-1, 0] {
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
        payment(id, 200, 200, Some("   ")),
        422,
        "BILL_TRANSACTION_REQUIRED",
    )
    .await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.cls_payments) AND NOT EXISTS(SELECT FROM v2.request_receipts WHERE operation='cls.pay')").await;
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
        payment(id, 200, 200, Some("k18_gia 01")),
        409,
        "TRANSFER_CODE_DUPLICATE",
    )
    .await;
    assert_eq!(a.get(&r, ORDERS).await["items"][0]["remaining"], 200);
    let pay = payment(id, 200, 200, Some("K18-GIẢ-02"));
    let key = random();
    let (x, y) = tokio::join!(
        a.send(&r, "POST", PAY, &key, pay.clone(), 200),
        a.send(&r, "POST", PAY, &key, pay.clone(), 200)
    );
    assert_eq!(x, y);
    assert_eq!(x["order_id"], id);
    assert_eq!(x["remaining"], 0);
    assert_eq!(a.send(&r, "POST", PAY, &key, pay.clone(), 200).await, x);
    assert_eq!(
        a.send(&r, "POST", PAY, &key, payment(id, 200, 200, None), 409)
            .await["code"],
        "IDEMPOTENCY_CONFLICT"
    );
    reject(&a, &r, PAY, pay, 409, "STALE_VERSION").await;
    let paid = a.get(&m, ORDERS).await;
    assert_eq!(paid["items"].as_array().unwrap().len(), 1);
    assert_eq!(paid["items"][0]["paid"], 200);
    assert_eq!(paid["items"][0]["remaining"], 0);
    assert!(paid["items"][0].get("transaction_code").is_none());
    assert_eq!(paid["items"][0]["status"], "paid");
    let day = a.get(&m, "settlement").await;
    assert_eq!(day["cash"], 0);
    assert_eq!(day["transfer"], 300);
    assert_eq!(day["service_revenue"], 300);
    assert_eq!(day["pending"], 0);
    assert_eq!(day["unmatched"], 2);
    a.check(
        "SELECT (SELECT count(*) FROM v2.cls_performed)=1
        AND (SELECT count(*) FROM v2.audit_log WHERE action='cls.perform')=1
        AND (SELECT count(*) FROM v2.audit_log WHERE action='cls.pay')=1
        AND (SELECT count(*) FROM v2.cls_payments)=1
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
    let second = second_order(&a, &m, &d).await;
    assert_ne!(second, id);
    let page = a.get(&d, "cls/orders?visit_id=1&limit=1").await;
    assert_eq!(page["next"], id);
    assert_eq!(
        a.get(&d, &format!("{VISIT}&after={id}")).await["items"][0]["id"],
        second
    );
    a.post(&r, PAY, payment(id, 200, 200, None)).await;
    assert_eq!(current(&a, &r, second).await["remaining"], 300);
    let day = a.get(&r, "settlement").await;
    assert_eq!(day["cash"], 200);
    assert_eq!(day["pending"], 300);
    assert!(day.get("service_revenue").is_none());
    a.send(&other, "GET", "settlement", "", Value::Null, 403)
        .await;
    a.post(&d, PERFORM, json!({"order_id":id})).await;
    a.post(&other, PAY, payment(second, 300, 300, None)).await;
    for actor in [&r, &other] {
        a.send(actor, "GET", "settlement", "", Value::Null, 403)
            .await;
    }
    let review = a.get(&m, "settlement").await;
    assert_eq!(review["service_revenue"], 500);
    assert_eq!(review["pending"], 0);
    a.post(&m,"settlement/assign",json!({
        "day":review["day"],"version":review["version"],"receptionist_id":a.get(&r,"session").await["id"],
        "reason":"Giao quầy giả K18"
    })).await;
    assert_eq!(a.get(&r, "settlement").await["cash"], 500);
    a.send(&other, "GET", "settlement", "", Value::Null, 403)
        .await;
}

fn discount(id: i64, amount: i64) -> Value {
    let mut body = request(id, "discount");
    body["amount"] = json!(amount);
    body
}

fn refund(id: i64, amount: i64, code: Option<&str>) -> Value {
    let mut body = request(id, "refund");
    body["amount"] = json!(amount);
    body["method"] = json!(if code.is_some() { "transfer" } else { "cash" });
    body["transaction_code"] = json!(code);
    body
}

fn refusal(proposal: &Value) -> Value {
    json!({"request_id":proposal["id"],"decision":"reject","reason":"Từ chối giả K18"})
}

#[tokio::test]
async fn k18_discount_requires_a_separate_manager_decision_and_full_repriced_payment() {
    let (a, m, r, d) = fixture().await;
    let id = a.post(&d, ORDERS, order()).await["id"].as_i64().unwrap();
    for amount in [-1, 0, 200, 201, i64::MAX] {
        reject(
            &a,
            &r,
            ADJUST,
            discount(id, amount),
            422,
            "BILL_AMOUNT_INVALID",
        )
        .await;
    }
    for kind in ["discount", "cancel", "no_charge", "refund"] {
        for body in [
            json!({"order_id":id,"kind":kind}),
            json!({"order_id":id,"kind":kind,"reason":"   "}),
        ] {
            reject(&a, &r, ADJUST, body, 422, "BILL_REASON_REQUIRED").await;
        }
    }
    let body = discount(id, 50);
    let key = random();
    let proposed = a.send(&r, "POST", ADJUST, &key, body.clone(), 200).await;
    assert_eq!(
        a.send(&r, "POST", ADJUST, &key, body.clone(), 200).await,
        proposed
    );
    assert_eq!(
        a.send(&r, "POST", ADJUST, &key, discount(id, 40), 409)
            .await["code"],
        "IDEMPOTENCY_CONFLICT"
    );
    reject(&a, &d, ADJUST, body.clone(), 409, "STALE_VERSION").await;
    for user in [&d, &r] {
        for decision in [approval(&proposed), refusal(&proposed)] {
            reject(&a, user, DECIDE, decision, 403, "FORBIDDEN").await;
        }
    }
    let pending = current(&a, &m, id).await;
    assert_eq!(pending["pending_adjustment"]["id"], proposed["id"]);
    assert_eq!(pending["due"], 200);
    assert_eq!(pending["remaining"], 200);
    let log = history(&a, &d, id).await;
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["requester_id"], a.get(&r, "session").await["id"]);
    assert_eq!(log[0]["reason"], body["reason"]);
    assert_eq!(log[0]["before"], 200);
    assert_eq!(log[0]["after"], 150);
    assert!(log[0]["requested_at"].is_string() && log[0]["decision"].is_null());
    reject(
        &a,
        &m,
        DECIDE,
        json!({"request_id":proposed["id"],"decision":"reject"}),
        422,
        "BILL_REASON_REQUIRED",
    )
    .await;
    let no = refusal(&proposed);
    let key = random();
    let decision = a.send(&m, "POST", DECIDE, &key, no.clone(), 200).await;
    assert_eq!(decision["decision"], "reject");
    assert_eq!(a.send(&m, "POST", DECIDE, &key, no, 200).await, decision);
    reject(&a, &m, DECIDE, approval(&proposed), 409, "STALE_VERSION").await;
    let log = history(&a, &r, id).await;
    assert_eq!(log[0]["decision_reason"], "Từ chối giả K18");
    assert_eq!(log[0]["decider_id"], a.get(&m, "session").await["id"]);
    assert!(log[0]["decided_at"].is_string());
    let open = current(&a, &r, id).await;
    assert_eq!(open["remaining"], 200);
    assert!(open["pending_adjustment"].is_null());
    // Even a manager's own request cannot implicitly approve its price.
    let request = a.post(&m, ADJUST, body).await;
    assert_eq!(current(&a, &r, id).await["remaining"], 200);
    let yes = approval(&request);
    let key = random();
    let outcome = a.send(&m, "POST", DECIDE, &key, yes.clone(), 200).await;
    assert_eq!(outcome["decision"], "approve");
    assert_eq!(
        a.send(&m, "POST", DECIDE, &key, yes.clone(), 200).await,
        outcome
    );
    reject(&a, &m, DECIDE, yes, 409, "STALE_VERSION").await;
    let reduced = current(&a, &r, id).await;
    assert_eq!(reduced["total"], 200);
    assert_eq!(reduced["due"], 150);
    assert_eq!(reduced["remaining"], 150);
    reject(
        &a,
        &r,
        PAY,
        payment(id, 200, 200, None),
        409,
        "STALE_VERSION",
    )
    .await;
    reject(
        &a,
        &r,
        PAY,
        payment(id, 150, 149, None),
        422,
        "BILL_FULL_AMOUNT_REQUIRED",
    )
    .await;
    a.post(&r, PAY, payment(id, 150, 150, None)).await;
    let paid = current(&a, &r, id).await;
    assert_eq!(paid["paid"], 150);
    assert_eq!(paid["remaining"], 0);
    assert_eq!(paid["due"], 150);
    assert_eq!(paid["total"], 200);
    a.check(
        "SELECT (SELECT count(*) FROM v2.cls_adjustment_requests)=2
        AND (SELECT count(*) FROM v2.cls_adjustment_decisions)=2
        AND (SELECT count(*) FROM v2.audit_log WHERE action='cls.adjustment.request')=2
        AND (SELECT count(*) FROM v2.audit_log WHERE action='cls.adjustment.approve')=1
        AND (SELECT count(*) FROM v2.audit_log WHERE action='cls.adjustment.reject')=1",
    )
    .await;
    for sql in [
        "UPDATE v2.cls_adjustment_requests SET after_amount=0",
        "DELETE FROM v2.cls_adjustment_decisions",
    ] {
        assert!(a.db.batch_execute(sql).await.is_err());
    }
}

#[tokio::test]
async fn k18_cancel_and_no_charge_are_distinct_and_cannot_rewrite_performance() {
    let (a, m, r, d) = fixture().await;
    let first = a.post(&d, ORDERS, order()).await["id"].as_i64().unwrap();
    let second = second_order(&a, &m, &d).await;
    let cancel = a.post(&d, ADJUST, request(first, "cancel")).await;
    let other = a.post(&r, ADJUST, request(second, "cancel")).await;
    assert_eq!(current(&a, &r, first).await["remaining"], 200);
    assert_eq!(current(&a, &r, second).await["remaining"], 300);
    a.post(&m, DECIDE, approval(&cancel)).await;
    let cancelled = current(&a, &r, first).await;
    assert_eq!(cancelled["status"], "cancelled");
    assert_eq!(cancelled["total"], 200);
    assert_eq!(cancelled["remaining"], 0);
    assert_eq!(cancelled["due"], 0);
    reject(
        &a,
        &d,
        PERFORM,
        json!({"order_id":first}),
        409,
        "BILL_LOCKED",
    )
    .await;
    reject(
        &a,
        &r,
        PAY,
        payment(first, 200, 200, None),
        409,
        "BILL_LOCKED",
    )
    .await;
    // Approval has to recheck clinical state, not only the proposed amount.
    a.post(&d, PERFORM, json!({"order_id":second})).await;
    reject(&a, &m, DECIDE, approval(&other), 409, "BILL_LOCKED").await;
    a.post(&m, DECIDE, refusal(&other)).await;
    reject(
        &a,
        &r,
        ADJUST,
        request(second, "cancel"),
        409,
        "BILL_LOCKED",
    )
    .await;
    let waive = a.post(&r, ADJUST, request(second, "no_charge")).await;
    assert_eq!(current(&a, &r, second).await["remaining"], 300);
    a.post(&m, DECIDE, approval(&waive)).await;
    let waived = current(&a, &r, second).await;
    assert_eq!(waived["status"], "no_charge");
    assert_eq!(waived["performed"], true);
    assert_eq!(waived["total"], 300);
    assert_eq!(waived["remaining"], 0);
    assert_eq!(waived["due"], 0);
    assert_eq!(waived["paid"], 0);
    reject(
        &a,
        &r,
        PAY,
        payment(second, 300, 300, None),
        409,
        "BILL_LOCKED",
    )
    .await;
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.cls_payments)
        AND (SELECT count(*) FROM v2.cls_performed)=1",
    )
    .await;
}

#[tokio::test]
async fn k18_pending_and_rejected_requests_do_not_block_or_reprice_a_collection() {
    let (a, m, r, d) = fixture().await;
    let id = a.post(&d, ORDERS, order()).await["id"].as_i64().unwrap();
    let refused = a.post(&d, ADJUST, request(id, "no_charge")).await;
    a.post(&m, DECIDE, refusal(&refused)).await;
    let pending = a.post(&r, ADJUST, discount(id, 30)).await;
    reject(
        &a,
        &r,
        PAY,
        payment(id, 200, 170, None),
        422,
        "BILL_FULL_AMOUNT_REQUIRED",
    )
    .await;
    a.post(&r, PAY, payment(id, 200, 200, None)).await;
    reject(&a, &m, DECIDE, approval(&pending), 409, "BILL_LOCKED").await;
    a.post(&m, DECIDE, refusal(&pending)).await;
    for change in [
        request(id, "no_charge"),
        request(id, "cancel"),
        discount(id, 10),
    ] {
        reject(&a, &r, ADJUST, change, 409, "BILL_LOCKED").await;
    }
    assert_eq!(current(&a, &m, id).await["paid"], 200);
    a.check("SELECT count(*)=2 AND bool_and(decision='reject') FROM v2.cls_adjustment_decisions")
        .await;
}

#[tokio::test]
async fn k18_refund_claims_global_code_only_on_approval_and_preserves_original_collection() {
    let (a, m, r, d) = fixture().await;
    let id = a.post(&d, ORDERS, order()).await["id"].as_i64().unwrap();
    reject(&a, &r, ADJUST, refund(id, 10, None), 409, "BILL_LOCKED").await;
    a.post(&r, PAY, payment(id, 200, 200, Some("K18-GIẢ-04")))
        .await;
    for amount in [-1, 0, 201] {
        reject(
            &a,
            &r,
            ADJUST,
            refund(id, amount, None),
            422,
            "BILL_AMOUNT_INVALID",
        )
        .await;
    }
    reject(
        &a,
        &r,
        ADJUST,
        refund(id, 40, Some(" ")),
        422,
        "BILL_TRANSACTION_REQUIRED",
    )
    .await;
    let duplicate = a.post(&r, ADJUST, refund(id, 40, Some("k18 gia_04"))).await;
    reject(
        &a,
        &m,
        DECIDE,
        approval(&duplicate),
        409,
        "TRANSFER_CODE_DUPLICATE",
    )
    .await;
    assert!(history(&a, &m, id).await[0]["decision"].is_null());
    a.post(&m, DECIDE, refusal(&duplicate)).await;
    let request = a.post(&r, ADJUST, refund(id, 40, Some("K18-GIẢ-05"))).await;
    let paid = current(&a, &r, id).await;
    assert_eq!(paid["status"], "paid");
    assert_eq!(paid["refunded"], 0);
    assert!(paid["pending_adjustment"].get("transaction_code").is_none());
    a.check("SELECT count(*)=1 FROM v2.transfer_references")
        .await;
    let decision = approval(&request);
    let manager2 = a.actor("manager").await;
    let (key1, key2) = (random(), random());
    let (x, y) = tokio::join!(
        call(&a.router, &m, "POST", DECIDE, &key1, decision.clone()),
        call(&a.router, &manager2, "POST", DECIDE, &key2, decision)
    );
    assert_eq!(winner(x, y, "STALE_VERSION")["decision"], "approve");
    let adjusted = current(&a, &r, id).await;
    assert_eq!(adjusted["status"], "refunded");
    assert_eq!(adjusted["paid"], 200);
    assert_eq!(adjusted["remaining"], 0);
    assert_eq!(adjusted["refunded"], 40);
    assert_eq!(adjusted["performed"], false);
    reject(&a, &d, PERFORM, json!({"order_id":id}), 409, "BILL_LOCKED").await;
    assert_eq!(current(&a, &r, id).await["performed"], false);
    let history = history(&a, &m, id).await;
    assert_eq!(history.len(), 2);
    let refund_row = history
        .iter()
        .find(|row| row["id"] == request["id"])
        .unwrap();
    assert_eq!(refund_row["before"], 200);
    assert_eq!(refund_row["after"], 160);
    assert_eq!(refund_row["method"], "transfer");
    assert!(refund_row.get("transaction_code").is_none());
    reject(&a, &r, ADJUST, refund(id, 10, None), 409, "BILL_LOCKED").await;
    reject(
        &a,
        &r,
        PAY,
        payment(id, 200, 200, None),
        409,
        "STALE_VERSION",
    )
    .await;
    a.check(
        "SELECT (SELECT count(*) FROM v2.cls_payments WHERE amount=200)=1
        AND (SELECT count(*) FROM v2.transfer_references WHERE source='cls_refund')=1
        AND (SELECT count(*) FROM v2.cls_adjustment_decisions WHERE decision='approve')=1",
    )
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
    let body = payment(id, 200, 200, Some("K18-GIẢ-03"));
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
    let k2 = random();
    let (x, y, ()) = tokio::join!(
        call(&a.router, &r, "POST", PAY, &key, body.clone()),
        call(&a.router, &other, "POST", PAY, &k2, body.clone()),
        release_when_blocked(&a, gate, pid)
    );
    let (actor, key) = if x.0 == 200 { (&r, key) } else { (&other, k2) };
    let receipt = winner(x, y, "STALE_VERSION");
    assert_eq!(receipt["remaining"], 0);
    assert_eq!(a.send(actor, "POST", PAY, &key, body, 200).await, receipt);
    a.check("SELECT count(*)=1 AND sum(amount)=200 FROM v2.cls_payments")
        .await;
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action='cls.pay'")
        .await;
    a.check("SELECT count(*)=1 FROM v2.transfer_references WHERE source='cls_payment'")
        .await;
}
