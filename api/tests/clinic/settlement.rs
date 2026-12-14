//! K16 integration through the real router. Only synthetic accounts/amounts.
use super::*;

const DAY: &str = "settlement?day=2030-01-01";
const REPORT: &str = "settlement/reports?from=2030-01-01&to=2030-01-02";

async fn clock(a: &App, timestamp: &str) {
    a.db.batch_execute(&format!(
        "CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz
         LANGUAGE sql STABLE AS $$ SELECT '{timestamp}'::timestamptz $$;"
    ))
    .await
    .unwrap();
}

fn payload(day: &Value, fields: Value) -> Value {
    let mut body = json!({"day":day["day"],"version":day["version"]});
    body.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    body
}

fn review(day: &Value, reason: &str) -> Value {
    payload(
        day,
        json!({"handover_id":day["handover_id"],"reason":reason}),
    )
}

async fn pay(a: &App, r: &str, d: &str, prices: i64, fields: Value) -> i64 {
    let id = active(a, r, d).await;
    finish(a, d, id).await;
    let selected = select(a, r, id, prices, &["KHAM"]).await;
    a.post(r, "billing/pay", command(&selected, fields)).await;
    id
}

async fn reject(a: &App, user: &str, path: &str, fields: Value, status: u16, code: &str) {
    assert_eq!(
        a.send(user, "POST", path, &random(), fields, status).await["code"],
        code
    );
}

