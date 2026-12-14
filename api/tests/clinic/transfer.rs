//! Fake receipts only. Exercise both the explicit upgrade CLI and the K13 API.
use super::*;

async fn legacy(a: &App) {
    // App::start guards v2_api_test with an advisory lock. Build an actual K14
    // database, not a K15 database with its version number edited backwards.
    a.db.batch_execute("DROP SCHEMA v2 CASCADE").await.unwrap();
    for n in 1..=11 {
        let path = format!(
            "{}/../store/migrations/{n:03}.sql",
            env!("CARGO_MANIFEST_DIR")
        );
        a.db.batch_execute(&std::fs::read_to_string(path).unwrap())
            .await
            .unwrap();
        a.db.execute("INSERT INTO v2.schema_migrations VALUES ($1)", &[&n])
            .await
            .unwrap();
    }
    a.db.batch_execute(
        "INSERT INTO v2.users(username,display_name,password_hash)
            VALUES ('fake','Giả lập','$argon2id$fixture');
         INSERT INTO v2.patients(full_name,search_name) VALUES ('Khách thử giả','khach thu gia');
         INSERT INTO v2.visits(patient_id,status,queue_number)
            SELECT 1,'completed',n FROM generate_series(1,4) n;
         INSERT INTO v2.price_books(version,created_by) VALUES (1,1);
         INSERT INTO v2.bills(visit_id,patient_id,patient_code,patient_name,price_version,version,total,actor_id)
            SELECT v.id,p.id,p.code,p.full_name,1,1,123,1 FROM v2.visits v JOIN v2.patients p ON p.id=v.patient_id ORDER BY v.id;
         INSERT INTO v2.bill_items SELECT id,1,'KHAM','Khám bệnh',123 FROM v2.bills;
         INSERT INTO v2.payments(visit_id,bill_id,amount,method,transaction_code,collector_id,collector_name)
            VALUES (1,1,123,'transfer','GĐ-GIẢ.01',1,'Giả'), (2,2,123,'transfer','THU-02',1,'Giả');
         INSERT INTO v2.bill_adjustments(visit_id,bill_id,kind,actor_id,amount_before,amount_after,reason,method,transaction_code)
            VALUES (1,1,'cancel',1,123,0,'Hủy giả',NULL,NULL),
                   (2,2,'refund',1,123,0,'Hoàn giả','transfer','GIẢ-HOÀN/02');"
    ).await.unwrap();
}

fn migrate_cli() -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_api"))
        .arg("migrate")
        .env(
            "V2_OWNER_DATABASE_URL",
            std::env::var("V2_API_TEST_URL").unwrap(),
        )
        .output()
        .unwrap()
}

#[tokio::test]
async fn k15_upgrade_reports_all_duplicate_groups_without_picking_a_winner() {
    let mut a = App::start().await;
    legacy(&a).await;
    a.db.batch_execute(
        "INSERT INTO v2.payments(visit_id,bill_id,amount,method,transaction_code,collector_id,collector_name)
            VALUES (3,3,123,'transfer','ＧＤ_gia 01',1,'Giả'),(4,4,123,'transfer','gia\u{200b}HOAN-02',1,'Giả');
         INSERT INTO v2.bill_adjustments(visit_id,bill_id,kind,actor_id,amount_before,amount_after,reason,method,transaction_code)
            VALUES (4,4,'refund',1,123,0,'Hoàn giả','transfer','---');"
    ).await.unwrap();
    // Running the DDL as a raw script cannot silently skip historical checks.
    assert!(
        a.db.batch_execute(include_str!("../../../store/migrations/012.sql"))
            .await
            .is_err()
    );
    let output = migrate_cli();
    assert!(!output.status.success());
    let diagnostics = String::from_utf8(output.stderr).unwrap();
    assert!(diagnostics.contains("gdgia01: service_payment#1, service_payment#3"));
    assert!(diagnostics.contains("giahoan02: service_payment#4, service_refund#2"));
    assert!(diagnostics.contains("Mã rỗng sau chuẩn hóa: service_refund#4"));
    assert!(!diagnostics.contains("Khách thử giả"));
    assert!(!diagnostics.contains("GĐ-GIẢ.01"));
    let e = store::migrate(&mut a.db).await.unwrap_err();
    assert!(!format!("{e:?} {}", e.message()).contains("gdgia01"));
    assert_eq!(store::version(&a.db).await.unwrap(), 11);
    a.check(
        "SELECT to_regclass('v2.transfer_references') IS NULL
        AND (SELECT count(*) FROM v2.payments)=4
        AND (SELECT count(*) FROM v2.bill_adjustments)=3
        AND (SELECT transaction_code FROM v2.payments WHERE bill_id=1)='GĐ-GIẢ.01'",
    )
    .await;
}

