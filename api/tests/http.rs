#[path = "common/integrity.rs"]
mod integrity;
#[path = "common/roles.rs"]
mod roles;

use serde_json::{Value, json};
use std::net::SocketAddr;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

async fn start(url: String) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, api::router(url)).await.unwrap() });
    addr
}

async fn request(addr: SocketAddr, line: &str, status: u16) -> (String, Value) {
    let mut tcp = TcpStream::connect(addr).await.unwrap();
    tcp.write_all(
        format!("{line} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let mut raw = String::new();
    tcp.read_to_string(&mut raw).await.unwrap();
    let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
    assert!(headers.starts_with(&format!("HTTP/1.1 {status} ")));
    let id = headers
        .lines()
        .find_map(|h| h.strip_prefix("x-request-id: "))
        .unwrap();
    assert!(!id.is_empty());
    (id.into(), serde_json::from_str(body).unwrap())
}

#[tokio::test]
async fn postgres_health() {
    let url = std::env::var("V2_API_TEST_URL").unwrap();
    assert!(url.ends_with("/v2_api_test"));
    let guard = store::connect(&url).await.unwrap();
    guard
        .query_one("SELECT pg_advisory_lock(20261212, 4)", &[])
        .await
        .unwrap();
    verify_startup(&url).await;
    let mut c = store::connect(&url).await.unwrap();
    store::migrate(&mut c).await.unwrap();
    let addr = start(url.clone()).await;
    let (_, body) = request(addr, "GET /api/v2/health", 200).await;
    assert_eq!(
        body,
        json!({"tls":null,"version":env!("CARGO_PKG_VERSION"),"database_ok":true,"migration_version":store::LATEST})
    );

    for (n, code, message) in [
        (
            store::LATEST + 2,
            "MIGRATION_HISTORY_INVALID",
            "Lịch sử migration",
        ),
        (store::LATEST + 1, "DATABASE_NEWER", "CSDL mới hơn"),
    ] {
        c.execute("INSERT INTO v2.schema_migrations VALUES ($1)", &[&n])
            .await
            .unwrap();
        let (_, error) = request(addr, "GET /api/v2/health", 503).await;
        for args in [vec![], vec!["migrate"]] {
            // Don't starve the in-process router's PostgreSQL connection
            // driver while the migration subprocess requests its own lock.
            let mut cmd = server_command(&url, addr);
            cmd.args(args);
            let result = tokio::task::spawn_blocking(move || cmd.output())
                .await
                .unwrap()
                .unwrap();
            assert!(!result.status.success());
            assert!(String::from_utf8_lossy(&result.stderr).contains(message));
        }
        let rows = c
            .query(
                "SELECT version FROM v2.schema_migrations ORDER BY version",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(
            rows.iter().map(|r| r.get::<_, i32>(0)).collect::<Vec<_>>(),
            (1..=store::LATEST).chain([n]).collect::<Vec<_>>()
        );
        c.execute("DELETE FROM v2.schema_migrations WHERE version=$1", &[&n])
            .await
            .unwrap();
        assert_eq!(error["code"], code);
        assert_eq!(error["database_ok"], true);
        assert_eq!(
            error["migration_version"],
            if n == store::LATEST + 1 {
                json!(n)
            } else {
                Value::Null
            }
        );
    }
    assert_eq!(request(addr, "GET /api/v2/health", 200).await.1, body);
}

#[tokio::test]
async fn public_errors() {
    let addr = start("SELECT private /internal/stack".into()).await;
    let (first, body) = request(addr, "GET /api/v2/health", 503).await;
    assert_eq!(
        body,
        json!({"tls":null,"version":env!("CARGO_PKG_VERSION"),"database_ok":false,"migration_version":null,"status":503,"code":"DATABASE_UNAVAILABLE","message":"Chưa đọc được trạng thái cơ sở dữ liệu"})
    );
    let (second, body) = request(addr, "GET /internal/stack", 404).await;
    assert_ne!(first, second);
    assert_eq!(
        body,
        json!({"status":404,"code":"NOT_FOUND","message":"Không tìm thấy đường dẫn"})
    );
    let (_, body) = request(addr, "POST /api/v2/health", 405).await;
    assert_eq!(
        body,
        json!({"status":405,"code":"METHOD_NOT_ALLOWED","message":"Phương thức không được hỗ trợ"})
    );
}
struct Server(std::process::Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn server_command(url: &str, addr: SocketAddr) -> std::process::Command {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_api"));
    cmd.env("V2_DATABASE_URL", url)
        .env("V2_OWNER_DATABASE_URL", url)
        .env_remove("V2_TLS_DIR")
        .env_remove("V2_TLS_NAME")
        .env("V2_BIND", addr.to_string());
    cmd
}

async fn verify_startup(url: &str) {
    let c = store::connect(url).await.unwrap();
    assert_eq!(
        c.query_one("SELECT current_database()::text", &[])
            .await
            .unwrap()
            .get::<_, String>(0),
        "v2_api_test"
    );
    c.batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
        .await
        .unwrap();
    assert_eq!(store::version(&c).await.unwrap(), 0);

    // Reserve the port: a premature bind would give an address error instead.
    let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = reserved.local_addr().unwrap();
    let mut cmd = server_command(url, addr);
    let rejected = cmd.output().unwrap();
    assert!(!rejected.status.success());
    let error = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        error.contains(&format!(
            "CSDL đang ở phiên bản 0, yêu cầu phiên bản {}",
            store::LATEST
        )),
        "{error}"
    );
    assert!(error.contains("cargo run --locked -p api -- migrate"));
    assert!(
        c.query_one("SELECT to_regnamespace('v2') IS NULL", &[])
            .await
            .unwrap()
            .get::<_, bool>(0)
    );
    drop(reserved);
    assert!(TcpStream::connect(addr).await.is_err());

    assert!(
        std::process::Command::new(env!("CARGO_BIN_EXE_api"))
            .env("V2_OWNER_DATABASE_URL", url)
            .arg("migrate")
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(store::version(&c).await.unwrap(), store::LATEST);
    drop(verify_binary_health(server_command(&roles::prepare(url).await, addr), addr).await);
}

async fn verify_binary_health(mut cmd: std::process::Command, addr: SocketAddr) -> Server {
    let mut server = Server(cmd.spawn().unwrap());
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while TcpStream::connect(addr).await.is_err() {
            assert!(server.0.try_wait().unwrap().is_none());
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
        let (_, body) = request(addr, "GET /api/v2/health", 200).await;
        assert_eq!(body["migration_version"], store::LATEST);
        assert_eq!(body["database_ok"], true);
    })
    .await
    .unwrap();
    server
}

#[test]
fn rejects_non_loopback_before_database_or_listener_startup() {
    for value in [
        "0.0.0.0",
        "0.0.0.0:8082",
        "192.168.1.10",
        "192.168.1.10:3100",
        "203.0.113.1:8082",
        "::",
        "[::]:8082",
        "[fd00::1]:8082",
        "[::ffff:192.168.1.10]:8082",
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_api"))
            .env_remove("V2_DATABASE_URL")
            .env_remove("V2_TLS_DIR")
            .env_remove("V2_TLS_NAME")
            .env("V2_BIND", value)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{value}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("Chưa có HTTPS nên V2_BIND chỉ được phép dùng địa chỉ loopback"),
            "{value}: {error}"
        );
    }
}

// Real binary and disposable local PostgreSQL only. Do not use api::router
// to simulate the process: the regression is *before* the listener exists.
async fn startup_database() -> (String, tokio_postgres::Client) {
    let url = std::env::var("V2_API_TEST_URL").unwrap();
    assert!(url.ends_with("/v2_api_test"));
    let db = store::connect(&url).await.unwrap();
    db.query_one(
        "SELECT FROM pg_advisory_lock(20261212,4) WHERE current_database()='v2_api_test'",
        &[],
    )
    .await
    .unwrap();
    db.batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
        .await
        .unwrap();
    (url, db)
}

async fn reject_before_listen(url: &str, cause: &str, health_code: &str) {
    use std::{io::Read, process::Stdio, time::Duration};
    use tower::ServiceExt;
    let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = reserved.local_addr().unwrap();
    let mut cmd = server_command(url, addr);
    cmd.stderr(Stdio::piped());
    drop(reserved);

    // Probe a free port while the process starts, not just after it exits.
    let mut server = Server(cmd.spawn().unwrap());
    let status = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some(status) = server.0.try_wait().unwrap() {
                break status;
            }
            assert!(
                TcpStream::connect(addr).await.is_err(),
                "listener opened for {cause}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("server did not reject incompatible schema");
    assert!(status.code().is_some_and(|n| n != 0));
    let mut error = String::new();
    server
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut error)
        .unwrap();
    assert!(!error.contains(url));
    assert!(error.contains(cause), "{error}");
    assert_eq!(
        TcpStream::connect(addr).await.unwrap_err().kind(),
        std::io::ErrorKind::ConnectionRefused
    );

    // A second launch with an occupied port detects even a transient attempt
    // to bind first: it must still report the schema error, not a bind error.
    let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let out = server_command(url, occupied.local_addr().unwrap())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains(cause));
    drop(occupied);

    // Independently exercise readiness in-process, without opening any port.
    let probe = axum::http::Request::builder()
        .uri("/api/v2/health")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = api::router(url.to_owned()).oneshot(probe).await.unwrap();
    assert_eq!(response.status(), 503);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["code"], health_code);
}

