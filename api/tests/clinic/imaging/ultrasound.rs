//! KN1. Synthetic service, template, actors and one fake pixel only.
use super::*;
use std::time::Duration;

const SETTINGS: &str = "imaging/ultrasound-settings";
const PREVIEW: &str = "printing/preview?kind=imaging&id=1";
const MIGRATION: &str = include_str!("../../../../store/migrations/024_kn1_imaging.sql");

fn flag(version: i64, enabled: bool) -> Value {
    json!({"expected_version":version,"enabled":enabled})
}

async fn pending(modality: &str) -> (App, String, String, String, Value) {
    let (a, m, _, d, t) = fixture().await;
    perform(&a, &d, 1).await;
    catalogs::seed(
        &a,
        &m,
        "import-imaging",
        &CSV.replace(",imaging,", &format!(",{modality},")),
    )
    .await;
    let image = a.post(&d, UPLOAD, upload(1)).await;
    let detail = a.get(&d, ORDER).await;
    assert_eq!(detail["modality"], modality);
    assert_eq!(
        a.get(&t, "imaging/orders").await["items"][0]["modality"],
        modality
    );
    let mut report = draft(Value::Null, Value::Null, json!([image["id"]]), true);
    report["expected_template_id"] = detail["templates"][0]["import_id"].clone();
    let id = a.post(&d, SAVE, report).await["id"].clone();
    (a, m, d, t, id)
}

