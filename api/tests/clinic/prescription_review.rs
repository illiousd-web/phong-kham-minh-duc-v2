//! C1/C2: synthetic combination drugs and explicit review of free-text allergies.
use super::*;

const UNMATCHED: &str = "Dị ứng mẫu khác; Chất Mẫu HaiX";

#[tokio::test]
async fn combination_checks_each_ingredient_and_reports_the_exact_matches() {
    let (mut a, owner) = fixture().await;
    let admin = a.actor("admin").await;
    let s = Session::begin(&mut a.db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_drugs("code,name,ingredient,strength\nFAKE04,Thuốc Giả Phối Hợp,Chất Mẫu Một;Chất Mẫu Hai;Chất Mẫu Ba,Mức giả D\n".as_bytes()).await.unwrap();
    s.commit().await.unwrap();
    let rx = order(0, &["FAKE01", "FAKE04"]);
    for (version, details, matched) in [
        (1, "CH\u{2060}AT MAU MÔT", json!(["Chất Mẫu Một"])),
        (2, "chất mẫu h\u{200b}ai", json!(["Chất Mẫu Hai"])),
        (3, "chAT mau bA", json!(["Chất Mẫu Ba"])),
        (
            4,
            "Chat mau hai; cháT mẫu mộT",
            json!(["Chất Mẫu Một", "Chất Mẫu Hai"]),
        ),
    ] {
        assess(&a, &owner, version, "present", Some(details)).await;
        let gate = a.send(&owner, "PATCH", RX, "", rx.clone(), 409).await;
        assert_eq!(gate["code"], "RX_ALLERGY_MATCH");
        assert!(gate["review_confirmation_token"].is_null());
        assert_eq!(gate["blocking_lines"].as_array().unwrap().len(), 1);
        let line = &gate["blocking_lines"][0];
        assert_eq!(line["line"], 2);
        assert_eq!(line["drug_code"], "FAKE04");
        assert_eq!(line["matched_name"], false);
        assert_eq!(line["matched_ingredients"], matched);
        let mut wrong = rx.clone();
        wrong["review_confirmation_token"] = gate["confirmation_token"].clone();
        assert_eq!(
            a.send(&owner, "PATCH", RX, "", wrong, 409).await["code"],
            "RX_CONFIRMATION_STALE"
        );
        unchanged(&a).await;
    }
}

#[tokio::test]
async fn missing_or_unverified_ingredient_is_not_overridable() {
    let (a, owner) = fixture().await;
    let rx = order(0, &["FAKE01", "FAKE04"]);
    let gate = a.send(&owner, "PATCH", RX, "", rx.clone(), 409).await;
    // Simulate a legacy verification gap and partial/total loss of child rows.
    for sql in [
        "UPDATE v2.drugs SET ingredients_verified=false WHERE code='FAKE04'",
        "UPDATE v2.drugs SET ingredients_verified=true WHERE code='FAKE04';
         DELETE FROM v2.drug_ingredients WHERE drug_code='FAKE04' AND position=2",
        "DELETE FROM v2.drug_ingredients WHERE drug_code='FAKE04'",
    ] {
        a.db.batch_execute(sql).await.unwrap();
        assert_eq!(
            a.get(&owner, "drugs?q=FAKE04").await["items"][0]["ingredients_verified"],
            false
        );
        for body in [rx.clone(), confirm(rx.clone(), &gate)] {
            let failure = a.send(&owner, "PATCH", RX, "", body, 409).await;
            assert_eq!(failure["code"], "RX_INGREDIENTS_MISSING");
            assert_eq!(failure["line"], 2);
            assert!(failure["confirmation_token"].is_null());
            assert!(failure["review_confirmation_token"].is_null());
        }
    }
    assess(&a, &owner, 1, "none", None).await;
    assert_eq!(
        a.send(&owner, "PATCH", RX, "", rx, 409).await["code"],
        "RX_INGREDIENTS_MISSING"
    );
    unchanged(&a).await;
}

#[tokio::test]
async fn manual_review_is_distinct_from_override_and_atomic_with_its_audit() {
    let (a, owner) = fixture().await;
    let record = assess(&a, &owner, 1, "present", Some(UNMATCHED)).await;
    let rx = order(0, &["FAKE01", "FAKE04"]);
    let gate = require_review(&a, &owner, &rx).await;
    assert_eq!(gate["allergy"]["id"], record["id"]);
    assert_eq!(gate["allergy"]["details"], UNMATCHED);
    assert_eq!(
        gate["review_items"][1]["ingredients"],
        json!(["Chất Mẫu Một", "Chất Mẫu Hai"])
    );
    let approved = reviewed(rx.clone(), &gate);
    let mut boolean = rx.clone();
    boolean["review_confirmation_token"] = json!(true);
    a.send(&owner, "PATCH", RX, "", boolean, 400).await;
    let mut other_channel = rx.clone();
    other_channel["confirmation_token"] = gate["review_confirmation_token"].clone();
    other_channel["override_reason"] = json!(REASON);
    assert_eq!(
        a.send(&owner, "PATCH", RX, "", other_channel, 409).await["code"],
        "RX_CONFIRMATION_STALE"
    );
    for extra in ["confirmation_token", "override_reason"] {
        let mut bad = approved.clone();
        bad[extra] = json!("Mẫu");
        a.send(&owner, "PATCH", RX, "", bad, 400).await;
    }
    unchanged(&a).await;
    a.db.batch_execute(
        "CREATE TRIGGER fail_review BEFORE INSERT ON v2.audit_log FOR EACH ROW
        WHEN (NEW.action='rx.review') EXECUTE FUNCTION v2.reject_record_change()",
    )
    .await
    .unwrap();
    a.send(&owner, "PATCH", RX, "", approved.clone(), 503).await;
    unchanged(&a).await;
    a.db.batch_execute("DROP TRIGGER fail_review ON v2.audit_log")
        .await
        .unwrap();
    let saved = a.send(&owner, "PATCH", RX, "", approved, 200).await;
    assert_eq!(saved["items"], gate["review_items"]);
    assert_eq!(a.get(&owner, READ).await, saved);
    let actor = a.get(&owner, "session").await["id"].as_i64().unwrap();
    let audit: Value =
        a.db.query_one(
            "SELECT rx_review FROM v2.audit_log WHERE action='rx.review' AND actor_id=$1
         AND occurred_at IS NOT NULL AND visit_id=1 AND prescription_id=1 AND rx_override IS NULL",
            &[&actor],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(audit["result"], "NO_AUTOMATIC_MATCH");
    assert_eq!(audit["review_items"], saved["items"]);
    assert_eq!(audit["prescription_version"], saved["version"]);
    assert_eq!(audit["allergy"], gate["allergy"]);
    assert!(
        !audit
            .to_string()
            .contains(gate["review_confirmation_token"].as_str().unwrap())
    );
    a.check(
        "SELECT NOT EXISTS (SELECT FROM v2.audit_log WHERE action IN ('rx.save','rx.override'))",
    )
    .await;
}

#[tokio::test]
async fn manual_review_expires_on_content_assessment_and_ownership_change() {
    let (a, owner) = fixture().await;
    assess(&a, &owner, 1, "present", Some(UNMATCHED)).await;
    let rx = order(0, &["FAKE04"]);
    let gate = require_review(&a, &owner, &rx).await;
    let mut dose = rx.clone();
    dose["items"][0]["dosage"] = json!("Liều mẫu mới");
    let mut quantity = rx.clone();
    quantity["items"][0]["quantity"] = json!(2);
    for changed in [
        dose,
        quantity,
        order(0, &["FAKE01"]),
        order(0, &["FAKE04", "FAKE01"]),
    ] {
        let stale = a
            .send(&owner, "PATCH", RX, "", reviewed(changed, &gate), 409)
            .await;
        assert_eq!(stale["code"], "RX_CONFIRMATION_STALE");
        assert!(stale["review_confirmation_token"].is_string());
    }
    // Another record, even with identical text, requires its own review.
    assess(&a, &owner, 2, "present", Some(UNMATCHED)).await;
    let stale = a
        .send(&owner, "PATCH", RX, "", reviewed(rx.clone(), &gate), 409)
        .await;
    assert_eq!(stale["code"], "RX_CONFIRMATION_STALE");
    let other = a.actor("doctor").await;
    let id = a.get(&other, "session").await["id"].clone();
    a.post(
        &owner,
        "visits/transfer",
        json!({"visit_id":1,"version":3,"doctor_id":id,"reason":"Mẫu"}),
    )
    .await;
    let approved = reviewed(rx, &stale);
    assert_eq!(
        a.send(&owner, "PATCH", RX, "", approved.clone(), 403).await["code"],
        "khong_phai_chu_luot"
    );
    assert_eq!(
        a.send(&other, "PATCH", RX, "", approved, 409).await["code"],
        "RX_CONFIRMATION_STALE"
    );
    unchanged(&a).await;
}

async fn pending_review() -> (App, String, Value) {
    let (a, owner) = fixture().await;
    assess(&a, &owner, 1, "present", Some(UNMATCHED)).await;
    let rx = order(0, &["FAKE04"]);
    let gate = require_review(&a, &owner, &rx).await;
    (a, owner, reviewed(rx, &gate))
}

#[tokio::test]
async fn concurrent_same_review_token_has_one_commit_and_one_audit() {
    let (a, owner, body) = pending_review().await;
    let second = a
        .session(a.get(&owner, "session").await["id"].as_i64().unwrap())
        .await;
    let (mut db, pid) = writer().await;
    let lock = db.transaction().await.unwrap();
    lock.query_one("SELECT id FROM v2.visits WHERE id=1 FOR UPDATE", &[])
        .await
        .unwrap();
    let (x, y, ()) = tokio::join!(
        call(&a.router, &owner, "PATCH", RX, "", body.clone()),
        call(&a.router, &second, "PATCH", RX, "", body),
        async {
            wait_for_requests(&a, pid, 2).await;
            lock.commit().await.unwrap();
        }
    );
    let saved = winner(x, y, "STALE_VERSION");
    assert_eq!(saved["version"], 1);
    assert_eq!(a.get(&owner, READ).await, saved);
    a.check(
        "SELECT count(*)=1 AND bool_and(action='rx.review') FROM v2.audit_log
        WHERE action IN ('rx.save','rx.override','rx.review')",
    )
    .await;
}

async fn finish_while_waiting(
    a: &App,
    owner: &str,
    body: Value,
    pid: i32,
    writer: Session<'_>,
    status: u16,
) -> Value {
    let (response, ()) = tokio::join!(a.send(owner, "PATCH", RX, "", body, status), async {
        wait_for_requests(a, pid, 1).await;
        writer.commit().await.unwrap();
    });
    unchanged(a).await;
    response
}

#[tokio::test]
async fn concurrent_new_allergy_upgrades_review_to_mandatory_override() {
    let (a, owner, body) = pending_review().await;
    let nurse = a.actor("nurse").await;
    let (mut db, pid) = writer().await;
    let s = Session::begin(&mut db, &nurse, Permission::Clinical)
        .await
        .unwrap();
    let change = json!({"patient_id":1,"version":2,"state":"present","details":"Chất mẫu Hai"});
    s.create_record(
        &random(),
        Creation::Assessment(serde_json::from_value(change).unwrap()),
    )
    .await
    .unwrap();
    let stale = finish_while_waiting(&a, &owner, body, pid, s, 409).await;
    assert_eq!(stale["code"], "RX_CONFIRMATION_STALE");
    assert!(stale["review_confirmation_token"].is_null());
    assert_eq!(
        stale["blocking_lines"][0]["matched_ingredients"],
        json!(["Chất Mẫu Hai"])
    );
    let mut needs_reason = confirm(order(0, &["FAKE04"]), &stale);
    needs_reason
        .as_object_mut()
        .unwrap()
        .remove("override_reason");
    a.send(&owner, "PATCH", RX, "", needs_reason, 422).await;
    unchanged(&a).await;
}

#[tokio::test]
async fn concurrent_component_change_expires_review_even_when_still_unmatched() {
    let (a, owner, body) = pending_review().await;
    let admin = a.actor("admin").await;
    let (mut db, pid) = writer().await;
    let s = Session::begin(&mut db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_drugs("code,name,ingredient,strength\nFAKE04,Thuốc Giả Phối Hợp,Chất Mẫu Một;Chất Mẫu Ba,Mức giả D\n".as_bytes()).await.unwrap();
    let stale = finish_while_waiting(&a, &owner, body, pid, s, 409).await;
    assert_eq!(stale["code"], "RX_CONFIRMATION_STALE");
    assert_eq!(stale["review_items"][0]["catalog_revision"], 2);
    assert_eq!(
        stale["review_items"][0]["ingredients"],
        json!(["Chất Mẫu Một", "Chất Mẫu Ba"])
    );
    let fresh = reviewed(order(0, &["FAKE04"]), &stale);
    let saved = a.send(&owner, "PATCH", RX, "", fresh, 200).await;
    assert_eq!(saved["items"], stale["review_items"]);
}

#[tokio::test]
async fn revoking_the_doctor_role_invalidates_a_review_in_flight() {
    let (a, owner, body) = pending_review().await;
    let admin = a.actor("admin").await;
    let actor = a.get(&owner, "session").await["id"].as_i64().unwrap();
    let (mut db, pid) = writer().await;
    let s = Session::begin(&mut db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.roles(actor, &["manager".to_owned()]).await.unwrap();
    let denied = finish_while_waiting(&a, &owner, body.clone(), pid, s, 401).await;
    assert_eq!(denied["code"], "INVALID_SESSION");
    let new_session = a.session(actor).await;
    for (method, path, data) in [("GET", READ, Value::Null), ("PATCH", RX, body)] {
        let denial = a.send(&new_session, method, path, "", data, 403).await;
        assert_eq!(denial["code"], "FORBIDDEN");
    }
    unchanged(&a).await;
}

#[tokio::test]
async fn read_committed_is_specific_to_prescription_writes() {
    let (mut a, owner, body) = pending_review().await;
    // Override the default for these requests only, never ALTER DATABASE.
    let mut url = std::env::var("V2_API_TEST_URL").unwrap();
    if url.starts_with("postgresql://") || url.starts_with("postgres://") {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str("options=-c%20default_transaction_isolation%3Drepeatable%5C%20read");
    } else {
        url.push_str(" options='-c default_transaction_isolation=repeatable\\\\ read'");
    }
    let mut db = store::connect(&url).await.unwrap();
    let session = Session::begin(&mut db, &owner, Permission::Examine)
        .await
        .unwrap();
    let input = serde_json::from_value(body.clone()).unwrap();
    assert!(matches!(
        session.save_prescription(input).await,
        Err(store::auth::Error::Unavailable)
    ));
    drop(session);
    unchanged(&a).await;
    a.router = api::router(url);
    a.db.batch_execute(
        "CREATE TABLE v2.test_isolation(action text, isolation_name text);
         CREATE FUNCTION v2.observe_isolation() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           INSERT INTO v2.test_isolation VALUES (NEW.action,current_setting('transaction_isolation'));
           RETURN NEW;
         END; $$;
         CREATE TRIGGER observe_isolation AFTER INSERT ON v2.audit_log
         FOR EACH ROW EXECUTE FUNCTION v2.observe_isolation()"
    ).await.unwrap();
    a.get(&owner, "exams?visit_id=1").await;
    a.send(&owner, "PATCH", RX, "", body, 200).await;
    a.get(&owner, READ).await;
    a.check(
        "SELECT count(*)=2 FROM v2.test_isolation WHERE action IN ('exam.view','rx.view')
        AND isolation_name='repeatable read'",
    )
    .await;
    a.check(
        "SELECT count(*)=1 FROM v2.test_isolation WHERE action='rx.review'
        AND isolation_name='read committed'",
    )
    .await;
}
