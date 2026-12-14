//! K24 on the real HTTP router and disposable v2_api_test database.
//! All products, people, limits, documents and amounts are synthetic.
//! The test quantities are not legal or clinical recommendations.
use super::*;
use drug_sales::{fixture, payment};

#[path = "controlled_identity.rs"]
mod identity;
#[path = "../common/integrity.rs"]
mod integrity;
#[path = "controlled_monitor.rs"]
mod monitor;

const QUERY: &str = "controlled-stock/query";
const POLICY: &str = "controlled-stock/policy";

fn policy(version: i64, max: Option<i64>) -> Value {
    json!({"drug_code":"FAKE01","group_code":"narcotic","max_quantity":max,
        "catalog_revision":1,"version":version,"reason":"Phân loại giả K24"})
}

async fn query(a: &App, user: &str, body: Value) -> Value {
    a.send(user, "POST", QUERY, "", body, 200).await
}

fn for_drug(action: &str) -> Value {
    json!({"action":action,"drug_code":"FAKE01"})
}

fn qty(n: i64) -> Value {
    json!({"drug_code":"FAKE01","quantity":n})
}

async fn issue(a: &App, k: &str, n: i64, document: &str) -> Value {
    let p = a.send(k, "POST", "stock/preview", "", qty(n), 200).await;
    json!({"drug_code":"FAKE01","quantity":n,"document":document,"preview_token":p["preview_token"]})
}

async fn blocked(a: &App, user: &str, path: &str, body: Value, code: &str) {
    let r = a.send(user, "POST", path, &random(), body, 409).await;
    assert_eq!(r["code"], code, "{path}: {r}");
    assert!(!r["message"].as_str().unwrap().is_ascii());
}

async fn reconciled(a: &App, user: &str, expected: &[i64]) {
    let page = query(a, user, for_drug("balance")).await;
    let rows = page["items"].as_array().unwrap();
    assert_eq!(rows.len(), expected.len());
    for (lot, quantity) in rows.iter().zip(expected) {
        assert_eq!(lot["balance"], *quantity);
        assert_eq!(lot["ledger_balance"], *quantity);
        assert_eq!(lot["matches"], true);
    }
}

#[tokio::test]
async fn kn2_bad_proof_before_or_inside_controlled_issue_rolls_back_the_entire_request() {
    let f = fixture().await;
    let (a, m) = (&f.app, &f.manager);
    let k = a.actor("stockkeeper").await;
    f.stock("KN2-GIA", "2030-04-02", 3).await;
    a.post(m, POLICY, policy(0, Some(3))).await;
    let body = issue(a, &k, 1, "GIẢ-KN2").await;
    let key = random();
    let unchanged = "SELECT NOT EXISTS(SELECT FROM v2.stock_documents WHERE kind='issue')
        AND NOT EXISTS(SELECT FROM v2.controlled_ledger WHERE kind='issue')
        AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action='stock.issue')
        AND NOT EXISTS(SELECT FROM v2.request_receipts WHERE operation='stock.issue')
        AND (SELECT count(*) FROM v2.stock_entries)=1";
    let good: Vec<u8> =
        a.db.query_one("SELECT tag FROM v2.legacy_binding", &[])
            .await
            .unwrap()
            .get(0);
    let bad = integrity::wrong_tag(&a.db).await;
    let change = "UPDATE v2.legacy_binding SET tag=$1";
    a.db.execute(change, &[&bad]).await.unwrap();
    a.send(&k, "POST", "stock/issue", &key, body.clone(), 503)
        .await;
    a.check(unchanged).await;
    a.db.execute(change, &[&good]).await.unwrap();
    // Inject a proof mismatch *after* the stock and controlled ledger writes.
    // It is visible only inside the transaction. A separate connection check
    // cannot detect it, nor can checking only before the first mutation.
    a.db.batch_execute(&format!(
        "CREATE FUNCTION v2.kn2_test_flip() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
            SET search_path=pg_catalog AS $$ BEGIN
                UPDATE v2.legacy_binding SET tag=decode('{}','hex'); RETURN NEW; END; $$;
         CREATE TRIGGER kn2_test_flip AFTER INSERT ON v2.controlled_ledger
            FOR EACH ROW WHEN (NEW.kind='issue') EXECUTE FUNCTION v2.kn2_test_flip()",
        hex::encode(bad)
    ))
    .await
    .unwrap();
    a.send(&k, "POST", "stock/issue", &key, body.clone(), 503)
        .await;
    a.check(unchanged).await;
    reconciled(a, m, &[3]).await;
    a.db.batch_execute("DROP TRIGGER kn2_test_flip ON v2.controlled_ledger")
        .await
        .unwrap();
    // Same idempotency key, no manual repair of the rolled-back tag.
    a.send(&k, "POST", "stock/issue", &key, body, 200).await;
    reconciled(a, m, &[2]).await;
}

