//! K8: exercise the real router, K3/K4 transitions and PostgreSQL transactions.
//! All example drugs, patients, doses and reasons are synthetic.
use super::*;
use std::time::Duration;
use store::{
    auth::{Permission, Session},
    clinic::Creation,
};

#[path = "prescription_review.rs"]
mod review;

const CATALOG: &[u8] = include_bytes!("../../../docs/drugs.fake.csv");
const RX: &str = "prescriptions";
const READ: &str = "prescriptions?visit_id=1";

async fn seed(a: &mut App, admin: &str) {
    let s = Session::begin(&mut a.db, admin, Permission::Admin)
        .await
        .unwrap();
    s.import_drugs(CATALOG).await.unwrap();
    s.import_icd("code,name,parent\nFAKE01,Mã giả lập,\n".as_bytes())
        .await
        .unwrap();
    s.commit().await.unwrap();
}

#[tokio::test]
async fn catalog_search_reimport_and_batch_rejection() {
    let mut a = App::start().await;
    let admin = a.actor("admin").await;
    let owner = a.actor("doctor").await;
    seed(&mut a, &admin).await;
    let before = a.get(&owner, "drugs").await;
    let s = Session::begin(&mut a.db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_drugs(CATALOG).await.unwrap();
    s.commit().await.unwrap();
    assert_eq!(a.get(&owner, "drugs").await, before);
    for q in ["thuoc+gia+do", "ThU%E2%80%8BoC+gia+DO"] {
        let page = a.get(&owner, &format!("drugs?q={q}")).await;
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(page["items"][0]["code"], "FAKE01");
        assert_eq!(page["items"][0]["name"], "Thuốc Giả Đỏ");
    }
    let shared = a.get(&owner, "drugs?q=HOAT+CHAT+MAU+A").await;
    assert_eq!(shared["items"].as_array().unwrap().len(), 2);
    assert_eq!(shared["items"][0]["code"], "FAKE01");
    assert_eq!(shared["items"][1]["code"], "FAKE03");
    for query in ["chat+mau+mot", "CHAT+MAU+H%E2%80%8BAI"] {
        let result = a.get(&owner, &format!("drugs?q={query}")).await;
        assert_eq!(result["items"].as_array().unwrap().len(), 1);
        assert_eq!(result["items"][0]["code"], "FAKE04");
        assert_eq!(
            result["items"][0]["ingredients"],
            json!(["Chất Mẫu Một", "Chất Mẫu Hai"])
        );
    }
    for bad in [
        "ERR02,Thiếu cột",
        "ERR01,Tên mẫu khác,X,Y",
        "ERR02,Thử\u{2060}   MẪU,X,Y", // same batch, normalized name collision
        "ERR02,THU\u{200b}OC gia DO,X,Y", // existing catalog entry
        "ERR02,Phối hợp,Chất X;Ch\u{2060}at x,Y",
        "ERR02,Phối hợp,Chất X;\u{200b},Y",
        "ERR02,Phối hợp,,Y",
    ] {
        let csv = format!("code,name,ingredient,strength\nERR01,Thu mau,X,Y\n{bad}\n");
        let s = Session::begin(&mut a.db, &admin, Permission::Admin)
            .await
            .unwrap();
        let error = s.import_drugs(csv.as_bytes()).await.unwrap_err();
        assert!(error.contains("dòng 3"), "{error}");
        drop(s);
        assert_eq!(a.get(&owner, "drugs").await, before);
    }
}

async fn start_visit(a: &App, owner: &str, patient_id: i64) -> i64 {
    let reception = a.actor("reception").await;
    let patient = a
        .post(
            &reception,
            "patients",
            json!({"full_name":format!("Giả lập {patient_id}")}),
        )
        .await;
    assert_eq!(patient["id"], patient_id);
    let v = a
        .post(&reception, "visits", json!({"patient_id":patient_id}))
        .await;
    let id = v["id"].as_i64().unwrap();
    a.post(&reception, "queue", json!({"visit_id":id,"version":1}))
        .await;
    a.send(
        owner,
        "PATCH",
        "queue",
        "",
        json!({"visit_id":id,"version":2,"status":"in_progress"}),
        200,
    )
    .await;
    id
}

async fn draft(a: &App, owner: &str, id: i64) {
    a.send(
        owner,
        "PATCH",
        "exams",
        "",
        json!({"visit_id":id,"version":0,"content":{"primary":"FAKE01"}}),
        200,
    )
    .await;
}

async fn fixture() -> (App, String) {
    let mut a = App::start().await;
    let admin = a.actor("admin").await;
    let owner = a.actor("doctor").await;
    seed(&mut a, &admin).await;
    assert_eq!(start_visit(&a, &owner, 1).await, 1);
    draft(&a, &owner, 1).await;
    (a, owner)
}

fn order(version: i64, codes: &[&str]) -> Value {
    let items: Vec<_> = codes
        .iter()
        .map(|code| json!({"drug_code":code,"dosage":"Liều mẫu","quantity":1}))
        .collect();
    json!({"visit_id":1,"version":version,"items":items})
}

async fn assess(a: &App, owner: &str, version: i64, state: &str, details: Option<&str>) -> Value {
    a.post(
        owner,
        "patients/allergies",
        json!({"patient_id":1,"version":version,"state":state,"details":details}),
    )
    .await
}

async fn not_owner(a: &App, actor: &str) {
    for (method, path, data) in [
        ("GET", READ, Value::Null),
        ("PATCH", RX, order(0, &["FAKE01"])),
    ] {
        let denied = a.send(actor, method, path, "", data, 403).await;
        assert_eq!(denied["code"], "khong_phai_chu_luot");
        for field in [
            "items",
            "allergy",
            "review_items",
            "confirmation_token",
            "review_confirmation_token",
        ] {
            assert!(denied.get(field).is_none());
        }
    }
}

#[tokio::test]
async fn only_current_owner_can_prescribe_for_the_exact_exam() {
    let mut a = App::start().await;
    let admin = a.actor("admin").await;
    let owner = a.actor("doctor").await;
    let other = a.actor("doctor").await;
    let reception = a.actor("reception").await;
    seed(&mut a, &admin).await;
    // Distinct IDs: visit 1 belongs to patient 2. Patient 1 remains unknown.
    a.post(&reception, "patients", json!({"full_name":"Hồ sơ khác"}))
        .await;
    assert_eq!(start_visit(&a, &owner, 2).await, 1);
    a.post(
        &owner,
        "patients/allergies",
        json!({"patient_id":2,"version":1,"state":"none"}),
    )
    .await;
    let rx = order(0, &["FAKE01"]);
    assert_eq!(
        a.send(&owner, "PATCH", RX, "", rx.clone(), 409).await["code"],
        "RX_EXAM_REQUIRED"
    );
    draft(&a, &owner, 1).await;
    not_owner(&a, &other).await;
    for (method, path, data) in [
        ("GET", "drugs", Value::Null),
        ("GET", READ, Value::Null),
        ("PATCH", RX, rx.clone()),
    ] {
        a.send("", method, path, "", data, 401).await;
    }
    for role in [
        "manager",
        "reception",
        "admin",
        "nurse",
        "pharmacy",
        "cashier",
        "lab",
        "ksk",
    ] {
        let denied = a.actor(role).await;
        for (method, path, data) in [
            ("GET", "drugs", Value::Null),
            ("GET", READ, Value::Null),
            ("PATCH", RX, rx.clone()),
        ] {
            let error = a.send(&denied, method, path, "", data, 403).await;
            assert_eq!(error["code"], "FORBIDDEN");
        }
    }
    for field in ["patient_id", "exam_id"] {
        let mut mixed = rx.clone();
        mixed[field] = json!(1);
        a.send(&owner, "PATCH", RX, "", mixed, 400).await;
    }
    let saved = a.send(&owner, "PATCH", RX, "", rx, 200).await;
    assert_eq!(saved["visit_id"], 1);
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["items"][0]["drug_code"], "FAKE01");
    assert_eq!(a.get(&owner, READ).await, saved);
    let other_id = a.get(&other, "session").await["id"].clone();
    a.post(
        &owner,
        "visits/transfer",
        json!({"visit_id":1,"version":3,"doctor_id":other_id,"reason":"Bàn giao mẫu"}),
    )
    .await;
    not_owner(&a, &owner).await;
    assert_eq!(a.get(&other, READ).await, saved);
    a.post(
        &other,
        "exams/finish",
        json!({"visit_id":1,"visit_version":4,"version":1}),
    )
    .await;
    a.post(
        &other,
        "exams/corrections",
        json!({"visit_id":1,"revision":1,"reason":"Điều chỉnh mẫu","content":{"primary":"FAKE01"}}),
    )
    .await;
    assert_eq!(
        a.send(&other, "PATCH", RX, "", order(1, &["FAKE02"]), 409)
            .await["code"],
        "EXAM_LOCKED"
    );
    assert_eq!(a.get(&other, READ).await, saved);
}

