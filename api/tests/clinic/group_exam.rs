//! K25 acceptance through HTTP + disposable PostgreSQL. All values are synthetic.
use super::*;

#[path = "group_exam/patient_link.rs"]
mod patient_link;
#[path = "group_exam/settlement.rs"]
mod settlement;

const W: &str = "group-exam/command";
const Q: &str = "group-exam/query";
const HEADER: &str = "member_code,patient_code,full_name,birth_date";
fn company(code: &str) -> Value {
    json!({"action":"company","code":code,"name":"Đơn vị giả",
        "address":"Địa chỉ GIẢ","contact":"Liên hệ giả","tax_code":"0000000000",
        "phone":"0000000","email":"demo@example.invalid","active":true})
}
fn package(amount: i64) -> Value {
    json!({"action":"package","code":"GOI_GIA","name":"Gói GIẢ","active":true,
        "items":[{"code":"GIA","name":"Hạng mục GIẢ","price":amount}]})
}
fn contract(company: &Value, package: &Value) -> Value {
    json!({"action":"contract","company_id":company["id"],"number":"HD-TEST",
        "package_id":package["id"],"package_version":package["version"],"signed_on":"2024-02-01",
        "valid_from":"2024-02-29","valid_to":"2099-12-31","value":1000,"terms":"Điều khoản GIẢ"})
}
fn transition(c: &Value, status: &str) -> Value {
    json!({"action":"transition","id":c["id"],"version":c["version"],"status":status})
}
fn batch(c: &Value) -> Value {
    json!({"action":"batch","contract_id":c["id"],"name":"Đợt GIẢ","exam_date":"2027-03-01"})
}
async fn setup(a: &App, user: &str, amount: i64) -> i64 {
    let co = a.post(user, W, company("CT_GIA")).await;
    let p = a.post(user, W, package(amount)).await;
    let c = a.post(user, W, contract(&co, &p)).await;
    a.post(user, W, transition(&c, "active")).await;
    a.post(user, W, batch(&c)).await["id"].as_i64().unwrap()
}
fn roster(batch: i64, csv: &str) -> Value {
    json!({"action":"import","batch_id":batch,"csv":csv})
}
fn admit(m: &Value) -> Value {
    json!({"action":"admit","member_id":m["id"]})
}

pub(super) async fn admitted(a: &App, actor: &str, amount: i64) -> i64 {
    let id = setup(a, actor, amount).await;
    let csv = format!("{HEADER}\nGIA01,,Người GIẢ Một,2000-02-29\nGIA02,,Người GIẢ Hai,");
    let imported = a.post(actor, W, roster(id, &csv)).await;
    assert_eq!(imported["count"], 2);
    let page = a
        .post(
            actor,
            Q,
            json!({"action":"members","batch_id":id,"status":"pending"}),
        )
        .await;
    let members = page["items"].as_array().unwrap();
    assert_eq!(members.len(), 2);
    for m in members {
        a.post(actor, W, admit(m)).await;
    }
    id
}
async fn denied(a: &App, u: &str, path: &str, data: Value, status: u16, code: &str) {
    let e = a.send(u, "POST", path, &random(), data, status).await;
    assert_eq!(e["code"], code, "{e}");
}

#[tokio::test]
async fn k25_company_query_validation_duplicates_permissions_and_no_delete() {
    let a = App::start().await;
    let clerk = a.actor("ksk").await;
    let cashier = a.actor("cashier").await;
    for role in ["doctor", "reception", "admin", "pharmacy"] {
        let u = a.actor(role).await;
        a.send(&u, "POST", W, &random(), company("A"), 403).await;
        a.send(&u, "POST", Q, "", json!({"action":"companies"}), 403)
            .await;
    }
    a.send(&cashier, "POST", W, &random(), company("A"), 403)
        .await;
    a.send(&cashier, "POST", Q, "", json!({"action":"members"}), 403)
        .await;
    for (k, v) in [
        ("name", "ấ".repeat(181)),
        ("tax_code", "bad".to_owned()),
        ("email", "x@".to_owned()),
        ("phone", "abc".to_owned()),
        ("code", "x x".to_owned()),
    ] {
        let mut x = company("GIA");
        x[k] = json!(v);
        denied(&a, &clerk, W, x, 422, "KSK_FIELD").await;
    }
    let first = a.post(&clerk, W, company("gia")).await;
    for code in ["GIA", "KHAC"] {
        denied(&a, &clerk, W, company(code), 409, "GROUP_DUPLICATE").await;
    }
    let mut edit = company("GIA");
    edit["id"] = first["id"].clone();
    edit["version"] = first["version"].clone();
    edit["active"] = json!(false);
    assert_eq!(a.post(&clerk, W, edit.clone()).await["version"], 2);
    denied(&a, &clerk, W, edit, 409, "GROUP_STALE").await;
    for code in ["GIA2", "GIA3"] {
        let mut x = company(code);
        x["tax_code"] = Value::Null;
        a.post(&clerk, W, x).await;
    }
    let mut q = json!({"action":"companies","status":"active","q":"don vi gia","limit":1});
    let pg = a.post(&clerk, Q, q.clone()).await;
    assert_eq!(pg["next"], 1);
    assert_eq!(pg["items"][0]["code"], "GIA3");
    q["offset"] = pg["next"].clone();
    let pg = a.post(&cashier, Q, q).await;
    assert_eq!(pg["items"][0]["code"], "GIA2");
    assert!(pg["items"][0]["phone"].is_null());
    assert!(pg["next"].is_null());
    assert!(
        a.db.batch_execute("DELETE FROM v2.ksk_companies")
            .await
            .is_err()
    );
    a.check("SELECT count(*)=4 FROM v2.ksk_events WHERE action='ksk.company'")
        .await;
}

