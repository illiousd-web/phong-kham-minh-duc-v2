//! K17 versioned clinic/practitioner metadata; uses synthetic values only.
use super::*;

#[tokio::test]
async fn k17_clinic_partial_edits_distinguish_missing_from_null_even_on_replay() {
    let a = App::start().await;
    let manager = a.actor("manager").await;
    let path = "clinic-profile";
    let start = json!({"expected_version":0,"name":"Phòng khám giả","license_number":"FAKE-K17",
        "address":"Địa chỉ giả","reason":"Tạo bản giả"});
    a.send(&manager, "PATCH", path, &random(), start, 200).await;
    let key = random();
    let rename = json!({"expected_version":1,"name":"Tên giả mới","reason":"Đổi tên giả"});
    let ack = a
        .send(&manager, "PATCH", path, &key, rename.clone(), 200)
        .await;
    assert_eq!(ack, json!({"version":2}));
    assert_eq!(a.get(&manager, path).await["license_number"], "FAKE-K17");
    let mut clear = rename.clone();
    clear["license_number"] = Value::Null;
    let error = a
        .send(&manager, "PATCH", path, &key, clear.clone(), 409)
        .await;
    assert_eq!(error["code"], "IDEMPOTENCY_CONFLICT");
    clear["expected_version"] = json!(2);
    a.send(&manager, "PATCH", path, &random(), clear, 200).await;
    assert_eq!(
        a.send(&manager, "PATCH", path, &key, rename, 200).await,
        ack
    );
    let current = a.get(&manager, path).await;
    assert_eq!(current["version"], 3);
    assert!(current["license_number"].is_null());
    assert_eq!(current["address"], "Địa chỉ giả");
    a.check(
        "SELECT (SELECT count(*) FROM v2.clinic_profile WHERE license_number='FAKE-K17')=2
         AND (SELECT count(*) FROM v2.audit_log WHERE action='clinic_profile.update')=3
         AND (SELECT count(*) FROM v2.request_receipts WHERE operation='clinic_profile.update')=3
         AND NOT EXISTS(SELECT FROM v2.request_receipts WHERE receipt::text LIKE '%FAKE-K17%')",
    )
    .await;
}

#[tokio::test]
async fn k17_practitioners_only_managers_doctor_only_versions_and_replay() {
    let a = App::start().await;
    let manager = a.actor("manager").await;
    let admin = a.actor("admin").await;
    let doctor = a.actor("doctor").await;
    let stock = a.actor("stockkeeper").await;
    let desk = a.actor("reception").await;
    let id = a.get(&doctor, "session").await["id"].as_i64().unwrap();
    let non_doc = a.get(&desk, "session").await["id"].as_i64().unwrap();
    let path = format!("users/practitioner?user_id={id}");
    let p = json!({"user_id":id,"expected_version":0,"print_name":"Bác sĩ Mẫu K17","professional_title":"BS giả",
        "license_number":"GIAY-PHEP-GIA-K17","scope":"Khám thử giả","issued_on":"2020-02-29","issued_at":"Nơi cấp giả"});
    for u in [&doctor, &desk, &admin, &stock] {
        a.send(u, "GET", "practitioners", "", Value::Null, 403)
            .await;
        a.send(u, "GET", &path, "", Value::Null, 403).await;
        a.send(u, "PATCH", "users/practitioner", &random(), p.clone(), 403)
            .await;
    }
    assert_eq!(
        a.get(&manager, "practitioners").await["items"][0]["user_id"],
        id
    );
    assert_eq!(a.get(&manager, &path).await["version"], 0);
    let key = random();
    let first = a
        .send(
            &manager,
            "PATCH",
            "users/practitioner",
            &key,
            p.clone(),
            200,
        )
        .await;
    assert_eq!(first, json!({"version":1}));
    assert_eq!(
        a.send(
            &manager,
            "PATCH",
            "users/practitioner",
            &key,
            p.clone(),
            200
        )
        .await,
        first
    );
    let mut changed = p.clone();
    changed["scope"] = json!("Khác");
    a.send(&manager, "PATCH", "users/practitioner", &key, changed, 409)
        .await;
    a.send(
        &manager,
        "PATCH",
        "users/practitioner",
        &random(),
        p.clone(),
        409,
    )
    .await;
    let profile = a.get(&manager, &path).await;
    assert_eq!(profile["issued_on"], "2020-02-29");
    assert_eq!(profile["issued_at"], "Nơi cấp giả");
    let invalid = a
        .send(
            &manager,
            "PATCH",
            "users/practitioner",
            &random(),
            json!({
                "user_id":id,"expected_version":1,"issued_on":"2021-02-29"
            }),
            422,
        )
        .await;
    assert_eq!(invalid["field"], "issued_on");
    a.send(
        &manager,
        "PATCH",
        "users/practitioner",
        &random(),
        json!({"user_id":non_doc,"expected_version":0}),
        404,
    )
    .await;
    a.check(
        "SELECT (SELECT count(*) FROM v2.practitioner_profiles)=1
       AND (SELECT count(*) FROM v2.audit_log WHERE action='practitioner.update')=1
       AND NOT EXISTS(SELECT FROM v2.request_receipts r WHERE r.receipt::text LIKE '%GIAY-PHEP%')",
    )
    .await;
    assert!(
        a.db.execute("DELETE FROM v2.practitioner_profiles", &[])
            .await
            .is_err()
    );
    assert_eq!(a.get(&doctor, "session").await["roles"], json!(["doctor"]));
}