#[tokio::test]
async fn self_approval_default_on_audited_once_original_and_reprint_keep_label_after_disable() {
    let (a, m, d, t, id) = pending("ultrasound").await;
    a.db.batch_execute(
        "INSERT INTO v2.clinic_profile(version,name,reason,actor_id)
         VALUES(1,'Phòng khám Minh Đức · Dữ liệu GIẢ KN1','Kiểm thử GIẢ',1)",
    )
    .await
    .unwrap();
    assert_eq!(
        a.get(&m, SETTINGS).await,
        json!({"enabled":true,"version":1})
    );
    assert_eq!(
        a.get(&t, ORDER).await["ultrasound_self_approval_enabled"],
        true
    );
    let key = random();
    for _ in 0..2 {
        a.send(&d, "POST", APPROVE, &key, approve(id.clone()), 200)
            .await;
    }
    a.check("SELECT count(*)=1 FROM v2.audit_log l JOIN v2.imaging_approvals p
        ON p.approved_by=l.actor_id AND p.entered_by=l.actor_id
        WHERE l.action='imaging.self_approve' AND l.occurred_at IS NOT NULL
         AND l.visit_id=1 AND l.ultrasound_event @> '{\"enabled\":true,\"version\":1,\"order_id\":1}'
         AND l.ultrasound_event->>'version_id'=p.version_id::text").await;
    let preview = a.get(&d, PREVIEW).await;
    assert!(printing::text_from_pdf(&preview).contains("TỰ DUYỆT"));
    let first = a
        .post(
            &d,
            "printing/issue",
            printing::issue("imaging", 1, &preview),
        )
        .await;
    assert!(printing::text_from_pdf(&first).contains("TỰ DUYỆT"));
    printing::save_evidence(&first, "KN1-sieu-am-GIA-tu-duyet-A4");
    a.post(&m, SETTINGS, flag(1, false)).await;
    let detail = a.get(&d, ORDER).await;
    assert_eq!(detail["ultrasound_self_approval_enabled"], false);
    let snap = &detail["official"]["snapshot"];
    assert_eq!(snap["self_approved"], true);
    assert_eq!(snap["ultrasound_self_approval_enabled"], true);
    assert_eq!(snap["modality"], "ultrasound");
    let preview = a.get(&d, PREVIEW).await;
    let second = a
        .post(
            &d,
            "printing/issue",
            printing::issue("imaging", 1, &preview),
        )
        .await;
    let text = printing::text_from_pdf(&second);
    assert!(text.contains("BẢN IN LẠI") && text.contains("TỰ DUYỆT"));
    printing::save_evidence(&second, "KN1-sieu-am-GIA-tu-duyet-in-lai-A4");

    let cancelled = a
        .send(
            &m,
            "PATCH",
            "visits",
            "",
            json!({"visit_id":1,"version":3,"status":"cancelled","reason":"Hủy lượt GIẢ KN1"}),
            200,
        )
        .await;
    assert_eq!(cancelled["status"], "cancelled");
    for paper in ["A4", "A5", "F4"] {
        let preview = a.get(&d, &format!("{PREVIEW}&paper={paper}")).await;
        let mut request = printing::issue("imaging", 1, &preview);
        request["paper"] = json!(paper);
        let reprint = a.post(&d, "printing/issue", request).await;
        assert_eq!(reprint["paper"], paper);
        for (reply, mark) in [(&preview, "XEM TRƯỚC"), (&reprint, "BẢN IN LẠI")] {
            let text = printing::text_from_pdf(reply);
            for label in [mark, "LƯỢT ĐÃ HỦY", "TỰ DUYỆT", "Kết luận GIẢ"] {
                assert!(text.contains(label), "{paper}: {text}");
            }
        }
        printing::save_evidence(&reprint, &format!("KN1-sieu-am-GIA-ba-nhan-{paper}"));
    }
}

#[tokio::test]
async fn manager_only_idempotent_switch_and_migration_preserve_off_independent_approval_unmarked() {
    let (a, m, d, t, id) = pending("ultrasound").await;
    for user in [&d, &t, &a.actor("admin").await] {
        a.send(user, "GET", SETTINGS, "", Value::Null, 403).await;
        refused(&a, user, SETTINGS, flag(1, false), 403, "FORBIDDEN").await;
    }
    let key = random();
    for _ in 0..2 {
        assert_eq!(
            a.send(&m, "POST", SETTINGS, &key, flag(1, false), 200)
                .await,
            json!({"enabled":false,"version":2})
        );
    }
    a.post(&m, SETTINGS, flag(2, false)).await;
    refused(&a, &m, SETTINGS, flag(1, true), 409, "STALE_VERSION").await;
    a.db.batch_execute(MIGRATION).await.unwrap();
    assert_eq!(
        a.get(&m, SETTINGS).await,
        json!({"enabled":false,"version":2})
    );
    refused(
        &a,
        &d,
        APPROVE,
        approve(id.clone()),
        403,
        "IMAGING_SELF_APPROVAL",
    )
    .await;
    let peer = a.actor("doctor").await;
    a.post(&peer, APPROVE, approve(id)).await;
    assert!(
        a.get(&d, ORDER).await["official"]["snapshot"]
            .get("self_approved")
            .is_none()
    );
    a.post(&m, SETTINGS, flag(2, true)).await;
    assert!(!printing::text_from_pdf(&a.get(&d, PREVIEW).await).contains("TỰ DUYỆT"));
    a.check(
        "SELECT count(*)=2 AND bool_and(actor_id IS NOT NULL AND occurred_at IS NOT NULL)
        AND jsonb_agg(ultrasound_event ORDER BY id)='[
          {\"before\":true,\"enabled\":false,\"version\":2},
          {\"before\":false,\"enabled\":true,\"version\":3}]'::jsonb
        FROM v2.audit_log WHERE action IN ('imaging.settings','imaging.self_approve')",
    )
    .await;
}

#[tokio::test]
async fn technician_and_earlier_contributor_cannot_bypass_independent_review() {
    let (a, m, d, t, id) = pending("ultrasound").await;
    let img = a.get(&t, ORDER).await["pending"]["image_ids"].clone();
    let replacement = a.post(&t, SAVE, draft(id, Value::Null, img, true)).await["id"].clone();
    refused(
        &a,
        &t,
        APPROVE,
        approve(replacement.clone()),
        403,
        "FORBIDDEN",
    )
    .await;
    refused(
        &a,
        &m,
        APPROVE,
        approve(replacement.clone()),
        403,
        "FORBIDDEN",
    )
    .await;
    refused(
        &a,
        &d,
        APPROVE,
        approve(replacement.clone()),
        403,
        "IMAGING_SELF_APPROVAL",
    )
    .await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.imaging_approvals) AND NOT EXISTS(SELECT FROM v2.audit_log WHERE ultrasound_event IS NOT NULL)").await;
    a.post(&a.actor("doctor").await, APPROVE, approve(replacement))
        .await;
}

#[tokio::test]
async fn non_ultrasound_case_cannot_be_promoted_by_new_import_or_forged_request() {
    let (a, m, d, _, id) = pending("ecg").await;
    catalogs::seed(
        &a,
        &m,
        "import-imaging",
        &CSV.replace(",imaging,", ",ultrasound,"),
    )
    .await;
    let detail = a.get(&d, ORDER).await;
    assert_eq!(detail["modality"], "ecg");
    let mut forged = approve(id.clone());
    forged["self_approved"] = json!(true);
    a.send(&d, "POST", APPROVE, &random(), forged, 400).await;
    refused(&a, &d, APPROVE, approve(id), 403, "IMAGING_SELF_APPROVAL").await;
    a.check("SELECT NOT EXISTS(SELECT FROM v2.imaging_approvals)")
        .await;
}

#[tokio::test]
async fn self_approval_waits_for_in_flight_disable_and_observes_committed_value() {
    use store::auth::{Permission, Session};
    use store::clinic::{Creation, imaging::Command};
    let (a, m, d, _, id) = pending("ultrasound").await;
    let mut db = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let switch = Session::begin(&mut db, &m, Permission::ProfileManage)
        .await
        .unwrap();
    switch
        .create_record(
            &random(),
            Creation::Imaging(Command::Settings(
                serde_json::from_value(flag(1, false)).unwrap(),
            )),
        )
        .await
        .unwrap();
    let router = a.router.clone();
    let mut approval =
        tokio::spawn(
            async move { call(&router, &d, "POST", APPROVE, &random(), approve(id)).await },
        );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                response=&mut approval => panic!("did not wait for the switch: {response:?}"),
                row=a.db.query_one("SELECT EXISTS(SELECT FROM pg_stat_activity
                    WHERE datname=current_database() AND state='active' AND wait_event_type='Lock'
                     AND query LIKE '%FOR SHARE OF cfg%')",&[]) => {
                    if row.unwrap().get::<_,bool>(0) { break; }
                }
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    switch.commit().await.unwrap();
    let (status, err) = approval.await.unwrap();
    assert_eq!(status, 403);
    assert_eq!(err["code"], "IMAGING_SELF_APPROVAL");
    a.check("SELECT NOT EXISTS(SELECT FROM v2.imaging_approvals)")
        .await;
}
