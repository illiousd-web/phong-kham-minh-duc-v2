use super::*;
use store::auth::{Permission, Session};

async fn waiting(a: &App, reception: &str, tag: &str) -> i64 {
    let p = a
        .post(
            reception,
            "patients",
            json!({"full_name":format!("Hồ sơ giả {tag}")}),
        )
        .await;
    let v = a
        .post(reception, "visits", json!({"patient_id":p["id"]}))
        .await;
    let id = v["id"].as_i64().unwrap();
    a.post(reception, "queue", json!({"visit_id":id,"version":1}))
        .await;
    id
}

fn progress(id: i64, version: i64, state: &str) -> Value {
    json!({"visit_id":id,"version":version,"status":state})
}

fn cancel(id: i64, version: i64, reason: Option<&str>) -> Value {
    json!({"visit_id":id,"version":version,"status":"cancelled","reason":reason})
}

fn transfer(id: i64, version: i64, recipient: i64, reason: Option<&str>) -> Value {
    json!({"visit_id":id,"version":version,"doctor_id":recipient,"reason":reason})
}

#[tokio::test]
async fn visit_and_exam_role_matrix() {
    let mut a = App::start().await;
    let admin = a.actor("admin").await;
    let d = a.actor("doctor").await;
    let other = a.actor("doctor").await;
    let third = a.actor("doctor").await;
    let manager = a.actor("manager").await;
    let reception = a.actor("reception").await;
    let nurse = a.actor("nurse").await;
    let d_id = a.get(&d, "session").await["id"].as_i64().unwrap();
    let other_id = a.get(&other, "session").await["id"].as_i64().unwrap();
    let third_id = a.get(&third, "session").await["id"].as_i64().unwrap();
    let manager_id = a.get(&manager, "session").await["id"].as_i64().unwrap();
    let s = Session::begin(&mut a.db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_icd("code,name,parent\nFAKE01,Mã giả lập,\n".as_bytes())
        .await
        .unwrap();
    s.commit().await.unwrap();

    let k3 = waiting(&a, &reception, "hoan tat khong nhap").await;
    let begin = progress(k3, 2, "in_progress");
    for who in [&reception, &manager, &admin, &nurse] {
        a.send(who, "PATCH", "queue", "", begin.clone(), 403).await;
    }
    assert_eq!(
        a.send(&d, "PATCH", "queue", "", begin, 200).await["doctor_id"],
        d_id
    );
    let end = progress(k3, 3, "completed");
    for who in [&other, &manager, &reception, &admin, &nurse] {
        a.send(who, "PATCH", "queue", "", end.clone(), 403).await; // BLOCK-01
    }
    assert_eq!(a.get(&d, &format!("visits?id={k3}")).await["version"], 3);
    a.send(&d, "PATCH", "queue", "", end, 200).await;
    for who in [&d, &manager, &reception] {
        a.send(who, "PATCH", "visits", "", cancel(k3, 4, Some("Mẫu")), 409)
            .await;
    }
    for who in [&d, &manager] {
        a.send(
            who,
            "POST",
            "visits/transfer",
            "",
            transfer(k3, 4, other_id, Some("Mẫu")),
            409,
        )
        .await;
    }

    let pending = waiting(&a, &reception, "huy co nhap").await;
    a.send(
        &d,
        "PATCH",
        "queue",
        "",
        progress(pending, 2, "in_progress"),
        200,
    )
    .await;
    let save = json!({"visit_id":pending,"version":0,"content":{"primary":"FAKE01"}});
    for who in [&other, &manager, &reception, &admin, &nurse] {
        a.send(who, "PATCH", "exams", "", save.clone(), 403).await;
    }
    a.send(&d, "PATCH", "exams", "", save, 200).await;
    for who in [&other, &reception, &admin, &nurse] {
        a.send(
            who,
            "PATCH",
            "visits",
            "",
            cancel(pending, 3, Some("Mẫu")),
            403,
        )
        .await; // BLOCK-02
    }
    for who in [&d, &manager] {
        for reason in [None, Some(" \u{200b} ")] {
            let reply = a
                .send(who, "PATCH", "visits", "", cancel(pending, 3, reason), 422)
                .await;
            assert_eq!(reply["code"], "CANCEL_REASON");
        }
    }
    assert_eq!(
        a.get(&d, &format!("visits?id={pending}")).await["version"],
        3
    );
    a.send(
        &manager,
        "PATCH",
        "visits",
        "",
        cancel(pending, 3, Some("Mẫu quản lý")),
        200,
    )
    .await;
    // Cancellation preserves the draft on disk, but cannot grant a live
    // read of the patient's current K17 administrative data.
    let draft =
        a.db.query_one(
            "SELECT version FROM v2.exam_drafts WHERE visit_id=$1",
            &[&pending],
        )
        .await
        .unwrap();
    assert_eq!(draft.get::<_, i64>(0), 1);
    assert_eq!(
        a.send(
            &d,
            "GET",
            &format!("exams?visit_id={pending}"),
            "",
            Value::Null,
            403
        )
        .await["code"],
        "FORBIDDEN"
    );
    a.send(
        &d,
        "PATCH",
        "exams",
        "",
        json!({"visit_id":pending,"version":1,"content":{}}),
        409,
    )
    .await;
    assert_eq!(
        a.db.query_one(
            "SELECT cancel_role FROM v2.audit_log WHERE visit_id=$1 AND action='visit.cancel'",
            &[&pending]
        )
        .await
        .unwrap()
        .get::<_, String>(0),
        "manager"
    );

    let handoff = waiting(&a, &reception, "ban giao").await;
    for who in [&d, &reception, &admin, &nurse] {
        a.send(
            who,
            "POST",
            "visits/transfer",
            "",
            transfer(handoff, 2, other_id, Some("Mẫu")),
            403,
        )
        .await;
    }
    for why in [None, Some(" \u{200b} ")] {
        let response = a
            .send(
                &manager,
                "POST",
                "visits/transfer",
                "",
                transfer(handoff, 2, other_id, why),
                422,
            )
            .await;
        assert_eq!(response["field"], "reason");
    }
    let response = a
        .send(
            &manager,
            "POST",
            "visits/transfer",
            "",
            transfer(handoff, 2, manager_id, Some("Mẫu")),
            400,
        )
        .await;
    assert_eq!(response["field"], "doctor_id");
    let moved = a
        .post(
            &manager,
            "visits/transfer",
            transfer(handoff, 2, d_id, Some(" Phân công mẫu ")),
        )
        .await;
    assert_eq!(moved["doctor_id"], d_id);
    assert_eq!(moved["version"], 3);
    a.send(
        &other,
        "PATCH",
        "queue",
        "",
        progress(handoff, 3, "in_progress"),
        403,
    )
    .await;
    a.send(
        &d,
        "PATCH",
        "queue",
        "",
        progress(handoff, 3, "in_progress"),
        200,
    )
    .await;
    a.send(
        &d,
        "PATCH",
        "exams",
        "",
        json!({"visit_id":handoff,"version":0,"content":{"primary":"FAKE01"}}),
        200,
    )
    .await;
    for who in [&other, &reception, &admin, &nurse] {
        a.send(
            who,
            "POST",
            "visits/transfer",
            "",
            transfer(handoff, 4, third_id, Some("Mẫu")),
            403,
        )
        .await;
    }
    a.send(
        &d,
        "POST",
        "visits/transfer",
        "",
        transfer(handoff, 3, other_id, Some("Mẫu")),
        409,
    )
    .await;
    for (actor, reason) in [(&d, None), (&manager, Some("  "))] {
        let response = a
            .send(
                actor,
                "POST",
                "visits/transfer",
                "",
                transfer(handoff, 4, other_id, reason),
                422,
            )
            .await;
        assert_eq!(response["field"], "reason");
    }
    let moved = a
        .post(
            &d,
            "visits/transfer",
            transfer(handoff, 4, other_id, Some(" Bàn giao mẫu ")),
        )
        .await;
    assert_eq!(moved["doctor_id"], other_id);
    let moved = a
        .post(
            &manager,
            "visits/transfer",
            transfer(handoff, 5, third_id, Some("Bàn giao quản lý")),
        )
        .await;
    assert_eq!(moved["doctor_id"], third_id);
    let change = json!({"visit_id":handoff,"version":1,"content":{"primary":"FAKE01"}});
    for who in [&d, &other, &manager, &reception] {
        a.send(who, "PATCH", "exams", "", change.clone(), 403).await;
        a.send(
            who,
            "POST",
            "exams/finish",
            &random(),
            json!({"visit_id":handoff,"version":1,"visit_version":6}),
            403,
        )
        .await;
    }
    a.send(&third, "PATCH", "exams", "", change, 200).await;
    a.post(
        &third,
        "exams/finish",
        json!({"visit_id":handoff,"version":2,"visit_version":6}),
    )
    .await;
    let correction = json!({"visit_id":handoff,"revision":1,"content":{"primary":"FAKE01","clinical":"Mẫu điều chỉnh"},"reason":"Lý do mẫu"});
    for who in [&d, &manager, &reception, &admin, &nurse] {
        a.send(
            who,
            "POST",
            "exams/corrections",
            &random(),
            correction.clone(),
            403,
        )
        .await;
    }
    assert_eq!(
        a.post(&third, "exams/corrections", correction).await["revision"],
        2
    );
    let row = a.db.query_one("SELECT count(*)=3 AND count(*) FILTER (WHERE transfer_from_id=$2 AND transfer_to_id=$3 AND transfer_reason='Bàn giao mẫu')=1 FROM v2.audit_log WHERE visit_id=$1 AND action='queue.transfer'", &[&handoff,&d_id,&other_id]).await.unwrap();
    assert!(row.get::<_, bool>(0));

    for (idx, allowed) in [&reception, &manager, &d].into_iter().enumerate() {
        let id = waiting(&a, &reception, &format!("huy cho {idx}")).await;
        let ver = if idx == 2 {
            a.post(
                &manager,
                "visits/transfer",
                transfer(id, 2, d_id, Some("Mẫu")),
            )
            .await;
            3
        } else {
            2
        };
        for who in [&other, &admin, &nurse] {
            a.send(who, "PATCH", "visits", "", cancel(id, ver, None), 403)
                .await;
        }
        a.send(
            allowed,
            "PATCH",
            "visits",
            "",
            cancel(id, ver, Some("Mẫu")),
            200,
        )
        .await;
    }

    let id = waiting(&a, &reception, "chu huy dang kham").await;
    a.send(
        &d,
        "PATCH",
        "queue",
        "",
        progress(id, 2, "in_progress"),
        200,
    )
    .await;
    a.send(
        &d,
        "PATCH",
        "visits",
        "",
        cancel(id, 3, Some("Chủ lượt hủy mẫu")),
        200,
    )
    .await;
}

#[tokio::test]
async fn transfer_rechecks_recipient_after_role_change() {
    use std::time::Duration;

    let a = App::start().await;
    let manager = a.actor("manager").await;
    let reception = a.actor("reception").await;
    let doctor = a.actor("doctor").await;
    let doctor_id = a.get(&doctor, "session").await["id"].as_i64().unwrap();
    let id = waiting(&a, &reception, "đồng thời bàn giao").await;

    let mut account_db = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let account = account_db.transaction().await.unwrap();
    let locker: i32 = account
        .query_one(
            "SELECT pg_backend_pid() FROM v2.users WHERE id=$1 FOR UPDATE",
            &[&doctor_id],
        )
        .await
        .unwrap()
        .get(0);
    account
        .execute(
            "DELETE FROM v2.user_roles WHERE user_id=$1 AND role_code='doctor'",
            &[&doctor_id],
        )
        .await
        .unwrap();
    let router = a.router.clone();
    let handoff = tokio::spawn(async move {
        call(
            &router,
            &manager,
            "POST",
            "visits/transfer",
            "",
            transfer(id, 2, doctor_id, Some("Bàn giao mẫu")),
        )
        .await
    });
    let wait = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let blocked: bool =
                a.db.query_one(
                    "SELECT EXISTS (SELECT FROM pg_stat_activity s
                    WHERE $1 = ANY(pg_blocking_pids(s.pid)))",
                    &[&locker],
                )
                .await
                .unwrap()
                .get(0);
            if blocked || handoff.is_finished() {
                break blocked;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    account.commit().await.unwrap();
    assert!(wait.unwrap(), "handoff must wait for the recipient lock");
    let (status, error) = tokio::time::timeout(Duration::from_secs(10), handoff)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status, 400);
    assert_eq!(error["field"], "doctor_id");
    let visit = a.get(&reception, &format!("visits?id={id}")).await;
    assert_eq!(visit["version"], 2);
    assert!(visit["doctor_id"].is_null());
    a.check("SELECT NOT EXISTS (SELECT FROM v2.audit_log WHERE action='queue.transfer')")
        .await;
}

