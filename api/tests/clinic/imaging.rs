//! K20: end-to-end Rust router/PostgreSQL tests using tiny synthetic pixels and fictional records.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};

const CSV: &str = include_str!("../../../docs/imaging.fake.csv");
const PNG: &str = "89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de0000000c49444154789c6310f6ac0400014800d6a6fca5a90000000049454e44ae426082";
const ORDER: &str = "imaging/order?order_id=1";
const UPLOAD: &str = "imaging/images";
const SAVE: &str = "imaging/reports";
const APPROVE: &str = "imaging/approve";

pub(super) fn upload(order: i64) -> Value {
    json!({"order_id":order,"data_base64":STANDARD.encode(hex::decode(PNG).unwrap()),
          "file_name":"anh-gia.png","declared_mime":"image/png"})
}
fn draft(v: Value, o: Value, imgs: Value, submit: bool) -> Value {
    let expected = v.is_null().then_some(1);
    json!({"order_id":1,"template_code":"FAKE_A","expected_template_id":expected,"fields":{"description":"Mô tả GIẢ","conclusion":"Kết luận GIẢ"},
          "image_ids":imgs,"expected_version_id":v,"expected_official_id":o,"submit":submit})
}
fn approve(id: Value) -> Value {
    json!({"order_id":1,"version_id":id})
}

async fn fixture() -> (App, String, String, String, String) {
    let (a, m, r, d) = cls::fixture().await;
    let t = a.actor("imaging_tech").await;
    catalogs::seed(&a, &m, "import-imaging", CSV).await;
    a.post(&d, "cls/orders", json!({"visit_id":1,"code":"0000001"}))
        .await;
    (a, m, r, d, t)
}
async fn perform(a: &App, d: &str, id: i64) {
    a.post(d, "cls/perform", json!({"order_id":id})).await;
}
async fn refused(a: &App, u: &str, path: &str, p: Value, status: u16, code: &str) {
    assert_eq!(
        a.send(u, "POST", path, &random(), p, status).await["code"],
        code
    );
}

#[tokio::test]
async fn performed_imaging_only_roles_and_unpaid_workflow() {
    let (a, m, r, d, t) = fixture().await;
    refused(&a, &t, UPLOAD, upload(1), 409, "IMAGING_NOT_ELIGIBLE").await;
    refused(
        &a,
        &d,
        SAVE,
        draft(Value::Null, Value::Null, json!([]), false),
        409,
        "IMAGING_NOT_ELIGIBLE",
    )
    .await;
    perform(&a, &d, 1).await;
    let other = cls::second_order(&a, &m, &d).await;
    perform(&a, &d, other).await;
    refused(&a, &t, UPLOAD, upload(other), 409, "IMAGING_NOT_ELIGIBLE").await;
    let queue = a.get(&t, "imaging/orders").await;
    assert_eq!(queue["items"].as_array().unwrap().len(), 1);
    for denied in [
        m.clone(),
        r,
        a.actor("lab_tech").await,
        a.actor("admin").await,
    ] {
        refused(&a, &denied, UPLOAD, upload(1), 403, "FORBIDDEN").await;
        refused(
            &a,
            &denied,
            SAVE,
            draft(Value::Null, Value::Null, json!([]), false),
            403,
            "FORBIDDEN",
        )
        .await;
        refused(&a, &denied, APPROVE, approve(json!(1)), 403, "FORBIDDEN").await;
        a.send(&denied, "GET", ORDER, "", Value::Null, 403).await;
    }
    let tech_photo = a.post(&t, UPLOAD, upload(1)).await["id"].clone();
    let doctor_photo = a.post(&d, UPLOAD, upload(1)).await["id"].clone();
    assert_eq!(tech_photo, doctor_photo);
    let mut empty = draft(Value::Null, Value::Null, json!([]), false);
    empty["fields"] = json!({});
    let raw = a.post(&t, SAVE, empty.clone()).await["id"].clone();
    empty["expected_version_id"] = raw.clone();
    empty["submit"] = json!(true);
    refused(&a, &t, SAVE, empty, 422, "IMAGING_INCOMPLETE").await;
    refused(
        &a,
        &t,
        SAVE,
        draft(raw.clone(), Value::Null, json!([]), true),
        422,
        "IMAGING_INCOMPLETE",
    )
    .await;
    let submitted = a
        .post(&d, SAVE, draft(raw, Value::Null, json!([tech_photo]), true))
        .await["id"]
        .clone();
    refused(
        &a,
        &d,
        APPROVE,
        approve(submitted.clone()),
        403,
        "IMAGING_SELF_APPROVAL",
    )
    .await;
    refused(
        &a,
        &t,
        APPROVE,
        approve(submitted.clone()),
        403,
        "FORBIDDEN",
    )
    .await;
    a.send(
        &t,
        "GET",
        "imaging/orders?queue=review",
        "",
        Value::Null,
        403,
    )
    .await;
    let reviewer = a.actor("doctor").await;
    assert_eq!(
        a.get(&reviewer, "imaging/orders?queue=review").await["items"][0]["pending"],
        true
    );
    a.post(&reviewer, APPROVE, approve(submitted)).await;
    assert_eq!(a.get(&t, ORDER).await["official"]["status"], "approved");
    assert!(a.get(&t, ORDER).await["pending"].is_null());
    a.check("SELECT NOT EXISTS(SELECT FROM v2.cls_payments)")
        .await;
}