#[tokio::test]
async fn k17_clinic_requires_manager_reason_and_only_one_concurrent_edit_wins() {
    let a = App::start().await;
    let m1 = a.actor("manager").await;
    let m2 = a.actor("manager").await;
    assert_eq!(a.get(&m1, "clinic-profile").await["version"], 0);
    for role in ["reception", "doctor", "stockkeeper", "admin"] {
        let token = a.actor(role).await;
        a.send(&token, "GET", "clinic-profile", "", Value::Null, 403)
            .await;
        a.send(&token, "PATCH", "clinic-profile", &random(), json!({}), 403)
            .await;
    }
    for (field, body) in [
        (
            "reason",
            json!({"expected_version":0,"name":"Phòng khám giả","reason":"   "}),
        ),
        (
            "logo_path",
            json!({"expected_version":0,"name":"Phòng khám giả","reason":"Kiểm thử giả","logo_path":"../not-logo"}),
        ),
    ] {
        assert_eq!(
            a.send(&m1, "PATCH", "clinic-profile", &random(), body, 422)
                .await["field"],
            field
        );
    }
    let p = json!({"expected_version":0,"name":"Phòng khám giả","reason":"Kiểm thử giả","logo_path":"clinic/logo.png"});
    let q = json!({"expected_version":0,"name":"Phòng khám khác giả","reason":"Kiểm thử giả"});
    let k1 = random();
    let k2 = random();
    let (one, two) = tokio::join!(
        call(&a.router, &m1, "PATCH", "clinic-profile", &k1, p.clone()),
        call(&a.router, &m2, "PATCH", "clinic-profile", &k2, q.clone()),
    );
    let mut statuses = [one.0, two.0];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 409]);
    let (winner, wkey, body) = if one.0 == 200 {
        (&m1, &k1, p)
    } else {
        (&m2, &k2, q)
    };
    assert_eq!(
        a.send(winner, "PATCH", "clinic-profile", wkey, body.clone(), 200)
            .await,
        json!({"version":1})
    );
    assert_eq!(a.get(&m1, "clinic-profile").await["name"], body["name"]);
    a.send(
        &m2,
        "PATCH",
        "clinic-profile",
        &random(),
        json!({"expected_version":1,"name":"Tên mới giả","reason":"Đổi tên giả"}),
        200,
    )
    .await;
    a.check(
        "SELECT (SELECT count(*) FROM v2.clinic_profile)=2 AND
        (SELECT count(*) FROM v2.audit_log WHERE action='clinic_profile.update')=2",
    )
    .await;
    assert!(
        a.db.batch_execute("TRUNCATE v2.clinic_profile")
            .await
            .is_err()
    );
}
