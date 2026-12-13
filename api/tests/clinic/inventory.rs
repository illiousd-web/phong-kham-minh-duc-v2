//! K14 tests on a disposable PostgreSQL, exercise the real registered API.
//! All dates, lot numbers, catalogue items and documents are synthetic.
use super::*;
use store::auth::{Permission, Session};

async fn fixture() -> (App, String, String) {
    let mut app = App::start().await;
    let admin = app.actor("admin").await;
    let session = Session::begin(&mut app.db, &admin, Permission::Admin)
        .await
        .unwrap();
    session
        .import_drugs(include_bytes!("../../../docs/drugs.fake.csv"))
        .await
        .unwrap();
    session.commit().await.unwrap();
    clock(&app, "2029-12-31 17:00:00+00").await;
    let stockkeeper = app.actor("stockkeeper").await;
    let manager = app.actor("manager").await;
    (app, stockkeeper, manager)
}

async fn clock(app: &App, moment: &str) {
    app.db
        .batch_execute(&format!(
            "CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz LANGUAGE sql STABLE
             AS $$ SELECT TIMESTAMPTZ '{moment}' $$"
        ))
        .await
        .unwrap();
}

fn receive(lot: &str, expiry: &str, received: &str, packs: i64, factor: i64) -> Value {
    json!({
        "drug_code":"FAKE01","catalog_revision":1,"unit":"viên","lot_number":lot,"expires_on":expiry,
        "received_on":received,"pack_unit":"hộp","pack_count":packs,
        "units_per_pack":factor,"document":format!("K14-GIẢ-{lot}"),"source":"Nguồn giả"
    })
}

async fn preview(app: &App, k: &str, quantity: i64) -> Value {
    app.send(
        k,
        "POST",
        "stock/preview",
        "",
        json!({"drug_code":"FAKE01","quantity":quantity}),
        200,
    )
    .await
}

fn issue(p: &Value, quantity: i64, document: &str) -> Value {
    json!({"drug_code":"FAKE01","quantity":quantity,
        "preview_token":p["preview_token"],"document":document})
}

async fn avail(app: &App, actor: &str) -> Value {
    app.get(actor, "stock/available?q=FAKE01").await["items"][0].clone()
}

#[tokio::test]
async fn k14_role_is_distinct_unit_is_fixed_and_replay_is_atomic() {
    let (a, k, m) = fixture().await;
    let d = a.actor("doctor").await;
    let r = a.actor("reception").await;
    let pharmacy = a.actor("pharmacy").await;
    let admin = a.actor("admin").await;
    a.check("SELECT count(*)=1 FROM v2.roles WHERE code='stockkeeper'")
        .await;
    let first = receive("THU-A", "2030-04-02", "2030-01-01", 2, 10);
    let mut second_warehouse = first.clone();
    second_warehouse["warehouse_id"] = json!(2);
    a.send(
        &k,
        "POST",
        "stock/receive",
        &random(),
        second_warehouse,
        400,
    )
    .await;
    let key = random();
    let ack = a
        .send(&k, "POST", "stock/receive", &key, first.clone(), 200)
        .await;
    assert_eq!(
        a.send(&k, "POST", "stock/receive", &key, first.clone(), 200)
            .await,
        ack
    );
    let another = a.actor("stockkeeper").await;
    let mut duplicate = first.clone();
    duplicate["document"] = json!("k14-gia-thu-a");
    assert_eq!(
        a.send(&another, "POST", "stock/receive", &random(), duplicate, 409)
            .await["code"],
        "STOCK_DUPLICATE"
    );
    let mut tampered = first.clone();
    tampered["pack_count"] = json!(8);
    assert_eq!(
        a.send(&k, "POST", "stock/receive", &key, tampered, 409)
            .await["code"],
        "IDEMPOTENCY_CONFLICT"
    );
    for role in [&d, &r, &m, &pharmacy, &admin] {
        a.send(role, "POST", "stock/receive", &random(), first.clone(), 403)
            .await;
    }
    for role in [&d, &r, &m, &k] {
        let item = avail(&a, role).await;
        assert_eq!(item["available"], 20);
        assert_eq!(item["unit"], "viên");
        for prohibited in [
            "lot_id",
            "lot_number",
            "balance",
            "source",
            "document",
            "ledger",
            "actor_id",
        ] {
            assert!(item.get(prohibited).is_none());
        }
    }
    for role in [&d, &r, &admin, &pharmacy] {
        for path in [
            "stock/lots",
            "stock/ledger",
            "stock/alerts",
            "stock/requests",
        ] {
            a.send(role, "GET", path, "", Value::Null, 403).await;
        }
    }
    for path in [
        "stock/lots",
        "stock/ledger",
        "stock/alerts",
        "stock/requests",
        "stock/available",
    ] {
        a.send("", "GET", path, "", Value::Null, 401).await;
    }
    for body in [
        receive("THU-HET", "2029-12-31", "2029-12-31", 1, 1),
        receive("THU-TRAN", "2030-04-01", "2030-01-01", i64::MAX, 2),
        receive("THU-AM", "2030-04-01", "2030-01-01", -1, 1),
        receive("THU-TUONG-LAI", "2030-04-01", "2030-01-02", 1, 1),
    ] {
        let (status, _) = call(&a.router, &k, "POST", "stock/receive", &random(), body).await;
        assert!(matches!(status, 400 | 409 | 422));
    }
    let mut unit = receive("THU-DON-VI", "2030-04-01", "2030-01-01", 1, 1);
    unit["unit"] = json!("ống");
    let (status, _) = call(&a.router, &k, "POST", "stock/receive", &random(), unit).await;
    assert!(matches!(status, 400 | 409 | 422));
    let list = a.get(&m, "stock/lots?drug_code=FAKE01").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["balance"], 20);
    assert_eq!(avail(&a, &k).await["available"], 20);
    a.send(
        &r,
        "POST",
        "stock/preview",
        "",
        json!({"drug_code":"FAKE01","quantity":1}),
        403,
    )
    .await;
}