async fn no_first_save_side_effects(a: &App) {
    a.check(
        "SELECT NOT EXISTS (SELECT FROM v2.imaging_reports)
        AND NOT EXISTS (SELECT FROM v2.imaging_cases)
        AND NOT EXISTS (SELECT FROM v2.audit_log WHERE action='imaging.save')
        AND NOT EXISTS (SELECT FROM v2.request_receipts WHERE operation='imaging.save')",
    )
    .await;
}

#[tokio::test]
async fn first_save_rejects_missing_and_null_template_id_without_writes() {
    let (a, _, _, d, t) = fixture().await;
    perform(&a, &d, 1).await;
    let mut body = draft(Value::Null, Value::Null, json!([]), false);
    body.as_object_mut().unwrap().remove("expected_template_id");
    for missing in [true, false] {
        if !missing {
            body["expected_template_id"] = Value::Null;
        }
        let error = a.send(&t, "POST", SAVE, &random(), body.clone(), 400).await;
        assert_eq!(error["code"], "INVALID_FIELD");
        assert_eq!(error["field"], "expected_template_id");
        no_first_save_side_effects(&a).await;
    }
}

#[tokio::test]
async fn first_save_waits_for_import_rejects_old_id_and_pins_the_confirmed_template() {
    use std::time::Duration;
    use store::auth::{Permission, Session};

    let (a, manager, _, d, t) = fixture().await;
    perform(&a, &d, 1).await;
    let seen = a.get(&t, ORDER).await["templates"][0].clone();
    let mut db = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let import = Session::begin(&mut db, &manager, Permission::Session)
        .await
        .unwrap();
    let changed = CSV.replace("Mẫu GIẢ A", "Mẫu GIẢ mới");
    let result = import
        .load_catalog(
            "import-imaging",
            "Nguồn GIẢ",
            "2026-07-01",
            changed.as_bytes(),
            false,
        )
        .await
        .unwrap();
    let new_id = result["versions"][0].clone();
    assert_ne!(seen["import_id"], new_id);

    let mut old = draft(Value::Null, Value::Null, json!([]), false);
    old["expected_template_id"] = seen["import_id"].clone();
    let router = a.router.clone();
    let actor = t.clone();
    let mut saving =
        tokio::spawn(async move { call(&router, &actor, "POST", SAVE, &random(), old).await });
    // Observe a real, waiting advisory lock before allowing the importer to commit.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                answer = &mut saving => panic!("save did not wait for the import: {answer:?}"),
                row = a.db.query_one("SELECT EXISTS (SELECT FROM pg_locks WHERE locktype='advisory'
                    AND database=(SELECT oid FROM pg_database WHERE datname=current_database())
                    AND classid=20261212 AND objid=17 AND objsubid=2
                    AND mode='ShareLock' AND NOT granted)", &[]) => {
                    if row.unwrap().get::<_, bool>(0) { break; }
                }
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    import.commit().await.unwrap();
    let (status, error) = saving.await.unwrap();
    assert_eq!(status, 409);
    assert_eq!(error["code"], "IMAGING_TEMPLATE_CHANGED");
    no_first_save_side_effects(&a).await;

    let mut body = draft(Value::Null, Value::Null, json!([]), false);
    body["expected_template_id"] = new_id;
    let id = a.post(&t, SAVE, body).await["id"].clone();
    let detail = a.get(&t, ORDER).await;
    assert_eq!(detail["pending"]["id"], id);
    assert_eq!(detail["pending"]["template"], detail["templates"][0]);
    assert_eq!(detail["pending"]["template"]["name"], "Mẫu GIẢ mới");
    a.check("SELECT count(*)=1 FROM v2.imaging_reports").await;
}

