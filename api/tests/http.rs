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
            let result = std::process::Command::new(env!("CARGO_BIN_EXE_api"))
                .env("V2_DATABASE_URL", &url)
                // Use the already occupied loopback port to avoid hanging on regression.
                .env_remove("V2_TLS_DIR")
                .env_remove("V2_TLS_NAME")
                .env("V2_BIND", addr.to_string())
                .args(args)
                .output()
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
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_api"));
    cmd.env("V2_DATABASE_URL", url)
        .env_remove("V2_TLS_DIR")
        .env_remove("V2_TLS_NAME")
        .env("V2_BIND", addr.to_string());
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
            .env("V2_DATABASE_URL", url)
            .arg("migrate")
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(store::version(&c).await.unwrap(), store::LATEST);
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