#[tokio::test]
async fn settlement_roles_manual_matching_and_immutable_submissions() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let other = a.actor("reception").await;
    let m = a.actor("manager").await;
    let d = a.actor("doctor").await;
    let k = a.actor("stockkeeper").await;
    clock(&a, "2030-01-01 23:59:59.999999+07").await;
    let prices = price(&a, &m, 0, "Giả", 200).await;
    pay(
        &a,
        &r,
        &d,
        prices,
        json!({"amount":200,"method":"transfer","transaction_code":"GIA-K16"}),
    )
    .await;
    for u in [&other, &k, &d] {
        a.send(u, "GET", DAY, "", Value::Null, 403).await;
        a.send(
            u,
            "POST",
            "settlement/match",
            &random(),
            json!({"day":"2030-01-01","version":"bad","code_key":"giak16","matched":true}),
            403,
        )
        .await;
    }
    for u in [&other, &k, &d, &r] {
        a.send(u, "GET", REPORT, "", Value::Null, 403).await;
        for route in ["assign", "close", "return", "correct"] {
            a.send(
                u,
                "POST",
                &format!("settlement/{route}"),
                &random(),
                json!({}),
                403,
            )
            .await;
        }
    }
    let day = a.get(&r, DAY).await;
    assert_eq!(day["transfer"], 200);
    assert_eq!(day["unmatched"], 1);
    assert_eq!(day["transfers"][0]["transaction_code"], "GIA-K16");
    assert!(day.get("service_revenue").is_none() && day.get("eligible_receptionists").is_none());
    assert_eq!(day["rows"], json!([]));
    assert_eq!(day["lots"], json!([]));
    reject(
        &a,
        &r,
        "settlement/handover",
        payload(&day, json!({"counted_cash":-1})),
        422,
        "SETTLEMENT_AMOUNT",
    )
    .await;
    let submit = payload(&day, json!({"counted_cash":0}));
    let key = random();
    let accepted = a
        .send(&r, "POST", "settlement/handover", &key, submit.clone(), 200)
        .await;
    assert_eq!(
        a.send(&r, "POST", "settlement/handover", &key, submit.clone(), 200)
            .await,
        accepted
    );
    reject(&a, &r, "settlement/handover", submit, 409, "STALE_VERSION").await;
    let posted = a.get(&m, DAY).await;
    assert_eq!(posted["status"], "submitted");
    reject(
        &a,
        &m,
        "settlement/close",
        review(&posted, "Giả"),
        409,
        "SETTLEMENT_NOT_ENDED",
    )
    .await;
    reject(
        &a,
        &m,
        "settlement/return",
        review(&posted, "  "),
        422,
        "SETTLEMENT_REASON_REQUIRED",
    )
    .await;
    // A late pending visit invalidates the snapshot despite identical cash and transfers.
    let late = active(&a, &r, &d).await;
    finish(&a, &d, late).await;
    clock(&a, "2030-01-02 00:00:00+07").await;
    let stale = a.get(&m, DAY).await;
    assert_eq!(stale["stale"], true);
    assert_eq!(stale["pending_count"], 1);
    reject(
        &a,
        &m,
        "settlement/close",
        review(&stale, "Giả"),
        409,
        "SETTLEMENT_STATE",
    )
    .await;
    a.post(&m, "settlement/return", review(&stale, "Bổ sung lượt giả"))
        .await;
    let returned = a.get(&r, DAY).await;
    assert_eq!(returned["status"], "returned");
    assert_eq!(returned["reason"], "Bổ sung lượt giả");
    a.post(
        &r,
        "settlement/handover",
        payload(&returned, json!({"counted_cash":0})),
    )
    .await;
    let current = a.get(&m, DAY).await;
    reject(
        &a,
        &m,
        "settlement/close",
        review(&current, ""),
        422,
        "SETTLEMENT_REASON_REQUIRED",
    )
    .await;
    let mark =
        |v: &Value, key: &str, matched: bool| payload(v, json!({"code_key":key,"matched":matched}));
    reject(
        &a,
        &m,
        "settlement/match",
        mark(&current, "other", true),
        422,
        "SETTLEMENT_REFERENCE",
    )
    .await;
    a.post(&r, "settlement/match", mark(&current, "giak16", false))
        .await;
    let checked = a.get(&m, DAY).await;
    assert!(checked["transfers"][0]["actor_id"].is_i64());
    assert!(checked["transfers"][0]["matched_at"].is_string());
    assert_eq!(checked["stale"], false);
    reject(
        &a,
        &m,
        "settlement/close",
        review(&checked, ""),
        422,
        "SETTLEMENT_REASON_REQUIRED",
    )
    .await;
    a.post(&m, "settlement/match", mark(&checked, "giak16", true))
        .await;
    let matched = a.get(&m, DAY).await;
    assert_eq!(matched["unmatched"], 0);
    assert_eq!(matched["stale"], false);
    a.post(&m, "settlement/close", review(&matched, "")).await;
    let final_day = a.get(&m, DAY).await;
    assert_eq!(final_day["status"], "closed");
    reject(
        &a,
        &r,
        "settlement/match",
        mark(&final_day, "giak16", false),
        409,
        "SETTLEMENT_CLOSED",
    )
    .await;
    a.check("SELECT count(*)=2 AND bool_and(counted_cash=0) FROM v2.settlement_handovers")
        .await;
    a.check("SELECT count(*)=6 AND bool_and(settlement_id IS NOT NULL) FROM v2.audit_log WHERE action LIKE 'settlement.%'").await;
    a.check("SELECT count(*)=1 AND bool_and(amount=200 AND transaction_code='GIA-K16') FROM v2.payments").await;
}

