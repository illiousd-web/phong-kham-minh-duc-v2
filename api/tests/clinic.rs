//! Real router, one PostgreSQL connection per request. Only synthetic data.
#[path = "common/roles.rs"]
mod roles;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_postgres::Client;
use tower::ServiceExt;

fn random() -> String {
    let mut b = [0; 24];
    getrandom::fill(&mut b).unwrap();
    hex::encode(b)
}

struct App {
    db: Client,
    router: Router,
}

impl App {
    async fn start() -> Self {
        let url = std::env::var("V2_API_TEST_URL").unwrap();
        let mut db = store::connect(&url).await.unwrap();
        assert_eq!(
            db.query_one("SELECT current_database()::text", &[])
                .await
                .unwrap()
                .get::<_, &str>(0),
            "v2_api_test"
        );
        db.query_one("SELECT pg_advisory_lock(20261212,4)", &[])
            .await
            .unwrap();
        db.batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
            .await
            .unwrap();
        store::migrate(&mut db).await.unwrap();
        store::auth::bootstrap(&mut db, "test_admin", random())
            .await
            .unwrap();
        Self {
            db,
            router: api::router(roles::prepare(&url).await),
        }
    }

    // Create independent actors and sessions without repeating K1's password tests.
    async fn actor(&self, role: &str) -> String {
        let id:i64 = self.db.query_one(
            "INSERT INTO v2.users(username,display_name,password_hash)
             SELECT $1,'Giả lập',password_hash FROM v2.users WHERE username='test_admin' RETURNING id",
            &[&random()]).await.unwrap().get(0);
        self.db
            .execute("INSERT INTO v2.user_roles VALUES ($1,$2)", &[&id, &role])
            .await
            .unwrap();
        self.session(id).await
    }
    async fn session(&self, id: i64) -> String {
        let token = random() + &random()[..16];
        let hash = Sha256::digest(token.as_bytes());
        self.db
            .execute(
                "INSERT INTO v2.sessions(user_id,token_hash) VALUES ($1,$2)",
                &[&id, &&hash[..]],
            )
            .await
            .unwrap();
        token
    }
    async fn check(&self, sql: &str) {
        assert!(
            self.db.query_one(sql, &[]).await.unwrap().get::<_, bool>(0),
            "{sql}"
        );
    }
    async fn post(&self, user: &str, path: &str, data: Value) -> Value {
        self.send(user, "POST", path, &random(), data, 200).await
    }
    async fn get(&self, user: &str, path: &str) -> Value {
        self.send(user, "GET", path, "", Value::Null, 200).await
    }
    async fn send(
        &self,
        user: &str,
        method: &str,
        path: &str,
        key: &str,
        data: Value,
        status: u16,
    ) -> Value {
        let (actual, value) = call(&self.router, user, method, path, key, data).await;
        assert_eq!(actual, status, "{method} {path} {:?}", value["code"]);
        value
    }
}

