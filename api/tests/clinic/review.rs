use super::*;

fn confirm(mut data: Value, warning: &Value) -> Value {
    assert_eq!(warning["code"], "DUPLICATE_PATIENT");
    assert!(warning["confirmation_token"].is_string());
    data["confirm_duplicates"] = warning["confirmation_token"].clone();
    data
}

#[tokio::test]
async fn warning_binds_actor_payload_and_current_candidate_set() {
    let a = App::start().await;
    let u = a.actor("reception").await;
    let v = a.actor("reception").await;
    let birth = "2000-01-01";
    let first = json!({"full_name":"Đặng   Mẫu","birth_date":birth,"phone":"090 000-0123"});
    a.post(&u, "patients", first).await;
    let name = "  dA\u{323}\u{306}NG\u{a0}   mau ";
    let data = json!({"full_name":name,"birth_date":birth,"phone":"+84 (90) 000.0123"});
    let key = random();
    let warn = a
        .send(&u, "POST", "patients", &key, data.clone(), 409)
        .await;
    assert_eq!(
        warn["candidates"],
        json!([{"code":"BN00000001","full_name":"Đặng Mẫu",
        "birth_date":birth,"phone_masked":"***123","reasons":["name_birth_date","name_phone"]}])
    );
    assert!(!warn.to_string().contains("0900000123"));
    a.check("SELECT count(*)=1 FROM v2.patients").await;
    a.check("SELECT count(*)=1 FROM v2.request_receipts").await;
    let old = confirm(data.clone(), &warn);
    a.send(&v, "POST", "patients", &key, old.clone(), 409).await;
    a.send(&u, "POST", "patients", &random(), old.clone(), 409)
        .await;
    let mut changed = old.clone();
    changed["phone"] = Value::Null;
    let birth_only = a.send(&u, "POST", "patients", &key, changed, 409).await;
    assert_eq!(
        birth_only["candidates"][0]["reasons"],
        json!(["name_birth_date"])
    );
    let phone_only = json!({"full_name":"DANG MAU","phone":"84900000123"});
    let k = random();
    let w = a
        .send(&v, "POST", "patients", &k, phone_only.clone(), 409)
        .await;
    assert_eq!(w["candidates"][0]["reasons"], json!(["name_phone"]));
    a.send(&v, "POST", "patients", &k, confirm(phone_only, &w), 200)
        .await;
    let updated = a.send(&u, "POST", "patients", &key, old, 409).await;
    assert_eq!(updated["candidates"].as_array().unwrap().len(), 2);
    let agreed = confirm(data.clone(), &updated);
    let receipt = a
        .send(&u, "POST", "patients", &key, agreed.clone(), 200)
        .await;
    assert_eq!(receipt["id"], 3);
    for retry in [agreed, data] {
        assert_eq!(
            a.send(&u, "POST", "patients", &key, retry, 200).await,
            receipt
        );
    }
    assert_eq!(
        a.send(
            &u,
            "POST",
            "patients",
            &key,
            json!({"full_name":"Khác"}),
            409
        )
        .await["code"],
        "IDEMPOTENCY_CONFLICT"
    );
    a.check("SELECT count(*)=3 FROM v2.patients").await;
    a.check(
        "SELECT count(*)=1 FROM v2.audit_log WHERE action='patient.create' AND actor_id=2
        AND patient_id=3 AND reviewed_patient_ids=ARRAY[1,2]::bigint[]",
    )
    .await;
    a.check("SELECT bool_and(row_to_json(a)::text NOT LIKE '%0123%') FROM v2.audit_log a")
        .await;
    a.post(
        &u,
        "patients",
        json!({"full_name":"Mẫu khác","phone":"0900000123"}),
    )
    .await;
    let found = a
        .post(&u, "patients/search", json!({"q":"+84 90 000 0123"}))
        .await;
    assert_eq!(found["items"].as_array().unwrap().len(), 4);
    for _ in 0..2 {
        a.post(
            &u,
            "patients",
            json!({"full_name":"Cùng tên thiếu thông tin"}),
        )
        .await;
    }
}