#[tokio::test]
async fn settlement_assignment_and_separation_of_duties() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let second = a.actor("reception").await;
    let m = a.actor("manager").await;
    let d = a.actor("doctor").await;
    let id = a.get(&r, "session").await["id"].as_i64().unwrap();
    let doctor = a.get(&d, "session").await["id"].as_i64().unwrap();
    clock(&a, "2030-01-02 00:00:00+07").await;
    let day = a.get(&m, DAY).await;
    a.send(&r, "GET", DAY, "", Value::Null, 403).await;
    assert_eq!(day["eligible_receptionists"].as_array().unwrap().len(), 2);
    assert_eq!(
        day["eligible_receptionists"][0].as_object().unwrap().len(),
        2
    );
    let assign =
        |p: &Value, id: i64, why: &str| payload(p, json!({"receptionist_id":id,"reason":why}));
    reject(
        &a,
        &m,
        "settlement/assign",
        assign(&day, doctor, "Giả"),
        422,
        "SETTLEMENT_REFERENCE",
    )
    .await;
    reject(
        &a,
        &m,
        "settlement/assign",
        assign(&day, id, "  "),
        422,
        "SETTLEMENT_REASON_REQUIRED",
    )
    .await;
    let m2 = a.actor("manager").await;
    race(
        &a,
        &m,
        &m2,
        "settlement/assign",
        assign(&day, id, "Ca giả"),
        "STALE_VERSION",
    )
    .await;
    a.send(&second, "GET", DAY, "", Value::Null, 403).await;
    let assigned = a.get(&r, DAY).await;
    assert_eq!(assigned["assigned_to"], id);
    reject(
        &a,
        &m,
        "settlement/assign",
        assign(&assigned, id, "Giả"),
        409,
        "SETTLEMENT_STATE",
    )
    .await;
    a.post(
        &r,
        "settlement/handover",
        payload(&assigned, json!({"counted_cash":0})),
    )
    .await;
    a.send(&second, "GET", DAY, "", Value::Null, 403).await;
    a.send(&second, "GET", REPORT, "", Value::Null, 403).await;
    a.db.execute(
        "INSERT INTO v2.user_roles(user_id,role_code) VALUES ($1,'manager')",
        &[&id],
    )
    .await
    .unwrap();
    let posted = a.get(&m, DAY).await;
    for route in ["close", "return"] {
        a.send(
            &r,
            "POST",
            &format!("settlement/{route}"),
            &random(),
            review(&posted, "Giả"),
            403,
        )
        .await;
    }
    a.post(&m, "settlement/close", review(&posted, "")).await;
    a.check("SELECT count(*)=1 FROM v2.audit_log a JOIN v2.settlement_assignments s ON s.id=a.settlement_id AND a.actor_id=s.actor_id WHERE action='settlement.assign'").await;
}

