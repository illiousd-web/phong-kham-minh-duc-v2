//! K17, L1. All people, document numbers and catalogue rows are synthetic.
use super::*;

const PROFILE: &str = "patients/administrative";
const FIRST: &str = "patients/administrative?id=1";
const SEARCH: &str = "patients/document-search";

async fn add(a: &App, reception: &str, name: &str) {
    a.post(
        reception,
        "patients",
        json!({"full_name":format!("Giả lập K17 {name}")}),
    )
    .await;
}

fn update(id: i64, version: i64, patient: Value) -> Value {
    json!({"id":id, "version":version, "patient":patient})
}

#[tokio::test]
async fn k17_document_visibility_follows_assignment_and_full_access_is_audited() {
    let a = App::start().await;
    let desk = a.actor("reception").await;
    let doctor = a.actor("doctor").await;
    let other = a.actor("doctor").await;
    add(&a, &desk, "giấy tờ").await;
    let p = a.get(&desk, FIRST).await;
    assert_eq!(p["version"], 0);
    assert!(p["document_number"].is_null() && p["ethnicity_code"].is_null());
    let number = "DEMO17X42";
    let body = update(
        1,
        0,
        json!({"document_type":"passport","document_number":number,"sex":"Nữ"}),
    );
    let q = json!({"document_number":number});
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
        a.send(&actor, "POST", SEARCH, "", q.clone(), 403).await;
        a.send(&actor, "PATCH", PROFILE, "", body.clone(), 403)
            .await;
    }
    let saved = a.send(&desk, "PATCH", PROFILE, "", body.clone(), 200).await;
    assert!(!saved.to_string().contains(number));
    assert_eq!(saved["warnings"], json!([]));
    a.send(&doctor, "GET", FIRST, "", Value::Null, 403).await;
    assert_eq!(a.post(&doctor, SEARCH, q.clone()).await["items"], json!([]));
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
    a.send(&doctor, "PATCH", PROFILE, "", body, 403).await;
    for actor in [&desk, &doctor] {
        let profile = a.get(actor, FIRST).await;
        assert_eq!(profile["document_number"], number);
        let page = a.post(actor, SEARCH, q.clone()).await;
        assert_eq!(page["items"][0]["document_masked"], "••••7X42");
        assert_eq!(page["items"][0]["version"], 1);
        assert!(!page.to_string().contains(number));
        for s in ["DEMO17", "demo17x42"] {
            assert_eq!(
                a.post(actor, SEARCH, json!({"document_number":s})).await["items"],
                json!([])
            );
        }
        assert!(
            !a.get(actor, "patients?id=1")
                .await
                .to_string()
                .contains(number)
        );
    }
    a.send(&other, "GET", FIRST, "", Value::Null, 403).await;
    let other_id = a.get(&other, "session").await["id"].clone();
    a.post(
        &doctor,
        "visits/transfer",
        json!({"visit_id":id,"version":3,"doctor_id":other_id,"reason":"Bàn giao giả lập K17"}),
    )
    .await;
    a.send(&doctor, "GET", FIRST, "", Value::Null, 403).await;
    assert!(
        a.post(&doctor, SEARCH, q).await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(a.get(&other, FIRST).await["document_number"], number);
    a.check(
        "SELECT count(*)=3 AND count(DISTINCT actor_id)=3 FROM v2.audit_log
             WHERE action='patient_document_viewed' AND patient_id=1",
    )
    .await;
    a.check("SELECT NOT EXISTS (SELECT FROM v2.audit_log a WHERE a::text LIKE '%DEMO17X42%')")
        .await;
}