#[tokio::test]
async fn validate_all_items_before_saving_and_preserve_last_good_version() {
    let (a, owner) = fixture().await;
    assess(&a, &owner, 1, "none", None).await;
    let saved = a
        .send(&owner, "PATCH", RX, "", order(0, &["FAKE01"]), 200)
        .await;
    a.send(&owner, "PATCH", RX, "", order(1, &[]), 400).await;
    for (bad, code) in [
        (order(1, &["FAKE01", "MISSING"]), "RX_DRUG_NOT_FOUND"),
        (order(1, &["FAKE02", "FAKE02"]), "RX_DUPLICATE_DRUG"),
    ] {
        let error = a.send(&owner, "PATCH", RX, "", bad, 400).await;
        assert_eq!(error["code"], code);
        assert_eq!(error["field"], "drug_code");
        assert_eq!(error["line"], 2);
    }
    for (field, val) in [
        ("dosage", json!(" \u{200b} ")),
        ("quantity", json!(0)),
        ("quantity", json!(100)),
    ] {
        let mut bad = order(1, &["FAKE02", "FAKE01"]);
        bad["items"][1][field] = val;
        let error = a.send(&owner, "PATCH", RX, "", bad.clone(), 400).await;
        assert_eq!(error["code"], "RX_LINE_INVALID");
        assert_eq!(error["field"], field);
        assert_eq!(error["line"], 2);
        bad["items"][1].as_object_mut().unwrap().remove(field);
        a.send(&owner, "PATCH", RX, "", bad, 400).await;
    }
    assert_eq!(a.get(&owner, READ).await, saved);
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action='rx.save'")
        .await;
}