// Hold the very same advisory fence until two independent sessions have
// arrived. This would fail if handlers did not synchronize their snapshots.
async fn race(a: &App, m: &str, m2: &str, path: &str, body: Value, loss: &str) {
    a.db.batch_execute("BEGIN; SELECT pg_advisory_xact_lock(20261212,16)")
        .await
        .unwrap();
    let (one, two) = (random(), random());
    let (x, y, ()) = tokio::join!(
        call(&a.router, m, "POST", path, &one, body.clone()),
        call(&a.router, m2, "POST", path, &two, body),
        async {
            let result = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let waiting: bool =
                        a.db.query_one(
                            "SELECT count(*)>=2 FROM pg_locks WHERE locktype='advisory' AND
                         database=(SELECT oid FROM pg_database WHERE datname=current_database())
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
            result.expect("both reviewers must reach the settlement fence");
        }
    );
    winner(x, y, loss);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settlement_single_close_difference_and_today_only_linked_correction() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let m = a.actor("manager").await;
    let m2 = a.actor("manager").await;
    let d = a.actor("doctor").await;
    clock(&a, "2030-01-01 23:59:59.999999+07").await;
    let prices = price(&a, &m, 0, "Giả", 200).await;
    let visit = pay(&a, &r, &d, prices, json!({"amount":200,"method":"cash"})).await;
    let original = bill(&a, &m, visit).await;
    let day = a.get(&r, DAY).await;
    a.post(
        &r,
        "settlement/handover",
        payload(&day, json!({"counted_cash":190})),
    )
    .await;
    clock(&a, "2030-01-02 00:00:00+07").await;
    let submitted = a.get(&m, DAY).await;
    assert_eq!(submitted["cash"], 200);
    assert_eq!(submitted["counted_cash"], 190);
    assert_eq!(submitted["unmatched"], 0);
    assert_eq!(submitted["cash_difference"], -10);
    reject(
        &a,
        &m,
        "settlement/close",
        review(&submitted, " \u{200b} "),
        422,
        "SETTLEMENT_REASON_REQUIRED",
    )
    .await;
    a.check("SELECT NOT EXISTS (SELECT FROM v2.audit_log WHERE action='settlement.close')")
        .await;
    race(
        &a,
        &m,
        &m2,
        "settlement/close",
        review(&submitted, "Thiếu tiền giả"),
        "SETTLEMENT_CLOSED",
    )
    .await;
    let closed = a.get(&m, DAY).await;
    assert_eq!(closed["reason"], "Thiếu tiền giả");
    assert_eq!(closed["cash_difference"], -10);
    assert_eq!(closed["service_revenue"], 200);
    assert_eq!(original, bill(&a, &m, visit).await);
    a.check("SELECT count(*)=1 FROM v2.settlement_closures")
        .await;
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action='settlement.close'")
        .await;
    for op in ["return", "close"] {
        reject(
            &a,
            &m,
            &format!("settlement/{op}"),
            review(&closed, "Giả"),
            409,
            "SETTLEMENT_CLOSED",
        )
        .await;
    }
    let today = a.get(&m, "settlement").await;
    let id = closed["rows"][0]["record_id"].as_i64().unwrap();
    let fix = |v: &Value, record: i64, amount: i64, why: &str| {
        payload(
            v,
            json!({
                "original_day":"2030-01-01","source":"service","record_id":record,"amount":amount,"reason":why
            }),
        )
    };
    let path = "settlement/correct";
    for invalid in [1, 0, -201, i64::MIN] {
        reject(
            &a,
            &m,
            path,
            fix(&today, id, invalid, "Giả"),
            422,
            "SETTLEMENT_AMOUNT",
        )
        .await;
    }
    reject(
        &a,
        &m,
        path,
        fix(&today, id, -30, ""),
        422,
        "SETTLEMENT_REASON_REQUIRED",
    )
    .await;
    reject(
        &a,
        &m,
        path,
        fix(&today, id + 1, -30, "Giả"),
        422,
        "SETTLEMENT_REFERENCE",
    )
    .await;
    reject(
        &a,
        &m,
        path,
        fix(&closed, id, -30, "Giả"),
        409,
        "SETTLEMENT_CLOSED",
    )
    .await;
    a.post(&m, path, fix(&today, id, -30, "Điều chỉnh giả"))
        .await;
    reject(
        &a,
        &m2,
        path,
        fix(&today, id, -30, "Giả"),
        409,
        "STALE_VERSION",
    )
    .await;
    let now = a.get(&m, "settlement").await;
    assert_eq!(now["day"], "2030-01-02");
    assert_eq!(now["service_revenue"], -30);
    assert_eq!(now["correction"], -30);
    assert_eq!(now["cash"], 0);
    assert_eq!(now["rows"][0]["original_day"], "2030-01-01");
    assert_eq!(now["rows"][0]["record_id"], id);
    assert_eq!(closed, a.get(&m, DAY).await);
    reject(
        &a,
        &m,
        path,
        fix(&now, id, -171, "Giả"),
        422,
        "SETTLEMENT_AMOUNT",
    )
    .await;
    reject(
        &a,
        &m,
        path,
        fix(&now, id, 31, "Giả"),
        422,
        "SETTLEMENT_AMOUNT",
    )
    .await;
    let refund = command(
        &original,
        json!({"amount":200,"method":"cash","reason":"Hoàn giả"}),
    );
    reject(
        &a,
        &m,
        "billing/refund",
        refund.clone(),
        409,
        "SETTLEMENT_CHECK",
    )
    .await;
    assert_eq!(original, bill(&a, &m, visit).await);
    a.post(&m, path, fix(&now, id, 30, "Đảo điều chỉnh giả"))
        .await;
    a.post(&m, "billing/refund", refund).await;
    let period = a.get(&m, REPORT).await;
    let days = &period["days"];
    assert_eq!(days[0]["version"], closed["version"]);
    assert_eq!(days[0]["service_revenue"], 200);
    assert_eq!(days[0]["cash_difference"], -10);
    assert_eq!(days[1]["correction"], 0);
    assert_eq!(days[1]["refund"], 200);
    assert_eq!(days[1]["cash"], -200);
    assert_eq!(days[1]["service_revenue"], -200);
    reject(
        &a,
        &m,
        path,
        fix(&days[1], id, -30, "Giả"),
        422,
        "SETTLEMENT_REFERENCE",
    )
    .await;
    a.check("SELECT count(*)=2 AND sum(amount)=0 FROM v2.settlement_corrections")
        .await;
    a.check(
        "SELECT count(*)=2 AND count(*) FILTER(WHERE amount_before=200 AND amount_after=170)=1
        AND count(*) FILTER(WHERE amount_before=170 AND amount_after=200)=1
        FROM v2.audit_log WHERE action='settlement.correct'",
    )
    .await;
    let history = format!("settlement/corrections?source=service&record_id={id}");
    a.send(&r, "GET", &history, "", Value::Null, 403).await;
    let rows = a.get(&m, &history).await;
    assert_eq!(rows["more"], false);
    let entries = rows["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["actor_id"], a.get(&m, "session").await["id"]);
    assert_eq!(entries[0]["at"], "2030-01-01T17:00:00.000000Z");
    assert_eq!(entries[0]["reason"], "Điều chỉnh giả");
    assert_eq!(entries[0]["amount_before"], 200);
    assert_eq!(entries[0]["amount_after"], 170);
    assert_eq!(entries[1]["amount_before"], 170);
    assert_eq!(entries[1]["amount_after"], 200);
    let cursor = entries[0]["id"].as_i64().unwrap();
    let rest = a.get(&m, &format!("{history}&after_id={cursor}")).await;
    assert_eq!(rest["entries"], json!([entries[1]]));
    assert!(
        a.db.batch_execute("DELETE FROM v2.settlement_corrections")
            .await
            .is_err()
    );
    clock(&a, "2030-01-03 00:00:00+07").await;
    assert_eq!(closed["version"], a.get(&m, DAY).await["version"]);
    a.send(
        &m,
        "GET",
        "settlement/reports?from=2029-12-01&to=2030-01-02",
        "",
        Value::Null,
        422,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settlement_reassign_append_only_and_safe_after_return() {
    let a = App::start().await;
    let (m, m2) = (a.actor("manager").await, a.actor("manager").await);
    let (first, second) = (a.actor("reception").await, a.actor("reception").await);
    let id = a.get(&first, "session").await["id"].as_i64().unwrap();
    let next = a.get(&second, "session").await["id"].as_i64().unwrap();
    clock(&a, "2030-01-02 00:00:01+07").await;
    let assign =
        |p: &Value, to: i64| payload(p, json!({"receptionist_id":to,"reason":"Đổi ca giả"}));
    let path = "settlement/assign";
    let day = a.get(&m, DAY).await;
    a.post(&m, path, assign(&day, id)).await;
    let assigned = a.get(&m, DAY).await;
    a.send(
        &first,
        "POST",
        path,
        &random(),
        assign(&assigned, next),
        403,
    )
    .await;
    race(&a, &m, &m2, path, assign(&assigned, next), "STALE_VERSION").await;
    a.send(&first, "GET", DAY, "", Value::Null, 403).await;
    let current = a.get(&second, DAY).await;
    assert_eq!(current["assigned_to"], next);
    a.post(
        &second,
        "settlement/handover",
        payload(&current, json!({"counted_cash":12})),
    )
    .await;
    let posted = a.get(&m, DAY).await;
    reject(&a, &m, path, assign(&posted, id), 409, "SETTLEMENT_STATE").await;
    a.post(&m, "settlement/return", review(&posted, "Khai nhầm giả"))
        .await;
    let returned = a.get(&m, DAY).await;
    a.db.execute("UPDATE v2.users SET locked=true WHERE id=$1", &[&next])
        .await
        .unwrap();
    a.post(&m, path, assign(&returned, id)).await;
    let moved = a.get(&first, DAY).await;
    assert_eq!(moved["assigned_to"], id);
    assert_eq!(moved["handover_by"], next);
    a.post(
        &first,
        "settlement/handover",
        payload(&moved, json!({"counted_cash":0})),
    )
    .await;
    let latest = a.get(&m, DAY).await;
    assert_eq!(latest["previous_receptionist_id"], next);
    a.post(&m, "settlement/close", review(&latest, "")).await;
    reject(
        &a,
        &m,
        path,
        assign(&a.get(&m, DAY).await, next),
        409,
        "SETTLEMENT_CLOSED",
    )
    .await;
    a.check(&format!("SELECT count(*)=3 AND count(*) FILTER(WHERE previous_receptionist_id={id} AND receptionist_id={next})=1
      AND count(*) FILTER(WHERE previous_receptionist_id={next} AND receptionist_id={id})=1
      AND bool_and(a.actor_id=s.actor_id AND a.occurred_at IS NOT NULL AND s.reason='Đổi ca giả')
      FROM v2.settlement_assignments s JOIN v2.audit_log a ON a.settlement_id=s.id AND a.action='settlement.assign'")).await;
    a.check("SELECT count(*)=2 AND sum(counted_cash)=12 FROM v2.settlement_handovers")
        .await;
    assert!(
        a.db.batch_execute("DELETE FROM v2.settlement_assignments")
            .await
            .is_err()
    );
}

// Wait for a real PostgreSQL lock edge rather than assuming request timing.
async fn reader_waits(a: &App) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if a.db
                .query_one(
                    "SELECT EXISTS(SELECT FROM pg_locks WHERE NOT granted AND locktype IN ('relation','transactionid')
                 AND pg_backend_pid()=ANY(pg_blocking_pids(pid)))",
                    &[],
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("report must reach held lock");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settlement_report_shared_gate_consistent_snapshot_does_not_block_posting() {
    let a = App::start().await;
    let m = a.actor("manager").await;
    let r = a.actor("reception").await;
    let d = a.actor("doctor").await;
    clock(&a, "2030-01-01 23:59:59+07").await;
    let prices = price(&a, &m, 0, "Giả", 200).await;
    let visit = active(&a, &r, &d).await;
    finish(&a, &d, visit).await;
    let selected = select(&a, &r, visit, prices, &["KHAM"]).await;
    clock(&a, "2030-01-02 00:00:01+07").await;
    a.db.batch_execute("BEGIN; LOCK TABLE v2.settlement_assignments IN ACCESS EXCLUSIVE MODE")
        .await
        .unwrap();
    let (old, ()) = tokio::join!(a.get(&m, REPORT), async {
        reader_waits(&a).await;
        a.check(
            "SELECT EXISTS(SELECT FROM pg_locks WHERE locktype='advisory' AND
            classid=20261212 AND objid=16 AND mode='ShareLock' AND granted
            AND database=(SELECT oid FROM pg_database WHERE datname=current_database()))",
        )
        .await;
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            a.post(
                &r,
                "billing/pay",
                command(&selected, json!({"amount":200,"method":"cash"})),
            ),
        )
        .await
        .expect("till must not wait for report");
        a.db.batch_execute("COMMIT").await.unwrap();
    });
    assert_eq!(old["days"][1]["pending"], 200);
    assert_eq!(old["days"][1]["cash"], 0);
    let fresh = a.get(&m, REPORT).await;
    assert_eq!(fresh["days"][1]["pending"], 0);
    assert_eq!(fresh["days"][1]["cash"], 200);
}

#[tokio::test]
async fn settlement_report_concurrent_role_revocation_never_uses_old_permission() {
    let a = App::start().await;
    let m = a.actor("manager").await;
    let id = a.get(&m, "session").await["id"].as_i64().unwrap();
    clock(&a, "2030-01-02 00:00:01+07").await;
    a.db.batch_execute(&format!(
        "BEGIN; SELECT id FROM v2.users WHERE id={id} FOR UPDATE;
        DELETE FROM v2.user_roles WHERE user_id={id}; DELETE FROM v2.sessions WHERE user_id={id}"
    ))
    .await
    .unwrap();
    let (stale, ()) = tokio::join!(a.send(&m, "GET", REPORT, "", Value::Null, 409), async {
        reader_waits(&a).await;
        a.db.batch_execute("COMMIT").await.unwrap();
    });
    assert_eq!(stale["code"], "STALE_VERSION");
    a.send(&m, "GET", REPORT, "", Value::Null, 401).await;
}

#[tokio::test]
async fn settlement_report_indexes_match_actual_predicates() {
    let a = App::start().await;
    for (index, table, keys) in [
        (
            "settlement_assignment_latest",
            "settlement_assignments",
            "(day, id DESC)",
        ),
        (
            "settlement_receipt_history",
            "settlement_corrections",
            "(source, record_id, id)",
        ),
        ("settlement_discounts", "drug_discounts", "(created_at)"),
        (
            "settlement_disposals",
            "stock_disposal_acknowledgments",
            "(created_at)",
        ),
        ("settlement_stock_entries", "stock_entries", "(created_at)"),
        ("settlement_cls_orders", "cls_orders", "(created_at)"),
        (
            "settlement_cls_approved",
            "cls_adjustment_decisions",
            "(decided_at) WHERE (decision = 'approve'::text)",
        ),
    ] {
        let def: String =
            a.db.query_one(
                "SELECT indexdef FROM pg_indexes WHERE schemaname='v2'
             AND tablename=$1 AND indexname=$2",
                &[&table, &index],
            )
            .await
            .unwrap()
            .get(0);
        assert!(def.contains(keys), "{def}");
    }
}

#[tokio::test]
async fn settlement_snapshot_limit_rejects_whole_projection_without_handover_or_audit() {
    let a = App::start().await;
    let m = a.actor("manager").await;
    let r = a.actor("reception").await;
    let d = a.actor("doctor").await;
    let id = a.get(&r, "session").await["id"].as_i64().unwrap();
    clock(&a, "2030-01-01 18:00:00+07").await;
    let visit = active(&a, &r, &d).await;
    let day = a.get(&m, DAY).await;
    a.post(
        &m,
        "settlement/assign",
        payload(&day, json!({"receptionist_id":id,"reason":"Mẫu giả"})),
    )
    .await;
    let small = a.get(&r, DAY).await;
    // Worst-case escaped control characters would be larger on K10 media;
    // ordinary printable synthetic 4-byte characters suffice for this case.
    a.db.batch_execute(&format!("INSERT INTO v2.prescriptions VALUES({visit},1,'[{{\"drug_code\":\"GIA\",\"quantity\":1}}]');
        INSERT INTO v2.drug_discounts(visit_id,cart_hash,lines,gross,amount,actor_id,reason)
        SELECT {visit},decode(repeat('01',32),'hex'),'[{{}}]',100,1,{id},repeat('🧪',500)
        FROM generate_series(1,4100)")).await.unwrap();
    reject(
        &a,
        &r,
        "settlement/handover",
        payload(&small, json!({"counted_cash":0})),
        422,
        "SETTLEMENT_SNAPSHOT_LIMIT",
    )
    .await;
    let denied = a.send(&m, "GET", DAY, "", Value::Null, 422).await;
    assert_eq!(denied["code"], "SETTLEMENT_SNAPSHOT_LIMIT");
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.settlement_handovers)
       AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action='settlement.handover')
       AND (SELECT count(*)=4100 FROM v2.drug_discounts)",
    )
    .await;
}
