//! K22 through the real router on disposable PostgreSQL, synthetic records only.
use super::*;

async fn clock(a: &App, timestamp: &str) {
    // Only string literals in the test below; never interpolate application input.
    a.db.batch_execute(&format!(
        "CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz
         LANGUAGE sql STABLE AS $$ SELECT TIMESTAMPTZ '{timestamp}' $$"
    ))
    .await
    .unwrap();
}

async fn patient(a: &App, actor: &str, name: &str) -> Value {
    a.post(actor, "patients", json!({"full_name": name})).await
}

fn appointment(patient: &Value, at: &str) -> Value {
    json!({
        "patient_id":patient["id"], "scheduled_at":at,
        "reason":"Tái khám GIẢ", "preparation":"Chuẩn bị GIẢ"
    })
}

fn uri(p: &Value, suffix: &str) -> String {
    format!("appointments/{}{suffix}", p["id"])
}

#[tokio::test]
async fn k22_appointment_vn_midnight_search_paging_and_optional_visit() {
    let a = App::start().await;
    clock(&a, "2032-02-27 08:00:00+07").await;
    let r = a.actor("reception").await;
    let m = a.actor("manager").await;
    let p = patient(&a, &r, "Đỗ Giả A").await;
    let other = patient(&a, &r, "Mẫu Giả B").await;
    let visit = a.post(&r, "visits", json!({"patient_id":p["id"]})).await;
    let mut linked = appointment(&p, "2032-02-28T16:59:59Z");
    linked["visit_id"] = visit["id"].clone();
    let before = a.post(&r, "appointments", linked.clone()).await;
    let midnight = a
        .post(&m, "appointments", appointment(&p, "2032-02-28T17:00:00Z"))
        .await;
    let unrelated = a
        .post(
            &m,
            "appointments",
            appointment(&other, "2032-02-29T12:00:00+07:00"),
        )
        .await;
    assert_eq!(before["visit_date"], "2032-02-27");
    assert_eq!(before["visit_id"], visit["id"]);
    assert!(midnight["visit_id"].is_null());
    assert_eq!(
        a.get(&m, &uri(&before, "")).await["patient_name"],
        "Đỗ Giả A"
    );
    assert_eq!(
        a.get(&r, &uri(&before, "")).await["patient_code"],
        p["code"]
    );
    for (day, id, count) in [
        ("2032-02-28", &before["id"], 1),
        ("2032-02-29", &midnight["id"], 2),
    ] {
        let page = a
            .get(&m, &format!("appointments?from={day}&to={day}"))
            .await;
        let items = page["items"].as_array().unwrap();
        assert_eq!(items.len(), count);
        assert_eq!(&items[0]["id"], id);
    }
    for query in ["do gia", p["code"].as_str().unwrap()] {
        let filter =
            json!({"from":"2032-02-28","to":"2032-02-29","q":query,"status":"scheduled","limit":1});
        let first = a.post(&m, "appointments/search", filter.clone()).await;
        assert_eq!(first["items"][0]["id"], before["id"]);
        assert_eq!(first["next"], 1);
        let mut page_two = filter;
        page_two["offset"] = first["next"].clone();
        let next = a.post(&m, "appointments/search", page_two).await;
        assert_eq!(next["items"][0]["id"], midnight["id"]);
        assert!(next["next"].is_null());
    }
    assert_ne!(midnight["id"], unrelated["id"]);
    let by_patient = a
        .get(
            &m,
            &format!(
                "appointments?from=2032-02-29&to=2032-02-29&patient_id={}",
                p["id"]
            ),
        )
        .await;
    assert_eq!(by_patient["items"].as_array().unwrap().len(), 1);
    assert_eq!(by_patient["items"][0]["id"], midnight["id"]);
    let matches = a
        .send(
            &m,
            "POST",
            "appointments/patients",
            "",
            json!({"q":"do gia"}),
            200,
        )
        .await;
    assert_eq!(
        matches["items"],
        json!([{
            "id":p["id"],"code":p["code"],"full_name":"Đỗ Giả A"
        }])
    );
    a.send(
        &m,
        "GET",
        "appointments?from=2032-02-29&to=2032-02-28",
        "",
        Value::Null,
        422,
    )
    .await;
    let none = a
        .get(
            &m,
            "appointments?from=2032-02-29&to=2032-02-29&status=cancelled",
        )
        .await;
    assert_eq!(none["items"], json!([]));
    linked["patient_id"] = other["id"].clone();
    a.send(&r, "POST", "appointments", &random(), linked, 422)
        .await;
}

