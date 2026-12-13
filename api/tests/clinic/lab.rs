//! K19 uses only synthetic catalogues, participants, values and thresholds.
use super::*;

const RESULTS: &str = "lab/results";
const APPROVE: &str = "lab/approve";
const ORDER: &str = "lab/order?order_id=1";
const CSV: &str = include_str!("../../../docs/lab.fake.csv");

fn result(code: &str, unit: &str, value: &str, version: Value) -> Value {
    json!({"order_id":1,"code":code,"value":value,"unit":unit,"expected_version_id":version})
}
fn numeric(value: &str, version: Value) -> Value {
    result("FAKE_A", "GIẢ-A", value, version)
}
fn approval(version: Value) -> Value {
    json!({"order_id":1,"code":"FAKE_A","version_id":version})
}

async fn fixture() -> (App, String, String, String, String) {
    let (a, manager, reception, doctor) = cls::fixture().await;
    let technician = a.actor("lab_tech").await;
    catalogs::seed(&a, &manager, "import-lab", CSV).await;
    a.post(
        &doctor,
        "cls/orders",
        json!({"visit_id":1,"code":"0000001"}),
    )
    .await;
    (a, manager, reception, doctor, technician)
}
async fn perform(a: &App, doctor: &str) {
    a.post(doctor, "cls/perform", json!({"order_id":1})).await;
}
async fn expect(a: &App, actor: &str, path: &str, input: Value, status: u16, code: &str) {
    assert_eq!(
        a.send(actor, "POST", path, &random(), input, status).await["code"],
        code
    );
}

#[tokio::test]
async fn only_lab_tech_and_doctors_enter_and_only_other_doctor_approves_unpaid() {
    let (a, manager, reception, doctor, technician) = fixture().await;
    let peer = a.actor("doctor").await;
    expect(
        &a,
        &doctor,
        RESULTS,
        numeric("819999.99", Value::Null),
        409,
        "LAB_NOT_PERFORMED",
    )
    .await;
    perform(&a, &doctor).await;
    for user in [
        manager,
        reception,
        a.actor("admin").await,
        a.actor("stockkeeper").await,
        a.actor("lab").await,
    ] {
        expect(
            &a,
            &user,
            RESULTS,
            numeric("819999.99", Value::Null),
            403,
            "FORBIDDEN",
        )
        .await;
        expect(&a, &user, APPROVE, approval(json!(1)), 403, "FORBIDDEN").await;
        a.send(&user, "GET", ORDER, "", Value::Null, 403).await;
    }
    let draft = a
        .post(&doctor, RESULTS, numeric("819999.99", Value::Null))
        .await;
    let id = draft["id"].clone();
    expect(
        &a,
        &doctor,
        APPROVE,
        approval(id.clone()),
        403,
        "LAB_SELF_APPROVAL",
    )
    .await;
    expect(
        &a,
        &technician,
        APPROVE,
        approval(id.clone()),
        403,
        "FORBIDDEN",
    )
    .await;
    a.send(
        &technician,
        "GET",
        "lab/orders?queue=review",
        "",
        Value::Null,
        403,
    )
    .await;
    assert_eq!(
        a.get(&peer, "lab/orders?queue=review").await["items"][0]["pending_count"],
        1
    );
    a.post(
        &technician,
        RESULTS,
        result("FAKE_B", "GIẢ-B", "Nhận xét giả", Value::Null),
    )
    .await;
    a.post(&peer, APPROVE, approval(id)).await;
    let head = a.get(&technician, ORDER).await;
    assert_eq!(head["indicators"][0]["official"]["value"], "819999.99");
    assert!(head["indicators"][0]["pending"].is_null());
    assert_eq!(head["indicators"][1]["pending"]["value"], "Nhận xét giả");
    a.check("SELECT NOT EXISTS(SELECT FROM v2.cls_payments)")
        .await;
}

