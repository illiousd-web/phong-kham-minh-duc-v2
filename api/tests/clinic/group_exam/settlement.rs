//! K27: only synthetic contracts, people and amounts; real HTTP handlers and PostgreSQL.
use super::*;

fn view(c: &Value) -> Value {
    json!({"action":"settlement","contract_id":c["id"]})
}

fn confirm(draft: &Value) -> Value {
    json!({"action":"confirm_settlement","contract_id":draft["contract_id"],
        "source_version":draft["source_version"]})
}

async fn active(a: &App, u: &str, price: i64) -> (Value, Value, Value) {
    let company = a.post(u, W, company("CT_GIA")).await;
    let pkg = a.post(u, W, package(price)).await;
    let draft = a.post(u, W, contract(&company, &pkg)).await;
    let c = a.post(u, W, transition(&draft, "active")).await;
    (company, pkg, c)
}

async fn intake(a: &App, u: &str, c: &Value, label: &str) -> (i64, Value) {
    let mut item = batch(c);
    item["name"] = json!(format!("Đợt GIẢ {label}"));
    let id = a.post(u, W, item).await["id"].as_i64().unwrap();
    a.post(
        u,
        W,
        roster(id, &format!("{HEADER}\nM1,,Người GIẢ {label},2000-02-29")),
    )
    .await;
    let list = a
        .post(u, Q, json!({"action":"members","batch_id":id}))
        .await;
    (id, a.post(u, W, admit(&list["items"][0])).await)
}

async fn pay(a: &App, u: &str, batch: i64, amount: i64) -> Value {
    let bal = a
        .post(u, Q, json!({"action":"balance","batch_id":batch}))
        .await;
    a.post(u,W,json!({"action":"pay","batch_id":batch,"version":bal["version"],"method":"cash","amount":amount})).await
}

#[tokio::test]
async fn k27_two_batches_separate_counts_net_money_and_frozen_source() {
    let a = App::start().await;
    let m = a.actor("manager").await;
    let cashier = a.actor("cashier").await;
    let (co, pkg, c) = active(&a, &m, 100).await;
    let (b1, first) = intake(&a, &m, &c, "Một").await;
    let (b2, _) = intake(&a, &m, &c, "Hai").await;
    a.post(&m, W, roster(b1, &format!("{HEADER}\nM2,,Người GIẢ chờ,")))
        .await;
    // Same company and package, but an unrelated contract must not contribute.
    let mut other = contract(&co, &pkg);
    other["number"] = json!("KHAC-GIA");
    let unrelated = a.post(&m, W, other).await;
    a.post(&m, W, transition(&unrelated, "active")).await;
    let (outside, _) = intake(&a, &m, &unrelated, "Ngoài").await;
    pay(&a, &cashier, outside, 99).await;
    let mut edited = package(777);
    edited["id"] = pkg["id"].clone();
    edited["version"] = pkg["version"].clone();
    a.post(&m, W, edited).await;

    let open = a.post(&m, Q, view(&c)).await;
    assert_eq!(open["status"], "draft");
    assert_eq!(open["can_confirm"], false);
    denied(&a, &m, W, confirm(&open), 409, "GROUP_STATE").await;
    a.post(&m, W, transition(&c, "closed")).await;
    let closed = a.post(&m, Q, view(&c)).await;
    assert_eq!(closed["snapshot"]["examined_count"], 0);
    assert_eq!(closed["can_confirm"], true);
    denied(&a, &m, W, confirm(&open), 409, "GROUP_STALE").await;
    // A completion changes the preview, but does not change the K25 admission charge.
    let reception = a.actor("reception").await;
    let doctor = a.actor("doctor").await;
    let v = &first["visit_id"];
    a.post(&reception, "queue", json!({"visit_id":v,"version":1}))
        .await;
    for (version, status) in [(2, "in_progress"), (3, "completed")] {
        a.send(
            &doctor,
            "PATCH",
            "queue",
            "",
            json!({"visit_id":v,"version":version,"status":status}),
            200,
        )
        .await;
    }
    denied(&a, &m, W, confirm(&closed), 409, "GROUP_STALE").await;
    let before_pay = a.post(&m, Q, view(&c)).await;
    let r1 = pay(&a, &cashier, b1, 80).await;
    a.post(
        &m,
        W,
        json!({"action":"adjust","batch_id":b1,"version":r1["version"],
        "original_id":r1["id"],"kind":"refund","amount":15,"method":"cash","reason":"Hoàn GIẢ"}),
    )
    .await;
    let r2 = pay(&a, &cashier, b2, 30).await;
    a.post(
        &m,
        W,
        json!({"action":"adjust","batch_id":b2,"version":r2["version"],
        "original_id":r2["id"],"kind":"cancel","amount":30,"reason":"Hủy GIẢ"}),
    )
    .await;
    denied(&a, &m, W, confirm(&before_pay), 409, "GROUP_STALE").await;
    let draft = a.post(&m, Q, view(&c)).await;
    assert_eq!(
        draft["snapshot"],
        json!({
            "company_id":co["id"],"contract_number":"HD-TEST","planned_count":3,"admitted_count":2,
            "examined_count":1,"unit_price":100,"due":200,"collected":110,"refunded":15,
            "cancelled":30,"paid":65,"remaining":135
        })
    );
    let sealed = a.post(&m, W, confirm(&draft)).await;
    assert_eq!(sealed["snapshot"], draft["snapshot"]);
    assert_eq!(sealed["confirmed_by"], a.get(&m, "session").await["id"]);
    assert!(sealed["confirmed_at"].is_string());
    assert_eq!(sealed["can_confirm"], false);
    assert_eq!(sealed["status"], "confirmed");
    // K25 postings on a closed contract still exist independently of its K27 snapshot.
    assert_eq!(pay(&a, &cashier, b2, 100).await["remaining"], 0);
    assert_eq!(a.post(&cashier, Q, view(&c)).await, sealed);
    for sql in [
        "UPDATE v2.ksk_contract_settlements SET snapshot=snapshot",
        "DELETE FROM v2.ksk_contract_settlements",
        "TRUNCATE v2.ksk_contract_settlements",
    ] {
        assert!(a.db.batch_execute(sql).await.is_err());
    }
    assert_eq!(a.post(&m, Q, view(&c)).await, sealed);
}