#[tokio::test]
async fn k22_appointment_states_version_idempotency_and_audit() {
    let a = App::start().await;
    clock(&a, "2032-02-28 08:00:00+07").await;
    let r = a.actor("reception").await;
    let m = a.actor("manager").await;
    let patient = patient(&a, &r, "Hồ sơ GIẢ").await;
    let key = random();
    let initial = appointment(&patient, "2032-02-29T09:00:00+07:00");
    let p = a
        .send(&r, "POST", "appointments", &key, initial.clone(), 200)
        .await;
    let retry = a
        .send(&r, "POST", "appointments", &key, initial.clone(), 200)
        .await;
    assert_eq!(retry["id"], p["id"]);
    assert_eq!(p["status"], "scheduled");
    assert_eq!(p["version"], 1);
    let duplicate = a
        .send(&m, "POST", "appointments", &random(), initial.clone(), 409)
        .await;
    assert_eq!(duplicate["code"], "APPOINTMENT_DUPLICATE");
    let changed = a
        .post(
            &m,
            &uri(&p, "/reschedule"),
            json!({"version":p["version"],"scheduled_at":"2032-03-01T09:00:00+07:00"}),
        )
        .await;
    assert_eq!(changed["version"], 2);
    assert_ne!(changed["scheduled_at"], p["scheduled_at"]);
    let stale = a
        .send(
            &r,
            "POST",
            &uri(&p, "/cancel"),
            &random(),
            json!({"version":1,"reason":"Hủy GIẢ"}),
            409,
        )
        .await;
    assert_eq!(stale["code"], "STALE_VERSION");
    let invalid = a
        .send(
            &r,
            "POST",
            &uri(&p, "/status"),
            &random(),
            json!({"version":2,"status":"completed"}),
            409,
        )
        .await;
    assert_eq!(invalid["code"], "APPOINTMENT_STATE");
    a.send(
        &r,
        "POST",
        &uri(&p, "/status"),
        &random(),
        json!({"version":2,"status":"no_show"}),
        409,
    )
    .await;
    a.send(
        &r,
        "POST",
        &uri(&p, "/cancel"),
        &random(),
        json!({"version":2,"reason":" \t "}),
        422,
    )
    .await;
    let canceled = a
        .post(
            &r,
            &uri(&p, "/cancel"),
            json!({"version":2,"reason":"Hủy GIẢ"}),
        )
        .await;
    assert_eq!(canceled["status"], "cancelled");
    assert_eq!(canceled["version"], 3);
    assert_eq!(a.get(&m, &uri(&p, "")).await["status"], "cancelled");
    let again = a.post(&r, "appointments", initial).await;
    let arrived = a
        .post(
            &m,
            &uri(&again, "/status"),
            json!({"version":1,"status":"arrived"}),
        )
        .await;
    assert_eq!(arrived["status"], "arrived");
    assert_eq!(
        a.post(
            &r,
            &uri(&again, "/status"),
            json!({"version":2,"status":"completed"})
        )
        .await["status"],
        "completed"
    );
    a.send(
        &r,
        "POST",
        &uri(&again, "/reschedule"),
        &random(),
        json!({"version":3,"scheduled_at":"2032-03-05T11:00:00+07:00"}),
        409,
    )
    .await;
    let missed = a
        .post(
            &r,
            "appointments",
            appointment(&patient, "2032-02-29T11:00:00+07:00"),
        )
        .await;
    clock(&a, "2032-02-29 11:00:01+07").await;
    assert_eq!(
        a.post(
            &m,
            &uri(&missed, "/status"),
            json!({"version":1,"status":"no_show"})
        )
        .await["status"],
        "no_show"
    );
    a.send(
        &r,
        "POST",
        "appointments",
        &random(),
        appointment(&patient, "2032-02-29T11:00:00+07:00"),
        422,
    )
    .await;
    a.check("SELECT count(*)=8 AND count(actor_id)=8
             AND bool_and(cancel_reason IS NULL)
             FROM v2.audit_log WHERE action IN ('appointment.create','appointment.reschedule','appointment.cancel','appointment.status')").await;
    a.check(
        "SELECT count(*)=8 AND count(actor_id)=8
             FROM v2.appointment_events",
    )
    .await;
    let event =
        a.db.query_one(
            "SELECT old_scheduled_at = TIMESTAMPTZ '2032-02-29 09:00:00+07',
                new_scheduled_at = TIMESTAMPTZ '2032-03-01 09:00:00+07'
         FROM v2.appointment_events WHERE action='reschedule' AND appointment_id=$1",
            &[&p["id"].as_i64().unwrap()],
        )
        .await
        .unwrap();
    assert!(event.get::<_, bool>(0) && event.get::<_, bool>(1));
    let denied =
        a.db.batch_execute("UPDATE v2.appointment_events SET version=99")
            .await
            .unwrap_err();
    assert_eq!(denied.code().unwrap().code(), "42501");
}

#[tokio::test]
async fn k22_appointment_roles_check_reads_and_writes_and_concurrent_duplicate() {
    let a = App::start().await;
    clock(&a, "2032-02-28 08:00:00+07").await;
    let r = a.actor("reception").await;
    let m = a.actor("manager").await;
    let patient = patient(&a, &r, "Mẫu cạnh tranh GIẢ").await;
    let body = appointment(&patient, "2032-02-29T10:00:00+07:00");
    let (first_key, second_key) = (random(), random());
    let (first, second) = tokio::join!(
        call(
            &a.router,
            &r,
            "POST",
            "appointments",
            &first_key,
            body.clone()
        ),
        call(
            &a.router,
            &m,
            "POST",
            "appointments",
            &second_key,
            body.clone()
        )
    );
    let one = winner(first, second, "APPOINTMENT_DUPLICATE");
    for role in ["doctor", "nurse", "admin", "pharmacy", "lab_tech"] {
        let actor = a.actor(role).await;
        a.send(
            &actor,
            "GET",
            "appointments?from=2032-02-29&to=2032-02-29",
            "",
            Value::Null,
            403,
        )
        .await;
        a.send(
            &actor,
            "POST",
            "appointments/search",
            "",
            json!({"from":"2032-02-29","to":"2032-02-29"}),
            403,
        )
        .await;
        a.send(&actor, "GET", &uri(&one, ""), "", Value::Null, 403)
            .await;
        a.send(
            &actor,
            "POST",
            "appointments/patients",
            "",
            json!({"q":"gia"}),
            403,
        )
        .await;
        a.send(&actor, "POST", "appointments", &random(), body.clone(), 403)
            .await;
        a.send(
            &actor,
            "POST",
            &uri(&one, "/reschedule"),
            &random(),
            json!({"version":1,"scheduled_at":"2032-03-01T10:00:00+07:00"}),
            403,
        )
        .await;
        a.send(
            &actor,
            "POST",
            &uri(&one, "/cancel"),
            &random(),
            json!({"version":1,"reason":"Hủy GIẢ"}),
            403,
        )
        .await;
        a.send(
            &actor,
            "POST",
            &uri(&one, "/status"),
            &random(),
            json!({"version":1,"status":"arrived"}),
            403,
        )
        .await;
    }
    a.send("", "GET", &uri(&one, ""), "", Value::Null, 401)
        .await;
    a.send(&r, "GET", "appointments/9999", "", Value::Null, 404)
        .await;
    a.check("SELECT count(*)=1 FROM v2.appointments").await;
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action IN ('appointment.create','appointment.reschedule','appointment.cancel','appointment.status')").await;
}

#[tokio::test]
async fn k22_appointment_rejects_unusable_dates_and_keeps_vietnam_boundary() {
    let a = App::start().await;
    clock(&a, "1600-12-31 16:00:00+00").await;
    let r = a.actor("reception").await;
    let p = patient(&a, &r, "Bệnh nhân GIẢ kiểm ngày biên").await;
    for invalid in [
        Value::Null,
        json!("0001-01-01T00:00:00+00:00"),
        json!("1600-12-31T16:59:59Z"),
        json!("9999-12-31T17:00:00Z"),
    ] {
        let mut input = appointment(&p, "2032-01-05T18:30:00Z");
        input["scheduled_at"] = invalid;
        let error = a
            .send(&r, "POST", "appointments", &random(), input, 422)
            .await;
        assert_eq!(error["code"], "APPOINTMENT_FIELD");
        assert_eq!(error["field"], "scheduled_at");
    }
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.appointments)
        AND NOT EXISTS(SELECT FROM v2.appointment_events)",
    )
    .await;
    for (day, field) in [("0001-01-01", "from"), ("1600-12-31", "from")] {
        let error = a
            .send(
                &r,
                "GET",
                &format!("appointments?from={day}&to={day}"),
                "",
                Value::Null,
                422,
            )
            .await;
        assert_eq!(error["code"], "APPOINTMENT_FIELD");
        assert_eq!(error["field"], field);
    }
    let valid = a
        .post(
            &r,
            "appointments",
            appointment(&p, "1601-01-01T00:00:00+07:00"),
        )
        .await;
    assert_eq!(valid["scheduled_at"], "1600-12-31T17:00:00Z");
    for invalid in [Value::Null, json!("0001-01-01T00:00:00Z")] {
        let error = a
            .send(
                &r,
                "POST",
                &uri(&valid, "/reschedule"),
                &random(),
                json!({"version":1, "scheduled_at":invalid}),
                422,
            )
            .await;
        assert_eq!(error["field"], "scheduled_at");
    }
    a.check("SELECT count(*)=1 AND bool_and(version=1) FROM v2.appointment_events")
        .await;
}
// Match WinUI's default JSON encoder: each non-ASCII UTF-16 unit is
// represented by a six-byte escape, not by its original UTF-8 bytes.
async fn escaped_post(a: &App, actor: &str, path: &str, payload: Value, expected: u16) -> Value {
    use std::fmt::Write;
    let mut wire = String::new();
    for unit in payload.to_string().encode_utf16() {
        if unit < 128 {
            wire.push(unit as u8 as char);
        } else {
            write!(wire, "\\u{unit:04X}").unwrap();
        }
    }
    let size = wire.len();
    let request = Request::post(format!("/api/v2/{path}"))
        .header("authorization", format!("Bearer {actor}"))
        .header("content-type", "application/json")
        .header("idempotency-key", random())
        .body(Body::from(wire))
        .unwrap();
    let response = a.router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status().as_u16(), expected, "{path}: {size} bytes");
    assert_eq!(response.headers()["cache-control"], "no-store");
    let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn k22_appointment_escaped_vietnamese_round_trip_at_text_limits() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let p = patient(&a, &r, "Hồ sơ kiểm thử GIẢ").await;
    clock(&a, "2032-02-27 08:00:00+07").await;
    for (n, ending) in [(500, "ấ"), (499, "ệ"), (500, "e\u{302}\u{323}"), (500, "🗓")] {
        let sample = |size: usize| {
            let fill = if ending == "🗓" { "🗓" } else { "ế" };
            format!("{}{ending}", fill.repeat(size - ending.chars().count()))
        };
        let reason = sample(n);
        let prep = sample(n + 500);
        let mut data = appointment(&p, "2032-02-28T10:00:00+07:00");
        data["reason"] = json!(reason);
        data["preparation"] = json!(prep);
        let appt = escaped_post(&a, &r, "appointments", data, 200).await;
        let moved = a
            .post(
                &r,
                &uri(&appt, "/reschedule"),
                json!({"version":1, "scheduled_at":"2032-02-29T10:00:00+07:00"}),
            )
            .await;
        let cancelled = escaped_post(
            &a,
            &r,
            &uri(&appt, "/cancel"),
            json!({"version":2,"reason":reason}),
            200,
        )
        .await;
        let saved = a.get(&r, &uri(&appt, "")).await;
        for row in [&appt, &moved, &cancelled, &saved] {
            assert_eq!(row["reason"], reason);
            assert_eq!(row["preparation"], prep);
        }
        assert_eq!(saved["cancel_reason"], reason);
    }
}