#[tokio::test]
async fn k15_upgrade_backfills_cancelled_and_refunded_and_rejects_unregistered_transfer() {
    let a = App::start().await;
    legacy(&a).await;
    assert!(migrate_cli().status.success());
    assert!(migrate_cli().status.success());
    assert_eq!(store::version(&a.db).await.unwrap(), store::LATEST);
    a.check(
        "SELECT count(*)=3 AND bool_and((source, record_id, code_key, original) IN
        (('service_payment',1,'gdgia01','GĐ-GIẢ.01'),
         ('service_payment',2,'thu02','THU-02'),
         ('service_refund',2,'giahoan02','GIẢ-HOÀN/02'))) FROM v2.transfer_references",
    )
    .await;
    // A stale writer that did not register a reference cannot commit.
    let err = a.db.batch_execute(
        "INSERT INTO v2.payments(visit_id,bill_id,amount,method,transaction_code,collector_id,collector_name)
         VALUES (3,3,123,'transfer','FAKE-3',1,'Giả')"
    ).await.unwrap_err();
    assert_eq!(err.code().unwrap().code(), "23503");
    a.check("SELECT count(*)=2 FROM v2.payments").await;
    for (sql, sql_state) in [
        (
            "UPDATE v2.transfer_references SET code_key='other'",
            "42501",
        ),
        ("DELETE FROM v2.transfer_references", "42501"),
        // K16 adds an inbound FK for manual reconciliation. Truncating the
        // registry alone fails at the FK check; the append-only trigger must
        // still refuse a truncation that explicitly includes its dependent.
        ("TRUNCATE v2.transfer_references", "0A000"),
        (
            "TRUNCATE v2.transfer_references, v2.settlement_matches",
            "42501",
        ),
    ] {
        assert_eq!(
            a.db.batch_execute(sql)
                .await
                .unwrap_err()
                .code()
                .unwrap()
                .code(),
            sql_state
        );
    }
    a.check("SELECT count(*)=3 FROM v2.transfer_references")
        .await;
}

async fn selected(a: &App, r: &str, d: &str, prices: i64) -> Value {
    let id = active(a, r, d).await;
    finish(a, d, id).await;
    select(a, r, id, prices, &["KHAM"]).await
}

fn pay(b: &Value, code: &str) -> Value {
    command(
        b,
        json!({"amount":200,"method":"transfer","transaction_code":code}),
    )
}

#[tokio::test]
async fn k15_cancellation_and_refund_never_release_transfer_keys() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let d = a.actor("doctor").await;
    let m = a.actor("manager").await;
    let prices = price(&a, &m, 0, "Giá giả", 200).await;
    let one = selected(&a, &r, &d, prices).await;
    let two = selected(&a, &r, &d, prices).await;
    let three = selected(&a, &r, &d, prices).await;
    let original = "  GiẢ\u{200b} Đ.1  ";
    let data = pay(&one, original);
    let k = random();
    a.send(&r, "POST", "billing/pay", &k, data.clone(), 200)
        .await;
    a.send(&r, "POST", "billing/pay", &k, data, 200).await;
    let paid = bill(&a, &m, one["visit_id"].as_i64().unwrap()).await;
    assert_eq!(paid["transaction_code"], original);
    a.post(
        &m,
        "billing/cancel",
        command(&paid, json!({"reason":"Hủy giả"})),
    )
    .await;
    let duplicate = a
        .send(
            &r,
            "POST",
            "billing/pay",
            &random(),
            pay(&two, "GIA-D-1"),
            409,
        )
        .await;
    assert_eq!(duplicate["code"], "TRANSFER_CODE_DUPLICATE");
    assert_eq!(duplicate["field"], "transaction_code");
    assert!(!duplicate.to_string().contains("GIA-D-1"));
    a.send(
        &d,
        "POST",
        "billing/pay",
        &random(),
        pay(&two, "GIA-D-1"),
        403,
    )
    .await;
    a.post(&r, "billing/pay", pay(&two, "GIA-2")).await;
    let paid = bill(&a, &m, two["visit_id"].as_i64().unwrap()).await;
    let refund = |code: &str| {
        command(
            &paid,
            json!({
                "amount":200,"method":"transfer","transaction_code":code,"reason":"Hoàn giả"
            }),
        )
    };
    a.send(
        &m,
        "POST",
        "billing/refund",
        &random(),
        refund("Gia.2"),
        409,
    )
    .await;
    a.post(&m, "billing/refund", refund("HOÀN-GIẢ2")).await;
    for code in ["ＧＩＡ2", "hoan_gia 2"] {
        a.send(&r, "POST", "billing/pay", &random(), pay(&three, code), 409)
            .await;
    }
    a.check(
        "SELECT (SELECT count(*) FROM v2.transfer_references)=3
        AND (SELECT count(*) FROM v2.payments)=2
        AND (SELECT count(*) FROM v2.bill_adjustments)=2
        AND (SELECT count(*) FROM v2.audit_log WHERE action IN ('billing.pay','billing.refund'))=3
        AND (SELECT count(*) FROM v2.request_receipts WHERE operation='billing.pay')=2",
    )
    .await;
}