const REASON: &str = "Lý do thử nghiệm";

fn confirm(mut order: Value, gate: &Value) -> Value {
    assert!(gate["confirmation_token"].is_string());
    order["confirmation_token"] = gate["confirmation_token"].clone();
    order["override_reason"] = json!(REASON);
    order
}

fn reviewed(mut order: Value, gate: &Value) -> Value {
    assert!(gate["review_confirmation_token"].is_string());
    assert!(gate["confirmation_token"].is_null());
    order["review_confirmation_token"] = gate["review_confirmation_token"].clone();
    order
}

async fn require_review(a: &App, owner: &str, rx: &Value) -> Value {
    let gate = a.send(owner, "PATCH", RX, "", rx.clone(), 409).await;
    assert_eq!(gate["code"], "RX_ALLERGY_REVIEW_REQUIRED");
    assert_eq!(gate["allergy_state"], "present");
    assert_eq!(gate["blocking_lines"], json!([]));
    gate
}

async fn unchanged(a: &App) {
    a.check(
        "SELECT NOT EXISTS (SELECT FROM v2.prescriptions)
        AND NOT EXISTS (SELECT FROM v2.audit_log WHERE action IN ('rx.save','rx.override','rx.review'))",
    )
    .await;
}

#[tokio::test]
async fn blocked_lines_and_override_audit_are_atomic() {
    let (a, owner) = fixture().await;
    let rx = order(0, &["FAKE02", "FAKE01"]);
    let unknown = a.send(&owner, "PATCH", RX, "", rx.clone(), 409).await;
    assert_eq!(unknown["code"], "RX_ALLERGY_UNKNOWN");
    assert_eq!(unknown["allergy_state"], "unknown");
    assert_eq!(unknown["blocking_lines"].as_array().unwrap().len(), 2);
    let unreadable = assess(&a, &owner, 1, "present", Some("\u{2060}")).await;
    let warning = a.send(&owner, "PATCH", RX, "", rx.clone(), 409).await;
    assert_eq!(warning["code"], "RX_ALLERGY_UNKNOWN");
    assert_eq!(warning["allergy_state"], "present");
    assert_eq!(warning["allergy"]["id"], unreadable["id"]);
    assert_eq!(warning["allergy"]["details"], "\u{2060}");
    assert_eq!(warning["review_items"][1]["drug_code"], "FAKE01");
    assert_eq!(
        warning["review_items"][1]["dosage"],
        rx["items"][1]["dosage"]
    );
    let mut gate = Value::Null;
    let mut record = Value::Null;
    for (version, details) in [
        (2, "THU\u{2060}OC GIA D\u{ad}O"),
        (3, "Mẫu khác; ho\u{200b}at CHẤT\u{a0}mau A"),
    ] {
        record = assess(&a, &owner, version, "present", Some(details)).await;
        gate = a.send(&owner, "PATCH", RX, "", rx.clone(), 409).await;
        assert_eq!(gate["code"], "RX_ALLERGY_MATCH");
        assert_eq!(gate["allergy_state"], "present");
        assert_eq!(gate["blocking_lines"].as_array().unwrap().len(), 1);
        assert_eq!(gate["blocking_lines"][0]["line"], 2);
        assert_eq!(gate["blocking_lines"][0]["drug_code"], "FAKE01");
    }

    let mut reason_only = rx.clone();
    reason_only["override_reason"] = json!(REASON);
    assert_eq!(
        a.send(&owner, "PATCH", RX, "", reason_only, 409).await["code"],
        "RX_ALLERGY_MATCH"
    );
    let confirmed = confirm(rx, &gate);
    for reason in [
        None,
        Some(Value::Null),
        Some(json!("")),
        Some(json!(" \u{200b}\t\u{a0} ")),
    ] {
        let mut invalid = confirmed.clone();
        if let Some(value) = reason {
            invalid["override_reason"] = value;
        } else {
            invalid.as_object_mut().unwrap().remove("override_reason");
        }
        let denied = a.send(&owner, "PATCH", RX, "", invalid, 422).await;
        assert_eq!(denied["code"], "RX_OVERRIDE_REASON");
    }
    unchanged(&a).await;
    // Fail after writing the prescription but before committing its audit.
    a.db.batch_execute(
        "CREATE TRIGGER fail_rx BEFORE INSERT ON v2.audit_log FOR EACH ROW
        WHEN (NEW.action='rx.override') EXECUTE FUNCTION v2.reject_record_change()",
    )
    .await
    .unwrap();
    a.send(&owner, "PATCH", RX, "", confirmed.clone(), 503)
        .await;
    unchanged(&a).await;
    a.db.batch_execute("DROP TRIGGER fail_rx ON v2.audit_log")
        .await
        .unwrap();
    let saved = a
        .send(&owner, "PATCH", RX, "", confirmed.clone(), 200)
        .await;
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        a.send(&owner, "PATCH", RX, "", confirmed, 409).await["code"],
        "STALE_VERSION"
    );
    let actor = a.get(&owner, "session").await["id"].as_i64().unwrap();
    let detail: Value =
        a.db.query_one(
            "SELECT rx_override FROM v2.audit_log WHERE action='rx.override' AND actor_id=$1
         AND occurred_at IS NOT NULL AND visit_id=1 AND prescription_id=1",
            &[&actor],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(detail["block_code"], "RX_ALLERGY_MATCH");
    assert_eq!(detail["prescription_version"], saved["version"]);
    assert_eq!(detail["confirmed_lines"], json!([saved["items"][1]]));
    assert_eq!(detail["blocking_lines"], gate["blocking_lines"]);
    assert_eq!(detail["allergy"]["id"], record["id"]);
    assert_eq!(detail["allergy"]["state"], "present");
    assert_eq!(detail["allergy"]["details"], "Mẫu khác; hoat CHẤT mau A");
    assert_eq!(detail["reason"], REASON);
    assert!(
        !detail
            .to_string()
            .contains(gate["confirmation_token"].as_str().unwrap())
    );
}