#[tokio::test]
async fn k22_appointment_text_and_wire_overflow_are_vietnamese_validation_errors() {
    let a = App::start().await;
    let r = a.actor("reception").await;
    let p = patient(&a, &r, "Hồ sơ kiểm thử GIẢ").await;
    clock(&a, "2032-02-27 08:00:00+07").await;
    let mut data = appointment(&p, "2032-02-28T10:00:00+07:00");
    data["reason"] = json!("ấ".repeat(500));
    data["preparation"] = json!("ệ".repeat(1000));
    let check = |err: Value, field: &str| {
        assert_eq!(err["code"], "APPOINTMENT_FIELD");
        assert_eq!(err["field"], field);
        assert!(!err["message"].as_str().unwrap().is_ascii());
    };
    for (field, n, rejected) in [
        ("reason", 501, "reason"),
        ("preparation", 1001, "preparation"),
        ("preparation", 4000, "body"),
    ] {
        let mut invalid = data.clone();
        invalid[field] = json!("ộ".repeat(n));
        check(
            escaped_post(&a, &r, "appointments", invalid, 422).await,
            rejected,
        );
    }
    a.check("SELECT count(*)=0 FROM v2.appointments").await;
    let appt = a.post(&r, "appointments", data).await;
    for (n, field) in [(501, "reason"), (1500, "body")] {
        check(
            escaped_post(
                &a,
                &r,
                &uri(&appt, "/cancel"),
                json!({"version":1,"reason":"ể".repeat(n)}),
                422,
            )
            .await,
            field,
        );
    }
    for n in [119, 120, 121] {
        let q = "ế".repeat(n);
        for (path, payload) in [
            ("appointments/patients", json!({"q":q})),
            (
                "appointments/search",
                json!({"from":"2032-02-28","to":"2032-02-28","q":q}),
            ),
        ] {
            let reply = escaped_post(&a, &r, path, payload, if n > 120 { 422 } else { 200 }).await;
            if n > 120 {
                check(reply, "q");
            }
        }
    }
    a.check("SELECT count(*)=1 AND max(version)=1 FROM v2.appointment_events")
        .await;
}