#[tokio::test]
async fn flags_exact_at_boundaries_demographics_fallback_and_missing() {
    let (a, _manager, _reception, doctor, technician) = fixture().await;
    perform(&a, &doctor).await;
    a.db.batch_execute("UPDATE v2.patients SET sex='Nam',birth_date='2029-01-01' WHERE id=1")
        .await
        .unwrap();
    let mut previous = Value::Null;
    for (value, flag) in [
        ("801111", "critical"),
        ("801111.01", "low"),
        ("811111", "normal"),
        ("822222.00", "normal"),
        ("822222.01", "high"),
        ("833333", "critical"),
    ] {
        previous = a.post(&technician, RESULTS, numeric(value, previous)).await["id"].clone();
        let pending = &a.get(&doctor, ORDER).await["indicators"][0]["pending"];
        assert_eq!(pending["flag"], flag);
        assert_eq!(pending["reference"]["low"], "811111");
        assert_eq!(pending["value"], value);
    }
    let review = a.get(&doctor, "lab/orders?queue=review").await;
    assert_eq!(review["items"][0]["pending_flags"], json!(["critical"]));
    let mut counterfeit = numeric("811111", previous.clone());
    counterfeit["flag"] = json!("normal");
    expect(&a, &technician, RESULTS, counterfeit, 400, "INVALID_INPUT").await;
    for (body, field) in [
        (numeric("811111.001", previous), "value"),
        (result("FAKE_C", "sai", "1", Value::Null), "unit"),
        (result("FAKE_D", "GIẢ-D", "1", Value::Null), "code"),
        (result("ANOTHER_SERVICE", "GIẢ", "1", Value::Null), "code"),
    ] {
        assert_eq!(
            a.send(&technician, "POST", RESULTS, &random(), body, 400)
                .await["field"],
            field
        );
    }
    a.post(
        &technician,
        RESULTS,
        result("FAKE_C", "GIẢ-C", "1", Value::Null),
    )
    .await;
    let body = a.get(&doctor, ORDER).await;
    assert_eq!(
        body["indicators"][2]["pending"]["flag"],
        "reference_missing"
    );
    assert!(body["indicators"][2]["pending"]["reference"].is_null());
    let newer = a
        .post(
            &technician,
            RESULTS,
            numeric("810000", body["indicators"][0]["pending"]["id"].clone()),
        )
        .await;
    a.db.batch_execute("UPDATE v2.patients SET sex=NULL,birth_date=NULL WHERE id=1")
        .await
        .unwrap();
    a.post(&technician, RESULTS, numeric("810000", newer["id"].clone()))
        .await;
    assert_eq!(
        a.get(&doctor, ORDER).await["indicators"][0]["pending"]["flag"],
        "normal"
    );
}

#[tokio::test]
async fn official_snapshot_survives_catalog_price_and_result_adjustment() {
    let (a, manager, reception, doctor, technician) = fixture().await;
    let peer = a.actor("doctor").await;
    perform(&a, &doctor).await;
    let first = a
        .post(&technician, RESULTS, numeric("830000", Value::Null))
        .await["id"]
        .clone();
    a.post(&doctor, APPROVE, approval(first.clone())).await;
    let before = a.get(&doctor, ORDER).await["indicators"][0]["official"].clone();
    assert_eq!(before["flag"], "critical");
    assert_eq!(before["name"], "Chỉ số GIẢ A");
    for reason in [Value::Null, json!("  ")] {
        let mut invalid = numeric("822222", first.clone());
        invalid["expected_official_id"] = first.clone();
        invalid["reason"] = reason;
        assert_eq!(
            a.send(&technician, "POST", RESULTS, &random(), invalid, 400)
                .await["field"],
            "reason"
        );
    }
    let altered = CSV
        .replace("Chỉ số GIẢ A", "Chỉ số GIẢ đã đổi")
        .replace("820000", "826000");
    catalogs::seed(&a, &manager, "import-lab", &altered).await;
    a.post(
        &reception,
        "cls/payments",
        json!({"order_id":1,"expected_remaining":200,"amount":200,"method":"cash"}),
    )
    .await;
    let req = a
        .post(
            &reception,
            "cls/adjustments",
            json!({"order_id":1,"kind":"refund","amount":200,"method":"cash","reason":"Hoàn giả"}),
        )
        .await;
    a.post(
        &manager,
        "cls/adjustments/decide",
        json!({"request_id":req["id"],"decision":"approve"}),
    )
    .await;
    let mut changed = numeric("822222", first.clone());
    changed["expected_official_id"] = first;
    changed["reason"] = json!("Sửa kết quả giả");
    let id = a.post(&doctor, RESULTS, changed).await["id"].clone();
    expect(
        &a,
        &doctor,
        APPROVE,
        approval(id.clone()),
        403,
        "LAB_SELF_APPROVAL",
    )
    .await;
    let waiting = a.get(&doctor, ORDER).await;
    assert_eq!(waiting["indicators"][0]["official"], before);
    assert_eq!(
        waiting["indicators"][0]["pending"]["name"],
        "Chỉ số GIẢ đã đổi"
    );
    assert_eq!(
        waiting["indicators"][0]["pending"]["reference"]["high"],
        "826000"
    );
    a.post(&peer, APPROVE, approval(id.clone())).await;
    let after = a.get(&doctor, ORDER).await;
    assert_eq!(after["indicators"][0]["official"]["id"], id);
    assert_eq!(
        after["indicators"][0]["official"]["reason"],
        "Sửa kết quả giả"
    );
    assert_eq!(after["indicators"][0]["history"][1], before);
    assert!(after["indicators"][0]["pending"].is_null());
}