#[tokio::test]
async fn k17_partial_patch_document_validation_duplicate_warning_and_two_editors() {
    let a = App::start().await;
    let desk = a.actor("reception").await;
    let peer = a.actor("reception").await;
    add(&a, &desk, "A").await;
    add(&a, &desk, "B").await;
    for (fields, field) in [
        (json!({}), "patient"),
        (
            json!({"document_type":"identity","document_number":"１２３４５６７８９０１２"}),
            "document_number",
        ),
        (
            json!({"document_type":"identity","document_number":"000000"}),
            "document_number",
        ),
        (
            json!({"document_type":"none","document_number":"FAKE17"}),
            "document_type",
        ),
        (
            json!({"document_type":"passport","document_number":"ABC12"}),
            "document_number",
        ),
        (
            json!({"document_type":"passport","document_number":"ABC/12"}),
            "document_number",
        ),
        (
            json!({"document_type":"passport","document_number":"A".repeat(41)}),
            "document_number",
        ),
        (json!({"sex":"unknown"}), "sex"),
        (json!({"occupation":"x".repeat(181)}), "occupation"),
        (json!({"workplace":"x".repeat(301)}), "workplace"),
        (json!({"address_detail":"x".repeat(301)}), "address_detail"),
    ] {
        let err = a
            .send(&desk, "PATCH", PROFILE, "", update(1, 0, fields), 422)
            .await;
        assert_eq!(err["code"], "INVALID_ADMINISTRATIVE_FIELD");
        assert_eq!(err["field"], field);
        assert!(!err.to_string().contains("FAKE17"));
    }
    a.send(
        &desk,
        "PATCH",
        PROFILE,
        "",
        update(1, 0, json!({"province":"Giả mạo"})),
        400,
    )
    .await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.patient_administrative)")
        .await;
    let fields = json!({"document_type":"identity","document_number":"000000000017","workplace":"Đơn vị giả",
                      "occupation":"Nghề giả","address_detail":"Số nhà giả"});
    let (left, right) = tokio::join!(
        call(
            &a.router,
            &desk,
            "PATCH",
            PROFILE,
            "",
            update(1, 0, fields.clone())
        ),
        call(
            &a.router,
            &peer,
            "PATCH",
            PROFILE,
            "",
            update(1, 0, fields.clone())
        )
    );
    assert_eq!(winner(left, right, "STALE_VERSION")["version"], 1);
    let retype = update(1, 1, json!({"document_type":"passport"}));
    let err = a.send(&desk, "PATCH", PROFILE, "", retype, 422).await;
    assert_eq!(err["field"], "document_number");
    let duplicate = a
        .send(&desk, "PATCH", PROFILE, "", update(2, 0, fields), 200)
        .await;
    assert_eq!(duplicate["warnings"].as_array().unwrap().len(), 1);
    let search = a
        .post(
            &desk,
            SEARCH,
            json!({"document_number":"000000000017","limit":1}),
        )
        .await;
    assert_eq!(search["next"], 1);
    assert_eq!(search["items"][0]["document_masked"], "••••0017");
    let page = a
        .post(
            &desk,
            SEARCH,
            json!({"document_number":"000000000017","after":1}),
        )
        .await;
    assert_eq!(page["items"][0]["id"], 2);
    a.send(
        &desk,
        "PATCH",
        PROFILE,
        "",
        update(1, 1, json!({"workplace":null})),
        200,
    )
    .await;
    let p = a.get(&desk, FIRST).await;
    assert_eq!(p["version"], 2);
    assert!(p["workplace"].is_null());
    assert_eq!(p["address_detail"], "Số nhà giả");
    assert_eq!(p["occupation"], "Nghề giả");
    assert_eq!(p["document_number"], "000000000017");
    a.check(
        "SELECT administrative_fields=ARRAY['workplace'] FROM v2.audit_log
        WHERE action='patient_administrative_updated' AND patient_id=1 ORDER BY id DESC LIMIT 1",
    )
    .await;
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.audit_log a WHERE a::text LIKE '%000000000017%'
           OR a::text LIKE '%Đơn vị giả%' OR a::text LIKE '%Số nhà giả%')",
    )
    .await;
    a.send(
        &desk,
        "PATCH",
        PROFILE,
        "",
        update(1, 2, json!({"document_type":"none","document_number":null})),
        200,
    )
    .await;
    assert!(a.get(&desk, FIRST).await["document_number"].is_null());
    assert_eq!(a.get(&desk, "patients?id=1").await["version"], 1);
}

