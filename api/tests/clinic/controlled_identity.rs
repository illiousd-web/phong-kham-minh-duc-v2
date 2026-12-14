//! K8 ↔ K24: the same synthetic code must never transfer a policy to a
//! different formulation. All quantities and unit examples are fictitious.
use super::*;
use store::auth::{Permission, Session};

const PENDING: &str = "CONTROLLED_RECONFIRM";
const ORIGINAL: &str = "Thuốc Giả Đỏ,Hoạt Chất Mẫu A,Mức giả A";
const COMBINATION: &str = "Thuốc Giả Đỏ,Hoạt Chất Mẫu A;Chất giả B,Mức giả A";

fn csv(fields: &str) -> String {
    format!("code,name,ingredient,strength\nFAKE01,{fields}\n")
}

async fn connection() -> Client {
    store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap()
}

async fn import(a: &App, fields: &str) -> Result<(), String> {
    let admin = a.actor("admin").await;
    let mut db = connection().await;
    let s = Session::begin(&mut db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_drugs(csv(fields).as_bytes()).await?;
    s.commit().await.unwrap();
    Ok(())
}

async fn catalog(a: &App, actor: &str) -> Value {
    query(a, actor, json!({"action":"catalog","q":"FAKE01"})).await["items"][0].clone()
}

fn receive(revision: i64) -> Value {
    json!({"drug_code":"FAKE01","catalog_revision":revision,
        "unit":"viên","lot_number":"K24-GIA","expires_on":"2030-05-01","received_on":"2029-12-31",
        "pack_unit":"viên","pack_count":8,"units_per_pack":1,
        "document":"K24-NHAP-GIA","source":"Nguồn hàng giả"})
}

fn reconfirm(version: i64, row: &Value) -> Value {
    let mut p = policy(version, None);
    p["catalog_revision"] = row["catalog_revision"].clone();
    p["identity_token"] = row["identity_token"].clone();
    p["confirm_identity"] = json!(true);
    p["reason"] = json!("Đã đối chiếu chế phẩm giả");
    p
}

async fn check_blocked(a: &App, k: &str, revision: i64) {
    blocked(a, k, "stock/receive", receive(revision), PENDING).await;
    blocked(a, k, "stock/preview", qty(1), PENDING).await;
    let body = json!({"drug_code":"FAKE01","quantity":1,"document":"K24-XUAT-GIA",
        "preview_token":"00"});
    blocked(a, k, "stock/issue", body, PENDING).await;
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.stock_units)
        AND NOT EXISTS(SELECT FROM v2.stock_documents)
        AND NOT EXISTS(SELECT FROM v2.controlled_ledger)",
    )
    .await;
}