// All of these are append-only. Compare counts before and after every
// failure, including the transfer claim, disposal, audit and receipt.
async fn k15_counts(a: &App) -> Vec<i64> {
    a.db.query_one(
        "SELECT ARRAY[(SELECT count(*) FROM v2.drug_return_requests),
            (SELECT count(*) FROM v2.drug_rejections), (SELECT count(*) FROM v2.drug_refunds),
            (SELECT count(*) FROM v2.drug_cancellations), (SELECT count(*) FROM v2.stock_return_disposals),
            (SELECT count(*) FROM v2.stock_disposal_acknowledgments),
            (SELECT count(*) FROM v2.transfer_references), (SELECT count(*) FROM v2.audit_log),
            (SELECT count(*) FROM v2.request_receipts), (SELECT count(*) FROM v2.stock_entries),
            (SELECT count(*) FROM v2.controlled_ledger)]",
        &[],
    ).await.unwrap().get(0)
}

async fn guarded_adjustment(a: &App, actor: &str, path: &str, body: Value) -> Value {
    let key = random();
    let before = k15_counts(a).await;
    let good: Vec<u8> =
        a.db.query_one("SELECT tag FROM v2.legacy_binding", &[])
            .await
            .unwrap()
            .get(0);
    let bad = integrity::wrong_tag(&a.db).await;
    let set_tag = "UPDATE v2.legacy_binding SET tag=$1";
    a.db.execute(set_tag, &[&bad]).await.unwrap();
    a.send(actor, "POST", path, &key, body.clone(), 503).await;
    a.db.execute(set_tag, &[&good]).await.unwrap();
    assert_eq!(k15_counts(a).await, before);

    a.db.batch_execute("ALTER TABLE v2.controlled_ledger DISABLE TRIGGER keep_controlled_ledger")
        .await
        .unwrap();
    a.send(actor, "POST", path, &key, body.clone(), 503).await;
    a.db.batch_execute("ALTER TABLE v2.controlled_ledger ENABLE TRIGGER keep_controlled_ledger")
        .await
        .unwrap();
    assert_eq!(k15_counts(a).await, before);

    // Damage only this transaction, after the last write: a separate
    // connection would not see the wrong-key tag or missing KN2 constraint.
    for fault in [
        format!(
            "UPDATE v2.legacy_binding SET tag=decode('{}','hex')",
            hex::encode(&bad)
        ),
        "ALTER TABLE v2.legacy_binding DROP CONSTRAINT legacy_binding_tag_check".to_owned(),
    ] {
        a.db.batch_execute(&format!(
            "CREATE SEQUENCE v2.kn2_test_seen;
             CREATE FUNCTION v2.kn2_test_after_receipt() RETURNS trigger
                LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$ BEGIN
                  {fault}; PERFORM nextval('v2.kn2_test_seen'); RETURN NEW; END; $$;
             CREATE TRIGGER kn2_test_after_receipt AFTER INSERT ON v2.request_receipts
               FOR EACH ROW EXECUTE FUNCTION v2.kn2_test_after_receipt()"
        ))
        .await
        .unwrap();
        a.send(actor, "POST", path, &key, body.clone(), 503).await;
        // nextval survives rollback: prove the handler reached its receipt
        // write, rather than rejecting the fixture at an earlier check.
        a.check("SELECT is_called FROM v2.kn2_test_seen").await;
        a.db.batch_execute(
            "DROP TRIGGER kn2_test_after_receipt ON v2.request_receipts;
             DROP FUNCTION v2.kn2_test_after_receipt();
             DROP SEQUENCE v2.kn2_test_seen",
        )
        .await
        .unwrap();
        assert_eq!(k15_counts(a).await, before);
    }

    // No manual repair: both the bad tag and the business transaction rolled
    // back. Reuse the original idempotency key, then check replay too.
    let saved = a.send(actor, "POST", path, &key, body.clone(), 200).await;
    let after = k15_counts(a).await;
    a.db.execute(set_tag, &[&bad]).await.unwrap();
    a.send(actor, "POST", path, &key, body.clone(), 503).await;
    // A changed payload would return 409 before commit. With a bad key,
    // 503 must win even over that conflict: verify before receipt lookup.
    let mut changed = body.clone();
    changed["reason"] = json!("Lý do giả khác");
    a.send(actor, "POST", path, &key, changed.clone(), 503)
        .await;
    a.db.execute(set_tag, &[&good]).await.unwrap();
    assert_eq!(
        a.send(actor, "POST", path, &key, changed, 409).await["code"],
        "IDEMPOTENCY_CONFLICT"
    );
    assert_eq!(a.send(actor, "POST", path, &key, body, 200).await, saved);
    assert_eq!(k15_counts(a).await, after);
    saved
}