#[tokio::test]
async fn k14_fefo_alert_boundary_and_preview_recheck_at_vietnam_midnight() {
    let (a, k, m) = fixture().await;
    for body in [
        receive("D91", "2030-04-02", "2029-12-31", 4, 1),
        receive("D90", "2030-04-01", "2029-12-31", 5, 1),
        receive("SAU", "2030-01-05", "2030-01-01", 2, 1),
        receive("TRUOC", "2030-01-05", "2029-12-30", 3, 1),
        receive("D0", "2030-01-01", "2029-12-30", 2, 1),
    ] {
        a.post(&k, "stock/receive", body).await;
    }

    let alerts = a.get(&m, "stock/alerts").await;
    let rows = alerts["items"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row["days_left"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        vec![0, 4, 4, 90]
    );
    assert!(!rows.iter().any(|row| row["lot_number"] == "D91"));
    let p = preview(&a, &k, 8).await;
    assert!(p["preview_token"].is_string());
    assert_eq!(
        p["allocations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| (
                line["lot_number"].as_str().unwrap(),
                line["quantity"].as_i64().unwrap()
            ))
            .collect::<Vec<_>>(),
        vec![("D0", 2), ("TRUOC", 3), ("SAU", 2), ("D90", 1)]
    );
    let mut changed = issue(&p, 9, "GIA-DOI-LUONG");
    let (status, _) = call(
        &a.router,
        &k,
        "POST",
        "stock/issue",
        &random(),
        changed.clone(),
    )
    .await;
    assert_eq!(status, 409);
    changed["quantity"] = json!(8);
    let other = a.actor("stockkeeper").await;
    a.send(
        &other,
        "POST",
        "stock/issue",
        &random(),
        changed.clone(),
        409,
    )
    .await;
    clock(&a, "2030-01-01 17:00:00+00").await;
    a.send(&k, "POST", "stock/issue", &random(), changed, 409)
        .await;
    assert_eq!(avail(&a, &k).await["available"], 14);
    let alerts = a.get(&m, "stock/alerts").await;
    assert_eq!(alerts["items"][0]["lot_number"], "D0");
    assert_eq!(alerts["items"][0]["days_left"], -1);
    let now = preview(&a, &k, 6).await;
    assert_eq!(now["allocations"][0]["lot_number"], "TRUOC");
    assert_eq!(now["allocations"][1]["lot_number"], "SAU");
    assert_eq!(now["allocations"][2]["lot_number"], "D90");
    a.post(&k, "stock/issue", issue(&now, 6, "GIA-XUAT-SAU-NGAY"))
        .await;
    assert_eq!(avail(&a, &k).await["available"], 8);
    let lots = a.get(&m, "stock/lots?drug_code=FAKE01").await;
    assert!(
        lots["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|lot| lot["lot_number"] == "D0" && lot["balance"] == 2)
    );
    a.send(
        &k,
        "POST",
        "stock/preview",
        "",
        json!({"drug_code":"FAKE01","quantity":9}),
        409,
    )
    .await;
}

#[tokio::test]
async fn k14_concurrent_issuance_has_one_winner_and_cannot_overdraw() {
    let (a, k, _) = fixture().await;
    let other = a.actor("stockkeeper").await;
    a.post(
        &k,
        "stock/receive",
        receive("GIA-DONG-THOI", "2030-04-02", "2030-01-01", 10, 1),
    )
    .await;
    let x = preview(&a, &k, 7).await;
    let y = preview(&a, &other, 7).await;
    let (key1, key2) = (random(), random());
    let (body1, body2) = (issue(&x, 7, "GIA-X01"), issue(&y, 7, "GIA-X02"));
    a.db.batch_execute("BEGIN").await.unwrap();
    let anchor: i32 =
        a.db.query_one("SELECT pg_backend_pid()", &[])
            .await
            .unwrap()
            .get(0);
    a.db.query_one(
        "SELECT code FROM v2.drugs WHERE code='FAKE01' FOR NO KEY UPDATE",
        &[],
    )
    .await
    .unwrap();
    let monitor = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let (left, right, ()) = tokio::join!(
        call(&a.router, &k, "POST", "stock/issue", &key1, body1.clone()),
        call(
            &a.router,
            &other,
            "POST",
            "stock/issue",
            &key2,
            body2.clone()
        ),
        async {
            let result=tokio::time::timeout(std::time::Duration::from_secs(15), async {
                loop {
                    let waiters: i64=monitor.query_one(
                       "WITH RECURSIVE waiting(pid) AS (
                         SELECT $1::int UNION
                         SELECT a.pid FROM pg_stat_activity a JOIN waiting w ON w.pid=ANY(pg_blocking_pids(a.pid))
                         WHERE a.datname=current_database()) SELECT count(*)-1 FROM waiting",
                       &[&anchor]).await.unwrap().get(0);
                    if waiters>=2 { break; }
                    tokio::task::yield_now().await;
                }
            }).await;
            a.db.batch_execute("COMMIT").await.unwrap();
            result.expect("the two independent actors must wait on the same stock write lock");
        }
    );
    assert!(
        matches!((left.0, right.0), (200, 409) | (409, 200)),
        "{left:?} / {right:?}"
    );
    let (actor, key, body, outcome) = if left.0 == 200 {
        (&k, key1, body1, left.1)
    } else {
        (&other, key2, body2, right.1)
    };
    assert_eq!(
        a.send(actor, "POST", "stock/issue", &key, body, 200).await,
        outcome
    );
    assert_eq!(avail(&a, &k).await["available"], 3);
    a.send(
        &k,
        "POST",
        "stock/preview",
        "",
        json!({"drug_code":"FAKE01","quantity":4}),
        409,
    )
    .await;
    let ledger = a.get(&k, "stock/ledger?drug_code=FAKE01&kind=issue").await;
    assert_eq!(ledger["items"].as_array().unwrap().len(), 1);
}