#[tokio::test]
async fn k24_binary_refuses_pre_027_partial_and_numbered_draft_until_explicit_migration() {
    let (url, mut db) = startup_database().await;
    // Let the real runner commit 001..026, then make registration of 027
    // fail in its own transaction. Rollback must leave no K24 structures.
    db.batch_execute(concat!(
        include_str!("../../store/migrations/001.sql"),
        "INSERT INTO v2.schema_migrations VALUES(1);
         ALTER TABLE v2.schema_migrations ADD CONSTRAINT fixture_through_026 CHECK(version<=26);"
    ))
    .await
    .unwrap();
    assert_eq!(
        store::migrate(&mut db).await,
        Err(store::MigrationError::Database)
    );
    db.batch_execute("ALTER TABLE v2.schema_migrations DROP CONSTRAINT fixture_through_026")
        .await
        .unwrap();
    assert_eq!(store::version(&db).await.unwrap(), 26);
    reject_before_listen(&url, "phiên bản 26", "DATABASE_OLDER").await;
    db.query_one(
        "SELECT WHERE to_regclass('v2.controlled_policies') IS NULL",
        &[],
    )
    .await
    .unwrap();

    let (draft, _) = include_str!("../../store/migrations/027.sql")
        .split_once("-- K24_IDENTITY_BINDING")
        .unwrap();
    db.batch_execute(draft).await.unwrap();
    reject_before_listen(&url, "phiên bản 26", "DATABASE_OLDER").await;
    assert_eq!(store::version(&db).await.unwrap(), 26);

    db.batch_execute("INSERT INTO v2.schema_migrations VALUES(27)")
        .await
        .unwrap();
    reject_before_listen(&url, "phiên bản 27", "DATABASE_OLDER").await;
    // Even a fabricated current version must not hide the old K24 draft.
    // Supply the relation locked by K27 so the check reaches the older
    // broken structure even though the test manually fabricates 028/029.
    db.batch_execute(
        "CREATE TABLE v2.ksk_contract_settlements (contract_id bigint);
                      INSERT INTO v2.schema_migrations VALUES(28),(29),(30)",
    )
    .await
    .unwrap();
    reject_before_listen(&url, "cấu trúc K24", "K24_SCHEMA_INCOMPATIBLE").await;
    db.batch_execute(
        "DROP TABLE v2.ksk_contract_settlements;
                      DELETE FROM v2.schema_migrations WHERE version IN (28,29,30)",
    )
    .await
    .unwrap();
    db.query_one(
        "SELECT WHERE to_regclass('v2.controlled_identity_events') IS NULL",
        &[],
    )
    .await
    .unwrap();

    // Starting must not repair the draft. Only the explicit CLI can do so.
    assert!(
        std::process::Command::new(env!("CARGO_BIN_EXE_api"))
            .env("V2_OWNER_DATABASE_URL", &url)
            .arg("migrate")
            .status()
            .unwrap()
            .success()
    );
    // Harmless local additions or index names are not schema incompatibilities.
    db.batch_execute(
        "CREATE TABLE v2.unrelated_fixture(k integer);
        ALTER INDEX v2.controlled_lot_chain RENAME TO fixture_lot_chain",
    )
    .await
    .unwrap();
    let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = reserved.local_addr().unwrap();
    drop(reserved);
    let running =
        verify_binary_health(server_command(&roles::prepare(&url).await, addr), addr).await;
    // The lease must still be held after validation, while traffic is served.
    db.query_one(
        "SELECT WHERE NOT pg_try_advisory_xact_lock(20261212,2)",
        &[],
    )
    .await
    .unwrap();
    drop(running);
    db.batch_execute("DROP SCHEMA v2 CASCADE").await.unwrap();
}