#[tokio::test]
async fn kn2_k15_dispose_checks_before_replay_and_rolls_back_ack_audit_and_receipt() {
    let f = fixture().await;
    let (a, m, r) = (&f.app, &f.manager, &f.reception);
    let keeper = a.actor("stockkeeper").await;
    f.stock("GIẢ-HỦY-KN2", "2030-04-02", 4).await;
    f.prices(0, 100).await;
    for controlled in [false, true] {
        if controlled {
            a.post(m, POLICY, policy(0, Some(3))).await;
        }
        let visit = f.visit(true, true, 1).await;
        let sale = a
            .post(
                r,
                "drug-sales/pay",
                payment(&f.preview(visit, 1).await, 1, "cash", Value::Null),
            )
            .await;
        let request = a
            .post(
                r,
                "drug-sales/request",
                json!({
                    "sale_id":sale["sale_id"], "reason":"Trả giả",
                    "items":[{"drug_code":"FAKE01","quantity":1,"returned":0}]
                }),
            )
            .await;
        let refund = a
            .post(
                m,
                "drug-sales/approve",
                json!({"request_id":request["request_id"],"reason":"Duyệt giả","method":"cash"}),
            )
            .await;
        // Approval already posted a non-stock disposal. Confirming it is
        // a separate operation: it cannot change the lot balance again.
        let ack = guarded_adjustment(
            a,
            &keeper,
            "drug-sales/dispose",
            json!({"refund_id":refund["refund_id"],"reason":"Xác nhận tiêu hủy giả"}),
        )
        .await;
        assert_eq!(
            ack,
            json!({"refund_id":refund["refund_id"],"acknowledged":true})
        );
    }
    a.check(
        "SELECT (SELECT count(*) FROM v2.stock_disposal_acknowledgments)=2
         AND (SELECT count(*) FROM v2.stock_return_disposals)=2
         AND (SELECT count(*) FROM v2.audit_log WHERE action='stock.disposal_ack')=2
         AND (SELECT count(*) FROM v2.request_receipts WHERE operation='sale.dispose')=2",
    )
    .await;
    reconciled(a, m, &[2]).await;
}