#[tokio::test]
async fn k25_contract_transition_dates_audit_price_snapshot_survives_package_edit() {
    let a = App::start().await;
    let u = a.actor("manager").await;
    let c = a.post(&u, W, company("CT")).await;
    let mut bad = package(i64::MAX);
    bad["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"code":"B","name":"GIẢ","price":1}));
    denied(&a, &u, W, bad, 422, "GROUP_AMOUNT").await;
    let mut bad = package(100);
    bad["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"code":"gia","name":"Giả","price":1}));
    denied(&a, &u, W, bad, 409, "GROUP_DUPLICATE").await;
    let p = a.post(&u, W, package(100)).await;
    let mut bad = contract(&c, &p);
    bad["signed_on"] = json!("0001-01-01");
    denied(&a, &u, W, bad, 422, "KSK_FIELD").await;
    let mut bad = contract(&c, &p);
    bad["valid_to"] = json!("2023-12-31");
    denied(&a, &u, W, bad, 422, "KSK_FIELD").await;
    let d = a.post(&u, W, contract(&c, &p)).await;
    denied(&a, &u, W, contract(&c, &p), 409, "GROUP_DUPLICATE").await;
    denied(&a, &u, W, batch(&d), 409, "GROUP_STATE").await;
    denied(&a, &u, W, transition(&d, "closed"), 409, "GROUP_STATE").await;
    let active = a.post(&u, W, transition(&d, "active")).await;
    denied(&a, &u, W, transition(&d, "active"), 409, "GROUP_STALE").await;
    let mut edit = package(999);
    edit["id"] = p["id"].clone();
    edit["version"] = p["version"].clone();
    a.post(&u, W, edit).await;
    denied(&a, &u, W, contract(&c, &p), 409, "GROUP_STALE").await;
    let packages = a.post(&u, Q, json!({"action":"packages","q":"goi"})).await;
    assert_eq!(packages["items"][0]["amount"], 999);
    let contracts = a
        .post(
            &u,
            Q,
            json!({"action":"contracts","company_id":c["id"],"status":"active"}),
        )
        .await;
    assert_eq!(contracts["items"][0]["items"][0]["price"], 100);
    assert_eq!(contracts["items"][0]["package_name"], "Gói GIẢ");
    let mut bad = batch(&d);
    bad["exam_date"] = json!("2100-01-01");
    denied(&a, &u, W, bad, 409, "GROUP_STATE").await;
    let b = a.post(&u, W, batch(&d)).await;
    assert_eq!(b["amount"], 100);
    let list = a
        .post(
            &u,
            Q,
            json!({"action":"batches","contract_id":d["id"],"from":"2027-03-01","to":"2027-03-01"}),
        )
        .await;
    assert_eq!(list["items"][0]["amount"], 100);
    let batch = b["id"].as_i64().unwrap();
    a.post(&u, W, roster(batch, &format!("{HEADER}\nG,,GIẢ Nhập,")))
        .await;
    let list = a
        .post(&u, Q, json!({"action":"members","batch_id":batch}))
        .await;
    a.post(&u, W, admit(&list["items"][0])).await;
    let bal = a
        .post(&u, Q, json!({"action":"balance","batch_id":batch}))
        .await;
    assert_eq!(bal["due"], 100);
    let closed = a.post(&u, W, transition(&active, "closed")).await;
    denied(&a, &u, W, transition(&closed, "active"), 409, "GROUP_STATE").await;
    denied(
        &a,
        &u,
        W,
        roster(batch, &format!("{HEADER}\nG2,,GIẢ B,")),
        409,
        "GROUP_STATE",
    )
    .await;
    a.check("SELECT count(*)=2 AND bool_and(details ? 'previous_status') FROM v2.ksk_events WHERE action='ksk.transition'").await;
    assert!(
        a.db.batch_execute("UPDATE v2.ksk_contracts SET amount=1")
            .await
            .is_err()
    );
    assert!(
        a.db.batch_execute("DELETE FROM v2.ksk_events")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn k25_roster_preview_bad_rows_existing_identity_and_atomic_replay() {
    let a = App::start().await;
    let u = a.actor("ksk").await;
    let reception = a.actor("reception").await;
    let id = setup(&a, &u, 50).await;
    let p = a
        .post(
            &reception,
            "patients",
            json!({"full_name":"Hồ Sơ GIẢ","birth_date":"2000-01-01"}),
        )
        .await;
    let pc = p["code"].as_str().unwrap();
    for csv in [
        String::new(),
        HEADER.to_owned(),
        "x".repeat(256 * 1024 + 1),
        format!("{HEADER}\rA,,GIẢ,"),
        format!("{HEADER}\nA,,GIẢ,\nB,,\"Lỗi,"),
        format!("{HEADER}\nA,,GIẢ A,\na,,GIẢ B,"),
        format!("{HEADER}\nA,,GIẢ,\nB,,GIẢ,"),
        format!("{HEADER}\nA,,GIẢ,\nB,,GIẢ,2000-01-01"),
        format!("{HEADER}\nA,,GIẢ,\nB,,GIẢ B,0001-01-01"),
        format!("{HEADER}\nA,,Hồ Sơ GIẢ,2000-01-01"),
        format!("{HEADER}\nA,{pc},Sai tên GIẢ,2000-01-01"),
        format!("{HEADER}\nA,{pc},Hồ Sơ GIẢ,\nB,{pc},Hồ Sơ GIẢ,"),
        format!(
            "{HEADER}\n{}",
            (0..501)
                .map(|i| format!("A{i},,Giả {i},\n"))
                .collect::<String>()
        ),
    ] {
        let mut query = roster(id, &csv);
        query["action"] = json!("preview");
        let preview = a.post(&u, Q, query).await;
        assert!(preview["errors"][0]["row"].is_number());
        let problem = a
            .send(&u, "POST", W, &random(), roster(id, &csv), 422)
            .await;
        assert_eq!(problem["code"], "GROUP_ROSTER_INVALID");
        assert_eq!(problem["errors"], preview["errors"]);
        a.check("SELECT NOT EXISTS(SELECT FROM v2.ksk_members)")
            .await;
    }
    let csv = format!(
        "\u{feff}{HEADER}\r\nM01,{pc},Hồ Sơ GIẢ,2000-01-01\r\nM02,,\"GIẢ, Người mới\",2000-02-29\r\n"
    );
    let preview = a
        .post(&u, Q, json!({"action":"preview","batch_id":id,"csv":csv}))
        .await;
    assert_eq!(preview["errors"], json!([]));
    assert_eq!(preview["total"], 2);
    assert_eq!(preview["items"][1]["full_name"], "GIẢ, Người mới");
    a.check("SELECT NOT EXISTS(SELECT FROM v2.ksk_members)")
        .await;
    let key = random();
    let imported = a.send(&u, "POST", W, &key, roster(id, &csv), 200).await;
    assert_eq!(
        a.send(&u, "POST", W, &key, roster(id, &csv), 200).await,
        imported
    );
    denied(&a, &u, W, roster(id, &csv), 422, "GROUP_ROSTER_INVALID").await;
    a.check("SELECT count(*)=2 FROM v2.ksk_members").await;
    let page=a.post(&u,Q,json!({"action":"members","q":"ho so gia","from":"2027-03-01","to":"2027-03-01","status":"pending"})).await;
    let m = &page["items"][0];
    assert_eq!(m["patient_id"], p["id"]);
    let visit = a.post(&u, W, admit(m)).await;
    assert_eq!(visit["patient_id"], p["id"]);
    a.check("SELECT count(*)=1 FROM v2.patients").await;
}

#[tokio::test]
async fn k25_racing_admission_only_one_visit_and_bb_s1_binding() {
    let a = App::start().await;
    let u = a.actor("ksk").await;
    let v = a.actor("manager").await;
    let id = setup(&a, &u, 50).await;
    a.post(
        &u,
        W,
        roster(id, &format!("{HEADER}\nT1,,Thành viên GIẢ,2000-03-01")),
    )
    .await;
    let page = a
        .post(&u, Q, json!({"action":"members","batch_id":id}))
        .await;
    let m = &page["items"][0];
    let k1 = random();
    let k2 = random();
    let (x, y) = tokio::join!(
        call(&a.router, &u, "POST", W, &k1, admit(m)),
        call(&a.router, &v, "POST", W, &k2, admit(m))
    );
    let win = winner(x, y, "GROUP_STATE");
    let mut q = json!({"action":"record","member_id":m["id"],"visit_id":win["visit_id"]});
    let record = a.post(&u, Q, q.clone()).await;
    assert_eq!(record["patient_id"], win["patient_id"]);
    assert_eq!(record["visit_status"], "registered");
    assert_eq!(record["status"], "admitted");
    q["visit_id"] = json!(999999);
    denied(&a, &u, Q, q, 404, "GROUP_NOT_FOUND").await;
    a.check("SELECT count(*)=1 FROM v2.visits").await;
    a.check("SELECT count(*)=1 FROM v2.patients").await;
    a.check("SELECT count(*)=1 FROM v2.allergy_history WHERE state='unknown'")
        .await;
    a.check(
        "SELECT count(*)=1 FROM v2.audit_log WHERE action='ksk.admit' AND visit_id IS NOT NULL",
    )
    .await;
    assert!(
        a.db.batch_execute("UPDATE v2.ksk_members SET visit_id=NULL")
            .await
            .is_err()
    );
}
