//! Exercise the real CLI, HTTP server, password hashing and database together.
#[path = "common/roles.rs"]
mod roles;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    net::SocketAddr,
    process::{Command, Stdio},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

fn secret() -> String {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).unwrap();
    hex::encode(bytes)
}

struct App {
    db: tokio_postgres::Client,
    addr: SocketAddr,
    url: String,
    username: String,
    password: String,
}
impl App {
    async fn start() -> Self {
        let url = std::env::var("V2_API_TEST_URL").unwrap();
        let mut db = store::connect(&url).await.unwrap();
        assert_eq!(
            db.query_one("SELECT current_database()::text", &[])
                .await
                .unwrap()
                .get::<_, String>(0),
            "v2_api_test"
        );
        // Also taken by postgres_health. Connection drop releases the lock.
        db.query_one("SELECT pg_advisory_lock(20261212,4)", &[])
            .await
            .unwrap();
        db.batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
            .await
            .unwrap();
        store::migrate(&mut db).await.unwrap();
        let url = roles::prepare(&url).await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = api::router(url.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let app = Self {
            db,
            addr,
            url,
            username: secret(),
            password: secret(),
        };
        assert!(app.bootstrap());
        app
    }

    fn bootstrap(&self) -> bool {
        let mut proc = Command::new(env!("CARGO_BIN_EXE_api"))
            .env("V2_DATABASE_URL", &self.url)
            .args(["bootstrap-admin", &self.username])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(proc.stdin.take().unwrap(), "{}", self.password).unwrap();
        let output = proc.wait_with_output().unwrap();
        for stream in [&output.stdout, &output.stderr] {
            assert!(!String::from_utf8_lossy(stream).contains(&self.password));
        }
        output.status.success()
    }

    async fn call(&self, method: &str, path: &str, token: &str, data: Value, status: u16) -> Value {
        let auth = if token.is_empty() {
            String::new()
        } else {
            format!("Authorization: Bearer {token}\r\n")
        };
        let body = data.to_string();
        let mut tcp = TcpStream::connect(self.addr).await.unwrap();
        let req = format!(
            "{method} /api/v2/{path} HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        tcp.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        tcp.read_to_string(&mut raw).await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        assert!(
            head.starts_with(&format!("HTTP/1.1 {status} ")),
            "{method} {path}: expected {status}, got {:?}",
            head.lines().next()
        );
        serde_json::from_str(body).unwrap()
    }

    async fn login(&self, name: &str, pw: &str, status: u16) -> Value {
        self.call(
            "POST",
            "login",
            "",
            json!({"username":name,"password":pw}),
            status,
        )
        .await
    }
    async fn token(&self, name: &str, pw: &str) -> String {
        self.login(name, pw, 200).await["token"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    async fn admin(&self) -> String {
        self.token(&self.username, &self.password).await
    }
    async fn session(&self, token: &str, status: u16) -> Value {
        self.call("GET", "session", token, Value::Null, status)
            .await
    }
    async fn create(&self, admin: &str, pw: &str, roles: &[&str]) -> i64 {
        self.call(
            "POST",
            "users",
            admin,
            json!({"username":"fixture","display_name":"Dữ liệu giả","password":pw,"roles":roles}),
            200,
        )
        .await["id"]
            .as_i64()
            .unwrap()
    }
    async fn check(&self, predicate: &str) {
        assert!(
            self.db
                .query_one(predicate, &[])
                .await
                .unwrap()
                .get::<_, bool>(0),
            "{predicate}"
        );
    }
}

#[tokio::test]
async fn bootstrap_once_and_generic_login_with_concurrent_lockout() {
    let a = App::start().await;
    assert!(!a.bootstrap());
    a.check("SELECT count(*)=1 AND bool_and(password_hash LIKE '$argon2id$v=19$m=19456,t=2,p=1$%') FROM v2.users").await;
    a.check("SELECT count(*)=12 AND bool_or(code='stockkeeper') AND bool_or(code='lab_tech') AND bool_or(code='imaging_tech') FROM v2.roles")
        .await;
    let token = a.admin().await;
    let wrong = secret();
    let generic = a.login("unknown", &wrong, 401).await;
    assert_eq!(generic["code"], "LOGIN_FAILED");
    for _ in 0..3 {
        assert_eq!(generic, a.login(&a.username, &wrong, 401).await);
    }
    let (four, five) = tokio::join!(
        a.login(&a.username, &wrong, 401),
        a.login(&a.username, &wrong, 401)
    );
    assert_eq!(four, generic);
    assert_eq!(five, generic);
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action='login.locked'")
        .await;
    a.check("SELECT locked_until BETWEEN clock_timestamp()+interval '14 minutes' AND clock_timestamp()+interval '15 minutes' FROM v2.users").await;
    assert_eq!(generic, a.login(&a.username, &a.password, 401).await);
    a.session(&token, 401).await;
    a.db.batch_execute("UPDATE v2.users SET locked_until=clock_timestamp()-interval '1 second'")
        .await
        .unwrap();
    a.admin().await;
    a.check("SELECT failures=0 AND locked_until IS NULL FROM v2.users")
        .await;
}

#[tokio::test]
async fn opaque_session_deadlines_logout_and_password_change() {
    let a = App::start().await;
    let first = a.admin().await;
    assert_eq!(hex::decode(&first).unwrap().len(), 32);
    let row =
        a.db.query_one(
            "SELECT token_hash, row_to_json(s)::text FROM v2.sessions s",
            &[],
        )
        .await
        .unwrap();
    assert!(row.get::<_, Vec<u8>>(0) == Sha256::digest(first.as_bytes()).to_vec());
    assert!(!row.get::<_, String>(1).contains(&first));
    a.check("SELECT expires_at BETWEEN now()+interval '479 minutes' AND now()+interval '480 minutes'
        AND idle_until BETWEEN now()+interval '29 minutes' AND now()+interval '30 minutes' FROM v2.sessions").await;
    a.db.batch_execute("UPDATE v2.sessions SET idle_until=now()+interval '1 minute', expires_at=now()+interval '5 minutes'").await.unwrap();
    assert_eq!(a.session(&first, 200).await["roles"], json!(["admin"]));
    a.check("SELECT idle_until>now()+interval '29 minutes' AND expires_at<=now()+interval '5 minutes' FROM v2.sessions").await;
    a.db.batch_execute("UPDATE v2.sessions SET expires_at=now()")
        .await
        .unwrap();
    a.session(&first, 401).await;
    let idle = a.admin().await;
    a.db.batch_execute("UPDATE v2.sessions SET idle_until=now()")
        .await
        .unwrap();
    a.session(&idle, 401).await;
    let one = a.admin().await;
    let two = a.admin().await;
    assert!(one != two);
    a.call("POST", "logout", &one, json!({}), 200).await;
    a.session(&one, 401).await;
    a.session(&two, 200).await;
    let three = a.admin().await;
    let new = secret();
    a.call(
        "POST",
        "password",
        &two,
        json!({"current_password":secret(),"new_password":new}),
        403,
    )
    .await;
    a.call(
        "POST",
        "password",
        &two,
        json!({"current_password":a.password,"new_password":new}),
        200,
    )
    .await;
    a.session(&two, 401).await;
    a.session(&three, 401).await;
    a.login(&a.username, &a.password, 401).await;
    a.token(&a.username, &new).await;
}

#[tokio::test]
async fn administration_revocation_and_multiple_roles() {
    let a = App::start().await;
    let admin = a.admin().await;
    let pw = secret();
    let id = a.create(&admin, &pw, &["reception", "cashier"]).await;
    let t = a.token("fixture", &pw).await;
    a.call(
        "PATCH",
        "users",
        &admin,
        json!({"id":id,"display_name":"Đã sửa"}),
        200,
    )
    .await;
    assert_eq!(a.session(&t, 200).await["display_name"], "Đã sửa");
    let list = a.call("GET", "users", &admin, Value::Null, 200).await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert!(!list.to_string().contains("password"));
    for method in ["GET", "POST"] {
        a.call(method, "debts", &t, Value::Null, 403).await;
    }
    a.call("POST", "discounts/approve", &t, Value::Null, 403)
        .await;
    a.call(
        "POST",
        "users/roles",
        &admin,
        json!({"id":id,"roles":["unknown"]}),
        400,
    )
    .await;
    assert_eq!(
        a.session(&t, 200).await["roles"],
        json!(["cashier", "reception"])
    );
    a.call("POST", "users/lock", &admin, json!({"id":id}), 200)
        .await;
    a.session(&t, 401).await;
    a.login("fixture", &pw, 401).await;
    a.call("POST", "users/unlock", &admin, json!({"id":id}), 200)
        .await;
    a.session(&t, 401).await;
    let t = a.token("fixture", &pw).await;
    a.call(
        "POST",
        "users/roles",
        &admin,
        json!({"id":id,"roles":["manager"]}),
        200,
    )
    .await;
    a.session(&t, 401).await;
    let t = a.token("fixture", &pw).await;
    a.call("GET", "debts", &t, Value::Null, 501).await;
    a.call("POST", "discounts/approve", &t, Value::Null, 501)
        .await;
    let new = secret();
    a.call(
        "POST",
        "users/reset-password",
        &admin,
        json!({"id":id,"new_password":new}),
        200,
    )
    .await;
    a.session(&t, 401).await;
    a.login("fixture", &pw, 401).await;
    a.token("fixture", &new).await;
    a.check(
        "SELECT count(*)=6 FROM v2.audit_log WHERE action LIKE 'user.%' OR action='password.reset'",
    )
    .await;
}

#[tokio::test]
async fn protected_routes_fail_closed() {
    let a = App::start().await;
    let admin = a.admin().await;
    let pw = secret();
    a.create(&admin, &pw, &["reception"]).await;
    let t = a.token("fixture", &pw).await;
    for (method, path) in [
        ("GET", "users"),
        ("POST", "users"),
        ("PATCH", "users"),
        ("POST", "users/lock"),
        ("POST", "users/unlock"),
        ("POST", "users/roles"),
        ("POST", "users/reset-password"),
        ("GET", "debts"),
        ("POST", "debts"),
        ("POST", "discounts/approve"),
    ] {
        a.call(method, path, "", Value::Null, 401).await;
        a.call(method, path, &t, json!({"roles":["admin"]}), 403)
            .await;
    }
    for (method, path) in [("GET", "session"), ("POST", "logout"), ("POST", "password")] {
        a.call(method, path, "", Value::Null, 401).await;
    }
    a.call("GET", "unregistered", &admin, Value::Null, 404)
        .await;
    a.call("DELETE", "users", &admin, Value::Null, 405).await;
    a.session(&"0".repeat(64), 401).await;
}

#[tokio::test]
async fn audit_immutable_atomic_and_redacted() {
    let mut a = App::start().await;
    let admin = a.admin().await;
    let pw = secret();
    let id = a.create(&admin, &pw, &["doctor"]).await;
    let token = a.token("fixture", &pw).await;
    a.call("POST", "logout", &token, Value::Null, 200).await;
    for sql in [
        "UPDATE v2.audit_log SET action='changed'",
        "DELETE FROM v2.audit_log",
        "TRUNCATE v2.audit_log",
    ] {
        let err = a.db.batch_execute(sql).await.unwrap_err();
        assert_eq!(err.code().unwrap().code(), "42501");
    }
    a.check("SELECT count(*)=1 FROM v2.audit_log l JOIN v2.users u ON u.id=l.target_id
        WHERE l.action='user.create' AND u.username='fixture' AND l.actor_id<>l.target_id AND occurred_at IS NOT NULL").await;
    {
        let s = store::auth::Session::begin(&mut a.db, &admin, store::auth::Permission::Admin)
            .await
            .unwrap();
        s.rename(id, "rollback").await.unwrap();
        // Drop before commit, including the audit INSERT.
    }
    a.check("SELECT NOT EXISTS(SELECT FROM v2.audit_log WHERE action='user.edit') AND NOT EXISTS(SELECT FROM v2.users WHERE display_name='rollback')").await;
    a.db.batch_execute(
        "ALTER TABLE v2.audit_log ADD CONSTRAINT fail_test CHECK (action <> 'user.lock')",
    )
    .await
    .unwrap();
    a.call("POST", "users/lock", &admin, json!({"id":id}), 400)
        .await;
    a.check("SELECT NOT locked FROM v2.users WHERE username='fixture'")
        .await;
    let rows: String =
        a.db.query_one("SELECT json_agg(l)::text FROM v2.audit_log l", &[])
            .await
            .unwrap()
            .get(0);
    for value in [
        &a.password,
        &pw,
        &admin,
        &token,
        "$argon2id$",
        &hex::encode(Sha256::digest(token.as_bytes())),
    ] {
        assert!(!rows.contains(value));
    }
}

#[tokio::test]
async fn request_waiting_on_user_lock_rechecks_revocation() {
    use store::auth::{Error, Permission, Session};
    let a = App::start().await;
    let admin = a.admin().await;
    let pw = secret();
    let id = a.create(&admin, &pw, &["doctor"]).await;
    let token = a.token("fixture", &pw).await;
    let mut writer = store::connect(&a.url).await.unwrap();
    let mut reader = store::connect(&a.url).await.unwrap();
    let pid: i32 = reader
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0);
    let s = Session::begin(&mut writer, &admin, Permission::Admin)
        .await
        .unwrap();
    s.roles(id, &["nurse".into()]).await.unwrap();
    let waiting = tokio::spawn(async move {
        matches!(
            Session::begin(&mut reader, &token, Permission::Session).await,
            Err(Error::Unauthorized)
        )
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !a
            .db
            .query_one("SELECT cardinality(pg_blocking_pids($1))>0", &[&pid])
            .await
            .unwrap()
            .get::<_, bool>(0)
        {
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    s.commit().await.unwrap();
    assert!(waiting.await.unwrap());
}
