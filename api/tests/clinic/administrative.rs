//! K17 B. Only fictitious patients, contact details and catalog samples.
use super::*;

const PROFILE: &str = "patients/administrative";
const FIRST: &str = "patients/administrative?id=1";

async fn add(a: &App, desk: &str, name: &str) {
    a.post(
        desk,
        "patients",
        json!({"full_name":format!("Giả lập K17 {name}")}),
    )
    .await;
}

fn update(id: i64, version: i64, patient: Value) -> Value {
    json!({"id":id,"version":version,"patient":patient})
}

#[tokio::test]
async fn k17_only_reception_edits_and_doctor_read_follows_assignment() {
    let a = App::start().await;
    let desk = a.actor("reception").await;
    let doctor = a.actor("doctor").await;
    let other = a.actor("doctor").await;
    add(&a, &desk, "chỉ tên").await;
    let first = a.get(&desk, FIRST).await;
    assert_eq!(first["version"], 0);
    assert!(first["sex"].is_null() && first["ethnicity_code"].is_null());
    let p = update(
        1,
        0,
        json!({"sex":"Không rõ","emergency_name":"Liên hệ giả K17",
        "emergency_phone":"+84 000-000-017","emergency_relationship":"Người thân giả"}),
    );
    for role in [
        "nurse",
        "admin",
        "manager",
        "stockkeeper",
        "cashier",
        "lab",
        "pharmacy",
        "ksk",
    ] {
        let actor = a.actor(role).await;
        a.send(&actor, "GET", FIRST, "", Value::Null, 403).await;
        a.send(&actor, "PATCH", PROFILE, &random(), p.clone(), 403)
            .await;
    }
    a.send(&desk, "PATCH", PROFILE, &random(), p.clone(), 200)
        .await;
    a.send(&doctor, "GET", FIRST, "", Value::Null, 403).await;
    let visit = a.post(&desk, "visits", json!({"patient_id":1})).await;
    let id = &visit["id"];
    a.post(&desk, "queue", json!({"visit_id":id,"version":1}))
        .await;
    a.send(
        &doctor,
        "PATCH",
        "queue",
        "",
        json!({"visit_id":id,"version":2,"status":"in_progress"}),
        200,
    )
    .await;
    a.send(&doctor, "PATCH", PROFILE, &random(), p, 403).await;
    let profile = a.get(&doctor, FIRST).await;
    assert_eq!(profile["sex"], "Không rõ");
    assert_eq!(profile["emergency_phone"], "+84000000017");
    a.send(&other, "GET", FIRST, "", Value::Null, 403).await;
    let next = a.get(&other, "session").await["id"].clone();
    a.post(
        &doctor,
        "visits/transfer",
        json!({"visit_id":id,"version":3,"doctor_id":next,"reason":"Bàn giao giả lập K17"}),
    )
    .await;
    a.send(&doctor, "GET", FIRST, "", Value::Null, 403).await;
    assert_eq!(a.get(&other, FIRST).await, profile);
    assert!(
        a.get(&desk, "patients?id=1")
            .await
            .get("emergency_name")
            .is_none()
    );
    a.check("SELECT NOT EXISTS(SELECT FROM v2.audit_log a WHERE a::text LIKE '%Liên hệ giả K17%')
             AND NOT EXISTS(SELECT FROM v2.request_receipts r WHERE r.receipt::text LIKE '%Liên hệ giả K17%')").await;
}

#[tokio::test]
async fn k17_idempotence_partial_patch_atomic_history_and_two_editors() {
    let a = App::start().await;
    let desk = a.actor("reception").await;
    let peer = a.actor("reception").await;
    add(&a, &desk, "A").await;
    for (fields, field) in [
        (json!({}), "patient"),
        (json!({"sex":"other"}), "sex"),
        (json!({"address_detail":"x".repeat(301)}), "address_detail"),
        (json!({"emergency_name":"x".repeat(121)}), "emergency_name"),
        (json!({"emergency_phone":"abc1234"}), "emergency_phone"),
        (json!({"occupation_code":"NO-SUCH-CODE"}), "occupation_code"),
        (
            json!({"emergency_relationship":"x".repeat(101)}),
            "emergency_relationship",
        ),
    ] {
        let err = a
            .send(
                &desk,
                "PATCH",
                PROFILE,
                &random(),
                update(1, 0, fields),
                422,
            )
            .await;
        assert_eq!(err["code"], "INVALID_ADMINISTRATIVE_FIELD");
        assert_eq!(err["field"], field);
    }
    for invalid in [
        json!({"document_number":"INVALID"}),
        json!({"occupation":"Chữ giả"}),
        json!({"province":"Giả mạo"}),
    ] {
        a.send(
            &desk,
            "PATCH",
            PROFILE,
            &random(),
            update(1, 0, invalid),
            400,
        )
        .await;
    }
    let body = update(
        1,
        0,
        json!({"sex":"Khác","address_detail":"Địa chỉ cũ giả K17"}),
    );
    a.send(&desk, "PATCH", PROFILE, "", body.clone(), 400).await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.patient_administrative_history)")
        .await;
    let key = random();
    a.db.batch_execute(
        "CREATE TRIGGER fail_history BEFORE INSERT ON v2.patient_administrative_history
         FOR EACH ROW EXECUTE FUNCTION v2.reject_record_change()",
    )
    .await
    .unwrap();
    a.send(&desk, "PATCH", PROFILE, &key, body.clone(), 503)
        .await;
    a.check("SELECT administrative_version=0 AND address_detail IS NULL
             AND NOT EXISTS(SELECT FROM v2.request_receipts WHERE operation='patient.administrative')
             FROM v2.patients WHERE id=1").await;
    a.db.batch_execute("DROP TRIGGER fail_history ON v2.patient_administrative_history")
        .await
        .unwrap();
    let (one, two) = tokio::join!(
        call(&a.router, &desk, "PATCH", PROFILE, &key, body.clone()),
        call(&a.router, &desk, "PATCH", PROFILE, &key, body.clone())
    );
    assert_eq!(one, (200, json!({"version":1})));
    assert_eq!(one, two);
    let changed = update(
        1,
        0,
        json!({"sex":"Khác","address_detail":"Địa chỉ cũ giả K17","emergency_phone":null}),
    );
    assert_eq!(
        a.send(&desk, "PATCH", PROFILE, &key, changed, 409).await["code"],
        "IDEMPOTENCY_CONFLICT"
    );
    a.check("SELECT count(*)=1 FROM v2.patient_administrative_history")
        .await;
    let edit = update(1, 1, json!({"sex":null,"emergency_name":"Liên hệ giả"}));
    let (left_key, right_key) = (random(), random());
    let (left, right) = tokio::join!(
        call(&a.router, &desk, "PATCH", PROFILE, &left_key, edit.clone()),
        call(&a.router, &peer, "PATCH", PROFILE, &right_key, edit)
    );
    assert_eq!(winner(left, right, "STALE_VERSION")["version"], 2);
    assert_eq!(
        a.send(&desk, "PATCH", PROFILE, &key, body, 200).await,
        json!({"version":1})
    );
    let current = a.get(&desk, FIRST).await;
    assert_eq!(current["version"], 2);
    assert!(current["sex"].is_null());
    assert_eq!(current["address_detail"], "Địa chỉ cũ giả K17");
    assert_eq!(a.get(&desk, "patients?id=1").await["version"], 1);
    a.check(
        "SELECT count(*)=2 AND count(DISTINCT after_profile->>'version')=2
              FROM v2.patient_administrative_history WHERE patient_id=1
              AND actor_id IS NOT NULL AND recorded_at IS NOT NULL",
    )
    .await;
    a.check("SELECT before_profile->>'sex'='Khác' AND after_profile->>'sex' IS NULL
             AND after_profile->>'emergency_name'='Liên hệ giả' FROM v2.patient_administrative_history
             ORDER BY id DESC LIMIT 1").await;
    for sql in [
        "UPDATE v2.patient_administrative_history SET after_profile='{}'",
        "DELETE FROM v2.patient_administrative_history",
        "TRUNCATE v2.patient_administrative_history",
    ] {
        assert!(a.db.batch_execute(sql).await.is_err());
    }
    // Editing pre-existing K3 identity fields is also tracked, without
    // invalidating the independent K17 administrative version.
    a.send(
        &desk,
        "PATCH",
        "patients",
        "",
        update(1, 1, json!({"full_name":"Giả lập K17 B"})),
        200,
    )
    .await;
    a.check(
        "SELECT before_profile->>'full_name'='Giả lập K17 A'
             AND after_profile->>'full_name'='Giả lập K17 B' FROM v2.patient_administrative_history
             ORDER BY id DESC LIMIT 1",
    )
    .await;
    assert_eq!(a.get(&desk, FIRST).await, current);
}

#[tokio::test]
async fn k17_only_active_choices_correct_parent_and_snapshot_after_reload() {
    use super::catalogs::seed;
    let a = App::start().await;
    let manager = a.actor("manager").await;
    let desk = a.actor("reception").await;
    let area = include_str!("../../../docs/dvhc.fake.csv");
    let jobs = include_str!("../../../docs/occupation.fake.csv");
    seed(&a, &manager, "import-dvhc", area).await;
    seed(
        &a,
        &manager,
        "import-ethnic",
        include_str!("../../../docs/ethnic.fake.csv"),
    )
    .await;
    seed(&a, &manager, "import-occupation", jobs).await;
    add(&a, &desk, "địa chỉ").await;
    for p in [
        json!({"province_code":"99","commune_code":"98001"}),
        json!({"commune_code":"98001"}),
    ] {
        let err = a
            .send(&desk, "PATCH", PROFILE, &random(), update(1, 0, p), 422)
            .await;
        assert_eq!(err["field"], "commune_code");
    }
    let good = update(
        1,
        0,
        json!({"province_code":"98","commune_code":"98001",
         "ethnicity_code":"01","occupation_code":"FAKE01","address_detail":"Thôn giả"}),
    );
    a.send(&desk, "PATCH", PROFILE, &random(), good, 200).await;
    let smaller = area
        .lines()
        .filter(|r| !r.ends_with("98001"))
        .collect::<Vec<_>>()
        .join("\n");
    seed(&a, &manager, "import-dvhc", &smaller).await;
    seed(
        &a,
        &manager,
        "import-occupation",
        &jobs.replace("Nghề giả 01", "Nghề giả đổi tên"),
    )
    .await;
    let edit = update(
        1,
        1,
        json!({"emergency_name":"Người liên hệ giả","commune_code":"98001"}),
    );
    a.send(&desk, "PATCH", PROFILE, &random(), edit, 200).await;
    let p = a.get(&desk, FIRST).await;
    assert_eq!(p["occupation"], "Nghề giả 01");
    assert_eq!(p["ethnicity"], "Dân tộc giả 01");
    assert_eq!(p["commune"], "Xã giả A1");
    assert_eq!(p["province"], "Tỉnh giả A");
    add(&a, &desk, "hồ sơ mới").await;
    let retired = update(2, 0, json!({"province_code":"98","commune_code":"98001"}));
    a.send(&desk, "PATCH", PROFILE, &random(), retired, 422)
        .await;
    a.send(
        &desk,
        "PATCH",
        PROFILE,
        &random(),
        update(1, 2, json!({"province_code":"99"})),
        422,
    )
    .await;
    let replacement = update(
        1,
        2,
        json!({"province_code":"99","commune_code":"99001","occupation_code":null}),
    );
    a.send(&desk, "PATCH", PROFILE, &random(), replacement, 200)
        .await;
    let p = a.get(&desk, FIRST).await;
    assert!(p["occupation"].is_null() && p["occupation_code"].is_null());
    assert_eq!(p["commune"], "Xã giả B1");
}

#[tokio::test]
async fn k17_doctor_cannot_read_administrative_profile_after_own_visit_completes() {
    let a = App::start().await;
    let desk = a.actor("reception").await;
    let doctor = a.actor("doctor").await;
    add(&a, &desk, "lượt đã hoàn tất").await;
    a.db.execute(
        "INSERT INTO v2.icd(code,name,search_name) VALUES ('FAKE01','Chẩn đoán giả','chan doan gia')",
        &[],
    ).await.unwrap();
    let visit = a.post(&desk, "visits", json!({"patient_id":1})).await;
    let id = visit["id"].as_i64().unwrap();
    a.post(&desk, "queue", json!({"visit_id":id,"version":1}))
        .await;
    a.send(
        &doctor,
        "PATCH",
        "queue",
        "",
        json!({"visit_id":id,"version":2,"status":"in_progress"}),
        200,
    )
    .await;
    assert_eq!(a.get(&doctor, FIRST).await["id"], 1);
    a.send(
        &doctor, "PATCH", "exams", "",
        json!({"visit_id":id,"version":0,"content":{"primary":"FAKE01","clinical":"Mô tả giả","conclusion":"Kết luận giả"}}),
        200,
    ).await;
    a.post(
        &doctor,
        "exams/finish",
        json!({"visit_id":id,"visit_version":3,"version":1}),
    )
    .await;
    let doctor_id = a.get(&doctor, "session").await["id"].as_i64().unwrap();
    let row =
        a.db.query_one(
            "SELECT count(*)=1 AND bool_and(status='completed' AND doctor_id=$1)
         FROM v2.visits WHERE patient_id=1",
            &[&doctor_id],
        )
        .await
        .unwrap();
    assert!(
        row.get::<_, bool>(0),
        "only the doctor's completed visit exists"
    );
    let forbidden = a.send(&doctor, "GET", FIRST, "", Value::Null, 403).await;
    assert_eq!(forbidden["code"], "FORBIDDEN");
    assert_eq!(a.get(&desk, FIRST).await["id"], 1);
}

#[tokio::test]
async fn k17_only_own_active_visit_allows_doctor_to_read_administrative_profile() {
    let a = App::start().await;
    let desk = a.actor("reception").await;
    let doctor = a.actor("doctor").await;
    let other = a.actor("doctor").await;
    add(&a, &desk, "lượt hiện hành").await;
    let result = a.get(&desk, FIRST).await;
    let doctor_id = a.get(&doctor, "session").await["id"].as_i64().unwrap();
    let visit = a.post(&desk, "visits", json!({"patient_id":1})).await;
    let id = visit["id"].as_i64().unwrap();
    // K17 does not add a route to assign doctors before starting an exam.
    // Seed each state explicitly so registered/waiting are checked as well.
    for (status, queue_number) in [
        ("registered", None),
        ("waiting", Some(1_i64)),
        ("in_progress", Some(1_i64)),
    ] {
        a.db.execute(
            "UPDATE v2.visits SET status=$1,queue_number=$2,doctor_id=$3 WHERE id=$4",
            &[&status, &queue_number, &doctor_id, &id],
        )
        .await
        .unwrap();
        assert_eq!(a.get(&doctor, FIRST).await, result, "owns {status} visit");
        let forbidden = a.send(&other, "GET", FIRST, "", Value::Null, 403).await;
        assert_eq!(
            forbidden["code"], "FORBIDDEN",
            "does not own {status} visit"
        );
    }
    a.db.execute(
        "UPDATE v2.visits SET status='cancelled' WHERE id=$1",
        &[&id],
    )
    .await
    .unwrap();
    assert_eq!(
        a.send(&doctor, "GET", FIRST, "", Value::Null, 403).await["code"],
        "FORBIDDEN",
        "cancelled visit does not authorize its former owner"
    );
}