#[tokio::test]
async fn k24_k8_cosmetic_revision_then_ingredient_change_and_restore_stays_pending() {
    let f = fixture().await;
    let (a, m) = (&f.app, &f.manager);
    let k = a.actor("stockkeeper").await;
    a.post(m, POLICY, policy(0, None)).await;
    let locked = catalog(a, &k).await["locked_identity"].clone();
    assert_eq!(locked["revision"], 1);
    assert_eq!(locked["verified"], true);
    assert_eq!(locked["ingredients"].as_array().unwrap().len(), 1);
    assert_eq!(locked["strength"], "Mức giả A");

    import(a, "Nhãn giả đổi tên, HOẠT  Chất Mẫu A ,MỨC \u{a0} GIẢ A")
        .await
        .unwrap();
    let row = catalog(a, &k).await;
    assert_eq!(row["catalog_revision"], 2);
    assert_eq!(row["status"], "unconfigured");
    assert_eq!(row["locked_identity"], locked);
    import(a, COMBINATION).await.unwrap();
    let changed = catalog(a, &k).await;
    assert_eq!(changed["status"], "reconfirmation_required");
    assert_eq!(changed["locked_identity"], locked);
    assert_eq!(changed["current_identity"]["revision"], 3);
    assert_eq!(
        changed["current_identity"]["ingredients"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        changed["block_reason"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    check_blocked(a, &k, 3).await;

    // A current K8 prescription and current K15 price cannot bypass K24.
    let visit = f.visit(true, true, 2).await;
    f.prices(0, 125).await;
    let choice = json!({"visit_id":visit,"items":[qty(1)]});
    blocked(a, &f.reception, "drug-sales/preview", choice, PENDING).await;
    let sale = payment(
        &json!({"visit_id":visit,"total":125,"preview_token":"00"}),
        1,
        "cash",
        Value::Null,
    );
    blocked(a, &f.reception, "drug-sales/pay", sale, PENDING).await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.drug_sales)")
        .await;

    import(a, ORIGINAL).await.unwrap();
    let restored = catalog(a, m).await;
    assert_eq!(restored["current_identity"]["revision"], 4);
    assert_eq!(restored["status"], "reconfirmation_required");
    assert_eq!(restored["locked_identity"], locked);
    check_blocked(a, &k, 4).await;
    blocked(a, m, POLICY, reconfirm(1, &changed), "STOCK_STALE").await;
    let mut ordinary = policy(1, None);
    ordinary["catalog_revision"] = json!(4);
    blocked(a, m, POLICY, ordinary, PENDING).await;
    let confirm = reconfirm(1, &restored);
    let mut missing = confirm.clone();
    missing.as_object_mut().unwrap().remove("identity_token");
    blocked(a, m, POLICY, missing, "STOCK_STALE").await;
    a.send(&k, "POST", POLICY, &random(), confirm.clone(), 403)
        .await;
    let mut no_reason = confirm.clone();
    no_reason["reason"] = json!("  ");
    assert_eq!(
        a.send(m, "POST", POLICY, &random(), no_reason, 422).await["field"],
        "reason"
    );
    let mut omitted = confirm.clone();
    omitted.as_object_mut().unwrap().remove("max_quantity");
    a.send(m, "POST", POLICY, &random(), omitted, 400).await;
    a.check(
        "SELECT (SELECT count(*)=1 FROM v2.controlled_policies)
        AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action='controlled.policy_reconfirm')",
    )
    .await;

    // Explicit null is the only possible choice before K14 freezes a unit.
    let key = random();
    let saved = a.send(m, "POST", POLICY, &key, confirm.clone(), 200).await;
    assert_eq!(saved["version"], 2);
    assert_eq!(saved["status"], "unconfigured");
    assert_eq!(
        a.send(m, "POST", POLICY, &key, confirm.clone(), 200).await,
        saved
    );
    blocked(a, m, POLICY, confirm, "STOCK_STALE").await;
    assert_eq!(
        catalog(a, &k).await["locked_identity"],
        restored["current_identity"]
    );
    a.check(
        "SELECT count(*)=1 FROM v2.controlled_policies p
        JOIN v2.controlled_policies old ON p.drug_code=old.drug_code AND p.version=old.version+1
        JOIN v2.audit_log au ON au.actor_id=p.actor_id AND au.action='controlled.policy_reconfirm'
        WHERE old.catalog_revision=1 AND p.catalog_revision=4 AND p.reconfirmed
          AND p.reason='Đã đối chiếu chế phẩm giả' AND p.max_quantity IS NULL
          AND p.created_at IS NOT NULL AND au.occurred_at IS NOT NULL",
    )
    .await;
    a.post(&k, "stock/receive", receive(4)).await;
    blocked(a, &k, "stock/preview", qty(1), "CONTROLLED_UNCONFIGURED").await;
    let mut limit = policy(2, Some(2));
    limit["catalog_revision"] = json!(4);
    a.post(m, POLICY, limit).await;
    let locked = catalog(a, &k).await["locked_identity"].clone();
    assert_eq!(locked["stock_unit"], "viên");
    a.post(&k, "stock/issue", issue(a, &k, 2, "GIA-CAP").await)
        .await;
    reconciled(a, &k, &[6]).await;

    // K14's stronger freeze still applies: no new K8 revision can replace a
    // stocked code, and rollback must not latch a false pending state.
    let before = query(a, m, for_drug("ledger")).await;
    assert!(
        import(a, COMBINATION)
            .await
            .unwrap_err()
            .contains("đã gắn kho")
    );
    assert_eq!(query(a, m, for_drug("ledger")).await, before);
    let unchanged = catalog(a, &k).await;
    assert_eq!(unchanged["status"], "configured");
    assert_eq!(unchanged["locked_identity"], locked);
}

#[tokio::test]
async fn k24_catalog_version_required_before_classification_and_strength_or_unit_change_relocks() {
    let f = fixture().await;
    let (a, m) = (&f.app, &f.manager);
    let k = a.actor("stockkeeper").await;
    import(a, "Thuốc Giả Đỏ,Hoạt Chất Mẫu A,7 mg/ml")
        .await
        .unwrap();
    blocked(a, m, POLICY, policy(0, None), "STOCK_STALE").await;
    let mut missing = policy(0, None);
    missing.as_object_mut().unwrap().remove("catalog_revision");
    a.send(m, "POST", POLICY, &random(), missing, 400).await;
    let mut initial = policy(0, None);
    initial["catalog_revision"] = json!(2);
    a.post(m, POLICY, initial).await;
    for (v, rev, before, after) in [(1, 3, "7 mg/ml", "9 mg/ml"), (2, 4, "9 mg/ml", "9 g/ml")] {
        import(a, &format!("Thuốc Giả Đỏ,Hoạt Chất Mẫu A,{after}"))
            .await
            .unwrap();
        let waiting = catalog(a, &k).await;
        assert_eq!(waiting["status"], "reconfirmation_required");
        assert_eq!(waiting["locked_identity"]["strength"], before);
        assert_eq!(waiting["current_identity"]["strength"], after);
        check_blocked(a, &k, rev).await;
        let saved = a.post(m, POLICY, reconfirm(v, &waiting)).await;
        assert_eq!(saved["version"], v + 1);
        let updated = catalog(a, &k).await;
        assert_eq!(updated["status"], "unconfigured");
        assert_eq!(updated["locked_identity"], waiting["current_identity"]);
    }
}

async fn wait_for_blocker(observer: &Client, pid: i32) {
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            let waiting: bool = observer
                .query_one(
                    "SELECT EXISTS(SELECT FROM pg_stat_activity
                   WHERE datname=current_database() AND $1::int=ANY(pg_blocking_pids(pid)))",
                    &[&pid],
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
    .await
    .expect("stock must wait for the K8 drug lock");
}

#[tokio::test]
async fn k24_issue_waits_for_real_k8_import_then_evaluates_the_committed_formulation() {
    let f = fixture().await;
    let a = &f.app;
    let k = a.actor("stockkeeper").await;
    a.post(&f.manager, POLICY, policy(0, None)).await;
    let admin = a.actor("admin").await;
    let mut db = connection().await;
    let pid = db
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0);
    let s = Session::begin(&mut db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_drugs(csv(COMBINATION).as_bytes()).await.unwrap();
    // Before commit the old guard would report CONTROLLED_UNCONFIGURED.
    // Do not release the importer until the HTTP writer really is waiting.
    let body = json!({"drug_code":"FAKE01","quantity":1,"document":"K24-DUA-GIA",
        "preview_token":"00"});
    tokio::join!(blocked(a, &k, "stock/issue", body, PENDING), async {
        wait_for_blocker(&a.db, pid).await;
        s.commit().await.unwrap();
    });
    assert_eq!(catalog(a, &k).await["status"], "reconfirmation_required");
    check_blocked(a, &k, 2).await;
}

#[tokio::test]
async fn k24_stocked_identity_drift_stops_real_signed_issue_and_sale_but_allows_reversal() {
    let f = fixture().await;
    let (a, m, r) = (&f.app, &f.manager, &f.reception);
    let k = a.actor("stockkeeper").await;
    let visit = f.visit(true, true, 2).await;
    f.prices(0, 125).await;
    f.stock("GIA-KHO", "2030-04-01", 8).await;
    a.post(m, POLICY, policy(0, Some(2))).await;
    let original = issue(a, &k, 1, "K24-XUAT-DA-GHI").await;
    a.post(&k, "stock/issue", original).await;
    let previous = query(a, &k, for_drug("ledger")).await;
    let manual = issue(a, &k, 1, "K24-CHO").await;
    let sale = payment(&f.preview(visit, 1).await, 1, "cash", Value::Null);

    // Simulate a catalog sync outside the K8 importer which incorrectly
    // leaves revision unchanged. Both signed previews were valid before it.
    let writer = connection().await;
    writer
        .batch_execute("BEGIN; UPDATE v2.drugs SET strength='Mức giả X' WHERE code='FAKE01'")
        .await
        .unwrap();
    let pid = writer
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0);
    tokio::join!(blocked(a, r, "drug-sales/pay", sale, PENDING), async {
        wait_for_blocker(&a.db, pid).await;
        writer.batch_execute("COMMIT").await.unwrap();
    });
    blocked(a, &k, "stock/issue", manual, PENDING).await;
    blocked(a, &k, "stock/receive", receive(1), PENDING).await;
    assert_eq!(query(a, &k, for_drug("ledger")).await, previous);
    a.check("SELECT NOT EXISTS(SELECT FROM v2.drug_sales)")
        .await;
    let waiting = catalog(a, &k).await;
    assert_eq!(waiting["status"], "reconfirmation_required");
    assert_eq!(waiting["locked_identity"]["strength"], "Mức giả A");
    assert_eq!(waiting["current_identity"]["strength"], "Mức giả X");
    assert_eq!(waiting["max_quantity"], 2);
    let mut confirm = reconfirm(1, &waiting);
    confirm["max_quantity"] = json!(1);
    blocked(
        a,
        m,
        POLICY,
        confirm.clone(),
        "CONTROLLED_IDENTITY_IN_STOCK",
    )
    .await;

    let entry = &a.get(&k, "stock/ledger?kind=issue").await["items"][0];
    let lot = &a.get(&k, "stock/lots?drug_code=FAKE01").await["items"][0];
    a.post(
        &k,
        "stock/request",
        json!({"kind":"reverse","lot_id":lot["lot_id"],
        "version":lot["version"],"original_id":entry["id"],"document":"K24-DAO-GIA",
        "reason":"Đảo chứng từ giả"}),
    )
    .await;
    let requests = a.get(m, "stock/requests").await;
    a.post(
        m,
        "stock/approve",
        json!({"request_id":requests["items"][0]["request_id"]}),
    )
    .await;
    let after = query(a, m, for_drug("ledger")).await;
    assert_eq!(
        after["items"][0]["original_ledger_id"],
        previous["items"][0]["id"]
    );
    assert_eq!(after["items"][1], previous["items"][0]);
    reconciled(a, &k, &[8]).await;
    a.db.batch_execute("UPDATE v2.drugs SET strength='Mức giả A' WHERE code='FAKE01'")
        .await
        .unwrap();
    blocked(a, &k, "stock/preview", qty(1), PENDING).await;
    blocked(a, m, POLICY, confirm.clone(), "STOCK_STALE").await;
    let restored = catalog(a, m).await;
    assert_eq!(restored["catalog_revision"], waiting["catalog_revision"]);
    assert_ne!(restored["identity_token"], waiting["identity_token"]);
    confirm["identity_token"] = restored["identity_token"].clone();
    a.post(m, POLICY, confirm).await;
    blocked(a, &k, "stock/preview", qty(2), "CONTROLLED_LIMIT").await;
    a.send(&k, "POST", "stock/preview", "", qty(1), 200).await;
    assert_eq!(query(a, m, for_drug("ledger")).await, after);
}