#[tokio::test]
async fn kn2_k15_returns_refunds_and_cancellations_recheck_before_commit() {
    let f = fixture().await;
    let (a, m, r) = (&f.app, &f.manager, &f.reception);
    f.stock("GIẢ-KN2", "2030-04-02", 6).await;
    f.prices(0, 100).await;
    // In both cases K15 has no physical stock movement on return or void.
    // The first sale is ordinary and the second one controlled.
    for controlled in [false, true] {
        if controlled {
            a.post(m, POLICY, policy(0, Some(3))).await;
        }
        let visit = f.visit(true, true, 2).await;
        let sale = a
            .post(
                r,
                "drug-sales/pay",
                payment(&f.preview(visit, 2).await, 2, "cash", Value::Null),
            )
            .await;
        let request = guarded_adjustment(
            a,
            r,
            "drug-sales/request",
            json!({
                "sale_id":sale["sale_id"],"reason":"Trả giả",
                "items":[{"drug_code":"FAKE01","quantity":1,"returned":0}]
            }),
        )
        .await;
        if controlled {
            let refund = guarded_adjustment(
                a,
                m,
                "drug-sales/approve",
                json!({
                    "request_id":request["request_id"],"reason":"Duyệt hoàn giả",
                    "method":"transfer","transaction_code":"KN2-GIA-HOAN"
                }),
            )
            .await;
            assert_eq!(refund["amount"], 100);
        } else {
            guarded_adjustment(
                a,
                m,
                "drug-sales/reject",
                json!({"request_id":request["request_id"],"reason":"Từ chối giả"}),
            )
            .await;
            guarded_adjustment(
                a,
                m,
                "drug-sales/cancel",
                json!({"sale_id":sale["sale_id"],"reason":"Hủy giả"}),
            )
            .await;
        }
    }
    a.check(
        "SELECT (SELECT count(*) FROM v2.drug_return_requests)=2
        AND (SELECT count(*) FROM v2.drug_rejections)=1
        AND (SELECT count(*) FROM v2.drug_cancellations)=1
        AND (SELECT count(*) FROM v2.drug_refunds)=1
        AND (SELECT count(*) FROM v2.transfer_references WHERE source='drug_refund')=1
        AND (SELECT count(*) FROM v2.stock_return_disposals)=1",
    )
    .await;
    reconciled(a, m, &[2]).await;
}

#[tokio::test]
async fn k24_policy_authorization_validation_idempotency_and_audit() {
    let f = fixture().await;
    let (a, m) = (&f.app, &f.manager);
    let k = a.actor("stockkeeper").await;
    let catalog = json!({"action":"catalog","q":"FAKE01"});
    let original = query(a, &k, catalog.clone()).await;
    assert_eq!(original["items"][0]["status"], "ordinary");
    assert_eq!(original["items"][0]["version"], 0);
    assert!(original["items"][0]["max_quantity"].is_null());
    for role in ["doctor", "reception", "pharmacy", "admin", "lab_tech"] {
        let actor = a.actor(role).await;
        for body in [catalog.clone(), for_drug("ledger"), for_drug("balance")] {
            a.send(&actor, "POST", QUERY, "", body, 403).await;
        }
        a.send(&actor, "POST", POLICY, &random(), policy(0, None), 403)
            .await;
    }
    a.send(&k, "POST", POLICY, &random(), policy(0, None), 403)
        .await;
    a.send(m, "POST", POLICY, "", policy(0, None), 400).await;
    // There is no frozen stock unit before the first K14 receipt.
    assert_eq!(
        a.send(m, "POST", POLICY, &random(), policy(0, Some(3)), 422)
            .await["field"],
        "unit"
    );
    for (field, bad) in [
        ("max_quantity", json!(0)),
        ("max_quantity", json!(-1)),
        ("reason", json!("   ")),
        ("group_code", json!("ordinary")),
        ("drug_code", json!("FAKE-ABSENT")),
    ] {
        let mut body = policy(0, None);
        body[field] = bad;
        assert_eq!(
            a.send(m, "POST", POLICY, &random(), body, 422).await["field"],
            field
        );
    }
    a.check(
        "SELECT NOT EXISTS (SELECT FROM v2.controlled_policies)
        AND NOT EXISTS (SELECT FROM v2.audit_log WHERE action='controlled.policy')",
    )
    .await;
    let key = random();
    let saved = a.send(m, "POST", POLICY, &key, policy(0, None), 200).await;
    assert_eq!(saved["status"], "unconfigured");
    assert_eq!(saved["version"], 1);
    assert_eq!(
        a.send(m, "POST", POLICY, &key, policy(0, None), 200).await,
        saved
    );
    assert_eq!(
        a.send(m, "POST", POLICY, &key, policy(0, Some(2)), 409)
            .await["code"],
        "IDEMPOTENCY_CONFLICT"
    );
    assert_eq!(a.post(m, POLICY, policy(1, None)).await, saved);
    assert_eq!(
        query(a, &k, catalog.clone()).await["items"][0]["status"],
        "unconfigured"
    );
    f.stock("GIA-A", "2030-05-01", 8).await;
    let manager2 = a.actor("manager").await;
    let (key1, key2) = (random(), random());
    let (left, right) = tokio::join!(
        call(&a.router, m, "POST", POLICY, &key1, policy(1, Some(4))),
        call(
            &a.router,
            &manager2,
            "POST",
            POLICY,
            &key2,
            policy(1, Some(5))
        )
    );
    let current = winner(left, right, "STOCK_STALE");
    assert_eq!(current["version"], 2);
    let updated = query(a, &k, catalog).await;
    assert_eq!(updated["items"][0]["max_quantity"], current["max_quantity"]);
    assert_eq!(updated["items"][0]["status"], "configured");
    assert_eq!(updated["items"][0]["group_code"], "narcotic");
    a.check("SELECT count(*)=2 AND bool_and(p.reason='Phân loại giả K24' AND p.created_at IS NOT NULL
         AND EXISTS (SELECT FROM v2.user_roles u WHERE u.user_id=p.actor_id AND role_code='manager'))
         FROM v2.controlled_policies p").await;
    a.check(
        "SELECT count(*)=2 AND bool_and(actor_id IS NOT NULL AND occurred_at IS NOT NULL)
         FROM v2.audit_log WHERE action='controlled.policy'",
    )
    .await;
    a.check(
        "SELECT count(*)=1 AND bool_and(kind='receive' AND prior_balance=0 AND balance=8)
         FROM v2.controlled_ledger",
    )
    .await;
}