pub(super) type Attempt<'a> = (&'a str, &'a str, &'a str, Value);

// Both authenticated requests must be observed blocked on the actual order
// row before releasing it. Result does not depend on sleeps or scheduling.
pub(super) async fn contend(
    a: &App,
    left: Attempt<'_>,
    right: Attempt<'_>,
) -> ((u16, Value), (u16, Value)) {
    let url = std::env::var("V2_API_TEST_URL").unwrap();
    let mut client = store::connect(&url).await.unwrap();
    let tx = client.transaction().await.unwrap();
    tx.query_one("SELECT id FROM v2.cls_orders WHERE id=1 FOR UPDATE", &[])
        .await
        .unwrap();
    let send = |(u, p, k, b)| call(&a.router, u, "POST", p, k, b);
    let release = async {
        let other = store::connect(&url).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(12), async {
            loop {
                let n: i64 = other
                    .query_one(
                        "SELECT count(*) FROM pg_stat_activity WHERE datname=current_database()
                   AND wait_event_type='Lock' AND strpos(query,'FOR UPDATE OF o')>0",
                        &[],
                    )
                    .await
                    .unwrap()
                    .get(0);
                if n == 2 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("both requests wait for the PostgreSQL order lock");
        tx.commit().await.unwrap();
    };
    let (one, two, ()) = tokio::join!(send(left), send(right), release);
    (one, two)
}

#[tokio::test]
async fn replays_and_concurrent_entry_approval_edit_preserve_single_lineage() {
    let (a, _manager, _reception, doctor, tech) = fixture().await;
    let other = a.actor("doctor").await;
    let tech2 = a.actor("lab_tech").await;
    perform(&a, &doctor).await;
    let k1 = random();
    let k2 = random();
    let entry = numeric("819999", Value::Null);
    let (one, two) = contend(
        &a,
        (&tech, RESULTS, &k1, entry.clone()),
        (&tech2, RESULTS, &k2, entry.clone()),
    )
    .await;
    let (actor, key) = if one.0 == 200 {
        (&tech, &k1)
    } else {
        (&tech2, &k2)
    };
    let created = winner(one, two, "STALE_VERSION");
    assert_eq!(
        a.send(actor, "POST", RESULTS, key, entry, 200).await,
        created
    );
    let id = created["id"].clone();
    let approve = approval(id.clone());
    let (one, two) = contend(
        &a,
        (&doctor, APPROVE, &random(), approve.clone()),
        (&other, APPROVE, &random(), approve),
    )
    .await;
    assert_eq!(winner(one, two, "STALE_VERSION")["id"], id);
    let mut edit = numeric("819998", id.clone());
    edit["expected_official_id"] = id.clone();
    edit["reason"] = json!("Điều chỉnh giả");
    let pending = a.post(&tech, RESULTS, edit).await["id"].clone();
    let mut replacement = numeric("819997", pending.clone());
    replacement["expected_official_id"] = id;
    replacement["reason"] = json!("Lý do thay đổi giả");
    let (one, two) = contend(
        &a,
        (&doctor, APPROVE, &random(), approval(pending)),
        (&tech2, RESULTS, &random(), replacement),
    )
    .await;
    winner(one, two, "STALE_VERSION");
    let order = a.get(&doctor, ORDER).await;
    let indicator = &order["indicators"][0];
    assert!(indicator["official"]["id"].is_number());
    assert!((2..=3).contains(&indicator["history"].as_array().unwrap().len()));
    if !indicator["pending"].is_null() {
        assert_eq!(indicator["pending"]["reason"], "Lý do thay đổi giả");
    }
}
