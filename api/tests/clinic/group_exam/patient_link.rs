//! Late K3 collisions after CSV import. Only synthetic identities.
use super::*;

async fn pending(a: &App, clerk: &str, birth: &str) -> Value {
    let batch = setup(a, clerk, 50).await;
    let csv = format!("{HEADER}\nTV01,,Đối Chiếu GIẢ,{birth}");
    a.post(clerk, W, roster(batch, &csv)).await;
    let query = json!({"action":"members","batch_id":batch});
    let page = a.post(clerk, Q, query).await;
    let m = &page["items"][0];
    assert_eq!(m["status"], "pending");
    assert!(m["patient_id"].is_null() && m["patient_code"].is_null());
    m.clone()
}

async fn patient(a: &App, receptionist: &str) -> Value {
    let p = json!({"full_name":"Doi Chieu GIA","birth_date":"2000-02-29","phone":"0000000123"});
    a.post(receptionist, "patients", p).await
}

fn candidates(m: &Value) -> Value {
    json!({"action":"patient_candidates","member_id":m["id"]})
}

fn link(m: &Value, p: &Value) -> Value {
    json!({"action":"link_patient","member_id":m["id"],"patient_id":p["id"],"confirmed":true})
}

async fn untouched(a: &App) {
    let sql = "SELECT (SELECT count(*)=1 AND bool_and(patient_id IS NULL AND visit_id IS NULL)
             FROM v2.ksk_members) AND NOT EXISTS(SELECT FROM v2.visits)
             AND NOT EXISTS(SELECT FROM v2.ksk_events WHERE action='ksk.link_patient')
             AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action='ksk.link_patient')
             AND NOT EXISTS(SELECT FROM v2.request_receipts WHERE operation='ksk.link_patient')";
    a.check(sql).await;
}

#[tokio::test]
async fn k25_late_k3_match_requires_confirmation_then_links_and_admits_once() {
    let a = App::start().await;
    let clerk = a.actor("ksk").await;
    let receptionist = a.actor("reception").await;
    let m = pending(&a, &clerk, "2000-02-29").await;
    // A matching chart appears after the CSV was imported without patient_code.
    let p = patient(&a, &receptionist).await;
    let code = "GROUP_PATIENT_MATCH_REQUIRED";
    denied(&a, &clerk, W, admit(&m), 409, code).await;
    let found = a.post(&clerk, Q, candidates(&m)).await;
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    let c = &found["items"][0];
    assert_eq!(c["patient_id"], p["id"]);
    assert_eq!(c["patient_code"], p["code"]);
    assert_eq!(c["full_name"], "Doi Chieu GIA");
    assert_eq!(c["birth_date"], "2000-02-29");
    assert_eq!(c["phone_masked"], "***123");
    assert_eq!(c["linkable"], true);
    assert!(!found.to_string().contains("0000000123"));
    assert!(c.get("phone").is_none() && c.get("allergy").is_none());
    untouched(&a).await;

    let key = random();
    let bound = a.send(&clerk, "POST", W, &key, link(&m, &p), 200).await;
    assert_eq!(bound["id"], m["id"]);
    assert_eq!(bound["batch_id"], m["batch_id"]);
    assert_eq!(bound["patient_id"], p["id"]);
    assert_eq!(bound["patient_code"], p["code"]);
    let replay = a.send(&clerk, "POST", W, &key, link(&m, &p), 200).await;
    assert_eq!(replay, bound);
    let query = json!({"action":"members","batch_id":m["batch_id"],"status":"pending"});
    let page = a.post(&clerk, Q, query).await;
    let row = &page["items"][0];
    assert_eq!(row["patient_code"], p["code"]);
    assert_eq!(row["patient_id"], p["id"]);
    assert!(row["visit_id"].is_null());
    a.check("SELECT NOT EXISTS(SELECT FROM v2.visits)").await;

    let key = random();
    let visit = a.send(&clerk, "POST", W, &key, admit(&m), 200).await;
    assert_eq!(visit["patient_id"], p["id"]);
    assert_eq!(visit["batch_id"], m["batch_id"]);
    let replay = a.send(&clerk, "POST", W, &key, admit(&m), 200).await;
    assert_eq!(replay, visit);
    denied(&a, &clerk, W, admit(&m), 409, "GROUP_STATE").await;
    let q = json!({"action":"record","member_id":m["id"],"visit_id":visit["visit_id"]});
    let record = a.post(&clerk, Q, q).await;
    assert_eq!(record["patient_code"], p["code"]);
    assert_eq!(record["batch_id"], m["batch_id"]);
    assert_eq!(record["status"], "admitted");
    let sql = "SELECT (SELECT count(*)=1 FROM v2.patients) AND (SELECT count(*)=1 FROM v2.visits)
             AND (SELECT count(*)=1 FROM v2.ksk_events WHERE action='ksk.admit')
             AND (SELECT count(*)=1 FROM v2.audit_log WHERE action='ksk.link_patient')
             AND (SELECT count(*)=1 FROM v2.request_receipts WHERE operation='ksk.link_patient')";
    a.check(sql).await;
    let sql = "SELECT count(*)=1 AND bool_and(e.actor_id=r.user_id AND e.occurred_at IS NOT NULL
              AND e.entity_id=m.id AND (e.details->>'batch_id')::bigint=m.batch_id
              AND (e.details->>'patient_id')::bigint=m.patient_id AND e.details->>'patient_code'=p.code
              AND e.details->'previous_patient_id'='null'::jsonb AND e.details->>'status'='pending'
              AND NOT (e.details ?| ARRAY['phone','full_name','birth_date','phone_masked']))
             FROM v2.ksk_events e JOIN v2.ksk_members m ON m.id=e.entity_id
             JOIN v2.patients p ON p.id=m.patient_id CROSS JOIN v2.user_roles r
             WHERE e.action='ksk.link_patient' AND r.role_code='ksk'";
    a.check(sql).await;
    let tamper = "DELETE FROM v2.ksk_events WHERE action='ksk.link_patient'";
    assert!(a.db.execute(tamper, &[]).await.is_err());
}