#[tokio::test]
async fn k24_ordinary_then_opening_per_lot_and_cap_on_whole_fefo_document() {
    let f = fixture().await;
    let (a, m) = (&f.app, &f.manager);
    let k = a.actor("stockkeeper").await;
    f.stock("GIA-XA", "2030-05-01", 6).await;
    f.stock("GIA-GAN", "2030-03-01", 3).await;
    a.post(&k, "stock/issue", issue(a, &k, 1, "GIA-THUONG").await)
        .await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.controlled_ledger)")
        .await;
    let old = issue(a, &k, 5, "GIA-CHO").await;
    a.post(m, POLICY, policy(0, None)).await;
    let initial = query(a, &k, for_drug("ledger")).await;
    assert_eq!(initial["items"].as_array().unwrap().len(), 2);
    assert_eq!(initial["summary"]["opening_recorded"], "8");
    assert_eq!(initial["summary"]["inbound"], "0");
    assert!(
        initial["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["kind"] == "opening"
                && row["prior_balance"] == 0
                && row["delta"] == row["balance"]
                && row["document_id"].is_null()
                && row["reason"] == "Phân loại giả K24")
    );
    reconciled(a, m, &[2, 6]).await;
    // An old signed preview cannot bypass a policy added after preview.
    for (limit, code) in [
        (None, "CONTROLLED_UNCONFIGURED"),
        (Some(4), "CONTROLLED_LIMIT"),
    ] {
        if limit.is_some() {
            a.post(m, POLICY, policy(1, limit)).await;
        }
        // 2+3 is over the synthetic cap 4, even though neither lot alone is.
        blocked(a, &k, "stock/preview", qty(5), code).await;
        blocked(a, &k, "stock/issue", old.clone(), code).await;
        assert_eq!(query(a, m, for_drug("ledger")).await, initial);
        a.check(
            "SELECT NOT EXISTS(SELECT FROM v2.stock_documents WHERE document='GIA-CHO')
            AND (SELECT count(*)=3 FROM v2.stock_entries)
            AND (SELECT count(*)=1 FROM v2.audit_log WHERE action='stock.issue')",
        )
        .await;
    }
    let body = issue(a, &k, 4, "GIA-DUNG-MUC").await;
    let key = random();
    let receipt = a
        .send(&k, "POST", "stock/issue", &key, body.clone(), 200)
        .await;
    assert_eq!(
        a.send(&k, "POST", "stock/issue", &key, body, 200).await,
        receipt
    );
    reconciled(a, &k, &[0, 4]).await;
    a.check("SELECT count(*)=2 AND count(DISTINCT e.document_id)=1 AND sum(k.delta)=-4
        AND bool_and(k.policy_version=2 AND k.balance=e.balance AND k.prior_balance=e.prior_balance)
        FROM v2.controlled_ledger k JOIN v2.stock_entries e ON k.entry_id=e.id WHERE k.kind='issue'").await;
    a.post(m, POLICY, policy(2, None)).await;
    blocked(a, &k, "stock/preview", qty(1), "CONTROLLED_UNCONFIGURED").await;
    a.check("SELECT count(*)=2 FROM v2.controlled_ledger WHERE kind='opening'")
        .await;
}