#[tokio::test]
async fn k27_role_matrix_wrong_contract_missing_input_and_no_override() {
    let a = App::start().await;
    let m = a.actor("manager").await;
    let (co, pkg, c) = active(&a, &m, 100).await;
    a.post(&m, W, transition(&c, "closed")).await;
    let draft = a.post(&m, Q, view(&c)).await;
    let req = confirm(&draft);
    for role in ["admin", "doctor", "reception", "ksk", "pharmacy", "cashier"] {
        let u = a.actor(role).await;
        if role == "cashier" {
            let d = a.post(&u, Q, view(&c)).await;
            assert_eq!(d["can_confirm"], false);
            assert_eq!(d["snapshot"], draft["snapshot"]);
        } else {
            let err = a.send(&u, "POST", Q, "", view(&c), 403).await;
            assert!(err.get("snapshot").is_none());
        }
        a.send(&u, "POST", W, &random(), req.clone(), 403).await;
    }
    let mut cmd = contract(&co, &pkg);
    cmd["number"] = json!("GIẢ KHÁC");
    let other = a.post(&m, W, cmd).await;
    let active = a.post(&m, W, transition(&other, "active")).await;
    a.post(&m, W, transition(&active, "closed")).await;
    let mut cross = req.clone();
    cross["contract_id"] = other["id"].clone();
    denied(&a, &m, W, cross, 409, "GROUP_STALE").await;
    for (route, mut body) in [(W, req.clone()), (Q, view(&c))] {
        body["contract_id"] = json!(999_999);
        denied(&a, &m, route, body, 404, "GROUP_NOT_FOUND").await;
    }
    let mut override_due = req.clone();
    override_due["due"] = json!(999);
    denied(&a, &m, W, override_due, 422, "KSK_FIELD").await;
    denied(&a, &m, Q, json!({"action":"settlement"}), 422, "KSK_FIELD").await;
    let mut bad = req;
    bad["source_version"] = json!("");
    denied(&a, &m, W, bad, 422, "KSK_FIELD").await;
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.ksk_contract_settlements) AND
        NOT EXISTS(SELECT FROM v2.audit_log WHERE action='ksk.confirm_settlement') AND
        NOT EXISTS(SELECT FROM v2.ksk_events WHERE action='ksk.confirm_settlement')",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn k27_empty_contract_race_and_replays_share_one_snapshot_and_audit() {
    let a = App::start().await;
    let m = a.actor("manager").await;
    let m2 = a.actor("manager").await;
    let (_, _, c) = active(&a, &m, 100).await;
    a.post(&m, W, transition(&c, "closed")).await;
    let draft = a.post(&m, Q, view(&c)).await;
    for key in [
        "planned_count",
        "admitted_count",
        "examined_count",
        "due",
        "collected",
        "refunded",
        "cancelled",
        "paid",
        "remaining",
    ] {
        assert_eq!(draft["snapshot"][key], 0, "{key}");
    }
    let req = confirm(&draft);
    let (key1, key2) = (random(), random());
    // Hold the K16 fence until both managers are waiting. No timing sleeps.
    a.db.batch_execute("BEGIN; SELECT pg_advisory_xact_lock(20261212,16)")
        .await
        .unwrap();
    let (left, right, ()) = tokio::join!(
        a.send(&m, "POST", W, &key1, req.clone(), 200),
        a.send(&m2, "POST", W, &key2, req.clone(), 200),
        async {
            let waited = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let waiting: bool =
                        a.db.query_one(
                            "SELECT count(*)>=2 FROM pg_locks WHERE locktype='advisory'
                        AND database=(SELECT oid FROM pg_database WHERE datname=current_database())
                        AND classid=20261212 AND objid=16 AND NOT granted",
                            &[],
                        )
                        .await
                        .unwrap()
                        .get(0);
                    if waiting {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await;
            a.db.batch_execute("COMMIT").await.unwrap();
            waited.expect("both managers must reach the ledger fence");
        }
    );
    assert_eq!(left, right);
    assert_eq!(left["status"], "confirmed");
    assert_eq!(a.send(&m, "POST", W, &key1, req.clone(), 200).await, left);
    assert_eq!(a.post(&m2, W, req.clone()).await, left);
    let mut changed = req;
    changed["source_version"] = json!("0".repeat(64));
    assert_eq!(
        a.send(&m, "POST", W, &key1, changed.clone(), 409).await["code"],
        "IDEMPOTENCY_CONFLICT"
    );
    denied(&a, &m, W, changed, 409, "GROUP_STALE").await;
    a.check("SELECT (SELECT count(*)=1 FROM v2.ksk_contract_settlements)
       AND (SELECT count(*)=1 FROM v2.audit_log WHERE action='ksk.confirm_settlement')
       AND (SELECT count(*)=1 FROM v2.ksk_events WHERE action='ksk.confirm_settlement')
       AND EXISTS(SELECT FROM v2.ksk_contract_settlements s JOIN v2.ksk_events e
         ON e.entity_id=s.contract_id AND e.actor_id=s.actor_id AND e.details->>'source_version'=s.source_version
         JOIN v2.audit_log a ON a.actor_id=s.actor_id AND a.action=e.action
         WHERE a.action='ksk.confirm_settlement' AND a.visit_id IS NULL AND a.patient_id IS NULL)").await;
}

#[tokio::test]
async fn k27_two_valid_batches_overflow_contract_rejected_not_truncated() {
    let a = App::start().await;
    let m = a.actor("manager").await;
    let (_, _, c) = active(&a, &m, i64::MAX).await;
    intake(&a, &m, &c, "Một").await;
    intake(&a, &m, &c, "Hai").await;
    a.post(&m, W, transition(&c, "closed")).await;
    denied(&a, &m, Q, view(&c), 422, "GROUP_AMOUNT").await;
    denied(&a,&m,W,json!({"action":"confirm_settlement","contract_id":c["id"],"source_version":"0".repeat(64)}),422,"GROUP_AMOUNT").await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.ksk_contract_settlements)")
        .await;
}
