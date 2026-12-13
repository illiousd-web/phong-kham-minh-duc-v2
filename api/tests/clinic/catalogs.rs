//! Entirely synthetic catalogs and administrator sessions.
use super::*;

fn batch(kind: &str, items: Value) -> Value {
    json!({"kind":kind,"version":"FAKE-1","document_number":"FAKE","source":"Dữ liệu giả lập","items":items})
}

async fn reviewed(a: &App, admin: &str, mut body: Value) -> Value {
    let before = a.post(admin, "catalogs/preview", body.clone()).await;
    assert_eq!(before["total"], body["items"].as_array().unwrap().len());
    assert_eq!(before["fingerprint"].as_str().unwrap().len(), 64);
    assert_eq!(before["items"][0]["kind"], body["kind"]);
    assert_eq!(before["items"][0]["active"], true);
    body["proof"] = before["fingerprint"].clone();
    body
}

async fn publish(a: &App, admin: &str, body: Value) {
    let body = reviewed(a, admin, body).await;
    let count = body["items"].as_array().unwrap().len();
    let result = a.post(admin, "catalogs/import", body).await;
    assert_eq!(result["imported"], count);
    assert!(result["import_id"].as_i64().unwrap() > 0);
}

#[tokio::test]
async fn catalog_review_binds_actor_revision_and_payload_and_never_partially_imports() {
    let a = App::start().await;
    let admin = a.actor("admin").await;
    let other = a.actor("admin").await;
    let doctor = a.actor("doctor").await;
    let desk = a.actor("reception").await;
    let input = batch(
        "occupation",
        json!([{"code":"F1","name":"Nghề giả lập I"},{"code":"F2","name":"Nghề giả lập II"}]),
    );
    for denied in [
        &doctor,
        &desk,
        &a.actor("manager").await,
        &a.actor("nurse").await,
    ] {
        for path in ["catalogs/preview", "catalogs/import"] {
            a.send(denied, "POST", path, "", input.clone(), 403).await;
        }
    }
    a.send(&admin, "POST", "catalogs/import", "", input.clone(), 409)
        .await;
    let save = reviewed(&a, &admin, input.clone()).await;
    let mut modified = save.clone();
    modified["items"][1]["name"] = json!("Thay nội dung giả");
    let mut changed_source = save.clone();
    changed_source["source"] = json!("Nguồn giả thứ hai");
    for (who, payload) in [
        (&admin, modified),
        (&admin, changed_source),
        (&other, save.clone()),
    ] {
        assert_eq!(
            a.send(who, "POST", "catalogs/import", "", payload, 409)
                .await["code"],
            "CATALOG_STALE"
        );
    }
    a.check("SELECT NOT EXISTS (SELECT FROM v2.standard_catalog)")
        .await;
    a.post(&admin, "catalogs/import", save.clone()).await;
    a.send(&admin, "POST", "catalogs/import", "", save, 409)
        .await;
    let before = reviewed(&a, &admin, input.clone()).await;
    let mut duplicate = input;
    duplicate["items"][1]["code"] = json!("F1");
    for path in ["catalogs/preview", "catalogs/import"] {
        let err = a
            .send(&admin, "POST", path, "", duplicate.clone(), 422)
            .await;
        assert_eq!(err["code"], "CATALOG_DUPLICATE");
        assert_eq!(err["line"], 2);
        assert_eq!(err["field"], "code");
    }
    let one = batch("occupation", json!([{"code":"F1","name":"Mới, giả lập"}]));
    let preview = a.post(&other, "catalogs/preview", one.clone()).await;
    let mut one = one;
    one["proof"] = preview["fingerprint"].clone();
    let result = a.post(&other, "catalogs/import", one).await;
    for stats in [preview, result] {
        assert_eq!(stats["added"], 0);
        assert_eq!(stats["updated"], 1);
        assert_eq!(stats["inactive"], 1);
    }
    a.send(&admin, "POST", "catalogs/import", "", before, 409)
        .await;
    assert_eq!(
        a.get(&doctor, "catalogs?kind=occupation&q=moi").await["total"],
        1
    );
    assert_eq!(
        a.get(&desk, "catalogs?kind=occupation&q=F2").await["total"],
        0
    );
    let retained = a
        .get(&admin, "catalogs?kind=occupation&include_inactive=true")
        .await;
    assert_eq!(retained["total"], 2);
    assert_eq!(retained["items"][1]["active"], false);
    a.send(
        &doctor,
        "GET",
        "catalogs?kind=occupation&include_inactive=true",
        "",
        Value::Null,
        403,
    )
    .await;
    a.check(
        "SELECT count(*)=2 FROM v2.catalog_imports ci JOIN v2.audit_log al
       ON ci.id=al.catalog_import_id AND ci.imported_by=al.actor_id
       WHERE al.action='catalog.import' AND ci.applied AND ci.document_date IS NULL",
    )
    .await;
    assert!(
        a.db.batch_execute("DELETE FROM v2.standard_catalog")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn catalog_geography_parents_aliases_and_official_codes_are_separate() {
    let a = App::start().await;
    let admin = a.actor("admin").await;
    let desk = a.actor("reception").await;
    let provinces = batch(
        "province",
        json!([{"code":"98","name":"Tỉnh giả A"},{"code":"99","name":"Tỉnh giả B"}]),
    );
    let towns = batch(
        "commune",
        json!([
            {"code":"0001","name":"Xã Đỏ giả","parent_code":"98","official_code":"00002"},
            {"code":"0002","name":"Xã Đỏ giả","parent_code":"99"}
        ]),
    );
    let missing = a
        .send(&admin, "POST", "catalogs/preview", "", towns.clone(), 422)
        .await;
    assert_eq!(missing["code"], "CATALOG_PARENT");
    publish(&a, &admin, provinces.clone()).await;
    let stale = reviewed(&a, &admin, towns.clone()).await;
    publish(&a, &admin, provinces).await;
    a.send(&admin, "POST", "catalogs/import", "", stale, 409)
        .await;
    publish(&a, &admin, towns).await;
    let q = a
        .get(&desk, "catalogs?kind=commune&parent_code=98&q=xa%20do")
        .await;
    assert_eq!(q["total"], 1);
    assert_eq!(q["items"][0]["official_code"], "00002");
    assert_eq!(q["items"][0]["code"], "0001");
    assert!(
        a.get(&desk, "catalogs?kind=commune&parent_code=99").await["items"][0]["official_code"]
            .is_null()
    );
    let retired = batch("province", json!([{"code":"99","name":"Tỉnh giả B"}]));
    a.send(&admin, "POST", "catalogs/preview", "", retired, 422)
        .await;
    let names = batch(
        "ethnicity",
        json!([{"code":"99","name":"Nhóm giả","aliases":"Đặc biệt"}]),
    );
    publish(&a, &admin, names).await;
    assert_eq!(
        a.get(&desk, "catalogs?kind=ethnicity&q=dac%20biet").await["total"],
        1
    );
    assert_eq!(
        a.get(&desk, "catalogs?kind=ethnicity&q=%25").await["total"],
        0
    );
}

#[tokio::test]
async fn catalog_clinical_details_pl02_exact_links_and_permission_boundary() {
    let a = App::start().await;
    let admin = a.actor("admin").await;
    let lab = a.actor("lab").await;
    for role in [
        "nurse",
        "manager",
        "pharmacy",
        "cashier",
        "stockkeeper",
        "ksk",
    ] {
        let token = a.actor(role).await;
        a.send(
            &token,
            "GET",
            "catalogs?kind=clinical_index",
            "",
            Value::Null,
            403,
        )
        .await;
    }
    a.send(&lab, "GET", "catalogs?kind=province", "", Value::Null, 403)
        .await;
    let cls = batch(
        "clinical_index",
        json!([{"code":"0000001","name":"Chỉ số giả","details":{"loinc":"FAKE-LOINC","component":"Mẫu giả"}}]),
    );
    publish(&a, &admin, cls).await;
    let found = a
        .get(&lab, "catalogs?kind=clinical_index&q=fake-loinc")
        .await;
    assert_eq!(found["items"][0]["details"]["component"], "Mẫu giả");
    let pl01 = batch(
        "technical_pl01",
        json!([{"code":"FAKE_A.1","name":"Kỹ thuật giả A"}]),
    );
    let pl02 = batch(
        "technical_pl02",
        json!([{"code":"001","name":"Dòng giả","details":{"ma_lien_ket_pl01":"FAKE_A.1; BROKEN, fake_a.1"}}]),
    );
    publish(&a, &admin, pl01).await;
    publish(&a, &admin, pl02).await;
    let found = a.get(&lab, "catalogs?kind=technical_pl02").await;
    assert_eq!(
        found["items"][0]["links"],
        json!([
            {"fragment":"FAKE_A.1","needs_review":false},
            {"fragment":"BROKEN","needs_review":true},
            {"fragment":"fake_a.1","needs_review":true}
        ])
    );
    let wrong = batch("clinical_index", json!([{"code":"1","name":"Giả lập"}]));
    a.send(&admin, "POST", "catalogs/preview", "", wrong, 422)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_concurrent_admin_replacements_require_new_review() {
    let a = App::start().await;
    let x = a.actor("admin").await;
    let y = a.actor("admin").await;
    let one = reviewed(
        &a,
        &x,
        batch("occupation", json!([{"code":"A","name":"Giả lập A"}])),
    )
    .await;
    let two = reviewed(
        &a,
        &y,
        batch("occupation", json!([{"code":"B","name":"Giả lập B"}])),
    )
    .await;
    let (one, two) = tokio::join!(
        call(&a.router, &x, "POST", "catalogs/import", "", one),
        call(&a.router, &y, "POST", "catalogs/import", "", two)
    );
    winner(one, two, "CATALOG_STALE");
    a.check("SELECT count(*)=1 FROM v2.standard_catalog").await;
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action='catalog.import'")
        .await;
}

#[tokio::test]
async fn tms_reload_preserves_reviewed_official_code_and_rejects_effective_collisions() {
    let a = App::start().await;
    let admin = a.actor("admin").await;
    publish(
        &a,
        &admin,
        batch("province", json!([{"code":"99","name":"Tỉnh giả"}])),
    )
    .await;
    publish(
        &a,
        &admin,
        batch(
            "commune",
            json!([
                {"code":"001","name":"Giả A","parent_code":"99","official_code":"00002"}
            ]),
        ),
    )
    .await;
    let mut update = batch(
        "commune",
        json!([
            {"code":"001","name":"Giả A mới","parent_code":"99"},
            {"code":"002","name":"Giả B","parent_code":"99","official_code":"00002"}
        ]),
    );
    let err = a
        .send(&admin, "POST", "catalogs/preview", "", update.clone(), 422)
        .await;
    assert_eq!(err["code"], "CATALOG_DUPLICATE");
    assert_eq!(err["field"], "official_code");
    update["items"][1]["official_code"] = Value::Null;
    let preview = a.post(&admin, "catalogs/preview", update.clone()).await;
    assert_eq!(preview["items"][0]["official_code"], "00002");
    assert_eq!(preview["items"][0]["details"]["code_source"], "mã thuế TMS");
    assert!(preview["items"][1]["official_code"].is_null());
    update["proof"] = preview["fingerprint"].clone();
    a.post(&admin, "catalogs/import", update.clone()).await;
    let effective = a
        .get(&admin, "catalogs?kind=commune&parent_code=99&q=00002")
        .await;
    assert_eq!(effective["total"], 1);
    assert_eq!(effective["items"][0]["code"], "001");
    assert_eq!(effective["items"][0]["official_code"], "00002");
    update["items"][0]["details"] = json!({"code_source":"ĐVHC"});
    a.send(&admin, "POST", "catalogs/preview", "", update, 422)
        .await;
}

#[tokio::test]
async fn official_communes_can_be_loaded_before_any_tms_mapping() {
    let a = App::start().await;
    let manager = a.actor("admin").await;
    let desk = a.actor("reception").await;
    let exact = batch(
        "official_commune",
        json!([
            {"code":"00000","name":"Xã Đối Chiếu giả","details":{"province_name":"Tỉnh Nguồn giả","stt":"07"}}
        ]),
    );
    let mut invalid = exact.clone();
    invalid["items"][0]["code"] = json!("4");
    let err = a
        .send(&manager, "POST", "catalogs/preview", "", invalid, 422)
        .await;
    assert_eq!(err["field"], "code");
    publish(&a, &manager, exact).await;
    let got = a
        .get(&desk, "catalogs?kind=official_commune&q=tinh%20nguon")
        .await;
    assert_eq!(got["items"][0]["code"], "00000");
    assert!(got["items"][0]["parent_code"].is_null());
    assert!(got["items"][0]["official_code"].is_null());
    a.check("SELECT count(*)=0 FROM v2.standard_catalog WHERE kind='commune'")
        .await;
}