#[tokio::test]
async fn k24_sale_rechecks_limit_and_late_posting_failure_rolls_back_every_lot_and_payment() {
    let f = fixture().await;
    let (a, m, r) = (&f.app, &f.manager, &f.reception);
    let visit = f.visit(true, true, 6).await;
    f.stock("GIA-GAN", "2030-03-01", 2).await;
    f.stock("GIA-XA", "2030-05-01", 6).await;
    f.prices(0, 125).await;
    let p = f.preview(visit, 5).await;
    let body = payment(&p, 5, "transfer", json!("K24-CHUYEN-GIA"));
    let preview = json!({"visit_id":visit,"items":[qty(5)]});
    for (version, cap, code) in [
        (0, None, "CONTROLLED_UNCONFIGURED"),
        (1, Some(4), "CONTROLLED_LIMIT"),
    ] {
        a.post(m, POLICY, policy(version, cap)).await;
        blocked(a, r, "drug-sales/preview", preview.clone(), code).await;
        blocked(a, r, "drug-sales/pay", body.clone(), code).await;
    }
    a.post(m, POLICY, policy(2, Some(5))).await;
    let good = payment(
        &f.preview(visit, 5).await,
        5,
        "transfer",
        json!("K24-CHUYEN-GIA"),
    );
    // Fail only on the second FEFO posting. Verify K15 money, stock, audit
    // and the first lot's K24 posting roll back before retrying the same key.
    a.db.batch_execute(
        "CREATE TRIGGER fail_second_k24 BEFORE INSERT ON v2.controlled_ledger
        FOR EACH ROW WHEN (NEW.kind='issue' AND NEW.delta=-3)
        EXECUTE FUNCTION v2.reject_record_change()",
    )
    .await
    .unwrap();
    let key = random();
    a.send(r, "POST", "drug-sales/pay", &key, good.clone(), 503)
        .await;
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.drug_sales)
        AND NOT EXISTS(SELECT FROM v2.transfer_references)
        AND NOT EXISTS(SELECT FROM v2.stock_documents WHERE kind='issue')
        AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action='stock.sale_issue')
        AND NOT EXISTS(SELECT FROM v2.controlled_ledger WHERE kind='issue')",
    )
    .await;
    reconciled(a, m, &[2, 6]).await;
    a.db.batch_execute("DROP TRIGGER fail_second_k24 ON v2.controlled_ledger")
        .await
        .unwrap();
    let receipt = a
        .send(r, "POST", "drug-sales/pay", &key, good.clone(), 200)
        .await;
    assert_eq!(
        a.send(r, "POST", "drug-sales/pay", &key, good, 200).await,
        receipt
    );
    reconciled(a, m, &[0, 3]).await;
    let ledger = query(a, m, for_drug("ledger")).await;
    let rows: Vec<_> = ledger["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["kind"] == "issue")
        .collect();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row["prescription_id"], visit);
        assert_eq!(row["sale_id"], receipt["sale_id"]);
        assert!(row["prescription_version"].is_number());
        assert!(row.get("patient_id").is_none());
    }
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action='stock.sale_issue'")
        .await;
}