#[tokio::test]
async fn k24_child_only_change_latches_and_reconfirmation_does_not_inherit_a_limit() {
    let f = fixture().await;
    let (a, m) = (&f.app, &f.manager);
    let k = a.actor("stockkeeper").await;
    f.stock("GIA-HOAT-CHAT", "2030-04-01", 8).await;
    a.post(m, POLICY, policy(0, Some(2))).await;
    let original = catalog(a, &k).await;
    // A direct sync cannot silently keep the old matching key for a different name.
    let bad_key =
        a.db.batch_execute(
            "UPDATE v2.drug_ingredients SET name='Hoạt chất giả X'
         WHERE drug_code='FAKE01' AND position=1",
        )
        .await
        .unwrap_err();
    assert_eq!(
        bad_key.code(),
        Some(&tokio_postgres::error::SqlState::CHECK_VIOLATION)
    );
    assert_eq!(catalog(a, &k).await, original);

    // The row count, position, parent revision and strength stay unchanged.
    a.db.batch_execute(
        "UPDATE v2.drug_ingredients
        SET name='Hoạt chất giả X',name_key='hoat chat gia x'
        WHERE drug_code='FAKE01' AND position=1",
    )
    .await
    .unwrap();
    let changed = catalog(a, &k).await;
    assert_eq!(changed["status"], "reconfirmation_required");
    assert_eq!(changed["catalog_revision"], original["catalog_revision"]);
    assert_ne!(
        changed["current_identity"]["ingredients"],
        original["current_identity"]["ingredients"]
    );
    blocked(a, &k, "stock/preview", qty(1), PENDING).await;
    a.db.batch_execute(
        "UPDATE v2.drug_ingredients
        SET name='Hoạt Chất Mẫu A',name_key='hoat chat mau a'
        WHERE drug_code='FAKE01' AND position=1",
    )
    .await
    .unwrap();
    let restored = catalog(a, m).await;
    assert_eq!(restored["status"], "reconfirmation_required");
    assert_eq!(restored["current_identity"], original["locked_identity"]);
    let saved = a.post(m, POLICY, reconfirm(1, &restored)).await;
    assert!(saved["max_quantity"].is_null());
    assert_eq!(saved["status"], "unconfigured");
    blocked(a, &k, "stock/preview", qty(1), "CONTROLLED_UNCONFIGURED").await;
    a.check("SELECT (SELECT max_quantity=2 FROM v2.controlled_policies WHERE version=1)
        AND (SELECT reconfirmed AND max_quantity IS NULL FROM v2.controlled_policies WHERE version=2)
        AND (SELECT count(*)=1 AND bool_and(policy_version=1) FROM v2.controlled_ledger)").await;
}