#[tokio::test]
async fn snapshot_and_revised_report_keep_official_until_independent_reapproval() {
    let (a, m, r, d, t) = fixture().await;
    let peer = a.actor("doctor").await;
    perform(&a, &d, 1).await;
    let image = a.post(&d, UPLOAD, upload(1)).await["id"].clone();
    let mut stale = draft(Value::Null, Value::Null, json!([image]), false);
    stale["expected_template_id"] = json!(999999);
    refused(&a, &t, SAVE, stale, 409, "IMAGING_TEMPLATE_CHANGED").await;
    let initial = a
        .post(
            &t,
            SAVE,
            draft(Value::Null, Value::Null, json!([image]), false),
        )
        .await["id"]
        .clone();
    let changed = CSV.replace("Mẫu GIẢ A", "Mẫu GIẢ đổi");
    catalogs::seed(&a, &m, "import-imaging", &changed).await;
    let pending = a.get(&t, ORDER).await;
    assert_eq!(pending["templates"][0]["name"], "Mẫu GIẢ đổi");
    assert_eq!(pending["pending"]["template"]["name"], "Mẫu GIẢ A");
    let first = a
        .post(&t, SAVE, draft(initial, Value::Null, json!([image]), true))
        .await["id"]
        .clone();
    a.post(&d, APPROVE, approve(first.clone())).await;
    let before = a.get(&t, ORDER).await["official"].clone();
    assert_eq!(
        before["snapshot"]["patient"]["full_name"],
        "Bệnh nhân giả K18"
    );
    assert_eq!(before["snapshot"]["template"]["name"], "Mẫu GIẢ A");
    assert_eq!(before["image_ids"][0], image);
    let hash = before["snapshot"]["images"][0]["sha256"].as_str().unwrap();
    assert_eq!(hash.len(), 64);
    a.db.execute(
        "UPDATE v2.patients SET full_name='Tên GIẢ đổi' WHERE id=1",
        &[],
    )
    .await
    .unwrap();
    a.post(
        &r,
        "cls/payments",
        json!({"order_id":1,"amount":200,"expected_remaining":200,"method":"cash"}),
    )
    .await;
    let refund = a
        .post(
            &r,
            "cls/adjustments",
            json!({"order_id":1,"kind":"refund","amount":200,"method":"cash","reason":"Giả"}),
        )
        .await;
    a.post(
        &m,
        "cls/adjustments/decide",
        json!({"request_id":refund["id"],"decision":"approve"}),
    )
    .await;
    assert_eq!(a.get(&t, ORDER).await["official"], before);
    let mut update = draft(first.clone(), first.clone(), json!([]), false);
    refused(&a, &d, SAVE, update.clone(), 400, "INVALID_FIELD").await;
    update["reason"] = json!("Đính chính GIẢ");
    let removed = a.post(&d, SAVE, update).await["id"].clone();
    a.check("SELECT EXISTS(SELECT FROM v2.audit_log WHERE action='imaging.detach' AND imaging_image_id IS NOT NULL)").await;
    let mut resubmit = draft(removed, first, json!([image]), true);
    resubmit["fields"]["conclusion"] = json!("Kết luận GIẢ cập nhật");
    let revision = a.post(&d, SAVE, resubmit).await["id"].clone();
    assert_eq!(a.get(&peer, ORDER).await["official"], before);
    refused(
        &a,
        &d,
        APPROVE,
        approve(revision.clone()),
        403,
        "IMAGING_SELF_APPROVAL",
    )
    .await;
    a.post(&peer, APPROVE, approve(revision.clone())).await;
    let after = a.get(&t, ORDER).await;
    assert_eq!(after["official"]["id"], revision);
    assert_eq!(after["official"]["reason"], "Đính chính GIẢ");
    assert!(after["history"].as_array().unwrap().contains(&before));
}

