//! K16 database invariants below the HTTP layer. All receipts are synthetic.
use std::time::Duration;
use tokio_postgres::Client;

async fn pid(c: &Client) -> i32 {
    c.query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0)
}

// Wait for PostgreSQL itself to report the lock edge; the timeout is a
// failure bound, not a timing assumption about which statement ran first.
async fn release_when_blocked(holder: &Client, waiter: i32) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if holder
                .query_one(
                    "SELECT pg_backend_pid() = ANY(pg_blocking_pids($1))",
                    &[&waiter],
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
        holder.batch_execute("COMMIT").await.unwrap();
    })
    .await
    .unwrap();
}

async fn blocked(c: &Client, sql: &str, expected: &str) {
    let error = c.batch_execute(sql).await.unwrap_err();
    assert_eq!(error.code().unwrap().code(), expected, "{error:?}");
}

#[tokio::test]
async fn posted_before_close_or_rejected_after_close() {
    let url = std::env::var("V2_STORE_TEST_URL").unwrap();
    let mut writer = store::connect(&url).await.unwrap();
    let manager = store::connect(&url).await.unwrap();
    assert_eq!(
        writer
            .query_one("SELECT current_database()", &[])
            .await
            .unwrap()
            .get::<_, &str>(0),
        "v2_store_test"
    );
    writer
        .query_one("SELECT pg_advisory_lock(20261212,4)", &[])
        .await
        .unwrap();
    writer
        .batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
        .await
        .unwrap();
    store::migrate(&mut writer).await.unwrap();
    writer.batch_execute(
        "SET TIME ZONE 'Pacific/Honolulu';
         INSERT INTO v2.users(username,display_name,password_hash) VALUES
            ('reception_fake','Mẫu 1','$argon2id$fixture'), ('manager_fake','Mẫu 2','$argon2id$fixture');
         INSERT INTO v2.user_roles VALUES (1,'reception'),(2,'manager');
         INSERT INTO v2.patients(full_name,search_name) VALUES ('Giả','gia');
         INSERT INTO v2.visits(patient_id,status,queue_number)
            SELECT 1,'completed',n FROM generate_series(1,2) n;
         INSERT INTO v2.price_books(version,created_by) VALUES (1,2);
         INSERT INTO v2.bills(visit_id,patient_id,patient_code,patient_name,price_version,version,total,actor_id,created_at)
            SELECT id,1,'FAKE','Giả',1,1,123,1,'2024-01-01T00:00+07' FROM v2.visits ORDER BY id;
         INSERT INTO v2.bill_items SELECT id,1,'KHAM','Khám thử',123 FROM v2.bills;
         BEGIN;
         INSERT INTO v2.payments VALUES (1,1,123,'cash',NULL,1,'Giả','2024-01-01T16:59:59.999999Z');"
    ).await.unwrap();
    let manager_pid = pid(&manager).await;
    manager.batch_execute("BEGIN").await.unwrap();
    let (gate, ()) = tokio::join!(
        manager.batch_execute("SELECT v2.settlement_gate('2024-01-01')"),
        release_when_blocked(&writer, manager_pid),
    );
    gate.unwrap();
    assert_eq!(
        manager
            .query_one("SELECT amount FROM v2.payments", &[])
            .await
            .unwrap()
            .get::<_, i64>(0),
        123
    );

    // The same race in reverse. Start a backdated insert while the closure
    // is still invisible. Its trigger must recheck after the lock wait.
    manager.batch_execute(
        "INSERT INTO v2.settlement_handovers(day,actor_id,counted_cash,snapshot)
             VALUES ('2024-01-01',1,123,'{}');
         INSERT INTO v2.settlement_closures(day,handover_id,actor_id,cash_difference,unmatched,snapshot)
             VALUES ('2024-01-01',1,2,0,0,'{}');"
    ).await.unwrap();
    let writer_pid = pid(&writer).await;
    tokio::join!(
        blocked(
            &writer,
            "INSERT INTO v2.payments VALUES
            (2,2,123,'cash',NULL,1,'Giả','2024-01-01T16:59:59.999999Z')",
            "MD016"
        ),
        release_when_blocked(&manager, writer_pid),
    );
    for sql in [
        "INSERT INTO v2.audit_log(actor_id,action,visit_id,occurred_at)
             VALUES (1,'queue.complete',1,'2023-12-31 17:00:00Z')",
        "INSERT INTO v2.bill_adjustments(visit_id,bill_id,kind,actor_id,amount_before,amount_after,reason,created_at)
             VALUES (1,1,'cancel',2,123,0,'Hủy thử','2024-01-01 00:00:00+07')",
        "INSERT INTO v2.bill_adjustments(visit_id,bill_id,kind,actor_id,amount_before,amount_after,reason)
             VALUES (1,1,'discount',2,123,100,'Đổi giá ngược')",
        "INSERT INTO v2.settlement_returns(handover_id,actor_id,reason) VALUES (1,2,'Trả thử')",
    ] {
        blocked(&writer, sql, "MD016").await;
    }
    blocked(
        &manager,
        "UPDATE v2.settlement_closures SET cash_difference=0",
        "42501",
    )
    .await;
    blocked(&manager, "DELETE FROM v2.settlement_handovers", "42501").await;
    blocked(
        &manager,
        "BEGIN ISOLATION LEVEL REPEATABLE READ; SELECT v2.settlement_gate('2024-01-02')",
        "25000",
    )
    .await;
    manager.batch_execute("ROLLBACK").await.unwrap();

    // Midnight starts a new day. A pending bill can be collected then.
    // A distinct correction on the prior payment cannot also be refunded.
    writer.batch_execute(
        "INSERT INTO v2.payments VALUES (2,2,123,'cash',NULL,1,'Giả','2024-01-01T17:00:00Z');
         BEGIN;
         INSERT INTO v2.settlement_corrections(day,original_day,source,record_id,amount,reason,actor_id)
             VALUES ((v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date,
                     '2024-01-01','service',1,-10,'Điều chỉnh thử',2);"
    ).await.unwrap();
    let refund = "INSERT INTO v2.bill_adjustments(visit_id,bill_id,kind,actor_id,amount_before,amount_after,reason,method)
        VALUES (1,1,'refund',2,123,0,'Hoàn thử','cash')";
    tokio::join!(
        blocked(&manager, refund, "MD017"),
        release_when_blocked(&writer, manager_pid),
    );
    manager.batch_execute(
        "INSERT INTO v2.settlement_corrections(day,original_day,source,record_id,amount,reason,actor_id)
             VALUES ((v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date,
                     '2024-01-01','service',1,10,'Đảo điều chỉnh thử',2);"
    ).await.unwrap();
    manager.batch_execute(refund).await.unwrap();
}
