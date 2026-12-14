//! KN2: gate closure after the real write has reached its final receipt.
//! Disposable PostgreSQL, synthetic K3 + K24 data. No mock mutation/monitor.
use super::*;
use std::time::Duration;
use tokio::{
    sync::mpsc::{self, UnboundedReceiver},
    time::{advance, pause, resume, timeout},
};

async fn wait_for_receipt(tx: &tokio_postgres::Transaction<'_>, deferred: bool) {
    // Check the exact blocking PID and point of contention, not wall time.
    // The caller has already written the domain rows and audit in its tx.
    timeout(Duration::from_secs(10), async {
        loop {
            let blocked: bool = tx
                .query_one(
                    "SELECT EXISTS (
                        SELECT FROM pg_locks l
                        WHERE NOT l.granted
                          AND CASE WHEN $1 THEN
                            l.locktype='advisory' AND l.classid=20261212 AND l.objid=9731
                          ELSE l.locktype='relation' AND l.relation='v2.request_receipts'::regclass
                            AND l.mode='RowExclusiveLock' END
                          AND pg_backend_pid()=ANY(pg_blocking_pids(l.pid)))",
                    &[&deferred],
                )
                .await
                .unwrap()
                .get(0);
            if blocked {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("app never waited for the receipt lock");
}

async fn probe(states: &mut UnboundedReceiver<bool>, expected: bool) {
    // Advance the real five-minute cadence, not the verifier's I/O deadline.
    pause();
    advance(Duration::from_secs(300)).await;
    resume();
    let observed = timeout(Duration::from_secs(5), states.recv())
        .await
        .expect("the monitor must not wait for the transaction");
    assert_eq!(observed, Some(expected));
}

async fn health(router: &Router, open: bool) {
    let req = Request::get("/api/v2/health").body(Body::empty()).unwrap();
    let response = timeout(Duration::from_secs(5), router.clone().oneshot(req))
        .await
        .expect("health must not queue behind the blocked app transaction")
        .unwrap();
    assert_eq!(response.status(), if open { 200 } else { 503 });
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["database_ok"], open);
    if !open {
        assert_eq!(body["code"], "KN2_INTEGRITY_FAILED");
    }
}

async fn snapshot(a: &App) -> Value {
    a.db.query_one(
        "SELECT jsonb_build_array(
           (SELECT count(*) FROM v2.patients), (SELECT count(*) FROM v2.stock_documents),
           (SELECT count(*) FROM v2.stock_entries), (SELECT count(*) FROM v2.controlled_ledger),
           (SELECT count(*) FROM v2.audit_log), (SELECT count(*) FROM v2.request_receipts),
           (SELECT array_agg(idle_until ORDER BY user_id,idle_until) FROM v2.sessions))",
        &[],
    )
    .await
    .unwrap()
    .get(0)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Release {
    Closed,
    Reopened,
    AlwaysOpen,
}

#[tokio::test]
async fn kn2_real_writes_waiting_at_receipt_must_not_outlive_monitor_closure() {
    let f = fixture().await;
    let a = &f.app;
    let keeper = a.actor("stockkeeper").await;
    f.stock("KN2-GIA", "2030-04-02", 3).await;
    a.post(&f.manager, POLICY, policy(0, Some(3))).await;
    let issue = issue(a, &keeper, 1, "GIẢ-KN2-GATE").await;
    let url = std::env::var("V2_API_TEST_URL").unwrap();
    let app = roles::prepare(&url).await;
    let mut blocker = store::connect(&url).await.unwrap();
    // Wait *inside* a deferred constraint for the recovery case, after
    // handler completion. An admission check on handler exit isn't enough.
    a.db.batch_execute(
        "CREATE FUNCTION v2.kn2_test_receipt_lock() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN PERFORM pg_advisory_xact_lock(20261212,9731); RETURN NEW; END $$;
         CREATE CONSTRAINT TRIGGER kn2_test_receipt_lock AFTER INSERT ON v2.request_receipts
            DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
            EXECUTE FUNCTION v2.kn2_test_receipt_lock()",
    )
    .await
    .unwrap();
    let good: Vec<u8> =
        a.db.query_one("SELECT tag FROM v2.legacy_binding", &[])
            .await
            .unwrap()
            .get(0);
    let bad = integrity::wrong_tag(&a.db).await;
    let (router, gate) = api::IntegrityGate::protect(a.router.clone(), None);
    let (changed, mut states) = mpsc::unbounded_channel();
    let monitor = tokio::spawn(async move {
        gate.monitor(&app, |healthy| changed.send(healthy).unwrap())
            .await;
    });
    let set_tag = "UPDATE v2.legacy_binding SET tag=$1";

    // Cover both the general session path and K24's own pre-commit proofs.
    for (user, path, payload) in [
        (
            &f.reception,
            "patients",
            json!({"full_name":"Người bệnh GIẢ KN2"}),
        ),
        (&keeper, "stock/issue", issue),
    ] {
        let key = random();
        let before = snapshot(a).await;
        for when in [Release::Closed, Release::Reopened, Release::AlwaysOpen] {
            let lock = blocker.transaction().await.unwrap();
            let deferred = when == Release::Reopened;
            if deferred {
                lock.query_one("SELECT pg_advisory_xact_lock(20261212,9731)", &[])
                    .await
                    .unwrap();
            } else {
                // SHARE permits the idempotency SELECT but blocks the INSERT.
                lock.batch_execute("LOCK TABLE v2.request_receipts IN SHARE MODE")
                    .await
                    .unwrap();
            }
            let pending = tokio::spawn({
                let (router, token, key, body) =
                    (router.clone(), user.clone(), key.clone(), payload.clone());
                async move { call(&router, &token, "POST", path, &key, body).await }
            });
            wait_for_receipt(&lock, deferred).await;
            health(&router, true).await;
            if when != Release::AlwaysOpen {
                a.db.execute(set_tag, &[&bad]).await.unwrap();
                probe(&mut states, false).await;
                health(&router, false).await;
                // Repair the DB BEFORE unlocking. A DB-only recheck would
                // now pass. The stale admission must fail even after a
                // second, successful monitor pass has reopened the gate.
                a.db.execute(set_tag, &[&good]).await.unwrap();
                health(&router, false).await;
                if when == Release::Reopened {
                    probe(&mut states, true).await;
                    health(&router, true).await;
                }
            }
            assert!(!pending.is_finished());
            lock.rollback().await.unwrap();
            let (status, response) = timeout(Duration::from_secs(10), pending)
                .await
                .unwrap()
                .unwrap();
            if when == Release::AlwaysOpen {
                assert_eq!(status, 200);
            } else {
                assert_eq!(status, 503);
                assert_eq!(response["code"], "KN2_INTEGRITY_FAILED");
                assert_eq!(snapshot(a).await, before, "rolled back: {path}");
                if when == Release::Closed {
                    health(&router, false).await;
                    probe(&mut states, true).await;
                }
            }
            health(&router, true).await;
        }
    }
    monitor.abort();
    let _ = monitor.await;
    // Retry with the original keys succeeded exactly once for each operation.
    a.check("SELECT (SELECT count(*) FROM v2.patients)=1
        AND (SELECT count(*) FROM v2.stock_documents WHERE kind='issue')=1
        AND (SELECT count(*) FROM v2.controlled_ledger WHERE kind='issue')=1
        AND (SELECT count(*) FROM v2.audit_log WHERE action IN ('patient.create','stock.issue'))=2
        AND (SELECT count(*) FROM v2.request_receipts WHERE operation IN ('patients','stock.issue'))=2").await;
    reconciled(a, &f.manager, &[2]).await;
}