#[tokio::test]
async fn k6_not_owner_error_on_each_owner_checked_write() {
    let a = App::start().await;
    let reception = a.actor("reception").await;
    let manager = a.actor("manager").await;
    let doctor = a.actor("doctor").await;
    let other = a.actor("doctor").await;
    let doctor_id = a.get(&doctor, "session").await["id"].as_i64().unwrap();
    let other_id = a.get(&other, "session").await["id"].as_i64().unwrap();
    let id = waiting(&a, &reception, "kiểm tra chủ lượt").await;
    a.post(
        &manager,
        "visits/transfer",
        transfer(id, 2, doctor_id, Some("Phân công mẫu")),
    )
    .await;

    let check = |reply: Value| {
        assert_eq!(reply["status"], 403);
        assert_eq!(reply["code"], "khong_phai_chu_luot");
        assert!(!reply["message"].as_str().unwrap().is_empty());
        assert_eq!(reply.as_object().unwrap().len(), 3);
    };
    let start = progress(id, 3, "in_progress");
    check(
        a.send(&other, "PATCH", "queue", "", start.clone(), 403)
            .await,
    );
    a.send(&doctor, "PATCH", "queue", "", start, 200).await;
    let end = progress(id, 4, "completed");
    check(a.send(&other, "PATCH", "queue", "", end.clone(), 403).await);
    check(
        a.send(
            &other,
            "PATCH",
            "exams",
            "",
            json!({"visit_id":id,"version":0,"content":{}}),
            403,
        )
        .await,
    );
    check(
        a.send(
            &other,
            "POST",
            "exams/finish",
            &random(),
            json!({"visit_id":id,"version":1,"visit_version":4}),
            403,
        )
        .await,
    );
    check(
        a.send(
            &other,
            "PATCH",
            "visits",
            "",
            cancel(id, 4, Some("Mẫu")),
            403,
        )
        .await,
    );
    check(
        a.send(
            &other,
            "POST",
            "visits/transfer",
            "",
            transfer(id, 4, other_id, Some("Mẫu")),
            403,
        )
        .await,
    );
    // All denied writes must leave the current version intact for its owner.
    a.send(&doctor, "PATCH", "queue", "", end, 200).await;
    check(
        a.send(
            &other,
            "POST",
            "exams/corrections",
            &random(),
            json!({"visit_id":id,"revision":1,"content":{},"reason":"Mẫu"}),
            403,
        )
        .await,
    );
}