#[tokio::test]
async fn k24_binary_refuses_in_flight_migration_disabled_trigger_and_replaced_function() {
    let (url, mut db) = startup_database().await;
    store::migrate(&mut db).await.unwrap();

    // The committed schema is healthy; only the migration lock can warn
    // this launch that the posting trigger is being disabled concurrently.
    let migration = db.transaction().await.unwrap();
    migration
        .batch_execute(
            "SELECT pg_advisory_xact_lock(20261212,2);
             ALTER TABLE v2.stock_entries DISABLE TRIGGER post_controlled_entry",
        )
        .await
        .unwrap();
    reject_before_listen(&url, "đang chạy migrate", "MIGRATION_IN_PROGRESS").await;
    migration.commit().await.unwrap();

    assert_eq!(store::version(&db).await.unwrap(), store::LATEST);
    reject_before_listen(&url, "cấu trúc K24", "K24_SCHEMA_INCOMPATIBLE").await;
    // Trigger, signature and return type all look right, but the ledger
    // posting and safety checks have disappeared from the function body.
    db.batch_execute(
        "ALTER TABLE v2.stock_entries ENABLE TRIGGER post_controlled_entry;
        CREATE OR REPLACE FUNCTION v2.post_controlled_entry() RETURNS trigger
        LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END; $$;",
    )
    .await
    .unwrap();
    reject_before_listen(&url, "cấu trúc K24", "K24_SCHEMA_INCOMPATIBLE").await;
    db.batch_execute("DROP SCHEMA v2 CASCADE").await.unwrap();
}