#[tokio::test]
async fn k25_link_rejects_nonoperators_missing_selection_or_confirmation_and_changed_identity() {
    let a = App::start().await;
    let clerk = a.actor("ksk").await;
    let receptionist = a.actor("reception").await;
    let m = pending(&a, &clerk, "2000-02-29").await;
    let p = patient(&a, &receptionist).await;
    for role in ["reception", "cashier", "doctor", "pharmacy", "admin"] {
        let u = a.actor(role).await;
        a.send(&u, "POST", Q, "", candidates(&m), 403).await;
        a.send(&u, "POST", W, &random(), link(&m, &p), 403).await;
    }
    let found = a.post(&clerk, Q, candidates(&m)).await;
    assert_eq!(found["items"][0]["patient_id"], p["id"]);
    // Dismissing the candidate dialog only ran a read.
    untouched(&a).await;
    for field in ["patient_id", "confirmed"] {
        let mut bad = link(&m, &p);
        bad.as_object_mut().unwrap().remove(field);
        a.send(&clerk, "POST", W, &random(), bad, 422).await;
    }
    let mut bad = link(&m, &p);
    bad["confirmed"] = json!(false);
    a.send(&clerk, "POST", W, &random(), bad, 422).await;
    untouched(&a).await;
    // Revalidate on commit: an old selection is not proof of identity.
    let edit = json!({"id":p["id"],"version":p["version"],"patient":{"full_name":"Tên khác GIẢ"}});
    a.send(&receptionist, "PATCH", "patients", "", edit, 200)
        .await;
    a.send(&clerk, "POST", W, &random(), link(&m, &p), 409)
        .await;
    let after = a.post(&clerk, Q, candidates(&m)).await;
    assert_eq!(after["items"], json!([]));
    untouched(&a).await;
}

#[tokio::test]
async fn k25_multiple_matches_never_auto_link_and_concurrent_choices_do_not_overwrite() {
    let a = App::start().await;
    let clerk = a.actor("ksk").await;
    let manager = a.actor("manager").await;
    let receptionist = a.actor("reception").await;
    let m = pending(&a, &clerk, "").await;
    let p = patient(&a, &receptionist).await;
    let body = json!({"full_name":"Đối Chiếu Giả","birth_date":"1999-03-01"});
    let other = a.post(&receptionist, "patients", body).await;
    let list = a.post(&manager, Q, candidates(&m)).await;
    let candidates = list["items"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    for person in [&p, &other] {
        let matched = |c: &Value| c["patient_id"] == person["id"] && c["linkable"] == true;
        assert!(candidates.iter().any(matched));
    }
    let code = "GROUP_PATIENT_MATCH_REQUIRED";
    denied(&a, &clerk, W, admit(&m), 409, code).await;
    untouched(&a).await;
    let (key1, key2) = (random(), random());
    let (x, y) = tokio::join!(
        call(&a.router, &clerk, "POST", W, &key1, link(&m, &p)),
        call(&a.router, &manager, "POST", W, &key2, link(&m, &other))
    );
    let (won, lost, chosen, rejected) = if x.0 == 200 {
        (x, y, p, other)
    } else {
        (y, x, other, p)
    };
    assert_eq!((won.0, lost.0), (200, 409));
    assert_eq!(won.1["patient_id"], chosen["id"]);
    assert!(!lost.1["message"].as_str().unwrap().is_ascii());
    let retry = link(&m, &rejected);
    a.send(&manager, "POST", W, &random(), retry, 409).await;
    let query = json!({"action":"members","batch_id":m["batch_id"]});
    let page = a.post(&clerk, Q, query).await;
    assert_eq!(page["items"][0]["patient_id"], chosen["id"]);
    assert!(page["items"][0]["visit_id"].is_null());
    let visit = a.post(&clerk, W, admit(&m)).await;
    assert_eq!(visit["patient_id"], chosen["id"]);
    let sql = "SELECT (SELECT count(*)=2 FROM v2.patients) AND (SELECT count(*)=1 FROM v2.visits)
             AND (SELECT count(*)=1 FROM v2.ksk_events WHERE action='ksk.link_patient')
             AND (SELECT count(*)=1 FROM v2.audit_log WHERE action='ksk.link_patient')";
    a.check(sql).await;
}