#[tokio::test]
async fn k24_count_reverse_expired_disposal_and_report_at_vietnam_midnight() {
    let f = fixture().await;
    let (a, m) = (&f.app, &f.manager);
    let k = a.actor("stockkeeper").await;
    a.post(m, POLICY, policy(0, None)).await;
    f.stock("GIA-HAN", "2030-01-01", 7).await;
    f.stock("GIA-CON", "2030-01-20", 9).await;
    let lots = a.get(&k, "stock/lots?drug_code=FAKE01").await;
    let id = &lots["items"][0]["lot_id"];
    let period = json!({"action":"ledger","drug_code":"FAKE01","lot_id":id,
        "from":"2030-01-02","to":"2030-01-02","limit":1});
    let today = query(a, m, period.clone()).await;
    assert_eq!(today["items"], json!([]));
    assert_eq!(today["summary"]["opening"], "7");
    a.db.batch_execute(
        "CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz
        LANGUAGE sql STABLE AS $$ SELECT TIMESTAMPTZ '2030-01-01 17:00:00+00' $$",
    )
    .await
    .unwrap();
    assert_eq!(a.get(&k, "stock/alerts").await["items"][0]["days_left"], -1);
    let mut original = None;
    let mut original_ledger = Value::Null;
    for (kind, count, before, after) in [
        ("adjust", Some(5), 7, 5),
        ("reverse", None, 5, 7),
        ("dispose", Some(7), 7, 0),
    ] {
        let lot = a.get(&k, "stock/lots?drug_code=FAKE01").await;
        let mut request = json!({"kind":kind,"lot_id":id,"version":lot["items"][0]["version"],
            "quantity":count,"original_id":original,"document":format!("GIA-{kind}"),
            "reason":"Kiểm tra giả K24"});
        if kind == "dispose" {
            request["quantity"] = json!(8);
            blocked(a, &k, "stock/request", request.clone(), "STOCK_SHORTAGE").await;
            request["quantity"] = json!(count);
        }
        a.send(m, "POST", "stock/request", &random(), request.clone(), 403)
            .await;
        a.post(&k, "stock/request", request).await;
        let pending = a.get(m, "stock/requests").await;
        let approve = json!({"request_id":pending["items"][0]["request_id"]});
        a.send(&k, "POST", "stock/approve", &random(), approve.clone(), 403)
            .await;
        reconciled(a, &k, &[before, 9]).await;
        a.post(m, "stock/approve", approve).await;
        reconciled(a, m, &[after, 9]).await;
        let report = query(a, m, period.clone()).await;
        let row = &report["items"][0];
        assert_eq!(row["kind"], kind);
        assert_eq!(row["lot_id"], *id);
        assert_eq!(row["prior_balance"], before);
        assert_eq!(row["balance"], after);
        assert_eq!(row["delta"], after - before);
        assert_eq!(row["reason"], "Kiểm tra giả K24");
        assert!(row["actor_id"].is_number() && row["occurred_at"].is_string());
        if kind == "adjust" {
            original = a.get(&k, "stock/ledger?kind=adjust").await["items"][0]["id"].as_i64();
            assert!(original.is_some());
            original_ledger = row["id"].clone();
        } else if kind == "reverse" {
            assert_eq!(row["original_id"], json!(original));
            assert_eq!(row["original_ledger_id"], original_ledger);
            original = None;
        }
    }
    let first = query(a, &k, period.clone()).await;
    assert_eq!(first["next_offset"], 1);
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        first["summary"],
        json!({"opening":"7","opening_recorded":"0",
        "inbound":"2","outbound":"9","closing":"0"})
    );
    let mut next = period;
    next["offset"] = first["next_offset"].clone();
    let second = query(a, &k, next).await;
    assert_eq!(second["summary"], first["summary"]);
    assert_eq!(second["items"][0]["kind"], "reverse");
    let prior = query(
        a,
        m,
        json!({"action":"ledger","drug_code":"FAKE01",
        "from":"2030-01-01","to":"2030-01-01"}),
    )
    .await;
    assert_eq!(prior["items"].as_array().unwrap().len(), 2);
    assert_eq!(prior["summary"]["inbound"], "16");
    assert_eq!(prior["summary"]["closing"], "16");
    assert_eq!(prior["items"][0]["source"], "Nguồn hàng giả");
    assert_eq!(
        query(a, m, json!({"action":"ledger","drug_code":"FAKE02"})).await["items"],
        json!([])
    );
    a.check(
        "SELECT count(*)=3 FROM v2.audit_log au
             JOIN v2.stock_approvals ap ON au.stock_document_id=ap.document_id
             JOIN v2.audit_log req ON req.stock_document_id=ap.document_id
             WHERE au.action='stock.approve' AND au.actor_id=ap.manager_id
             AND req.action='stock.request' AND req.actor_id=ap.requester_id",
    )
    .await;
    a.check("SELECT count(*)=5 AND count(DISTINCT entry_id)=5 FROM v2.controlled_ledger")
        .await;
    for table in ["controlled_policies", "controlled_ledger"] {
        for sql in [
            format!("UPDATE v2.{table} SET drug_code=drug_code"),
            format!("DELETE FROM v2.{table}"),
            format!("TRUNCATE v2.{table} CASCADE"),
        ] {
            assert!(a.db.batch_execute(&sql).await.is_err(), "{sql}");
        }
    }
}