#[tokio::test]
async fn wrong_type_corruption_and_audited_read_fail_closed() {
    let (a, _, _, d, t) = fixture().await;
    perform(&a, &d, 1).await;
    for (field, value) in [
        ("declared_mime", json!("image/jpeg")),
        ("file_name", json!("anh-gia.jpg")),
        ("file_name", json!("../anh-gia.png")),
        ("data_base64", json!(STANDARD.encode("GIẢ".as_bytes()))),
    ] {
        let mut invalid = upload(1);
        invalid[field] = value;
        refused(&a, &t, UPLOAD, invalid, 422, "IMAGING_INVALID_IMAGE").await;
    }
    let mut malformed = hex::decode(PNG).unwrap();
    malformed.push(0);
    let mut poly = upload(1);
    poly["data_base64"] = json!(STANDARD.encode(malformed));
    refused(&a, &t, UPLOAD, poly, 422, "IMAGING_INVALID_IMAGE").await;
    let key = random();
    let uploaded = a.send(&t, "POST", UPLOAD, &key, upload(1), 200).await;
    assert_eq!(
        a.send(&t, "POST", UPLOAD, &key, upload(1), 200).await,
        uploaded
    );
    let id = uploaded["id"].as_str().unwrap();
    let view = format!("imaging/image?image_id={id}&purpose=view");
    let served = a.get(&t, &view).await;
    assert_eq!(served["integrity"], "verified");
    let saved = STANDARD
        .decode(served["data_base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        hex::encode(Sha256::digest(&saved)),
        served["image"]["sha256"]
    );
    assert_eq!(
        a.get(&d, &format!("imaging/image?image_id={id}&purpose=download"))
            .await["integrity"],
        "verified"
    );
    a.check("SELECT count(*)=1 FROM v2.imaging_images").await;
    a.db.batch_execute(
        "ALTER TABLE v2.imaging_blobs DISABLE TRIGGER keep_imaging;
                UPDATE v2.imaging_blobs SET bytes=set_byte(bytes,0,0);
                ALTER TABLE v2.imaging_blobs ENABLE TRIGGER keep_imaging",
    )
    .await
    .unwrap();
    let broken = a.get(&t, &view).await;
    assert_eq!(broken["integrity"], "corrupt");
    assert!(broken["data_base64"].is_null());
    a.check("SELECT count(*)=3 FROM v2.audit_log WHERE action IN ('imaging.view','imaging.download','imaging.integrity_failed')
        AND imaging_image_id IS NOT NULL").await;
    refused(
        &a,
        &d,
        SAVE,
        draft(Value::Null, Value::Null, json!([id]), true),
        409,
        "IMAGING_INTEGRITY",
    )
    .await;
}

#[tokio::test]
async fn distinct_requests_lock_same_order_and_versions_do_not_overwrite() {
    let (a, _, _, d, t) = fixture().await;
    let peer = a.actor("doctor").await;
    perform(&a, &d, 1).await;
    let (one, two) = lab::contend(
        &a,
        (&d, UPLOAD, &random(), upload(1)),
        (&t, UPLOAD, &random(), upload(1)),
    )
    .await;
    assert_eq!(one, two);
    assert_eq!(one.0, 200);
    let id = one.1["id"].clone();
    let body = draft(Value::Null, Value::Null, json!([id]), true);
    let (one, two) = lab::contend(
        &a,
        (&d, SAVE, &random(), body.clone()),
        (&t, SAVE, &random(), body),
    )
    .await;
    let winner_is_d = one.0 == 200;
    let submitted = winner(one, two, "STALE_VERSION")["id"].clone();
    let independent = if winner_is_d {
        a.actor("doctor").await
    } else {
        d.clone()
    };
    let (one, two) = lab::contend(
        &a,
        (&independent, APPROVE, &random(), approve(submitted.clone())),
        (&peer, APPROVE, &random(), approve(submitted.clone())),
    )
    .await;
    assert_eq!(winner(one, two, "STALE_VERSION")["id"], submitted);
    a.check("SELECT count(*)=1 FROM v2.imaging_images").await;
    a.check("SELECT count(*)=1 FROM v2.imaging_reports").await;
    a.check("SELECT count(*)=1 FROM v2.imaging_approvals").await;
}

#[tokio::test]
async fn designated_performed_service_without_template_needs_import() {
    let (a, m, _, d, t) = fixture().await;
    catalogs::seed(
        &a,
        &m,
        "import-imaging",
        "service_code,modality,code,name,sections\n0000001,imaging,,,\n",
    )
    .await;
    perform(&a, &d, 1).await;
    let detail = a.get(&t, ORDER).await;
    assert_eq!(detail["templates"], json!([]));
    let current: i64 =
        a.db.query_one("SELECT max(id) FROM v2.imaging_imports", &[])
            .await
            .unwrap()
            .get(0);
    let mut body = draft(Value::Null, Value::Null, json!([]), false);
    body["expected_template_id"] = json!(current);
    refused(&a, &t, SAVE, body, 409, "IMAGING_TEMPLATE_MISSING").await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.imaging_reports)")
        .await;
}

#[path = "imaging/ultrasound.rs"]
mod ultrasound;