async fn call(
    router: &Router,
    user: &str,
    method: &str,
    path: &str,
    key: &str,
    data: Value,
) -> (u16, Value) {
    let mut builder = Request::builder()
        .uri(format!("/api/v2/{path}"))
        .method(method)
        .header("content-type", "application/json");
    if !user.is_empty() {
        builder = builder.header("authorization", format!("Bearer {user}"))
    }
    if !key.is_empty() {
        builder = builder.header("idempotency-key", key)
    }
    let req = builder.body(Body::from(data.to_string())).unwrap();
    let response = router.clone().oneshot(req).await.unwrap();
    let status = response.status().as_u16();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn winner(a: (u16, Value), b: (u16, Value), code: &str) -> Value {
    let (win, loss) = if a.0 == 200 { (a, b) } else { (b, a) };
    assert_eq!((win.0, loss.0), (200, 409));
    assert_eq!(loss.1["code"], code);
    assert!(!loss.1["message"].as_str().unwrap().is_ascii());
    win.1
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_patients_search_and_two_editors() {
    use std::{collections::HashSet, sync::Arc};
    let a = App::start().await;
    let mut tasks = tokio::task::JoinSet::new();
    let barrier = Arc::new(tokio::sync::Barrier::new(12));
    let key = random();
    for i in 0..12 {
        let r = a.router.clone();
        let actor = a.actor("reception").await;
        let barrier = barrier.clone();
        let key = key.clone(); // Same key across 12 distinct users is independent.
        tasks.spawn(async move {
            barrier.wait().await;
            call(&r,&actor,"POST","patients",&key,json!({"full_name":format!("Đặng Mẫu {i}"),"birth_date":"2000-02-29","phone":format!("0000000{i:02}")})).await
        });
    }
    let mut codes = HashSet::new();
    while let Some(result) = tasks.join_next().await {
        let (status, p) = result.unwrap();
        assert_eq!(status, 200);
        assert_eq!(p["code"], format!("BN{:08}", p["id"].as_i64().unwrap()));
        assert!(codes.insert(p["code"].as_str().unwrap().to_owned()));
    }
    assert_eq!(codes.len(), 12);
    a.check("SELECT count(*)=12 AND count(DISTINCT code)=12 FROM v2.patients")
        .await;
    a.check("SELECT count(*)=12 FROM v2.audit_log WHERE action='patient.create' AND patient_id IS NOT NULL").await;
    let u = a.actor("reception").await;
    let v = a.actor("reception").await;
    let page = a
        .post(&u, "patients/search", json!({"q":"DANG mau","limit":5}))
        .await;
    assert_eq!(page["items"].as_array().unwrap().len(), 5);
    assert_eq!(page["next"], 5);
    let rest = a
        .post(
            &v,
            "patients/search",
            json!({"q":"Đa\u{323}\u{306}ng","after":page["next"]}),
        )
        .await;
    assert_eq!(rest["items"].as_array().unwrap().len(), 7);
    assert_eq!(rest["items"][0]["id"], 6);
    assert!(rest["next"].is_null());
    for q in ["000000000", "bn00000001"] {
        assert_eq!(
            a.post(&u, "patients/search", json!({"q":q})).await["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
    for p in [json!({"q":"a","limit":101}), json!({"q":"","limit":0})] {
        a.send(&v, "POST", "patients/search", "", p, 400).await;
    }
    for p in [
        json!({"full_name":"  "}),
        json!({"full_name":"Mẫu","birth_date":"2023-02-29"}),
        json!({"full_name":"Mẫu","birth_date":"9999-01-01"}),
    ] {
        a.send(&v, "POST", "patients", &random(), p, 400).await;
    }
    let (one, two) = tokio::join!(a.get(&u, "patients?id=1"), a.get(&v, "patients?id=1"));
    let change =
        |p: Value, n: &str| json!({"id":1,"version":p["version"],"patient":{"full_name":n}});
    let (first, second) = tokio::join!(
        call(&a.router, &u, "PATCH", "patients", "", change(one, "Thử A")),
        call(&a.router, &v, "PATCH", "patients", "", change(two, "Thử B"))
    );
    let expected = if first.0 == 200 { "Thử A" } else { "Thử B" };
    assert_eq!(winner(first, second, "STALE_VERSION")["version"], 2);
    let final_p = a.get(&u, "patients?id=1").await;
    assert_eq!(final_p["full_name"], expected);
    assert_eq!(final_p["version"], 2);
    assert_eq!(final_p["code"], "BN00000001");
    assert_eq!(final_p["birth_date"], "2000-02-29");
    assert!(final_p["phone"].is_string());
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action='patient.edit' AND patient_id=1")
        .await;
    assert_eq!(
        a.db.batch_execute("UPDATE v2.patients SET id=100 WHERE id=1")
            .await
            .unwrap_err()
            .code()
            .unwrap()
            .code(),
        "428C9"
    );
    for sql in [
        "UPDATE v2.patients SET id=DEFAULT WHERE id=1",
        "DELETE FROM v2.patients WHERE id=1",
    ] {
        assert_eq!(
            a.db.batch_execute(sql)
                .await
                .unwrap_err()
                .code()
                .unwrap()
                .code(),
            "42501"
        );
    }
}

#[tokio::test]
async fn allergy_history_permissions_and_corrections() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let n = a.actor("nurse").await;
    let d = a.actor("doctor").await;
    let admin = a.actor("admin").await;
    let p = a.post(&r, "patients", json!({"full_name":"Mẫu thử"})).await;
    assert_eq!(p["allergy"]["state"], "unknown");
    let initial = a.get(&d, "patients?id=1").await;
    assert_eq!(initial["allergy"]["state"], "unknown");
    assert!(
        initial["allergy"]["warning"]
            .as_str()
            .unwrap()
            .contains("chưa xác định")
    );
    for (method, path) in [
        ("GET", "patients?id=1"),
        ("POST", "patients"),
        ("PATCH", "patients"),
        ("POST", "patients/search"),
        ("GET", "patients/allergies?patient_id=1"),
        ("POST", "patients/allergies"),
        ("GET", "visits?id=1"),
        ("POST", "visits"),
        ("PATCH", "visits"),
        ("GET", "queue"),
        ("POST", "queue"),
        ("PATCH", "queue"),
    ] {
        a.send("", method, path, "", Value::Null, 401).await;
        a.send(&admin, method, path, "", Value::Null, 403).await;
    }
    a.send(&r, "POST", "patients/allergies", &random(), json!({}), 403)
        .await;
    a.send(&n, "PATCH", "queue", "", json!({}), 403).await;
    a.send(&d, "POST", "visits", &random(), json!({}), 403)
        .await;
    for (state, details) in [
        ("present", None),
        ("present", Some(" \u{200b} ")),
        ("unknown", Some("x")),
        ("none", Some("x")),
    ] {
        a.send(
            &d,
            "POST",
            "patients/allergies",
            &random(),
            json!({"patient_id":1,"state":state,"details":details,"version":1}),
            400,
        )
        .await;
    }
    let route = "patients/allergies";
    for (version, state, details, actor) in [
        (1, "none", None, &n),
        (2, "present", Some("Mẫu X"), &d),
        (3, "present", Some("Mẫu Y"), &d),
    ] {
        let data = json!({"patient_id":1,"state":state,"version":version,"details":details});
        let key = random();
        let (x, y) = tokio::join!(
            a.send(actor, "POST", route, &key, data.clone(), 200),
            a.send(actor, "POST", route, &key, data.clone(), 200)
        );
        assert_eq!(x, y);
        assert_eq!(x["version"], version + 1);
        assert_eq!(
            a.send(actor, "POST", route, &key, data.clone(), 200).await,
            x
        );
        let other = json!({"patient_id":1,"state":"unknown","version":version});
        assert_eq!(
            a.send(actor, "POST", route, &key, other, 409).await["code"],
            "IDEMPOTENCY_CONFLICT"
        );
        assert_eq!(
            a.send(actor, "POST", route, &random(), data, 409).await["code"],
            "STALE_VERSION"
        );
        let p = a.get(&n, "patients?id=1").await;
        assert_eq!(p["allergy"]["state"], state);
        assert_eq!(p["allergy"]["details"], json!(details));
        assert!(p["allergy"]["warning"].is_null());
    }
    assert!(a.get(&r, "patients?id=1").await.get("allergy").is_none());
    a.send(
        &r,
        "GET",
        "patients/allergies?patient_id=1",
        "",
        Value::Null,
        403,
    )
    .await;
    let history = a.get(&d, "patients/allergies?patient_id=1").await;
    assert_eq!(history["items"].as_array().unwrap().len(), 4);
    for (i, actor) in [4, 4, 3, 2].into_iter().enumerate() {
        assert_eq!(history["items"][i]["actor_id"], actor);
        assert!(
            history["items"][i]["recorded_at"]
                .as_str()
                .unwrap()
                .ends_with('Z')
        );
    }
    assert_eq!(history["items"][1]["details"], "Mẫu X");
    for sql in [
        "UPDATE v2.allergy_history SET state='none'",
        "DELETE FROM v2.allergy_history",
        "TRUNCATE v2.allergy_history",
    ] {
        assert_eq!(
            a.db.batch_execute(sql)
                .await
                .unwrap_err()
                .code()
                .unwrap()
                .code(),
            "42501"
        );
    }
    a.check("SELECT count(*)=3 FROM v2.audit_log WHERE action='allergy.append' AND patient_id=1")
        .await;
    a.check("SELECT bool_and(row_to_json(a)::text NOT LIKE '%Mẫu%') FROM v2.audit_log a")
        .await;
    a.check("SELECT bool_and(receipt::text NOT LIKE '%Mẫu%') FROM v2.request_receipts")
        .await;
}

#[tokio::test]
async fn retries_across_sessions_and_queue_conflicts() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let again = a.session(2).await;
    let r2 = a.actor("reception").await;
    let d = a.actor("doctor").await;
    let d2 = a.actor("doctor").await;
    let key = random();
    let p = json!({"full_name":"Giả lập"});
    let v = json!({"patient_id":1});
    let q = json!({"visit_id":1,"version":1});
    for (path, body, different) in [
        ("patients", p.clone(), json!({"full_name":"Khác"})),
        ("visits", v.clone(), json!({"patient_id":2})),
        ("queue", q.clone(), json!({"visit_id":1,"version":2})),
    ] {
        for bad in ["", "bad"] {
            assert_eq!(
                a.send(&r, "POST", path, bad, body.clone(), 400).await["code"],
                "IDEMPOTENCY_KEY_REQUIRED"
            );
        }
        let (x, y) = tokio::join!(
            a.send(&r, "POST", path, &key, body.clone(), 200),
            a.send(&again, "POST", path, &key, body.clone(), 200)
        );
        assert_eq!(x, y);
        assert_eq!(a.send(&r, "POST", path, &key, body, 200).await, x);
        let err = a.send(&r, "POST", path, &key, different, 409).await;
        assert_eq!(err["code"], "IDEMPOTENCY_CONFLICT");
        assert!(!err.to_string().contains(&key));
    }
    a.check("SELECT count(*)=1 FROM v2.patients").await;
    a.check(
        "SELECT count(*)=1 FROM v2.visits WHERE queue_number=1 AND status='waiting' AND version=2",
    )
    .await;
    a.check("SELECT count(*)=3 FROM v2.request_receipts").await;
    a.check("SELECT count(*)=2 FROM v2.audit_log WHERE visit_id=1 AND action IN ('visit.register','queue.enqueue')").await;
    a.send(
        &r,
        "POST",
        "visits",
        &random(),
        json!({"patient_id":99}),
        404,
    )
    .await;
    assert_eq!(
        a.send(&r2, "POST", "visits", &random(), v.clone(), 409)
            .await["code"],
        "ACTIVE_VISIT"
    );
    assert_eq!(a.get(&r, "patients?id=1").await["active_visit_id"], 1);
    let status = |n: i64, s: &str| json!({"visit_id":1,"version":n,"status":s});
    assert_eq!(
        a.send(
            &r,
            "POST",
            "queue",
            &random(),
            json!({"visit_id":1,"version":2}),
            409
        )
        .await["code"],
        "INVALID_TRANSITION"
    );
    assert_eq!(
        a.send(&d, "PATCH", "queue", "", status(2, "completed"), 409)
            .await["code"],
        "INVALID_TRANSITION"
    );
    let (one, two) = tokio::join!(a.get(&d, "visits?id=1"), a.get(&d2, "visits?id=1"));
    assert_eq!(one, two);
    assert_eq!(one["version"], 2);
    let (x, y) = tokio::join!(
        call(
            &a.router,
            &d,
            "PATCH",
            "queue",
            "",
            status(2, "in_progress")
        ),
        call(
            &a.router,
            &d2,
            "PATCH",
            "queue",
            "",
            status(2, "in_progress")
        )
    );
    let owner = if x.0 == 200 { &d } else { &d2 };
    let active = winner(x, y, "STALE_VERSION");
    assert_eq!(active["version"], 3);
    assert_eq!(active["status"], "in_progress");
    a.send(&r, "PATCH", "visits", "", status(3, "cancelled"), 403)
        .await;
    a.send(&r, "POST", "visits", &random(), v.clone(), 409)
        .await;
    let end = a
        .send(owner, "PATCH", "queue", "", status(3, "completed"), 200)
        .await;
    assert_eq!(end["version"], 4);
    a.send(&d, "PATCH", "queue", "", status(4, "in_progress"), 409)
        .await;
    // Replay after later transitions returns the original receipt, never the current visit.
    let original = a.send(&r, "POST", "queue", &key, q, 200).await;
    assert_eq!(original["status"], "waiting");
    assert_eq!(original["version"], 2);
    assert_eq!(a.get(&r, "visits?id=1").await["status"], "completed");
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE visit_id=1 AND action='queue.start'")
        .await;

    assert!(a.get(&r, "patients?id=1").await["active_visit_id"].is_null());
    let (x, y) = tokio::join!(
        call(&a.router, &r, "POST", "visits", &key, v.clone()),
        call(&a.router, &r2, "POST", "visits", &key, v.clone())
    );
    assert_eq!(x.1["id"], 1);
    assert_eq!(y.1["status"], "registered");
    let cancel = |id: &Value| json!({"visit_id":id,"version":1,"status":"cancelled"});
    a.send(&r, "PATCH", "visits", "", cancel(&y.1["id"]), 409)
        .await;
    a.post(&r, "queue", json!({"visit_id":y.1["id"],"version":1}))
        .await;
    a.send(
        &r,
        "PATCH",
        "visits",
        "",
        json!({"visit_id":y.1["id"],"version":2,"status":"cancelled","reason":"Mẫu"}),
        200,
    )
    .await;
    let (k1, k2) = (random(), random());
    let (x, y) = tokio::join!(
        call(&a.router, &r, "POST", "visits", &k1, v.clone()),
        call(&a.router, &r2, "POST", "visits", &k2, v)
    );
    let id = winner(x, y, "ACTIVE_VISIT")["id"].clone();
    let enter = json!({"visit_id":id,"version":1});
    let (x, y) = tokio::join!(
        call(&a.router, &r, "POST", "queue", &k1, enter.clone()),
        call(&a.router, &r2, "POST", "queue", &k2, enter)
    );
    let entered = winner(x, y, "STALE_VERSION");
    assert_eq!(entered["status"], "waiting");
    a.send(
        &r,
        "PATCH",
        "visits",
        "",
        json!({"visit_id":id,"version":2,"status":"cancelled","reason":"Mẫu"}),
        200,
    )
    .await;
    a.check("SELECT count(*)=0 FROM v2.visits WHERE status NOT IN ('completed','cancelled')")
        .await;
}

#[tokio::test]
async fn vietnam_midnight_and_daily_queue_numbers() {
    let a = App::start().await;
    let u = a.actor("reception").await;
    let v = a.actor("reception").await;
    // Force a database session calendar unrelated to either UTC or Viet Nam.
    a.db.batch_execute("SET TIME ZONE 'Pacific/Honolulu'")
        .await
        .unwrap();
    for (i, utc) in [
        "2024-12-31 16:59:59.999999+00",
        "2024-12-31 17:00:00+00",
        "2025-01-01 00:00:01+00",
        "2025-01-01 17:00:00+00",
    ]
    .into_iter()
    .enumerate()
    {
        let patient = a
            .post(&u, "patients", json!({"full_name":format!("Mẫu {i}")}))
            .await;
        let id = patient["id"].as_i64().unwrap();
        a.db.execute(
            "INSERT INTO v2.visits(patient_id,registered_at) VALUES ($1,$2::text::timestamptz)",
            &[&id, &utc],
        )
        .await
        .unwrap();
    }
    a.send(
        &u,
        "POST",
        "visits",
        &random(),
        json!({"patient_id":1}),
        409,
    )
    .await;
    let entry = |n: i64| json!({"visit_id":n,"version":1});
    let before = a.post(&u, "queue", entry(1)).await;
    assert_eq!(before["service_date"], "2024-12-31");
    assert_eq!(before["queue_number"], 1);
    let (x, y) = tokio::join!(a.post(&u, "queue", entry(2)), a.post(&v, "queue", entry(3)));
    assert_eq!(x["service_date"], "2025-01-01");
    assert_eq!(y["service_date"], x["service_date"]);
    assert_ne!(x["queue_number"], y["queue_number"]);
    let after = a.post(&u, "queue", entry(4)).await;
    assert_eq!(after["queue_number"], 1);
    assert_eq!(after["service_date"], "2025-01-02");
    assert_eq!(
        a.get(&u, "visits?id=2").await["registered_at"],
        "2024-12-31T17:00:00.000000Z"
    );
    let first = a
        .get(&u, "queue?date=2025-01-01&status=waiting&limit=1")
        .await;
    assert_eq!(first["next"], 1);
    let second = a.get(&u, "queue?date=2025-01-01&after=1").await;
    assert_eq!(second["items"][0]["queue_number"], 2);
    assert!(second["next"].is_null());
    assert_eq!(
        a.get(&u, "queue?date=2025-01-01&status=completed").await["items"],
        json!([])
    );
    for (date, count) in [("2024-12-31", 1), ("2025-01-01", 2), ("2025-01-02", 1)] {
        let page = a.get(&u, &format!("queue?date={date}")).await;
        let rows = page["items"].as_array().unwrap();
        assert_eq!(rows.len(), count);
        assert!(rows.iter().all(|r| r["service_date"] == date));
    }
    for path in [
        "queue?date=2025-02-29",
        "queue?date=2025-01-01&status=other",
        "queue?date=2025-01-01&limit=0",
    ] {
        a.send(&u, "GET", path, "", Value::Null, 400).await;
    }
}

#[tokio::test]
async fn audit_receipt_and_record_are_atomic() {
    let a = App::start().await;
    let user = a.actor("reception").await;
    let key = random();
    let data = json!({"full_name":"Giả lập riêng tư"});
    // Fail after business writes AND audit, just before commit.
    a.db.batch_execute(
        "CREATE TRIGGER test_abort BEFORE INSERT ON v2.request_receipts
        FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change()",
    )
    .await
    .unwrap();
    let err = a
        .send(&user, "POST", "patients", &key, data.clone(), 503)
        .await;
    assert!(!err.to_string().contains("Giả lập"));
    a.check("SELECT NOT EXISTS (SELECT FROM v2.patients) AND NOT EXISTS (SELECT FROM v2.allergy_history)
        AND NOT EXISTS (SELECT FROM v2.request_receipts) AND NOT EXISTS (SELECT FROM v2.audit_log WHERE action='patient.create')").await;
    a.db.batch_execute("DROP TRIGGER test_abort ON v2.request_receipts")
        .await
        .unwrap();
    let retry = a.send(&user, "POST", "patients", &key, data, 200).await;
    assert_eq!(retry["code"], "BN00000002");
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action='patient.create' AND patient_id=2 AND actor_id=2").await;
}

#[tokio::test]
async fn concurrent_different_payload_one_key_and_missing_history() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let also = a.session(2).await;
    let d = a.actor("doctor").await;
    let k = random();
    let (x, y) = tokio::join!(
        call(
            &a.router,
            &r,
            "POST",
            "patients",
            &k,
            json!({"full_name":"Mẫu A"})
        ),
        call(
            &a.router,
            &also,
            "POST",
            "patients",
            &k,
            json!({"full_name":"Mẫu B"})
        )
    );
    assert_eq!(winner(x, y, "IDEMPOTENCY_CONFLICT")["id"], 1);
    a.check("SELECT count(*)=1 FROM v2.patients").await;
    a.send(
        &r,
        "PATCH",
        "patients",
        "",
        json!({"id":1,"version":1,"patient":{"phone":"000000000"}}),
        200,
    )
    .await;
    a.send(
        &r,
        "PATCH",
        "patients",
        "",
        json!({"id":1,"version":2,"patient":{"phone":null}}),
        200,
    )
    .await;
    assert!(a.get(&r, "patients?id=1").await["phone"].is_null());
    a.db.execute(
        "INSERT INTO v2.patients(full_name,search_name) VALUES ('Giả lập','gia lap')",
        &[],
    )
    .await
    .unwrap();
    let missing = a.get(&d, "patients?id=2").await;
    assert_eq!(missing["allergy"]["state"], "unknown");
    assert!(
        missing["allergy"]["warning"]
            .as_str()
            .unwrap()
            .contains("chưa xác định")
    );
}

#[path = "clinic/review.rs"]
mod review;

#[path = "clinic/exam.rs"]
mod exam;

#[path = "clinic/visit_permissions.rs"]
mod visit_permissions;

#[path = "clinic/prescriptions.rs"]
mod prescriptions;

#[path = "clinic/billing.rs"]
mod billing;

#[path = "clinic/administrative.rs"]
mod administrative;

#[path = "clinic/inventory.rs"]
mod inventory;

#[path = "clinic/controlled_stock.rs"]
mod controlled_stock;

#[path = "clinic/catalogs.rs"]
mod catalogs;
#[path = "clinic/cls.rs"]
mod cls;
#[path = "clinic/convert_v1.rs"]
mod convert_v1;
#[path = "clinic/imaging.rs"]
mod imaging;
#[path = "clinic/lab.rs"]
mod lab;

#[path = "clinic/drug_sales.rs"]
mod drug_sales;

#[path = "clinic/practitioner.rs"]
mod practitioner;

#[path = "clinic/printing.rs"]
mod printing;

#[path = "clinic/ecg.rs"]
mod ecg;

#[path = "clinic/appointments.rs"]
mod appointments;

#[path = "clinic/group_exam.rs"]
mod group_exam;
#[path = "clinic/group_exam_money.rs"]
mod group_exam_money;

#[path = "clinic/group_exam_print.rs"]
mod group_exam_print;