#[tokio::test]
async fn edit_requires_fresh_review_and_excludes_self() {
    let a = App::start().await;
    let u = a.actor("reception").await;
    let birth = "2002-02-02";
    for name in ["Đỗ Thử", "Mẫu hai"] {
        a.post(&u, "patients", json!({"full_name":name,"birth_date":birth}))
            .await;
    }
    let edit = json!({"id":2,"version":1,"patient":{"full_name":"DO THU"}});
    let warning = a.send(&u, "PATCH", "patients", "", edit.clone(), 409).await;
    assert_eq!(warning["candidates"][0]["phone_masked"], Value::Null);
    a.check("SELECT version=1 AND full_name='Mẫu hai' FROM v2.patients WHERE id=2")
        .await;
    a.send(
        &u,
        "PATCH",
        "patients",
        "",
        json!({"id":1,"version":1,"patient":{"phone":"000000000"}}),
        200,
    )
    .await;
    let new_warning = a
        .send(
            &u,
            "PATCH",
            "patients",
            "",
            confirm(edit.clone(), &warning),
            409,
        )
        .await;
    assert_eq!(
        new_warning["candidates"][0]["code"],
        warning["candidates"][0]["code"]
    );
    assert_ne!(
        new_warning["confirmation_token"],
        warning["confirmation_token"]
    );
    let accepted = confirm(edit, &new_warning);
    a.send(&u, "PATCH", "patients", "", accepted.clone(), 200)
        .await;
    assert_eq!(
        a.send(&u, "PATCH", "patients", "", accepted, 409).await["code"],
        "STALE_VERSION"
    );
    a.check(
        "SELECT count(*)=1 FROM v2.audit_log WHERE action='patient.edit' AND actor_id=2
        AND patient_id=2 AND reviewed_patient_ids=ARRAY[1]::bigint[]",
    )
    .await;
    let phone = json!({"id":2,"version":2,"patient":{"birth_date":null,"phone":"000000000"}});
    let conflict = a.send(&u, "PATCH", "patients", "", phone, 409).await;
    assert_eq!(conflict["candidates"][0]["reasons"], json!(["name_phone"]));
    a.send(
        &u,
        "PATCH",
        "patients",
        "",
        json!({"id":2,"version":2,"patient":{"birth_date":null}}),
        200,
    )
    .await;
    a.send(
        &u,
        "PATCH",
        "patients",
        "",
        json!({"id":2,"version":3,"patient":{"birth_date":birth}}),
        409,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_new_and_edited_identities_cannot_bypass_review() {
    let a = App::start().await;
    let u = a.actor("reception").await;
    let v = a.actor("reception").await;
    let (k, l) = (random(), random());
    let (x, y) = tokio::join!(
        call(
            &a.router,
            &u,
            "POST",
            "patients",
            &k,
            json!({"full_name":"Đỗ Mẫu","phone":"0900-000-123"})
        ),
        call(
            &a.router,
            &v,
            "POST",
            "patients",
            &l,
            json!({"full_name":"do mau","phone":"+84 900000123"})
        )
    );
    let warning = if x.0 == 409 { &x.1 } else { &y.1 };
    assert_eq!(warning["candidates"][0]["code"], "BN00000001");
    winner(x, y, "DUPLICATE_PATIENT");
    a.check("SELECT count(*)=1 FROM v2.patients").await;
    for n in ["Một", "Hai"] {
        a.post(
            &u,
            "patients",
            json!({"full_name":n,"birth_date":"2001-01-01"}),
        )
        .await;
    }
    let change = |id: i64, name: &str| json!({"id":id,"version":1,"patient":{"full_name":name}});
    let (x, y) = tokio::join!(
        call(&a.router, &u, "PATCH", "patients", "", change(2, "Đặng")),
        call(&a.router, &v, "PATCH", "patients", "", change(3, "DANG"))
    );
    winner(x, y, "DUPLICATE_PATIENT");
    a.check("SELECT count(*)=1 FROM v2.patients WHERE search_name='dang' AND version=2")
        .await;
}

async fn register(a: &App, r: &str, patient: i64) -> i64 {
    a.post(r, "visits", json!({"patient_id":patient})).await["id"]
        .as_i64()
        .unwrap()
}

async fn enter(a: &App, r: &str, id: i64) -> Value {
    a.post(r, "queue", json!({"visit_id":id,"version":1})).await
}

fn transition(id: i64, version: i64, status: &str) -> Value {
    json!({"visit_id":id,"version":version,"status":status})
}

async fn start_exam(a: &App, d: &str, id: i64) {
    a.send(
        d,
        "PATCH",
        "queue",
        "",
        transition(id, 2, "in_progress"),
        200,
    )
    .await;
}

#[tokio::test]
async fn live_queue_at_vietnam_midnight() {
    let a = App::start().await;
    let u = a.actor("reception").await;
    let d = a.actor("doctor").await;
    // Only replace the time source in this disposable test schema. The service
    // cannot override the time via an HTTP parameter or configuration setting.
    a.db.batch_execute(
        "CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz
        LANGUAGE sql STABLE AS $$ SELECT '2026-01-31 23:59:00+07'::timestamptz $$",
    )
    .await
    .unwrap();
    for n in 1..=4 {
        a.post(&u, "patients", json!({"full_name":format!("Mẫu {n}")}))
            .await;
        if n < 4 {
            assert_eq!(register(&a, &u, n).await, n)
        }
    }
    for id in [1, 2] {
        assert_eq!(enter(&a, &u, id).await["queue_number"], id);
    }
    start_exam(&a, &d, 2).await;
    let before = a.get(&u, "queue").await;
    assert_eq!(before["items"].as_array().unwrap().len(), 3);
    assert!(
        before["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["carried_over"] == false)
    );
    a.db.batch_execute(
        "CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz
        LANGUAGE sql STABLE AS $$ SELECT '2026-02-01 00:01:00+07'::timestamptz $$",
    )
    .await
    .unwrap();
    let current = register(&a, &u, 4).await;
    let today = enter(&a, &u, current).await;
    assert_eq!(today["queue_number"], 1);
    let list = a.get(&u, "queue").await;
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    for (i, state) in ["waiting", "in_progress", "registered"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(items[i]["id"], i + 1);
        assert_eq!(items[i]["status"], state);
        assert_eq!(items[i]["carried_over"], true);
        assert_eq!(items[i]["service_date"], "2026-01-31");
        let conflict = a
            .send(
                &u,
                "POST",
                "visits",
                &random(),
                json!({"patient_id":i+1}),
                409,
            )
            .await;
        assert_eq!(conflict["code"], "ACTIVE_VISIT");
        for field in [
            "id",
            "version",
            "status",
            "service_date",
            "queue_number",
            "carried_over",
        ] {
            assert_eq!(conflict["active_visit"][field], items[i][field]);
        }
    }
    assert_eq!(items[3]["service_date"], "2026-02-01");
    assert_eq!(items[3]["carried_over"], false);
    let mut path = "queue?limit=1".to_owned();
    for expected in items {
        let page = a.get(&u, &path).await;
        assert_eq!(&page["items"][0], expected);
        if let Some(cursor) = page["next"].as_str() {
            path = format!("queue?limit=1&after={cursor}")
        }
    }
    assert_eq!(
        a.get(&u, "queue?date=2026-01-31").await["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        a.get(&u, "queue?date=2026-02-01").await["items"],
        json!([items[3]])
    );
    assert_eq!(
        a.get(&u, "queue?status=in_progress").await["items"],
        json!([items[1]])
    );
    let old = enter(&a, &u, 3).await;
    assert_eq!(old["service_date"], "2026-01-31");
    assert_eq!(old["queue_number"], 3);
    start_exam(&a, &d, 1).await;
    for id in [1, 2] {
        let end = a
            .send(
                &d,
                "PATCH",
                "queue",
                "",
                transition(id, 3, "completed"),
                200,
            )
            .await;
        assert_eq!(end["queue_number"], id);
        assert_eq!(end["service_date"], "2026-01-31");
    }
    a.send(
        &u,
        "PATCH",
        "visits",
        "",
        transition(3, 2, "cancelled"),
        200,
    )
    .await;
    assert_eq!(
        a.get(&u, "queue").await["items"].as_array().unwrap().len(),
        1
    );
    for patient in 1..=3 {
        let id = register(&a, &u, patient).await;
        let entry = enter(&a, &u, id).await;
        assert_eq!(entry["queue_number"], patient + 1);
        assert_eq!(entry["service_date"], "2026-02-01");
    }
}

#[tokio::test]
async fn cancellation_matrix_and_audit() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let d = a.actor("doctor").await;
    let n = a.actor("nurse").await;
    let admin = a.actor("admin").await;
    a.post(&r, "patients", json!({"full_name":"Mẫu"})).await;
    for (i, state) in ["registered", "waiting", "in_progress", "completed"]
        .into_iter()
        .enumerate()
    {
        let id = register(&a, &r, 1).await;
        if i >= 1 {
            enter(&a, &r, id).await;
        }
        if i >= 2 {
            start_exam(&a, &d, id).await;
        }
        if i == 3 {
            a.send(
                &d,
                "PATCH",
                "queue",
                "",
                transition(id, 3, "completed"),
                200,
            )
            .await;
        }
        let version = i as i64 + 1;
        let mut cancel = transition(id, version, "cancelled");
        cancel["reason"] = json!("  Đề nghị thử  ");
        for denied in [&n, &admin] {
            a.send(denied, "PATCH", "visits", "", cancel.clone(), 403)
                .await;
        }
        a.send("", "PATCH", "visits", "", cancel.clone(), 401).await;
        if i == 3 {
            for actor in [&r, &d] {
                a.send(actor, "PATCH", "visits", "", cancel.clone(), 409)
                    .await;
            }
            break;
        }
        if i == 2 {
            let denied = a.send(&r, "PATCH", "visits", "", cancel.clone(), 409).await;
            assert_eq!(denied["code"], "DOCTOR_REQUIRED");
            for value in [None, Some(""), Some(" \t\u{200b}\u{a0} ")] {
                let mut invalid = transition(id, version, "cancelled");
                if let Some(s) = value {
                    invalid["reason"] = json!(s)
                }
                assert_eq!(
                    a.send(&d, "PATCH", "visits", "", invalid, 400).await["code"],
                    "CANCEL_REASON"
                );
            }
        } else {
            a.send(&d, "PATCH", "visits", "", cancel.clone(), 403).await;
        }
        let prior = a.get(&r, &format!("visits?id={id}")).await;
        assert_eq!(prior["status"], state);
        assert_eq!(prior["version"], version);
        assert!(
            a.db.query(
                "SELECT 1 FROM v2.audit_log WHERE visit_id=$1 AND action='visit.cancel'",
                &[&id]
            )
            .await
            .unwrap()
            .is_empty()
        );
        let actor = if i == 2 { &d } else { &r };
        a.send(actor, "PATCH", "visits", "", cancel, 200).await;
        for u in [&r, &d] {
            a.send(
                u,
                "PATCH",
                "visits",
                "",
                transition(id, version + 1, "cancelled"),
                409,
            )
            .await;
        }
        let row =
            a.db.query_one(
                "SELECT actor_id,cancel_role,from_status,to_status,cancel_reason,
            occurred_at IS NOT NULL FROM v2.audit_log WHERE visit_id=$1 AND action='visit.cancel'",
                &[&id],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, i64>(0), if i == 2 { 3 } else { 2 });
        assert_eq!(
            row.get::<_, &str>(1),
            if i == 2 { "doctor" } else { "reception" }
        );
        assert_eq!(row.get::<_, &str>(2), state);
        assert_eq!(row.get::<_, &str>(3), "cancelled");
        assert_eq!(row.get::<_, &str>(4), "Đề nghị thử");
        assert!(row.get::<_, bool>(5));
    }
    a.check("SELECT count(*)=3 FROM v2.audit_log WHERE action='visit.cancel'")
        .await;
}

#[tokio::test]
async fn only_one_terminal_action_commits() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let d = a.actor("doctor").await;
    let other = a.actor("doctor").await;
    a.post(&r, "patients", json!({"full_name":"Mẫu"})).await;
    for competing in ["completed", "cancelled"] {
        let id = register(&a, &r, 1).await;
        enter(&a, &r, id).await;
        start_exam(&a, &d, id).await;
        let mut cancel = transition(id, 3, "cancelled");
        cancel["reason"] = json!("Lý do giả lập");
        let (route, second) = if competing == "completed" {
            ("queue", transition(id, 3, competing))
        } else {
            ("visits", cancel.clone())
        };
        let (x, y) = tokio::join!(
            call(&a.router, &d, "PATCH", "visits", "", cancel),
            call(&a.router, &other, "PATCH", route, "", second)
        );
        let won = winner(x, y, "STALE_VERSION");
        assert_eq!(won["version"], 4);
        assert_eq!(
            a.get(&r, &format!("visits?id={id}")).await["status"],
            won["status"]
        );
        let audit=a.db.query_one("SELECT action FROM v2.audit_log WHERE visit_id=$1 AND action IN ('visit.cancel','queue.complete')",&[&id]).await.unwrap();
        assert_eq!(
            audit.get::<_, &str>(0),
            if won["status"] == "completed" {
                "queue.complete"
            } else {
                "visit.cancel"
            }
        );
    }
}

#[tokio::test]
async fn cancellation_rolls_back_if_audit_fails() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let d = a.actor("doctor").await;
    a.post(&r, "patients", json!({"full_name":"Mẫu"})).await;
    let id = register(&a, &r, 1).await;
    enter(&a, &r, id).await;
    start_exam(&a, &d, id).await;
    a.db.batch_execute(
        "CREATE TRIGGER fail_cancel BEFORE INSERT ON v2.audit_log FOR EACH ROW
        WHEN (NEW.action='visit.cancel') EXECUTE FUNCTION v2.reject_record_change()",
    )
    .await
    .unwrap();
    let mut request = transition(id, 3, "cancelled");
    request["reason"] = json!("Nội dung giả lập");
    let error = a.send(&d, "PATCH", "visits", "", request, 503).await;
    assert!(!error.to_string().contains("giả lập"));
    a.check("SELECT status='in_progress' AND version=3 FROM v2.visits WHERE id=1")
        .await;
    a.check("SELECT count(*)=0 FROM v2.audit_log WHERE action='visit.cancel'")
        .await;
}