async fn import(a: &App, admin: &str, kind: &str, version: &str, items: Value) {
    let mut body = json!({"kind":kind,"document_number":"FAKE-L1","source":"Giả lập K17","version":version,"items":items});
    let preview = a.post(admin, "catalogs/preview", body.clone()).await;
    body["proof"] = preview["fingerprint"].clone();
    a.post(admin, "catalogs/import", body).await;
}

#[tokio::test]
async fn k17_current_references_only_free_occupation_and_frozen_names_after_reload() {
    let a = App::start().await;
    let admin = a.actor("admin").await;
    let desk = a.actor("reception").await;
    for (kind, items) in [
        (
            "province",
            json!([{"code":"01","name":"Tỉnh giả A"},{"code":"02","name":"Tỉnh giả B"}]),
        ),
        (
            "commune",
            json!([{"code":"000017","name":"Xã giả A","parent_code":"01","official_code":"00017"}]),
        ),
        ("occupation", json!([{"code":"TEST17","name":"Nghề giả A"}])),
        ("ethnicity", json!([{"code":"01","name":"Dân tộc giả A"}])),
    ] {
        import(&a, &admin, kind, "V1", items).await;
    }
    add(&a, &desk, "địa chỉ").await;
    let invalid = update(1, 0, json!({"province_code":"02","commune_code":"000017"}));
    assert_eq!(
        a.send(&desk, "PATCH", PROFILE, "", invalid, 422).await["field"],
        "commune_code"
    );
    a.send(&desk,"PATCH",PROFILE,"",update(1,0,json!({
        "province_code":"01","commune_code":"000017","occupation_code":"TEST17","ethnicity_code":"01"
    })),200).await;
    import(
        &a,
        &admin,
        "commune",
        "V2",
        json!([{"code":"0".repeat(80),"name":"Xã giả B","parent_code":"02"}]),
    )
    .await;
    import(
        &a,
        &admin,
        "ethnicity",
        "V2",
        json!([{"code":"01","name":"Dân tộc giả đổi tên"}]),
    )
    .await;
    let unrelated = update(
        1,
        1,
        json!({"workplace":"Nơi giả","ethnicity_code":"01","commune_code":"000017"}),
    );
    a.send(&desk, "PATCH", PROFILE, "", unrelated, 200).await;
    let p = a.get(&desk, FIRST).await;
    assert_eq!(p["occupation"], "Nghề giả A");
    assert_eq!(p["ethnicity"], "Dân tộc giả A");
    assert_eq!(p["commune"], "Xã giả A");
    assert_eq!(p["official_commune_code"], "00017");
    assert_eq!(p["province"], "Tỉnh giả A");
    add(&a, &desk, "hồ sơ mới").await;
    let retired = update(2, 0, json!({"province_code":"01","commune_code":"000017"}));
    a.send(&desk, "PATCH", PROFILE, "", retired, 422).await;
    a.send(
        &desk,
        "PATCH",
        PROFILE,
        "",
        update(1, 2, json!({"province_code":"02"})),
        422,
    )
    .await;
    a.send(
        &desk,
        "PATCH",
        PROFILE,
        "",
        update(
            1,
            2,
            json!({
                "province_code":"02","commune_code":"0".repeat(80),"occupation":"Nghề tự nhập giả"
            }),
        ),
        200,
    )
    .await;
    let now = a.get(&desk, FIRST).await;
    assert!(now["official_commune_code"].is_null() && now["occupation_code"].is_null());
    assert_eq!(now["occupation"], "Nghề tự nhập giả");
    assert_eq!(now["commune"], "Xã giả B");
    assert_eq!(now["commune_code"], "0".repeat(80));
    assert_eq!(a.get(&desk, "patients?id=1").await["version"], 1);
}