#[tokio::test]
async fn k15_different_receipts_race_for_one_reference() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let other = a.actor("reception").await;
    let d = a.actor("doctor").await;
    let m = a.actor("manager").await;
    let prices = price(&a, &m, 0, "Giá giả", 200).await;
    let one = selected(&a, &r, &d, prices).await;
    let two = selected(&a, &other, &d, prices).await;
    let (k1, k2) = (random(), random());
    // Both independent API transactions reach the insert before release.
    a.db.batch_execute("BEGIN; LOCK TABLE v2.transfer_references IN SHARE MODE")
        .await
        .unwrap();
    let (x, y, ()) = tokio::join!(
        call(
            &a.router,
            &r,
            "POST",
            "billing/pay",
            &k1,
            pay(&one, "GĐ-GIẢ 1")
        ),
        call(
            &a.router,
            &other,
            "POST",
            "billing/pay",
            &k2,
            pay(&two, "gd_gia.1")
        ),
        async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    if a.db.query_one(
                        "SELECT count(*)>=2 FROM pg_locks WHERE relation='v2.transfer_references'::regclass
                         AND database=(SELECT oid FROM pg_database WHERE datname=current_database())
                         AND mode='RowExclusiveLock' AND NOT granted",&[]
                    ).await.unwrap().get::<_,bool>(0) {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            }).await.unwrap();
            a.db.batch_execute("COMMIT").await.unwrap();
        }
    );
    winner(x, y, "TRANSFER_CODE_DUPLICATE");
    a.check(
        "SELECT (SELECT count(*) FROM v2.transfer_references)=1
        AND (SELECT count(*) FROM v2.payments)=1
        AND (SELECT count(*) FROM v2.request_receipts WHERE operation='billing.pay')=1
        AND (SELECT count(*) FROM v2.audit_log WHERE action='billing.pay')=1",
    )
    .await;
}

#[tokio::test]
async fn k15_cutover_waits_for_inflight_k13_payment_before_checking_collisions() {
    let a = App::start().await;
    legacy(&a).await;
    // A legacy till has already submitted its insert when the upgrade starts.
    a.db.batch_execute(
        "BEGIN;
         INSERT INTO v2.payments(visit_id,bill_id,amount,method,transaction_code,collector_id,collector_name)
         VALUES (3,3,123,'transfer','gd_gia_01',1,'Giả')"
    ).await.unwrap();
    let mut upgrader = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    // A stricter session default would otherwise pin the snapshot at the
    // advisory lock query, before the legacy writer commits.
    upgrader
        .batch_execute("SET default_transaction_isolation = 'repeatable read'")
        .await
        .unwrap();
    let pid: i32 = upgrader
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0);
    let (result, ()) = tokio::join!(store::migrate(&mut upgrader), async {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if a.db
                    .query_one(
                        "SELECT pg_backend_pid() = ANY(pg_blocking_pids($1))",
                        &[&pid],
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
        .unwrap();
        a.db.batch_execute("COMMIT").await.unwrap();
    });
    assert!(matches!(
        result,
        Err(store::MigrationError::TransferCodes(_))
    ));
    assert_eq!(store::version(&a.db).await.unwrap(), 11);
    a.check("SELECT to_regclass('v2.transfer_references') IS NULL AND count(*)=3 FROM v2.payments")
        .await;
}