#[tokio::test]
async fn confirmation_is_bound_to_the_whole_order_visit_and_allergy_record() {
    let (a, owner) = fixture().await;
    let rx = order(0, &["FAKE01"]);
    let gate = a.send(&owner, "PATCH", RX, "", rx.clone(), 409).await;
    let confirmed = confirm(rx, &gate);
    let both = order(0, &["FAKE01", "FAKE02"]);
    let multi = a.send(&owner, "PATCH", RX, "", both.clone(), 409).await;
    let other = start_visit(&a, &owner, 2).await;
    draft(&a, &owner, other).await;
    let mut wrong_visit = confirmed.clone();
    wrong_visit["visit_id"] = json!(other);
    let mut dosage = confirmed.clone();
    dosage["items"][0]["dosage"] = json!("Liều mẫu khác");
    let mut quantity = confirmed.clone();
    quantity["items"][0]["quantity"] = json!(2);
    for changed in [
        wrong_visit,
        dosage,
        quantity,
        confirm(order(0, &["FAKE02"]), &gate),
        confirm(both, &gate),
        confirm(order(0, &["FAKE01"]), &multi),
    ] {
        assert_eq!(
            a.send(&owner, "PATCH", RX, "", changed, 409).await["code"],
            "RX_CONFIRMATION_STALE"
        );
    }
    // Even an identical state from a new assessment invalidates prior consent.
    assess(&a, &owner, 1, "unknown", None).await;
    let stale = a
        .send(&owner, "PATCH", RX, "", confirmed.clone(), 409)
        .await;
    assert_eq!(stale["code"], "RX_CONFIRMATION_STALE");
    assert!(stale["confirmation_token"].is_string());
    assert!(stale["confirmation_token"] != gate["confirmation_token"]);
    assess(&a, &owner, 2, "none", None).await;
    let clear = a.send(&owner, "PATCH", RX, "", confirmed, 409).await;
    assert_eq!(clear["code"], "RX_CONFIRMATION_STALE");
    assert!(clear["confirmation_token"].is_null());
    unchanged(&a).await;
    a.send(&owner, "PATCH", RX, "", order(0, &["FAKE01"]), 200)
        .await;
}

