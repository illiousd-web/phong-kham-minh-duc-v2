//! K25 through the real router and PostgreSQL. All names, amounts, transfer
//! codes and companies in this module and its admission fixture are fake.
use super::*;

const QUERY: &str = "group-exam/query";
const WRITE: &str = "group-exam/command";

fn scope(batch: i64) -> Value {
    json!({"action":"balance","batch_id":batch})
}
async fn balance(a: &App, u: &str, batch: i64) -> Value {
    a.post(u, QUERY, scope(batch)).await
}
fn payment(batch: i64, state: &Value, amount: i64) -> Value {
    json!({"action":"pay","batch_id":batch,"version":state["version"],"amount":amount,
        "method":"cash","note":"Ghi chú giả"})
}
fn adjust(posting: &Value, state: &Value, kind: &str, amount: i64) -> Value {
    json!({"action":"adjust","batch_id":posting["batch_id"],"version":state["version"],
        "original_id":posting["id"],"amount":amount,"kind":kind,
        "method":(kind=="refund").then_some("cash"),"reason":"Điều chỉnh giả"})
}
fn bank(mut body: Value, code: &str) -> Value {
    body["method"] = json!("transfer");
    body["transaction_code"] = json!(code);
    body
}
async fn reject(a: &App, actor: &str, body: Value, status: u16, code: &str) {
    assert_eq!(
        a.send(actor, "POST", WRITE, &random(), body, status).await["code"],
        code
    );
}

pub(super) async fn paid(a: &App, manager: &str) -> i64 {
    let batch = group_exam::admitted(a, manager, 100).await;
    let first = balance(a, manager, batch).await;
    a.post(manager, WRITE, payment(batch, &first, 80)).await["id"]
        .as_i64()
        .unwrap()
}

#[tokio::test]
async fn k25_money_partial_full_replay_and_company_contract_batch_totals() {
    let a = App::start().await;
    let manager = a.actor("manager").await;
    let cashier = a.actor("cashier").await;
    let batch = group_exam::admitted(&a, &manager, 100).await;
    let first = balance(&a, &cashier, batch).await;
    assert_eq!(first["admitted_count"], 2);
    assert_eq!(first["due"], 200);
    assert_eq!(first["remaining"], 200);
    for amount in [0, -1, 201, i64::MAX] {
        reject(
            &a,
            &cashier,
            payment(batch, &first, amount),
            422,
            "GROUP_AMOUNT",
        )
        .await;
    }
    reject(
        &a,
        &cashier,
        bank(payment(batch, &first, 5), " "),
        422,
        "BILL_TRANSACTION_REQUIRED",
    )
    .await;
    let mut long = payment(batch, &first, 10);
    long["note"] = json!("ắ".repeat(501));
    a.send(&cashier, "POST", WRITE, &random(), long, 422).await;
    let key = random();
    let part = bank(payment(batch, &first, 80), "K25-GIẢ-01");
    let (one, replay) = tokio::join!(
        a.send(&cashier, "POST", WRITE, &key, part.clone(), 200),
        a.send(&cashier, "POST", WRITE, &key, part.clone(), 200)
    );
    assert_eq!(one, replay);
    assert_eq!(one["remaining"], 120);
    assert_eq!(
        a.send(
            &cashier,
            "POST",
            WRITE,
            &key,
            payment(batch, &first, 90),
            409
        )
        .await["code"],
        "IDEMPOTENCY_CONFLICT"
    );
    reject(
        &a,
        &cashier,
        bank(payment(batch, &one, 50), " k25 gia_0.1 "),
        409,
        "TRANSFER_CODE_DUPLICATE",
    )
    .await;
    reject(&a, &cashier, payment(batch, &one, 121), 422, "GROUP_AMOUNT").await;
    let full = a.post(&cashier, WRITE, payment(batch, &one, 120)).await;
    assert_eq!(full["remaining"], 0);
    reject(&a, &cashier, payment(batch, &full, 1), 422, "GROUP_AMOUNT").await;
    let ids =
        a.db.query_one(
            "SELECT c.company_id,c.id FROM v2.ksk_batches b
                     JOIN v2.ksk_contracts c ON c.id=b.contract_id WHERE b.id=$1",
            &[&batch],
        )
        .await
        .unwrap();
    for (field, id) in [
        ("company_id", ids.get::<_, i64>(0)),
        ("contract_id", ids.get(1)),
        ("batch_id", batch),
    ] {
        let q = json!({"action":"balance",field:id,"limit":1});
        let result = a.post(&manager, QUERY, q.clone()).await;
        assert_eq!(result["paid"], 200);
        assert_eq!(result["collected"], 200);
        assert_eq!(result["next"], full["id"]);
        let mut next = q;
        next["after"] = result["next"].clone();
        let final_page = a.post(&manager, QUERY, next).await;
        assert_eq!(final_page["items"][0]["id"], one["id"]);
        assert_eq!(final_page["items"][0]["transaction_code"], "K25-GIẢ-01");
        assert_eq!(final_page["items"][0]["note"], "Ghi chú giả");
        assert!(final_page["next"].is_null());
        assert_eq!(final_page["remaining"], 0);
    }
    a.check("SELECT count(*)=2 AND sum(amount)=200 FROM v2.ksk_postings")
        .await;
    a.check("SELECT count(*)=2 FROM v2.audit_log WHERE action='ksk.pay'")
        .await;
    a.check("SELECT count(*)=2 FROM v2.request_receipts WHERE operation='ksk.pay'")
        .await;
}