#[tokio::test]
async fn k26_binary_requires_real_028_preserves_k25_prints_and_restarts() {
    let (url, mut db) = startup_database().await;
    // Fail the registration of step 28 after running its DDL. The whole
    // step must roll back, leaving the actual 027 schema, not just its number.
    db.batch_execute(concat!(
        include_str!("../../store/migrations/001.sql"),
        "INSERT INTO v2.schema_migrations VALUES(1);
         ALTER TABLE v2.schema_migrations ADD CONSTRAINT fixture_through_027 CHECK(version<=27);"
    ))
    .await
    .unwrap();
    assert_eq!(
        store::migrate(&mut db).await,
        Err(store::MigrationError::Database)
    );
    assert_eq!(store::version(&db).await.unwrap(), 27);
    db.query_one(
        "SELECT FROM pg_constraint WHERE conrelid='v2.document_prints'::regclass
         AND conname='document_prints_kind_check' AND pg_get_constraintdef(oid) NOT LIKE '%ksk_form03%'",
        &[],
    ).await.unwrap();
    db.batch_execute(
        "ALTER TABLE v2.schema_migrations DROP CONSTRAINT fixture_through_027;
         INSERT INTO v2.users(username,display_name,password_hash)
          VALUES ('k26_fake','Người GIẢ','$argon2id$fixture');
         INSERT INTO v2.document_prints(kind,document_id,revision,print_number,actor_id,snapshot,paper)
          VALUES('ksk_receipt',1,'1',1,1,'{\"title\":\"K25 GIẢ\"}','A4');
         INSERT INTO v2.audit_log(actor_id,action,document_print_id) VALUES(1,'print.issue',1);",
    ).await.unwrap();
    let lookup = "SELECT jsonb_build_array(to_jsonb(d),to_jsonb(a)) FROM v2.document_prints d
                  JOIN v2.audit_log a ON a.document_print_id=d.id";
    let before: Value = db.query_one(lookup, &[]).await.unwrap().get(0);
    reject_before_listen(&url, "phiên bản 27", "DATABASE_OLDER").await;
    // Supply the relation locked by K27 so the check reaches the older
    // broken structure even though the test manually fabricates 028/029.
    db.batch_execute(
        "CREATE TABLE v2.ksk_contract_settlements (contract_id bigint);
                      INSERT INTO v2.schema_migrations VALUES(28),(29),(30)",
    )
    .await
    .unwrap();
    reject_before_listen(&url, "cấu trúc K26", "K26_SCHEMA_INCOMPATIBLE").await;
    db.batch_execute(
        "DROP TABLE v2.ksk_contract_settlements;
                      DELETE FROM v2.schema_migrations WHERE version IN (28,29,30)",
    )
    .await
    .unwrap();

    for _ in 0..2 {
        let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = reserved.local_addr().unwrap();
        let result = server_command(&url, addr).arg("migrate").output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(store::version(&db).await.unwrap(), store::LATEST);
        assert_eq!(
            db.query_one(lookup, &[]).await.unwrap().get::<_, Value>(0),
            before
        );
        drop(reserved);
        let running =
            verify_binary_health(server_command(&roles::prepare(&url).await, addr), addr).await;
        drop(running);
    }

    // Keeping the right names and version is not sufficient.
    db.batch_execute(
        "ALTER TABLE v2.document_prints DROP CONSTRAINT document_prints_form03_paper,
         ADD CONSTRAINT document_prints_form03_paper CHECK(kind <> 'ksk_form03' OR paper='A5')",
    )
    .await
    .unwrap();
    reject_before_listen(&url, "cấu trúc K26", "K26_SCHEMA_INCOMPATIBLE").await;
    for args in [["bootstrap-admin", "fake"], ["import-drugs", "fake.csv"]] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_api"))
            .env("V2_DATABASE_URL", &url)
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("cấu trúc K26"));
    }
    db.batch_execute(
        "ALTER TABLE v2.document_prints DROP CONSTRAINT document_prints_form03_paper,
         ADD CONSTRAINT document_prints_form03_paper CHECK(kind <> 'ksk_form03' OR paper='A4');
         ALTER TABLE v2.document_prints DISABLE TRIGGER keep_document_prints",
    )
    .await
    .unwrap();
    reject_before_listen(&url, "cấu trúc K26", "K26_SCHEMA_INCOMPATIBLE").await;
    db.batch_execute(
        "ALTER TABLE v2.document_prints ENABLE TRIGGER keep_document_prints;
         ALTER TABLE v2.document_prints RENAME COLUMN snapshot TO broken_snapshot",
    )
    .await
    .unwrap();
    reject_before_listen(&url, "cấu trúc K26", "K26_SCHEMA_INCOMPATIBLE").await;
    db.batch_execute("DROP SCHEMA v2 CASCADE").await.unwrap();
}

