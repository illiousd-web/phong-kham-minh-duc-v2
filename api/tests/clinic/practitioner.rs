//! K17 administrative metadata, all data synthetic.
use super::*;

#[tokio::test]
async fn k17_practitioner_requires_admin_preserves_history_and_does_not_grant_roles() {
    let a = App::start().await;
    let admin = a.actor("admin").await;
    let doctor = a.actor("doctor").await;
    let reception = a.actor("reception").await;
    let id: i64 =
        a.db.query_one(
            "SELECT user_id FROM v2.user_roles WHERE role_code='doctor'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let url = format!("users/practitioner?user_id={id}");
    for user in [&doctor, &reception] {
        a.send(user, "GET", &url, "", Value::Null, 403).await;
        a.send(
            user,
            "PATCH",
            "users/practitioner",
            "",
            json!({"user_id":id,"version":0,"scopes":["Xét nghiệm"]}),
            403,
        )
        .await;
    }
    let start = a.get(&admin, &url).await;
    assert_eq!(start["version"], 0);
    assert_eq!(start["allowed_scopes"].as_array().unwrap().len(), 10);
    let first = a.send(&admin, "PATCH","users/practitioner","",json!({
        "user_id":id,"version":0,"print_name":"Bác sĩ Mẫu K17","professional_title":"BS giả",
        "license_number":"GIAY-PHEP-GIA-K17","scopes":["Xét nghiệm","Nội","Nội"]
    }),200).await;
    assert_eq!(first["scopes"], json!(["Nội", "Xét nghiệm"]));
    a.send(
        &admin,
        "PATCH",
        "users/practitioner",
        "",
        json!({
            "user_id":id,"version":0,"print_name":null
        }),
        409,
    )
    .await;
    let bad = a
        .send(
            &admin,
            "PATCH",
            "users/practitioner",
            "",
            json!({
                "user_id":id,"version":1,"scopes":["ADMIN"]
            }),
            422,
        )
        .await;
    assert_eq!(bad["field"], "scopes");
    let next = a
        .send(
            &admin,
            "PATCH",
            "users/practitioner",
            "",
            json!({
                "user_id":id,"version":1,"license_number":null
            }),
            200,
        )
        .await;
    assert_eq!(next["version"], 2);
    assert_eq!(next["print_name"], "Bác sĩ Mẫu K17");
    assert!(next["license_number"].is_null());
    a.check(
        "SELECT (SELECT count(*) FROM v2.practitioner_profiles)=2 AND
       (SELECT count(*) FROM v2.audit_log WHERE action='practitioner.update')=2 AND
       NOT EXISTS(SELECT FROM v2.audit_log a WHERE a::text LIKE '%GIAY-PHEP-GIA-K17%')",
    )
    .await;
    assert!(
        a.db.execute("DELETE FROM v2.practitioner_profiles", &[])
            .await
            .is_err()
    );
    let current = a.get(&doctor, "session").await;
    assert_eq!(current["roles"], json!(["doctor"]));
}