#[tokio::test]
async fn k6_reasons_required_for_waiting_and_in_progress() {
    let a = App::start().await;
    let reception = a.actor("reception").await;
    let manager = a.actor("manager").await;
    let doctor = a.actor("doctor").await;
    let recipient = a.actor("doctor").await;
    let recipient_id = a.get(&recipient, "session").await["id"].as_i64().unwrap();
    for started in [false, true] {
        let id = waiting(&a, &reception, "thử lý do").await;
        let version = if started {
            a.send(
                &doctor,
                "PATCH",
                "queue",
                "",
                progress(id, 2, "in_progress"),
                200,
            )
            .await;
            3
        } else {
            2
        };
        for (method, path, request, expected) in [
            (
                "PATCH",
                "visits",
                cancel(id, version, None),
                "CANCEL_REASON",
            ),
            (
                "POST",
                "visits/transfer",
                transfer(id, version, recipient_id, None),
                "INVALID_FIELD",
            ),
        ] {
            for reason in [
                None,
                Some(Value::Null),
                Some(json!("")),
                Some(json!("  \t ")),
                Some(json!("\u{200b}\u{a0}")),
            ] {
                let mut body = request.clone();
                if let Some(value) = reason {
                    body["reason"] = value;
                } else {
                    body.as_object_mut().unwrap().remove("reason");
                }
                let reply = a.send(&manager, method, path, "", body, 422).await;
                assert_eq!(reply["status"], 422);
                assert_eq!(reply["code"], expected);
                if method == "POST" {
                    assert_eq!(reply["field"], "reason");
                }
            }
            for invalid in ["x".repeat(501), "a\0b".to_owned()] {
                let mut body = request.clone();
                body["reason"] = json!(invalid);
                a.send(&manager, method, path, "", body, 400).await;
            }
        }
        let moved = a
            .post(
                &manager,
                "visits/transfer",
                transfer(id, version, recipient_id, Some("Lý do mẫu")),
            )
            .await;
        assert_eq!(moved["doctor_id"], recipient_id);
        let cancelled = a
            .send(
                &recipient,
                "PATCH",
                "visits",
                "",
                cancel(id, version + 1, Some("Hủy mẫu")),
                200,
            )
            .await;
        assert_eq!(cancelled["status"], "cancelled");
    }
    a.check(
        "SELECT count(*)=4 FROM v2.audit_log WHERE action IN ('queue.transfer','visit.cancel')",
    )
    .await;
}