// Observe actual PostgreSQL lock edges, not elapsed time. The root is always
// a separate connection (not App.db, which serializes the whole test suite).
async fn writer() -> (Client, i32) {
    let db = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let pid = db
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0);
    (db, pid)
}

async fn wait_for_requests(a: &App, locker: i32, target: i64) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            // A second request by the same owner waits transitively on the
            // account lock held by the first request, which waits on the visit.
            let waiting: i64 =
                a.db.query_one(
                    "WITH RECURSIVE waiting(pid) AS (
                     SELECT $1::int
                     UNION
                     SELECT s.pid FROM pg_stat_activity s
                     JOIN waiting w ON w.pid=ANY(pg_blocking_pids(s.pid))
                     WHERE s.datname=current_database()
                 ) SELECT count(*)-1 FROM waiting",
                    &[&locker],
                )
                .await
                .unwrap()
                .get(0);
            if waiting >= target {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("prescription requests must wait for the writing transaction");
}

#[tokio::test]
async fn concurrent_creates_and_edits_have_one_winner_per_version() {
    let (a, owner) = fixture().await;
    let second = a
        .session(a.get(&owner, "session").await["id"].as_i64().unwrap())
        .await;
    assess(&a, &owner, 1, "none", None).await;
    let (mut db, pid) = writer().await;
    for version in [0, 1] {
        let lock = db.transaction().await.unwrap();
        lock.query_one("SELECT id FROM v2.visits WHERE id=1 FOR UPDATE", &[])
            .await
            .unwrap();
        let (x, y, ()) = tokio::join!(
            call(
                &a.router,
                &owner,
                "PATCH",
                RX,
                "",
                order(version, &["FAKE01"])
            ),
            call(
                &a.router,
                &second,
                "PATCH",
                RX,
                "",
                order(version, &["FAKE02"])
            ),
            async {
                wait_for_requests(&a, pid, 2).await;
                lock.commit().await.unwrap();
            }
        );
        let expected = if x.0 == 200 { "FAKE01" } else { "FAKE02" };
        let result = winner(x, y, "STALE_VERSION");
        assert_eq!(result["version"], version + 1);
        assert_eq!(result["items"][0]["drug_code"], expected);
        assert_eq!(a.get(&owner, READ).await, result);
    }
    a.check("SELECT count(*)=2 FROM v2.audit_log WHERE action='rx.save'")
        .await;
}