async fn lot(a: &App, actor: &str) -> Value {
    a.get(actor, "stock/lots?drug_code=FAKE01").await["items"][0].clone()
}

fn change(l: &Value, kind: &str, doc: &str, quantity: Option<i64>, original: Option<i64>) -> Value {
    json!({"kind":kind,"lot_id":l["lot_id"],"version":l["version"],"document":doc,
        "reason":"Đối soát kho giả","quantity":quantity,"original_id":original})
}

async fn pending_request(a: &App, k: &str, m: &str, body: Value, old: i64) -> Value {
    let doc = body["document"].clone();
    let receipt = a.post(k, "stock/request", body).await;
    assert_eq!(receipt["document"], doc);
    assert_eq!(avail(a, k).await["available"], old);
    a.get(m, "stock/requests").await["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["document"] == doc)
        .expect("pending request")
        .clone()
}

#[tokio::test]
async fn k14_approval_reversal_and_stock_ledger_are_immutable() {
    let (a, k, m) = fixture().await;
    a.db.execute(
        "INSERT INTO v2.user_roles(user_id,role_code)
        SELECT user_id,'manager' FROM v2.sessions WHERE token_hash=$1",
        &[&&Sha256::digest(k.as_bytes())[..]],
    )
    .await
    .unwrap();
    a.post(
        &k,
        "stock/receive",
        receive("GIA-SO", "2030-04-02", "2030-01-01", 6, 2),
    )
    .await;
    let p = preview(&a, &k, 5).await;
    a.post(&k, "stock/issue", issue(&p, 5, "GIA-SO-XUAT")).await;
    let issue_ledger = a
        .get(
            &m,
            "stock/ledger?drug_code=FAKE01&lot_number=GIA-SO&kind=issue",
        )
        .await;
    let original = issue_ledger["items"][0]["id"].as_i64().unwrap();
    let l = lot(&a, &k).await;
    assert_eq!(l["balance"], 7);
    let fix = change(&l, "reverse", "GIA-SO-DAO", None, Some(original));
    let request = pending_request(&a, &k, &m, fix, 7).await;
    let approve = json!({"request_id":request["request_id"]});
    a.send(&k, "POST", "stock/approve", &random(), approve.clone(), 403)
        .await;
    let key = random();
    let result = a
        .send(&m, "POST", "stock/approve", &key, approve.clone(), 200)
        .await;
    assert_eq!(
        a.send(&m, "POST", "stock/approve", &key, approve, 200)
            .await,
        result
    );
    let reversed = lot(&a, &k).await;
    assert_eq!(reversed["balance"], 12);
    let twice = change(&reversed, "reverse", "GIA-SO-DAO-LAI", None, Some(original));
    a.send(&k, "POST", "stock/request", &random(), twice, 409)
        .await;

    let mut absent = change(&reversed, "dispose", "GIA-SO-LY-DO", Some(2), None);
    absent["reason"] = json!(" \u{2060}");
    a.send(&k, "POST", "stock/request", &random(), absent, 422)
        .await;
    let disposed = pending_request(
        &a,
        &k,
        &m,
        change(&reversed, "dispose", "GIA-SO-HUY", Some(2), None),
        12,
    )
    .await;
    a.post(
        &m,
        "stock/approve",
        json!({"request_id":disposed["request_id"]}),
    )
    .await;
    let before_count = lot(&a, &k).await;
    let counted = pending_request(
        &a,
        &k,
        &m,
        change(&before_count, "adjust", "GIA-SO-KIEM", Some(6), None),
        10,
    )
    .await;
    a.post(
        &m,
        "stock/approve",
        json!({"request_id":counted["request_id"]}),
    )
    .await;
    assert_eq!(avail(&a, &k).await["available"], 6);

    let ledger = a
        .get(
            &m,
            "stock/ledger?drug_code=FAKE01&lot_number=GIA-SO&from=2030-01-01&to=2030-01-01",
        )
        .await;
    let entries = ledger["items"].as_array().unwrap();
    assert_eq!(entries.len(), 5);
    assert_eq!(
        entries
            .iter()
            .map(|v| v["delta"].as_i64().unwrap())
            .sum::<i64>(),
        6
    );
    let reversal = entries.iter().find(|v| v["kind"] == "reverse").unwrap();
    assert_eq!(reversal["original_id"], original);
    assert_eq!(reversal["balance"], 12);
    assert!(reversal["approved_by"].is_string());
    let intake = entries.iter().find(|v| v["kind"] == "receive").unwrap();
    assert_eq!(
        (
            intake["pack_count"].as_i64(),
            intake["units_per_pack"].as_i64(),
            intake["delta"].as_i64()
        ),
        (Some(6), Some(2), Some(12))
    );
    assert_eq!(
        a.get(
            &m,
            "stock/ledger?drug_code=FAKE01&lot_number=GIA-SO&kind=issue"
        )
        .await,
        issue_ledger
    );

    for sql in [
        "UPDATE v2.stock_entries SET delta=4",
        "DELETE FROM v2.stock_entries",
        "TRUNCATE v2.stock_entries",
        "DELETE FROM v2.stock_documents",
    ] {
        assert!(a.db.batch_execute(sql).await.is_err(), "{sql}");
    }
}

#[tokio::test]
async fn k14_stale_approval_cannot_consume_changed_stock() {
    let (a, k, m) = fixture().await;
    a.post(
        &k,
        "stock/receive",
        receive("GIA-STALE", "2030-04-02", "2030-01-01", 10, 1),
    )
    .await;
    let l = lot(&a, &k).await;
    let x = pending_request(
        &a,
        &k,
        &m,
        change(&l, "dispose", "GIA-STALE-HUY", Some(8), None),
        10,
    )
    .await;
    let before = preview(&a, &k, 6).await;
    a.post(&k, "stock/issue", issue(&before, 6, "GIA-STALE-XUAT"))
        .await;
    a.send(
        &m,
        "POST",
        "stock/approve",
        &random(),
        json!({"request_id":x["request_id"]}),
        409,
    )
    .await;
    assert_eq!(avail(&a, &k).await["available"], 4);
    assert_eq!(
        a.get(&m, "stock/ledger?kind=dispose").await["items"],
        json!([])
    );
}

#[tokio::test]
async fn k14_drug_total_is_checked_across_lots() {
    let (a, k, _) = fixture().await;
    a.post(
        &k,
        "stock/receive",
        receive("GIA-MAX", "2030-04-02", "2030-01-01", i64::MAX, 1),
    )
    .await;
    assert_eq!(avail(&a, &k).await["available"].as_i64(), Some(i64::MAX));
    let (status, _) = call(
        &a.router,
        &k,
        "POST",
        "stock/receive",
        &random(),
        receive("GIA-TRAN", "2030-04-02", "2030-01-01", 1, 1),
    )
    .await;
    assert!(matches!(status, 409 | 422));
    assert_eq!(avail(&a, &k).await["available"].as_i64(), Some(i64::MAX));
    assert_eq!(
        a.get(&k, "stock/lots?drug_code=FAKE01").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn k14_when_audit_fails_stock_and_dedup_roll_back_together() {
    let (a, k, _) = fixture().await;
    let body = receive("GIA-ROLLBACK", "2030-04-02", "2030-01-01", 2, 10);
    let key = random();
    a.db.batch_execute(
        "CREATE TRIGGER fail_stock_audit BEFORE INSERT ON v2.audit_log FOR EACH ROW
        WHEN(NEW.action='stock.receive') EXECUTE FUNCTION v2.reject_record_change()",
    )
    .await
    .unwrap();
    a.send(&k, "POST", "stock/receive", &key, body.clone(), 503)
        .await;
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.stock_entries)
      AND NOT EXISTS(SELECT FROM v2.stock_documents)
      AND NOT EXISTS(SELECT FROM v2.stock_lots)
      AND NOT EXISTS(SELECT FROM v2.request_receipts WHERE operation='stock.receive')",
    )
    .await;
    a.db.batch_execute("DROP TRIGGER fail_stock_audit ON v2.audit_log")
        .await
        .unwrap();
    a.send(&k, "POST", "stock/receive", &key, body, 200).await;
    a.check("SELECT (SELECT count(*) FROM v2.stock_entries)=1 AND
     (SELECT count(*) FROM v2.audit_log WHERE action='stock.receive' AND stock_document_id IS NOT NULL)=1").await;
    assert_eq!(avail(&a, &k).await["available"], 20);
}

#[tokio::test]
async fn k14_catalog_identity_is_not_reusable_for_another_stocked_drug() {
    let (mut a, k, _) = fixture().await;
    let admin = a.actor("admin").await;
    // Revision 1 is stale on FAKE02 after an ordinary K8 pre-stock edit.
    let s = Session::begin(&mut a.db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_drugs(
        "code,name,ingredient,strength\nFAKE02,Thuốc Giả Xanh,Hoạt Chất Mẫu B,Mức giả B sửa\n"
            .as_bytes(),
    )
    .await
    .unwrap();
    s.commit().await.unwrap();
    a.db.execute(
        "UPDATE v2.drugs SET ingredients_verified=false WHERE code='FAKE03'",
        &[],
    )
    .await
    .unwrap();
    let mut unverified = receive("GIA-CHUA-XM", "2030-04-02", "2030-01-01", 1, 1);
    unverified["drug_code"] = json!("FAKE03");
    assert_eq!(
        a.send(&k, "POST", "stock/receive", &random(), unverified, 409)
            .await["code"],
        "STOCK_UNVERIFIED"
    );
    let mut outdated = receive("GIA-MA-CU", "2030-04-02", "2030-01-01", 1, 1);
    outdated["drug_code"] = json!("FAKE02");
    a.send(&k, "POST", "stock/receive", &random(), outdated, 409)
        .await;
    a.post(
        &k,
        "stock/receive",
        receive("GIA-GIU-MA", "2030-04-02", "2030-01-01", 3, 1),
    )
    .await;
    let s = Session::begin(&mut a.db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_drugs(
        "code,name,ingredient,strength\nFAKE01,Thuốc Giả Đỏ,Hoạt Chất Mẫu A,Mức giả A\n".as_bytes(),
    )
    .await
    .unwrap();
    s.commit().await.unwrap();
    let s = Session::begin(&mut a.db, &admin, Permission::Admin)
        .await
        .unwrap();
    assert!(s.import_drugs(
        "code,name,ingredient,strength\nFAKE99,Thuốc mẫu khác,Chất giả,Liều giả\nFAKE01,Thuốc Giả Đỏ,Hoạt Chất Giả Khác,Mức giả khác\n".as_bytes()
    ).await.is_err());
    drop(s);
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.drugs WHERE code='FAKE99')
      AND EXISTS(SELECT FROM v2.drugs WHERE code='FAKE01' AND revision=1 AND strength='Mức giả A')",
    )
    .await;
    assert_eq!(avail(&a, &k).await["available"], 3);
}

#[tokio::test]
async fn k14_new_earlier_lot_invalidates_preview_even_with_enough_stock() {
    let (a, k, _) = fixture().await;
    a.post(
        &k,
        "stock/receive",
        receive("GIA-XA", "2030-04-02", "2030-01-01", 10, 1),
    )
    .await;
    let old = preview(&a, &k, 4).await;
    let other = a.actor("stockkeeper").await;
    a.post(
        &other,
        "stock/receive",
        receive("GIA-GAN", "2030-01-02", "2030-01-01", 2, 1),
    )
    .await;
    assert_eq!(
        a.send(
            &k,
            "POST",
            "stock/issue",
            &random(),
            issue(&old, 4, "GIA-CU"),
            409
        )
        .await["code"],
        "STOCK_STALE"
    );
    assert_eq!(avail(&a, &k).await["available"], 12);
    let new = preview(&a, &k, 4).await;
    assert_eq!(new["allocations"][0]["lot_number"], "GIA-GAN");
    assert_eq!(new["allocations"][1]["lot_number"], "GIA-XA");
    a.post(&k, "stock/issue", issue(&new, 4, "GIA-MOI")).await;
    assert_eq!(avail(&a, &k).await["available"], 8);
}

#[tokio::test]
async fn k14_fefo_tie_uses_earliest_receipt_that_was_not_reversed() {
    let (a, k, m) = fixture().await;
    a.post(
        &k,
        "stock/receive",
        receive("GIA-DAO-A", "2030-04-02", "2029-12-28", 2, 1),
    )
    .await;
    a.post(
        &k,
        "stock/receive",
        receive("GIA-DAO-B", "2030-04-02", "2029-12-30", 1, 1),
    )
    .await;
    let mut replenish = receive("GIA-DAO-A", "2030-04-02", "2029-12-31", 1, 1);
    replenish["document"] = json!("GIA-DAO-A-LAN-HAI");
    a.post(&k, "stock/receive", replenish).await;
    assert_eq!(
        preview(&a, &k, 1).await["allocations"][0]["lot_number"],
        "GIA-DAO-A"
    );
    let receipts = a
        .get(&m, "stock/ledger?lot_number=GIA-DAO-A&kind=receive")
        .await;
    let old = receipts["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["document"] == "K14-GIẢ-GIA-DAO-A")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let lots = a.get(&k, "stock/lots?drug_code=FAKE01").await;
    let first = lots["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["lot_number"] == "GIA-DAO-A")
        .unwrap();
    let q = pending_request(
        &a,
        &k,
        &m,
        change(first, "reverse", "GIA-DAO-PN", None, Some(old)),
        4,
    )
    .await;
    a.post(&m, "stock/approve", json!({"request_id":q["request_id"]}))
        .await;
    assert_eq!(
        preview(&a, &k, 2).await["allocations"][0]["lot_number"],
        "GIA-DAO-B"
    );
    assert_eq!(avail(&a, &k).await["available"], 2);
}