#[tokio::test]
async fn k24_two_stockkeepers_cannot_overdraw_or_duplicate_issue() {
    let f = fixture().await;
    let a = &f.app;
    let left = a.actor("stockkeeper").await;
    let right = a.actor("stockkeeper").await;
    a.post(&f.manager, POLICY, policy(0, None)).await;
    f.stock("GIA-TRANH", "2030-04-01", 7).await;
    a.post(&f.manager, POLICY, policy(1, Some(8))).await;
    blocked(a, &left, "stock/preview", qty(8), "STOCK_SHORTAGE").await;
    let x = issue(a, &left, 5, "GIA-KHO-A").await;
    let y = issue(a, &right, 5, "GIA-KHO-B").await;
    let (key1, key2) = (random(), random());
    // Both transactions must actually contend on the K14 lock. Release
    // when PostgreSQL reports both blocked (no timing/sleep assumption).
    let locker = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    locker.batch_execute("BEGIN").await.unwrap();
    let pid: i32 = locker
        .query_one(
            "SELECT pg_backend_pid() FROM v2.drugs WHERE code='FAKE01' FOR NO KEY UPDATE",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let (one, two, ()) = tokio::join!(
        call(&a.router, &left, "POST", "stock/issue", &key1, x),
        call(&a.router, &right, "POST", "stock/issue", &key2, y),
        async {
            let observed = tokio::time::timeout(std::time::Duration::from_secs(15), async {
                loop {
                    let blocked: bool =
                        a.db.query_one(
                            "WITH RECURSIVE waiting(pid) AS (
                        SELECT $1::int UNION SELECT a.pid FROM pg_stat_activity a
                        JOIN waiting w ON w.pid=ANY(pg_blocking_pids(a.pid))
                        WHERE a.datname=current_database())
                        SELECT count(*)>=3 FROM waiting",
                            &[&pid],
                        )
                        .await
                        .unwrap()
                        .get(0);
                    if blocked {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await;
            locker.batch_execute("COMMIT").await.unwrap();
            observed.expect("both K24 issues must queue on the same drug");
        }
    );
    winner(one, two, "STOCK_SHORTAGE");
    reconciled(a, &left, &[2]).await;
    a.check(
        "SELECT count(*)=1 AND bool_and(e.delta=-5 AND k.prior_balance=7 AND k.balance=2)
        FROM v2.controlled_ledger k JOIN v2.stock_entries e ON k.entry_id=e.id
        JOIN v2.audit_log au ON au.stock_document_id=e.document_id
        WHERE k.kind='issue' AND au.action='stock.issue'",
    )
    .await;
    a.check("SELECT count(*)=1 FROM v2.request_receipts WHERE operation='stock.issue'")
        .await;
}