#[tokio::test]
async fn concurrent_drug_replacement_wins_over_an_old_confirmation() {
    let (a, owner) = fixture().await;
    let second = a
        .session(a.get(&owner, "session").await["id"].as_i64().unwrap())
        .await;
    assess(&a, &owner, 1, "present", Some("Thuốc Giả Đỏ")).await;
    let initial = order(0, &["FAKE02"]);
    let review = require_review(&a, &owner, &initial).await;
    a.send(&owner, "PATCH", RX, "", reviewed(initial, &review), 200)
        .await;
    let rx = order(1, &["FAKE01"]);
    let gate = a.send(&owner, "PATCH", RX, "", rx.clone(), 409).await;
    assert_eq!(gate["code"], "RX_ALLERGY_MATCH");

    let updated = order(1, &["FAKE03"]);
    let review = require_review(&a, &second, &updated).await;
    let (mut db, pid) = writer().await;
    let s = Session::begin(&mut db, &second, Permission::Examine)
        .await
        .unwrap();
    let replacement = s
        .save_prescription(serde_json::from_value(reviewed(updated, &review)).unwrap())
        .await
        .unwrap();
    let (stale, ()) = tokio::join!(
        a.send(&owner, "PATCH", RX, "", confirm(rx, &gate), 409),
        async {
            wait_for_requests(&a, pid, 1).await;
            s.commit().await.unwrap();
        }
    );
    assert_eq!(stale["code"], "STALE_VERSION");
    assert_eq!(replacement["version"], 2);
    assert_eq!(replacement["items"][0]["drug_code"], "FAKE03");
    // Even a retry with the current version needs fresh confirmation.
    let retry = confirm(order(2, &["FAKE01"]), &gate);
    assert_eq!(
        a.send(&owner, "PATCH", RX, "", retry, 409).await["code"],
        "RX_CONFIRMATION_STALE"
    );
    assert_eq!(a.get(&owner, READ).await, replacement);
    a.check("SELECT NOT EXISTS (SELECT FROM v2.audit_log WHERE action='rx.override')")
        .await;
}

#[tokio::test]
async fn concurrent_allergy_append_invalidates_pending_override() {
    let (a, owner) = fixture().await;
    let nurse = a.actor("nurse").await;
    let rx = order(0, &["FAKE01"]);
    let gate = a.send(&owner, "PATCH", RX, "", rx.clone(), 409).await;
    assert_eq!(gate["code"], "RX_ALLERGY_UNKNOWN");
    let (mut db, pid) = writer().await;
    let s = Session::begin(&mut db, &nurse, Permission::Clinical)
        .await
        .unwrap();
    let change =
        json!({"patient_id":1, "version":1, "state":"present", "details":"Hoạt Chất Mẫu A"});
    s.create_record(
        &random(),
        Creation::Assessment(serde_json::from_value(change).unwrap()),
    )
    .await
    .unwrap();
    let (stale, ()) = tokio::join!(
        a.send(&owner, "PATCH", RX, "", confirm(rx.clone(), &gate), 409),
        async {
            wait_for_requests(&a, pid, 1).await;
            s.commit().await.unwrap();
        }
    );
    assert_eq!(stale["code"], "RX_CONFIRMATION_STALE");
    assert_eq!(stale["allergy_state"], "present");
    assert_eq!(
        a.send(&owner, "PATCH", RX, "", rx, 409).await["code"],
        "RX_ALLERGY_MATCH"
    );
    unchanged(&a).await;
}

#[tokio::test]
async fn concurrent_catalog_edit_invalidates_pending_override() {
    let (a, owner) = fixture().await;
    let admin = a.actor("admin").await;
    let rx = order(0, &["FAKE01"]);
    let gate = a.send(&owner, "PATCH", RX, "", rx.clone(), 409).await;
    let (mut db, pid) = writer().await;
    let s = Session::begin(&mut db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_drugs(
        "code,name,ingredient,strength\nFAKE01,Thuốc Giả Đỏ,Chất mẫu mới,Mức giả A\n".as_bytes(),
    )
    .await
    .unwrap();
    let (stale, ()) = tokio::join!(
        a.send(&owner, "PATCH", RX, "", confirm(rx.clone(), &gate), 409),
        async {
            wait_for_requests(&a, pid, 1).await;
            s.commit().await.unwrap();
        }
    );
    assert_eq!(stale["code"], "RX_CONFIRMATION_STALE");
    assert_eq!(
        stale["review_items"][0]["ingredients"],
        json!(["Chất mẫu mới"])
    );
    unchanged(&a).await;
    let saved = a
        .send(&owner, "PATCH", RX, "", confirm(rx, &stale), 200)
        .await;
    assert_eq!(saved["items"][0]["ingredients"], json!(["Chất mẫu mới"]));
    assert_eq!(saved["items"][0]["catalog_revision"], 2);
    a.check(
        "SELECT count(*)=1 FROM v2.audit_log WHERE action='rx.override'
        AND rx_override->>'block_code'='RX_ALLERGY_UNKNOWN'",
    )
    .await;
}