#[tokio::test]
async fn k25_money_authorization_manager_refunds_void_and_immutable_linked_audit() {
    let a = App::start().await;
    let manager = a.actor("manager").await;
    let cashier = a.actor("cashier").await;
    let batch = group_exam::admitted(&a, &manager, 100).await;
    let empty = balance(&a, &manager, batch).await;
    let pay = payment(batch, &empty, 80);
    let mixed = a.actor("manager").await;
    a.db.batch_execute("INSERT INTO v2.user_roles SELECT max(id),'reception' FROM v2.users")
        .await
        .unwrap();
    for forbidden in [
        a.actor("ksk").await,
        a.actor("reception").await,
        a.actor("doctor").await,
        mixed,
    ] {
        a.send(&forbidden, "POST", QUERY, "", scope(batch), 403)
            .await;
        a.send(&forbidden, "POST", WRITE, &random(), pay.clone(), 403)
            .await;
    }
    let posted = a.post(&cashier, WRITE, pay.clone()).await;
    for kind in ["cancel", "refund"] {
        let mut change = adjust(&posted, &posted, kind, 80);
        a.send(&cashier, "POST", WRITE, &random(), change.clone(), 403)
            .await;
        change["reason"] = json!("  ");
        reject(&a, &manager, change, 422, "BILL_REASON_REQUIRED").await;
    }
    reject(
        &a,
        &manager,
        adjust(&posted, &posted, "refund", 81),
        422,
        "GROUP_AMOUNT",
    )
    .await;
    reject(
        &a,
        &manager,
        adjust(&posted, &posted, "cancel", 79),
        422,
        "GROUP_AMOUNT",
    )
    .await;
    let key = random();
    let refund = adjust(&posted, &posted, "refund", 50);
    let partial = a
        .send(&manager, "POST", WRITE, &key, refund.clone(), 200)
        .await;
    assert_eq!(
        partial,
        a.send(&manager, "POST", WRITE, &key, refund, 200).await
    );
    assert_eq!(partial["paid"], 30);
    assert_eq!(partial["remaining"], 170);
    reject(
        &a,
        &manager,
        adjust(&posted, &partial, "cancel", 80),
        422,
        "GROUP_AMOUNT",
    )
    .await;
    reject(
        &a,
        &manager,
        adjust(&posted, &partial, "refund", 31),
        422,
        "GROUP_AMOUNT",
    )
    .await;
    let restored = a
        .post(&manager, WRITE, adjust(&posted, &partial, "refund", 30))
        .await;
    assert_eq!(restored["remaining"], 200);
    reject(&a, &cashier, pay, 409, "STALE_VERSION").await; // ABA: same balance, newer ledger
    let new = a
        .post(&cashier, WRITE, payment(batch, &restored, 200))
        .await;
    reject(
        &a,
        &manager,
        adjust(&posted, &new, "refund", 1),
        422,
        "GROUP_AMOUNT",
    )
    .await;
    let cancelled = a
        .post(&manager, WRITE, adjust(&new, &new, "cancel", 200))
        .await;
    reject(
        &a,
        &manager,
        adjust(&new, &cancelled, "cancel", 200),
        422,
        "GROUP_AMOUNT",
    )
    .await;
    let final_state = balance(&a, &cashier, batch).await;
    assert_eq!(final_state["collected"], 280);
    assert_eq!(final_state["paid"], 0);
    assert_eq!(final_state["cancelled"], 200);
    assert_eq!(final_state["refunded"], 80);
    assert_eq!(final_state["remaining"], 200);
    a.check(
        "SELECT count(*)=5 AND bool_and(p.actor_id=a.actor_id AND p.created_at IS NOT NULL
           AND p.paid_after=a.amount_after AND p.paid_before=a.amount_before
           AND a.action='ksk.'||p.kind)
        FROM v2.ksk_postings p JOIN v2.audit_log a ON p.id=a.ksk_posting_id",
    )
    .await;
    a.check(
        "SELECT count(*)=3 AND bool_and(p.kind='pay' AND r.note='Điều chỉnh giả')
        FROM v2.ksk_postings r JOIN v2.ksk_postings p ON p.id=r.original_id",
    )
    .await;
    assert!(
        a.db.batch_execute("UPDATE v2.ksk_postings SET amount=1")
            .await
            .is_err()
    );
    assert!(
        a.db.batch_execute("DELETE FROM v2.ksk_postings")
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn k25_money_competing_partial_tills_same_version_only_one_wins() {
    let a = App::start().await;
    let manager = a.actor("manager").await;
    let c1 = a.actor("cashier").await;
    let c2 = a.actor("cashier").await;
    let batch = group_exam::admitted(&a, &manager, 100).await;
    // Both could fit. Only the version/locking contract forces a single winner.
    let body = payment(batch, &balance(&a, &manager, batch).await, 20);
    a.db.batch_execute("BEGIN; SELECT pg_advisory_xact_lock(20261212,16)")
        .await
        .unwrap();
    let (key1, key2) = (random(), random());
    let (r, s, ()) = tokio::join!(
        call(&a.router, &c1, "POST", WRITE, &key1, body.clone()),
        call(&a.router, &c2, "POST", WRITE, &key2, body),
        async {
            let fence=tokio::time::timeout(std::time::Duration::from_secs(10),async{
                loop {
                    let ready:bool=a.db.query_one("SELECT count(*)>=2 FROM pg_locks
                        WHERE locktype='advisory' AND NOT granted AND classid=20261212 AND objid=16
                        AND database=(SELECT oid FROM pg_database WHERE datname=current_database())",&[])
                        .await.unwrap().get(0);
                    if ready {break;}
                    tokio::task::yield_now().await;
                }
            }).await;
            a.db.batch_execute("COMMIT").await.unwrap();
            fence.expect("both tills must wait at the K16 ledger fence");
        }
    );
    let win = winner(r, s, "STALE_VERSION");
    assert_eq!(win["paid"], 20);
    a.check("SELECT count(*)=1 FROM v2.ksk_postings").await;
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action='ksk.pay'")
        .await;
}

#[tokio::test]
async fn k25_money_k16_manual_matching_closure_and_next_day_refund() {
    let a = App::start().await;
    let m = a.actor("manager").await;
    let r = a.actor("reception").await;
    let batch = group_exam::admitted(&a, &m, 100).await;
    let rid: i64 =
        a.db.query_one(
            "SELECT user_id FROM v2.user_roles WHERE role_code='reception'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    a.db.batch_execute(
        "CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz
        LANGUAGE sql STABLE AS $$ SELECT TIMESTAMPTZ '2030-01-01 22:00+07' $$",
    )
    .await
    .unwrap();
    let first = balance(&a, &m, batch).await;
    let p = a
        .post(&m, WRITE, bank(payment(batch, &first, 80), "K25-GIẢ-77"))
        .await;
    let day = "settlement?day=2030-01-01";
    let day1 = a.get(&m, day).await;
    assert_eq!(day1["service_revenue"], 80);
    assert_eq!(day1["transfer"], 80);
    assert_eq!(day1["pending"], 0);
    assert_eq!(day1["transfers"][0]["source"], "ksk_payment");
    a.post(&m,"settlement/assign",json!({"day":day1["day"],"version":day1["version"],"receptionist_id":rid,"reason":"Phân công giả"})).await;
    let daily = a.get(&r, day).await;
    assert_eq!(daily["rows"], json!([])); // no company debt
    assert!(daily["service_revenue"].is_null());
    a.post(
        &r,
        "settlement/match",
        json!({"day":daily["day"],"version":daily["version"],
        "code_key":"k25gia77","matched":true}),
    )
    .await;
    let checked = a.get(&r, day).await;
    a.post(
        &r,
        "settlement/handover",
        json!({"day":checked["day"],"version":checked["version"],"counted_cash":0}),
    )
    .await;
    a.db.batch_execute(
        "CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz
        LANGUAGE sql STABLE AS $$ SELECT TIMESTAMPTZ '2030-01-02 00:00+07' $$",
    )
    .await
    .unwrap();
    let submitted = a.get(&m, day).await;
    a.post(
        &m,
        "settlement/close",
        json!({"day":submitted["day"],"version":submitted["version"],
        "handover_id":submitted["handover_id"]}),
    )
    .await;
    let closed = a.get(&m, day).await;
    assert_eq!(closed["status"], "closed");
    let refund = bank(adjust(&p, &p, "refund", 20), "K25-GIẢ-HOÀN");
    let reversal = a.post(&m, WRITE, refund).await;
    assert_eq!(reversal["remaining"], 140);
    assert_eq!(a.get(&m, day).await, closed);
    let today = a.get(&m, "settlement").await;
    assert_eq!(today["transfer"], -20);
    assert_eq!(today["service_revenue"], -20);
    assert_eq!(today["transfers"][0]["source"], "ksk_refund");
    a.db.batch_execute(
        "CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz
        LANGUAGE sql STABLE AS $$ SELECT TIMESTAMPTZ '2030-01-01 23:59+07' $$",
    )
    .await
    .unwrap();
    reject(
        &a,
        &m,
        payment(batch, &reversal, 10),
        409,
        "SETTLEMENT_CLOSED",
    )
    .await;
    a.check("SELECT count(*)=2 FROM v2.ksk_postings").await;
}

#[tokio::test]
async fn k25_money_company_admission_never_billed_again_in_k13_or_k16_pending() {
    let a = App::start().await;
    let m = a.actor("manager").await;
    let r = a.actor("reception").await;
    let d = a.actor("doctor").await;
    let batch = group_exam::admitted(&a, &m, 100).await;
    let id: i64 =
        a.db.query_one(
            "SELECT min(visit_id) FROM v2.ksk_members WHERE batch_id=$1",
            &[&batch],
        )
        .await
        .unwrap()
        .get(0);
    a.post(&r, "queue", json!({"visit_id":id,"version":1}))
        .await;
    for (version, status) in [(2, "in_progress"), (3, "completed")] {
        a.send(
            &d,
            "PATCH",
            "queue",
            "",
            json!({"visit_id":id,"version":version,"status":status}),
            200,
        )
        .await;
    }
    assert_eq!(a.get(&r, "billing").await["items"], json!([]));
    assert_eq!(
        a.send(
            &r,
            "POST",
            "billing/select",
            &random(),
            json!({"visit_id":id,"visit_version":4,"version":0,
          "price_version":1,"codes":["KHAM"]}),
            409
        )
        .await["code"],
        "BILL_LOCKED"
    );
    assert_eq!(a.get(&m, "settlement").await["pending_count"], 0);
    assert_eq!(balance(&a, &m, batch).await["remaining"], 200);
    a.check("SELECT count(*)=0 FROM v2.bills").await;
}