#[tokio::test]
async fn k6_manager_queue_visibility_does_not_grant_other_permissions() {
    let a = App::start().await;
    let reception = a.actor("reception").await;
    let manager = a.actor("manager").await;
    let id = waiting(&a, &reception, "giới hạn quyền quản lý").await;
    let queue = a.get(&manager, "queue").await;
    let item = &queue["items"][0];
    assert_eq!(item["id"], id);
    assert!(item.get("allergy").is_none());
    for (method, path, data) in [
        ("GET", "patients?id=1", Value::Null),
        ("GET", "patients/allergies?patient_id=1", Value::Null),
        ("POST", "patients/search", json!({"q":""})),
        ("GET", "visits?id=1", Value::Null),
        ("POST", "visits", json!({"patient_id":1})),
        ("POST", "queue", json!({"visit_id":id,"version":2})),
        ("PATCH", "queue", progress(id, 2, "in_progress")),
        (
            "PATCH",
            "exams",
            json!({"visit_id":id,"version":0,"content":{}}),
        ),
    ] {
        let denied = a.send(&manager, method, path, &random(), data, 403).await;
        assert_eq!(denied["code"], "FORBIDDEN");
    }
    assert_eq!(
        a.get(&manager, "queue").await["items"][0]["status"],
        "waiting"
    );
}