#[tokio::test]
async fn k27_binary_requires_real_029_and_preserves_k25_on_upgrade_and_restart() {
    let (url, mut db) = startup_database().await;
    // Run the actual migrator through 028 and fail the final step *after*
    // it has issued all DDL. Neither the table nor the new allow-list
    // entries may survive that transaction.
    db.batch_execute(concat!(
        include_str!("../../store/migrations/001.sql"),
        "INSERT INTO v2.schema_migrations VALUES(1);
         ALTER TABLE v2.schema_migrations ADD CONSTRAINT fixture_through_028 CHECK(version<=28);"
    ))
    .await
    .unwrap();
    assert_eq!(
        store::migrate(&mut db).await,
        Err(store::MigrationError::Database)
    );
    assert_eq!(store::version(&db).await.unwrap(), 28);
    db.query_one(
        "SELECT WHERE to_regclass('v2.ksk_contract_settlements') IS NULL AND
         NOT EXISTS (SELECT FROM pg_constraint WHERE conrelid IN
            ('v2.ksk_events'::regclass,'v2.request_receipts'::regclass)
            AND pg_get_constraintdef(oid) LIKE '%ksk.confirm_settlement%')",
        &[],
    )
    .await
    .unwrap();
    db.batch_execute(
        "ALTER TABLE v2.schema_migrations DROP CONSTRAINT fixture_through_028;
         INSERT INTO v2.users(username,display_name,password_hash)
             VALUES ('k27_fake','Người GIẢ','$argon2id$fixture');
         INSERT INTO v2.ksk_companies(code,name,active,search) VALUES('K27','Đơn vị GIẢ',true,'gia');
         INSERT INTO v2.ksk_events(actor_id,action,entity_id,details) VALUES(1,'ksk.company',1,'{}');
         INSERT INTO v2.request_receipts VALUES(1,'ksk.company',
             decode(repeat('11',32),'hex'),decode(repeat('22',32),'hex'),'{}')",
    ).await.unwrap();
    let lookup = "SELECT jsonb_build_array(to_jsonb(c),to_jsonb(e),to_jsonb(r))
          FROM v2.ksk_companies c JOIN v2.ksk_events e ON e.entity_id=c.id
          JOIN v2.request_receipts r ON r.operation=e.action";
    let before: Value = db.query_one(lookup, &[]).await.unwrap().get(0);
    reject_before_listen(&url, "phiên bản 28", "DATABASE_OLDER").await;
    db.batch_execute("INSERT INTO v2.schema_migrations VALUES(29),(30)")
        .await
        .unwrap();
    reject_before_listen(&url, "cấu trúc K27", "K27_SCHEMA_INCOMPATIBLE").await;
    db.batch_execute("DELETE FROM v2.schema_migrations WHERE version IN (29,30)")
        .await
        .unwrap();

    for _ in 0..2 {
        let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = reserved.local_addr().unwrap();
        let result = server_command(&url, addr).arg("migrate").output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(store::version(&db).await.unwrap(), store::LATEST);
        assert_eq!(
            db.query_one(lookup, &[]).await.unwrap().get::<_, Value>(0),
            before
        );
        db.query_one(
            "SELECT WHERE NOT EXISTS(SELECT FROM v2.ksk_contract_settlements)",
            &[],
        )
        .await
        .unwrap();
        drop(reserved);
        drop(verify_binary_health(server_command(&roles::prepare(&url).await, addr), addr).await);
    }
    db.batch_execute(
        "ALTER TABLE v2.ksk_contract_settlements DISABLE TRIGGER keep_ksk_contract_settlements",
    )
    .await
    .unwrap();
    reject_before_listen(&url, "cấu trúc K27", "K27_SCHEMA_INCOMPATIBLE").await;
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_api"))
        .env("V2_DATABASE_URL", &url)
        .args(["bootstrap-admin", "fake"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("cấu trúc K27"));
    db.batch_execute("ALTER TABLE v2.ksk_contract_settlements ENABLE TRIGGER keep_ksk_contract_settlements;
                       ALTER TABLE v2.ksk_contract_settlements DROP CONSTRAINT ksk_contract_settlements_snapshot_check,
                       ADD CONSTRAINT ksk_contract_settlements_snapshot_check CHECK (true)")
        .await.unwrap();
    reject_before_listen(&url, "cấu trúc K27", "K27_SCHEMA_INCOMPATIBLE").await;
    db.batch_execute("DROP SCHEMA v2 CASCADE").await.unwrap();
}

#[tokio::test]
async fn kn2_binary_requires_real_030_valid_binding_right_key_and_non_owner() {
    let (url, mut db) = startup_database().await;
    db.batch_execute(concat!(
        include_str!("../../store/migrations/001.sql"),
        "INSERT INTO v2.schema_migrations VALUES(1);
         ALTER TABLE v2.schema_migrations ADD CONSTRAINT fixture_through_029 CHECK(version<=29);"
    ))
    .await
    .unwrap();
    assert_eq!(
        store::migrate(&mut db).await,
        Err(store::MigrationError::Database)
    );
    assert_eq!(store::version(&db).await.unwrap(), 29);
    let seed = "INSERT INTO v2.users(username,display_name,password_hash)
                VALUES ('kn2_fake','Người GIẢ','$argon2id$fixture')
                RETURNING to_jsonb(users)";
    let before: Value = db.query_one(seed, &[]).await.unwrap().get(0);
    db.batch_execute("ALTER TABLE v2.schema_migrations DROP CONSTRAINT fixture_through_029")
        .await
        .unwrap();
    reject_before_listen(&url, "phiên bản 29", "DATABASE_OLDER").await;
    db.batch_execute("INSERT INTO v2.schema_migrations VALUES(30)")
        .await
        .unwrap();
    reject_before_listen(&url, "cấu trúc KN2", "KN2_SCHEMA_INCOMPATIBLE").await;
    db.batch_execute("DELETE FROM v2.schema_migrations WHERE version=30")
        .await
        .unwrap();
    store::migrate(&mut db).await.unwrap();
    store::migrate(&mut db).await.unwrap();
    assert_eq!(
        db.query_one(
            "SELECT to_jsonb(u) FROM v2.users u WHERE username='kn2_fake'",
            &[]
        )
        .await
        .unwrap()
        .get::<_, Value>(0),
        before
    );
    let app_url = roles::prepare(&url).await;
    let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = reserved.local_addr().unwrap();
    // A port held by the test distinguishes rejection before listener bind.
    let mut wrong = server_command(&app_url, addr);
    let bad = "0202020202020202020202020202020202020202020202020202020202020202";
    let result = wrong.env("V2_INTEGRITY_KEY", bad).output().unwrap();
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("Không xác minh được toàn vẹn KN2"),
        "{stderr}"
    );
    assert!(!stderr.contains(bad) && !stderr.contains(&url));
    let wrong_cli = wrong.arg("verify-integrity").output().unwrap();
    assert!(!wrong_cli.status.success());
    assert!(
        String::from_utf8_lossy(&wrong_cli.stderr).contains("Không xác minh được toàn vẹn KN2")
    );
    let owner = server_command(&url, addr).output().unwrap();
    assert!(!owner.status.success());
    assert!(String::from_utf8_lossy(&owner.stderr).contains("không đạt phân quyền KN2"));
    drop(reserved);
    drop(verify_binary_health(server_command(&app_url, addr), addr).await);
    db.batch_execute("DELETE FROM v2.legacy_binding")
        .await
        .unwrap();
    reject_before_listen(&url, "Không xác minh được toàn vẹn", "KN2_INTEGRITY_FAILED").await;
    // Explicit migrate must not recreate a binding on an already-versioned DB.
    store::migrate(&mut db).await.unwrap();
    assert_eq!(
        db.query_one("SELECT count(*) FROM v2.legacy_binding", &[])
            .await
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    db.batch_execute("DROP SCHEMA v2 CASCADE").await.unwrap();
}

#[tokio::test]
async fn kn2_periodic_real_binding_failure_and_recovery_gate_writes() {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
        routing::post,
    };
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tower::ServiceExt;

    let (url, mut db) = startup_database().await;
    store::migrate(&mut db).await.unwrap();
    let app_url = roles::prepare(&url).await;
    // A valid-length proof computed with the wrong key is not a missing row.
    // Inject a mismatching authentication tag as the maintenance owner.
    let tag: Vec<u8> = db
        .query_one("SELECT tag FROM v2.legacy_binding", &[])
        .await
        .unwrap()
        .get(0);
    let bad = integrity::wrong_tag(&db).await;

    let handled = Arc::new(AtomicUsize::new(0));
    let counted = handled.clone();
    // Hold a distinct advisory lock on the disposable database. The slow
    // request uses an actual app connection and cannot finish until released.
    db.query_one("SELECT pg_advisory_lock(20261212,9730)", &[])
        .await
        .unwrap();
    let slow_db = Arc::new(store::connect(&app_url).await.unwrap());
    let (router, gate) = api::IntegrityGate::protect(
        api::router(app_url.clone())
            .route(
                "/slow",
                post(move || {
                    let slow_db = slow_db.clone();
                    async move {
                        slow_db
                            .query_one("SELECT pg_advisory_xact_lock(20261212,9730)", &[])
                            .await
                            .unwrap();
                        StatusCode::NO_CONTENT
                    }
                }),
            )
            .route(
                "/write",
                post(move || {
                    let counted = counted.clone();
                    async move {
                        counted.fetch_add(1, Ordering::SeqCst);
                        StatusCode::NO_CONTENT
                    }
                }),
            ),
        None,
    );
    let write = || {
        router
            .clone()
            .oneshot(Request::post("/write").body(Body::empty()).unwrap())
    };
    let slow = tokio::spawn(
        router
            .clone()
            .oneshot(Request::post("/slow").body(Body::empty()).unwrap()),
    );
    // Synchronize on PostgreSQL's lock graph, not a timing assumption.
    tokio::time::timeout(Duration::from_secs(5), async {
        while !db.query_one(
            "SELECT EXISTS (SELECT FROM pg_locks WHERE locktype='advisory' AND NOT granted
               AND classid=20261212 AND objid=9730 AND pg_backend_pid()=ANY(pg_blocking_pids(pid)))",
            &[]
        ).await.unwrap().get::<_,bool>(0) {
            tokio::task::yield_now().await;
        }
    }).await.expect("slow request never reached database lock");
    let health = || async {
        tokio::time::timeout(
            Duration::from_secs(5),
            router
                .clone()
                .oneshot(Request::get("/api/v2/health").body(Body::empty()).unwrap()),
        )
        .await
        .expect("health must not queue behind /slow")
        .unwrap()
        .status()
    };
    assert_eq!(health().await, StatusCode::OK);
    let (changed, mut states) = tokio::sync::mpsc::unbounded_channel();
    let monitor = tokio::spawn(async move {
        gate.monitor(&app_url, |healthy| changed.send(healthy).unwrap())
            .await;
    });
    tokio::task::yield_now().await;
    db.execute("UPDATE v2.legacy_binding SET tag=$1", &[&bad])
        .await
        .unwrap();
    assert_eq!(write().await.unwrap().status(), StatusCode::NO_CONTENT);

    // Step the real monitor's clock; resume elapsed time during TCP queries
    // so Tokio doesn't auto-advance the verifier's I/O timeout in the test.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(300)).await;
    tokio::time::resume();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(12), states.recv())
            .await
            .unwrap(),
        Some(false)
    );
    assert_eq!(
        write().await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(handled.load(Ordering::SeqCst), 1);
    assert!(!slow.is_finished());
    assert_eq!(health().await, StatusCode::SERVICE_UNAVAILABLE);

    db.execute("UPDATE v2.legacy_binding SET tag=$1", &[&tag])
        .await
        .unwrap();
    assert_eq!(
        write().await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(300)).await;
    tokio::time::resume();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(12), states.recv())
            .await
            .unwrap(),
        Some(true)
    );
    assert_eq!(write().await.unwrap().status(), StatusCode::NO_CONTENT);
    assert_eq!(handled.load(Ordering::SeqCst), 2);
    assert!(!slow.is_finished());
    assert_eq!(health().await, StatusCode::OK);
    db.query_one("SELECT pg_advisory_unlock(20261212,9730)", &[])
        .await
        .unwrap();
    let done = tokio::time::timeout(Duration::from_secs(5), slow)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
    assert_eq!(health().await, StatusCode::OK);
    monitor.abort();
    let _ = monitor.await;
    db.batch_execute("DROP SCHEMA v2 CASCADE").await.unwrap();
}
