//! Synthetic K21 fixtures on the real router and PostgreSQL.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::HashMap;

#[path = "printing/appointment.rs"]
mod appointment;
#[path = "printing/cancelled.rs"]
mod cancelled;
#[path = "printing/form03.rs"]
mod form03;

fn path(kind: &str, id: i64) -> String {
    format!("printing/preview?kind={kind}&id={id}")
}
pub(super) fn issue(kind: &str, id: i64, preview: &Value) -> Value {
    json!({"kind":kind,"id":id,"expected_count":preview["print_count"],"preview_version":preview["preview_version"],
        "reprint":preview["print_count"].as_i64().unwrap()>0})
}

// Inspect actual PDF text operators and ToUnicode mapping, not the envelope.
pub(super) fn text_from_pdf(reply: &Value) -> String {
    assert_eq!(reply["media_type"], "application/pdf");
    let bytes = STANDARD
        .decode(reply["data_base64"].as_str().unwrap())
        .unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    let pdf = String::from_utf8_lossy(&bytes);
    assert!(pdf.contains("/FontFile2") && pdf.contains("/ToUnicode"));
    let (w, h) = match reply["paper"].as_str() {
        Some("A4") => (210.0, 297.0),
        Some("A5") => (148.0, 210.0),
        Some("F4") => (210.0, 330.0),
        other => panic!("unexpected paper: {other:?}"),
    };
    let mut pages = 0;
    for (i, token) in pdf.match_indices("/MediaBox [") {
        let bounds: Vec<f64> = pdf[i + token.len()..]
            .split(']')
            .next()
            .unwrap()
            .split_ascii_whitespace()
            .map(|v| v.parse().unwrap())
            .collect();
        assert_eq!(bounds[..2], [0.0, 0.0]);
        assert!((bounds[2] * 25.4 / 72.0 - w).abs() < 0.01);
        assert!((bounds[3] * 25.4 / 72.0 - h).abs() < 0.01);
        pages += 1;
    }
    assert!(pages > 0);
    assert_eq!(pdf.matches("/ClinicLogo Do").count(), pages);
    assert_eq!(
        pdf.matches("/Subtype /Image").count(),
        1,
        "reuse the approved logo on every page"
    );
    let mut cmap = HashMap::new();
    let mut mapping = false;
    for line in pdf.lines() {
        if line.ends_with(" beginbfchar") {
            mapping = true;
            continue;
        }
        if line == "endbfchar" {
            mapping = false;
        }
        if mapping {
            let [glyph, unicode]: [&str; 2] = line
                .split_ascii_whitespace()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
            let key = u16::from_str_radix(&glyph[1..glyph.len() - 1], 16).unwrap();
            let raw = u32::from_str_radix(&unicode[1..unicode.len() - 1], 16).unwrap();
            cmap.insert(key, char::from_u32(raw).unwrap());
        }
    }
    let mut text = String::new();
    for line in pdf.lines() {
        let Some(op) = line.trim().strip_suffix(" Tj") else {
            continue;
        };
        let data = if let Some(hex) = op.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
            hex::decode(hex).unwrap()
        } else {
            let mut chars = op
                .strip_prefix('(')
                .unwrap()
                .strip_suffix(')')
                .unwrap()
                .bytes()
                .peekable();
            let mut data = Vec::new();
            while let Some(ch) = chars.next() {
                if ch != b'\\' {
                    data.push(ch);
                    continue;
                }
                data.push(match chars.next().unwrap() {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'b' => 8,
                    b'f' => 12,
                    d @ b'0'..=b'7' => {
                        let mut n = d - b'0';
                        for _ in 0..2 {
                            if let Some(d) = chars.next_if(|x| matches!(x, b'0'..=b'7')) {
                                n = n * 8 + d - b'0';
                            } else {
                                break;
                            }
                        }
                        n
                    }
                    ch => ch,
                });
            }
            data
        };
        let (glyphs, trailing) = data.as_chunks::<2>();
        assert!(trailing.is_empty());
        for &glyph in glyphs {
            text.push(cmap[&u16::from_be_bytes(glyph)]);
        }
        text.push('\n');
    }
    assert!(!text.is_empty());
    let mut page_text = text.as_str();
    for i in 1..=pages {
        let footer = format!("Trang {i}/{pages} · {}\n", reply["paper"].as_str().unwrap());
        let (page, rest) = page_text.split_once(&footer).expect("missing page footer");
        assert_eq!(
            page.matches("BẢN IN LẠI").count(),
            usize::from(reply["reprint"] == true)
        );
        assert_eq!(
            page.matches("XEM TRƯỚC").count(),
            usize::from(reply["issued"] == false)
        );
        assert_eq!(
            page.matches("LƯỢT ĐÃ HỦY").count(),
            usize::from(reply["visit_cancelled"].as_bool().unwrap())
        );
        page_text = rest;
    }
    text
}

pub(super) fn save_evidence(reply: &Value, name: &str) {
    if let Some(dir) = std::env::var_os("V2_K21_FAKE_PDF_DIR") {
        std::fs::write(
            std::path::PathBuf::from(dir).join(format!("{name}.pdf")),
            STANDARD
                .decode(reply["data_base64"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap();
    }
}

async fn two_copies(a: &App, user: &str, kind: &str, id: i64, title: &str, content: &str) {
    copies_on_paper(a, user, kind, id, title, content, "F4").await;
}

async fn copies_on_paper(
    a: &App,
    user: &str,
    kind: &str,
    id: i64,
    title: &str,
    content: &str,
    paper: &str,
) {
    let url = format!("{}&paper={paper}", path(kind, id));
    let request = |preview: &Value| {
        let mut req = issue(kind, id, preview);
        req["paper"] = json!(paper);
        req
    };
    let p = a.get(user, &url).await;
    assert_eq!(p["paper"], paper);
    assert_eq!(p["issued"], false);
    assert_eq!(p["print_count"], 0);
    assert!(text_from_pdf(&p).contains("XEM TRƯỚC"));
    save_evidence(&p, &format!("{kind}-{paper}-preview"));
    let req = request(&p);
    let first = a.post(user, "printing/issue", req.clone()).await;
    assert_eq!(first["paper"], paper);
    assert_eq!(first["print_count"], 1);
    assert_eq!(first["reprint"], false);
    let text = text_from_pdf(&first);
    assert!(text.contains(title) && text.contains(content), "{text}");
    assert!(!text.contains("BẢN IN LẠI"));
    let error = a
        .send(user, "POST", "printing/issue", &random(), req, 409)
        .await;
    assert_eq!(error["code"], "PRINT_CHANGED");
    let p = a.get(user, &url).await;
    assert_eq!(p["print_count"], 1);
    let second = a.post(user, "printing/issue", request(&p)).await;
    assert_eq!(second["paper"], paper);
    let logged =
        a.db.query_one(
            "SELECT count(*),bool_and(d.paper=$3)
         FROM v2.document_prints d JOIN v2.audit_log l ON l.document_print_id=d.id
         WHERE d.kind=$1 AND d.document_id=$2 AND l.action IN ('print.issue','print.reissue')",
            &[&kind, &id, &paper],
        )
        .await
        .unwrap();
    assert_eq!(logged.get::<_, i64>(0), 2);
    assert!(logged.get::<_, bool>(1));
    assert_eq!(second["print_count"], 2);
    assert_eq!(second["reprint"], true);
    save_evidence(&first, &format!("{kind}-{paper}-first"));
    save_evidence(&second, &format!("{kind}-{paper}-reprint"));
    let text = text_from_pdf(&second);
    if kind == "imaging" {
        assert_eq!(text.matches("Minh họa GIẢ").count(), 65);
        assert!(text.matches("BẢN IN LẠI").count() >= 2);
    }
    assert!(
        text.contains("BẢN IN LẠI") && text.contains(content),
        "{text}"
    );
}

#[tokio::test]
async fn exam_prescription_and_both_receipts_render_server_f4_pdf() {
    let f = drug_sales::fixture().await;
    let a = &f.app;
    let id = f.visit(true, false, 3).await;
    for kind in ["exam", "prescription", "service_receipt"] {
        let user = if kind == "service_receipt" {
            &f.reception
        } else {
            &f.doctor
        };
        assert_eq!(
            a.send(user, "GET", &path(kind, id), "", Value::Null, 409)
                .await["code"],
            "PRINT_NOT_READY"
        );
    }
    a.db.batch_execute(
        "INSERT INTO v2.clinic_profile(version,name,reason,actor_id)
        VALUES(1,'Phòng khám GIẢ ban đầu','Thiết lập giả',1)",
    )
    .await
    .unwrap();
    a.post(
        &f.doctor,
        "exams/finish",
        json!({"visit_id":id,"visit_version":3,"version":1}),
    )
    .await;
    for kind in ["exam", "prescription"] {
        a.send(&f.manager, "GET", &path(kind, id), "", Value::Null, 403)
            .await;
        let other = a.actor("doctor").await;
        a.send(&other, "GET", &path(kind, id), "", Value::Null, 403)
            .await;
    }
    two_copies(a, &f.doctor, "exam", id, "PHIẾU KHÁM", "Người bệnh giả K15").await;
    two_copies(
        a,
        &f.doctor,
        "prescription",
        id,
        "ĐƠN THUỐC",
        "Cách dùng giả",
    )
    .await;
    f.service(id, "cash", Value::Null, 200).await;
    two_copies(
        a,
        &f.reception,
        "service_receipt",
        id,
        "BIÊN LAI DỊCH VỤ",
        "Tổng đã thu (đồng): 250",
    )
    .await;
    f.stock("LO-GIA", "2030-02-01", 8).await;
    f.prices(0, 150).await;
    let quote = f.preview(id, 1).await;
    let sale = a
        .post(
            &f.reception,
            "drug-sales/pay",
            drug_sales::payment(&quote, 1, "cash", Value::Null),
        )
        .await;
    let sale_id = sale["sale_id"].as_i64().unwrap();
    a.send(
        &f.doctor,
        "GET",
        &path("drug_receipt", sale_id),
        "",
        Value::Null,
        403,
    )
    .await;
    two_copies(
        a,
        &f.reception,
        "drug_receipt",
        sale_id,
        "BIÊN LAI BÁN THUỐC",
        "LO-GIA",
    )
    .await;
    a.check(
        "SELECT (SELECT count(*) FROM v2.document_prints)=8
        AND (SELECT count(*) FROM v2.audit_log WHERE document_print_id IS NOT NULL)=8
        AND (SELECT count(*) FROM v2.bill_prints)=2 AND (SELECT count(*) FROM v2.drug_prints)=2",
    )
    .await;
    assert!(
        a.db.execute("DELETE FROM v2.document_prints", &[])
            .await
            .is_err()
    );
    a.db.execute(
        "UPDATE v2.patients SET full_name='TÊN GIẢ ĐÃ ĐỔI' WHERE id=1",
        &[],
    )
    .await
    .unwrap();
    a.db.batch_execute(
        "INSERT INTO v2.clinic_profile(version,name,reason,actor_id)
        VALUES(2,'Phòng khám GIẢ đã đổi','Đổi giả',1)",
    )
    .await
    .unwrap();
    let preview = a.get(&f.doctor, &path("exam", id)).await;
    assert_eq!(preview["paper"], "A4");
    let snapshot = text_from_pdf(&preview);
    assert!(!snapshot.contains("TÊN GIẢ ĐÃ ĐỔI") && snapshot.contains("Phòng khám GIẢ ban đầu"));
    a.send(
        &f.reception,
        "POST",
        "printing/issue",
        &random(),
        issue("exam", id, &preview),
        403,
    )
    .await;
    let p = a.get(&f.reception, &path("service_receipt", id)).await;
    assert_eq!(p["paper"], "A4");
    let second_till = a.actor("reception").await;
    let payload = issue("service_receipt", id, &p);
    let peer_preview = a.get(&second_till, &path("service_receipt", id)).await;
    let url = std::env::var("V2_API_TEST_URL").unwrap();
    let mut db = store::connect(&url).await.unwrap();
    let tx = db.transaction().await.unwrap();
    tx.query_one("SELECT id FROM v2.visits WHERE id=$1 FOR UPDATE", &[&id])
        .await
        .unwrap();
    let release = async {
        tokio::time::timeout(std::time::Duration::from_secs(12), async {
            loop {
                let row =
                    a.db.query_one(
                        "SELECT count(*) FROM pg_stat_activity
                    WHERE datname=current_database() AND wait_event_type='Lock'
                      AND strpos(query,'FROM v2.visits WHERE id=$1 FOR NO KEY UPDATE')>0",
                        &[],
                    )
                    .await
                    .unwrap();
                if row.get::<_, i64>(0) == 2 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("both tills must wait on the receipt visit row");
        tx.commit().await.unwrap();
    };
    let (one, two, ()) = tokio::join!(
        call(
            &a.router,
            &f.reception,
            "POST",
            "printing/issue",
            "",
            payload
        ),
        call(
            &a.router,
            &second_till,
            "POST",
            "printing/issue",
            "",
            issue("service_receipt", id, &peer_preview)
        ),
        release
    );
    let outcomes = (one, two);
    assert_eq!(
        winner(outcomes.0, outcomes.1, "PRINT_CHANGED")["print_count"],
        3
    );
}

struct Results {
    a: App,
    reception: String,
    manager: String,
    doctor: String,
    lab: String,
    tech: String,
    order: i64,
}

async fn approved_results() -> Results {
    let (a, m, reception, doctor) = cls::fixture().await;
    let lab = a.actor("lab_tech").await;
    let tech = a.actor("imaging_tech").await;
    catalogs::seed(
        &a,
        &m,
        "import-lab",
        include_str!("../../../docs/lab.fake.csv"),
    )
    .await;
    catalogs::seed(
        &a,
        &m,
        "import-imaging",
        include_str!("../../../docs/imaging.fake.csv"),
    )
    .await;
    let order = a
        .post(
            &doctor,
            "cls/orders",
            json!({"visit_id":1,"code":"0000001"}),
        )
        .await["id"]
        .as_i64()
        .unwrap();
    a.post(&doctor, "cls/perform", json!({"order_id":order}))
        .await;
    let lab_id = a
        .post(
            &lab,
            "lab/results",
            json!({"order_id":order,"code":"FAKE_A","value":"819999.99","unit":"GIẢ-A"}),
        )
        .await["id"]
        .clone();
    let image = a
        .post(&tech, "imaging/images", imaging::upload(order))
        .await["id"]
        .clone();
    let report = a
        .post(
            &tech,
            "imaging/reports",
            json!({"order_id":order,"template_code":"FAKE_A","expected_template_id":1,
        "image_ids":[image],"fields":{"description":"Minh họa GIẢ\n".repeat(65),"conclusion":"Kết quả ảnh GIẢ đã duyệt"},"submit":true}),
        )
        .await["id"]
        .clone();
    result_buttons(&a, &reception, false).await;
    for (kind, user) in [("lab", &lab), ("imaging", &tech)] {
        assert_eq!(
            a.send(user, "GET", &path(kind, order), "", Value::Null, 409)
                .await["code"],
            "PRINT_NOT_READY"
        );
        let err = a
            .send(&reception, "GET", &path(kind, order), "", Value::Null, 409)
            .await;
        assert_eq!(err["code"], "PRINT_NOT_READY");
        deny_issue(&a, &reception, kind, order).await;
    }
    a.check("SELECT NOT EXISTS(SELECT FROM v2.document_prints)")
        .await;
    a.post(
        &doctor,
        "lab/approve",
        json!({"order_id":order,"code":"FAKE_A","version_id":lab_id}),
    )
    .await;
    a.post(
        &doctor,
        "imaging/approve",
        json!({"order_id":order,"version_id":report}),
    )
    .await;
    a.post(
        &lab,
        "lab/results",
        json!({"order_id":order,"code":"FAKE_A","value":"840000.00","unit":"GIẢ-A",
        "expected_version_id":lab_id,"expected_official_id":lab_id,"reason":"Điều chỉnh GIẢ"}),
    )
    .await;
    result_buttons(&a, &reception, true).await;
    Results {
        a,
        manager: m,
        doctor,
        reception,
        lab,
        tech,
        order,
    }
}

async fn result_buttons(a: &App, reception: &str, visible: bool) {
    let orders = a.get(reception, "cls/orders").await;
    let first = &orders["items"][0];
    assert_eq!(first["lab_approved"], visible);
    assert_eq!(first["imaging_approved"], visible);
    for internal in ["lab/order?order_id=1", "imaging/order?order_id=1"] {
        a.send(reception, "GET", internal, "", Value::Null, 403)
            .await;
    }
}

async fn deny_issue(a: &App, user: &str, kind: &str, id: i64) {
    let req =
        json!({"kind":kind,"id":id,"expected_count":0,"preview_version":"invalid","reprint":false});
    let err = a.send(user, "POST", "printing/issue", "", req, 409).await;
    assert_eq!(err["code"], "PRINT_NOT_READY");
}

#[tokio::test]
async fn lab_and_imaging_print_only_the_official_results() {
    let Results {
        a,
        lab,
        tech,
        order,
        ..
    } = approved_results().await;
    two_copies(
        &a,
        &lab,
        "lab",
        order,
        "PHIẾU KẾT QUẢ XÉT NGHIỆM",
        "819999.99",
    )
    .await;
    assert!(!text_from_pdf(&a.get(&lab, &path("lab", order)).await).contains("840000.00"));
    two_copies(
        &a,
        &tech,
        "imaging",
        order,
        "PHIẾU KẾT QUẢ CHẨN ĐOÁN HÌNH ẢNH",
        "Kết quả ảnh GIẢ đã duyệt",
    )
    .await;
    a.check(
        "SELECT (SELECT count(*) FROM v2.document_prints)=4
        AND NOT EXISTS(SELECT FROM v2.cls_payments)",
    )
    .await;
}

#[tokio::test]
async fn reception_prints_approved_results_and_changing_paper_preserves_count() {
    let Results {
        a,
        reception,
        order,
        ..
    } = approved_results().await;
    for (kind, title, value) in [
        ("lab", "PHIẾU KẾT QUẢ XÉT NGHIỆM", "819999.99"),
        (
            "imaging",
            "PHIẾU KẾT QUẢ CHẨN ĐOÁN HÌNH ẢNH",
            "Kết quả ảnh GIẢ đã duyệt",
        ),
    ] {
        copies_on_paper(&a, &reception, kind, order, title, value, "A5").await;
        let preview = a
            .get(&reception, &format!("{}&paper=A4", path(kind, order)))
            .await;
        assert_eq!(preview["print_count"], 2);
        let mut req = issue(kind, order, &preview);
        req["paper"] = json!("A4");
        let reprint = a.post(&reception, "printing/issue", req).await;
        assert_eq!(reprint["print_count"], 3);
        assert_eq!(reprint["paper"], "A4");
        assert_eq!(reprint["reprint"], true);
        let text = text_from_pdf(&reprint);
        assert!(text.contains(value) && !text.contains("840000.00"));
        if kind == "imaging" {
            assert_eq!(text.matches("Minh họa GIẢ").count(), 65);
            assert!(text.matches("BẢN IN LẠI").count() >= 2);
        }
    }
    for kind in [
        "exam",
        "prescription",
        "cls_order",
        "settlement",
        "refund",
        "service_refund",
        "drug_refund",
    ] {
        a.send(&reception, "GET", &path(kind, order), "", Value::Null, 403)
            .await;
        a.send(&reception,"POST","printing/issue","",json!({"kind":kind,"id":order,"preview_version":"invalid","expected_count":0,"reprint":false}),403).await;
    }
    a.check("SELECT count(*)=6 AND count(*) FILTER (WHERE paper='A4')=2 FROM v2.document_prints")
        .await;
}

#[tokio::test]
async fn unsupported_paper_and_switch_after_preview_do_not_issue_or_audit() {
    let (a, _, _, d) = cls::fixture().await;
    let id = a
        .post(&d, "cls/orders", json!({"visit_id":1,"code":"0000001"}))
        .await["id"]
        .as_i64()
        .unwrap();
    let url = path("cls_order", id);
    let preview = a.get(&d, &url).await;
    assert_eq!(preview["paper"], "A4");
    let req = issue("cls_order", id, &preview);
    for bad in ["Letter", "a5", ""] {
        let mut invalid = req.clone();
        invalid["paper"] = json!(bad);
        for err in [
            a.send(
                &d,
                "GET",
                &format!("{url}&paper={bad}"),
                "",
                Value::Null,
                400,
            )
            .await,
            a.send(&d, "POST", "printing/issue", "", invalid, 400).await,
        ] {
            assert_eq!(err["code"], "INVALID_FIELD");
            assert_eq!(err["field"], "paper");
        }
    }
    let a5 = a.get(&d, &format!("{url}&paper=A5")).await;
    assert_ne!(a5["preview_version"], preview["preview_version"]);
    let mut changed = issue("cls_order", id, &a5);
    changed["paper"] = json!("A4");
    assert_eq!(
        a.send(&d, "POST", "printing/issue", "", changed, 409).await["code"],
        "PRINT_CHANGED"
    );
    no_issues(&a).await;
}

async fn no_issues(a: &App) {
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.document_prints)
         AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action IN ('print.issue','print.reissue'))",
    )
    .await;
}

#[tokio::test]
async fn cls_order_receipt_approved_refund_and_closed_settlement_on_all_three_papers() {
    for paper in ["F4", "A4", "A5"] {
        let (a, m, r, d) = cls::fixture().await;
        a.db.batch_execute(
            "INSERT INTO v2.clinic_profile(version,name,reason,actor_id)
             VALUES(1,'Phòng khám GIẢ K21 · Dữ liệu thử nghiệm','Kiểm thử GIẢ',1)",
        )
        .await
        .unwrap();
        let order = a
            .post(&d, "cls/orders", json!({"visit_id":1,"code":"0000001"}))
            .await["id"]
            .as_i64()
            .unwrap();
        let other = a.actor("doctor").await;
        a.send(
            &other,
            "GET",
            &path("cls_order", order),
            "",
            Value::Null,
            403,
        )
        .await;
        deny_issue(&a, &r, "cls_receipt", order).await;
        copies_on_paper(
            &a,
            &d,
            "cls_order",
            order,
            "PHIẾU CHỈ ĐỊNH CẬN LÂM SÀNG",
            "Chỉ số giả A",
            paper,
        )
        .await;
        a.post(
            &r,
            "cls/payments",
            json!({"order_id":order,"expected_remaining":200,"amount":200,"method":"cash"}),
        )
        .await;
        copies_on_paper(
            &a,
            &r,
            "cls_receipt",
            order,
            "BIÊN LAI CẬN LÂM SÀNG",
            "Chỉ số giả A",
            paper,
        )
        .await;
        let refund=a.post(&r,"cls/adjustments",json!({"order_id":order,"kind":"refund","amount":40,"method":"cash","reason":"Hoàn GIẢ K21"})).await["id"].as_i64().unwrap();
        deny_issue(&a, &m, "refund", refund).await;
        assert!(a.get(&m, "cls/orders").await["items"][0]["approved_refund_id"].is_null());
        a.post(
            &m,
            "cls/adjustments/decide",
            json!({"request_id":refund,"decision":"approve"}),
        )
        .await;
        assert_eq!(
            a.get(&m, "cls/orders").await["items"][0]["approved_refund_id"],
            refund
        );
        assert!(a.get(&r, "cls/orders").await["items"][0]["approved_refund_id"].is_null());
        a.send(&r, "GET", &path("refund", refund), "", Value::Null, 403)
            .await;
        copies_on_paper(
            &a,
            &m,
            "refund",
            refund,
            "PHIẾU HOÀN",
            "Số tiền hoàn: 40 đồng",
            paper,
        )
        .await;
        let day = a.get(&r, "settlement").await;
        assert_eq!(day["cash"], 160);
        let handover = a
            .post(
                &r,
                "settlement/handover",
                json!({"day":day["day"],"version":day["version"],"counted_cash":160}),
            )
            .await["id"]
            .as_i64()
            .unwrap();
        deny_issue(&a, &m, "settlement", handover).await;
        a.db.batch_execute(
            "CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz
            LANGUAGE sql STABLE AS $$ SELECT TIMESTAMPTZ '2030-01-02 01:00+07' $$",
        )
        .await
        .unwrap();
        let review = a.get(&m, "settlement?day=2030-01-01").await;
        a.post(
            &m,
            "settlement/close",
            json!({"day":day["day"],"version":review["version"],"handover_id":handover}),
        )
        .await;
        a.send(
            &r,
            "GET",
            &path("settlement", handover),
            "",
            Value::Null,
            403,
        )
        .await;
        copies_on_paper(
            &a,
            &m,
            "settlement",
            handover,
            "BẢNG QUYẾT TOÁN",
            "Ngày quyết toán: 2030-01-01",
            paper,
        )
        .await;
        a.check("SELECT count(*)=8 AND count(*) FILTER (WHERE visit_id IS NULL AND kind='settlement')=2 FROM v2.document_prints").await;
    }
}

#[tokio::test]
async fn manager_refund_documents_use_distinct_real_postings_not_pending_requests() {
    let f = drug_sales::fixture().await;
    let a = &f.app;
    let visit = f.visit(true, true, 2).await;
    f.service(visit, "cash", Value::Null, 200).await;
    let b = a
        .get(&f.manager, &format!("billing?visit_id={visit}"))
        .await;
    let bill = b["receipt_id"].as_i64().unwrap();
    deny_issue(a, &f.manager, "service_refund", bill).await;
    a.post(
        &f.manager,
        "billing/refund",
        json!({"visit_id":visit,"visit_version":b["visit_version"],"version":b["version"],
        "amount":250,"method":"cash","reason":"Hoàn dịch vụ GIẢ K21"}),
    )
    .await;
    // Both financial sources share one logical setting, not two hidden preferences.
    change_papers(a, &f.manager, json!([{"kind":"refund","paper":"A5"}])).await;
    assert_eq!(
        a.get(&f.manager, &path("service_refund", bill)).await["paper"],
        "A5"
    );
    two_copies(
        a,
        &f.manager,
        "service_refund",
        bill,
        "PHIẾU HOÀN",
        "Số tiền hoàn: 250 đồng",
    )
    .await;
    f.stock("LO-GIA", "2030-02-01", 8).await;
    f.prices(0, 150).await;
    let quote = f.preview(visit, 1).await;
    let sale = a
        .post(
            &f.reception,
            "drug-sales/pay",
            drug_sales::payment(&quote, 1, "cash", Value::Null),
        )
        .await;
    let proposed = a
        .post(
            &f.reception,
            "drug-sales/request",
            json!({"sale_id":sale["sale_id"],
        "items":[{"drug_code":"FAKE01","quantity":1,"returned":0}],"reason":"Trả thuốc GIẢ K21"}),
        )
        .await;
    deny_issue(
        a,
        &f.manager,
        "drug_refund",
        proposed["request_id"].as_i64().unwrap(),
    )
    .await;
    let approved = a.post(&f.manager,"drug-sales/approve",json!({"request_id":proposed["request_id"],"reason":"Hoàn thuốc GIẢ K21","method":"cash"})).await;
    let refund = approved["refund_id"].as_i64().unwrap();
    assert_eq!(
        a.get(&f.manager, &path("drug_refund", refund)).await["paper"],
        "A5"
    );
    two_copies(
        a,
        &f.manager,
        "drug_refund",
        refund,
        "PHIẾU HOÀN",
        "Số tiền hoàn: 150 đồng",
    )
    .await;
}

#[tokio::test]
async fn cancellation_of_order_blocks_original_and_reprint() {
    let (a, m, r, d) = cls::fixture().await;
    let order = a
        .post(&d, "cls/orders", json!({"visit_id":1,"code":"0000001"}))
        .await["id"]
        .as_i64()
        .unwrap();
    let preview = a.get(&d, &path("cls_order", order)).await;
    a.post(&d, "printing/issue", issue("cls_order", order, &preview))
        .await;
    let again = a.get(&d, &path("cls_order", order)).await;
    let cancel = a
        .post(
            &r,
            "cls/adjustments",
            json!({"order_id":order,"kind":"cancel","reason":"Hủy GIẢ K21"}),
        )
        .await;
    a.post(
        &m,
        "cls/adjustments/decide",
        json!({"request_id":cancel["id"],"decision":"approve"}),
    )
    .await;
    a.send(&d, "GET", &path("cls_order", order), "", Value::Null, 409)
        .await;
    let err = a
        .send(
            &d,
            "POST",
            "printing/issue",
            "",
            issue("cls_order", order, &again),
            409,
        )
        .await;
    assert_eq!(err["code"], "PRINT_NOT_READY");
    deny_issue(&a, &r, "cls_receipt", order).await;
    a.check("SELECT count(*)=1 AND max(print_number)=1 FROM v2.document_prints")
        .await;
}

// Resolve an actual backend wait edge, never a guessed scheduling delay.
async fn blocked_request(a: &App, blocker: i32) -> (i32, String) {
    loop {
        if let Some(row) =
            a.db.query_opt(
                "SELECT pid,query FROM pg_stat_activity
            WHERE datname=current_database() AND $1=ANY(pg_blocking_pids(pid))",
                &[&blocker],
            )
            .await
            .unwrap()
        {
            return (row.get(0), row.get(1));
        }
        tokio::task::yield_now().await;
    }
}

async fn issue_after_cancel_wins(
    a: &App,
    manager: &str,
    reception: &str,
    order: i64,
    request: Value,
    expected: u16,
) -> Value {
    // Hold the PATCH in its own AFTER UPDATE trigger: cancellation has the
    // visit lock but is still invisible to ordinary READ COMMITTED queries.
    a.db.batch_execute(
        "CREATE FUNCTION v2.hold_cancel() RETURNS trigger LANGUAGE plpgsql AS $$
          BEGIN PERFORM pg_advisory_xact_lock(20261212,121); RETURN NEW; END $$;
         CREATE TRIGGER hold_cancel AFTER UPDATE ON v2.visits
         FOR EACH ROW WHEN (NEW.status='cancelled') EXECUTE FUNCTION v2.hold_cancel()",
    )
    .await
    .unwrap();
    let mut db = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let gate = db.transaction().await.unwrap();
    let control: i32 = gate
        .query_one(
            "SELECT pg_backend_pid(),pg_advisory_xact_lock(20261212,121)",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let cancel = a.send(
        manager,
        "PATCH",
        "visits",
        "",
        json!({"visit_id":1,"version":3,
        "status":"cancelled","reason":"Hủy đồng thời GIẢ K21"}),
        200,
    );
    let compete = async {
        let (cancelling, _) = blocked_request(a, control).await;
        let print = a.send(reception, "POST", "printing/issue", "", request, expected);
        let release = async {
            let (_, sql) = blocked_request(a, cancelling).await;
            assert!(
                sql.contains("FROM v2.visits") && sql.contains("UPDATE"),
                "{sql}"
            );
            // The waiting issue must not have locked the order first.
            gate.query_one(
                "SELECT id FROM v2.cls_orders WHERE id=$1 FOR UPDATE NOWAIT",
                &[&order],
            )
            .await
            .unwrap();
            gate.commit().await.unwrap();
        };
        let (reply, ()) = tokio::join!(print, release);
        reply
    };
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        let (cancelled, reply) = tokio::join!(cancel, compete);
        assert_eq!(cancelled["status"], "cancelled");
        reply
    })
    .await
    .expect("print and cancellation must finish without deadlock")
}

#[tokio::test]
async fn cancel_wins_while_reception_issues_approved_result_no_print_no_audit() {
    let Results {
        a,
        order,
        manager,
        reception,
        ..
    } = approved_results().await;
    let preview = a.get(&reception, &path("lab", order)).await;
    let imaging = a.get(&reception, &path("imaging", order)).await;
    no_issues(&a).await;
    let err = issue_after_cancel_wins(
        &a,
        &manager,
        &reception,
        order,
        issue("lab", order, &preview),
        409,
    )
    .await;
    assert_eq!(err["code"], "PRINT_NOT_READY");
    for (kind, p) in [("lab", preview), ("imaging", imaging)] {
        assert_eq!(
            a.send(&reception, "GET", &path(kind, order), "", Value::Null, 409)
                .await["code"],
            "PRINT_NOT_READY"
        );
        let err = a
            .send(
                &reception,
                "POST",
                "printing/issue",
                "",
                issue(kind, order, &p),
                409,
            )
            .await;
        assert_eq!(err["code"], "PRINT_NOT_READY");
    }
    result_buttons(&a, &reception, false).await;
    a.check("SELECT count(*)=1 FROM v2.audit_log WHERE action='visit.cancel'")
        .await;
    no_issues(&a).await;
}

const PAPER_DEFAULTS: &str = "printing/paper-defaults";

async fn change_papers(a: &App, manager: &str, items: Value) -> Value {
    a.send(
        manager,
        "PATCH",
        PAPER_DEFAULTS,
        "",
        json!({"items":items}),
        200,
    )
    .await
}

// Check the API and the actual seeded rows independently of output order.
async fn papers(a: &App, manager: &str) -> Value {
    let stored: Value =
        a.db.query_one(
            "SELECT jsonb_object_agg(kind,paper) FROM v2.print_paper_defaults",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let response = a.get(manager, PAPER_DEFAULTS).await;
    let items = response["items"].as_array().unwrap();
    assert_eq!(items.len(), 10);
    for (kind, paper) in stored.as_object().unwrap() {
        assert!(items.contains(&json!({"kind":kind,"paper":paper})));
    }
    stored
}

#[tokio::test]
async fn ten_paper_defaults_audit_each_change_once_and_reseed_preserves_manager_choices() {
    let (a, manager, _, _) = cls::fixture().await; // Uses a fixed clinic clock.
    let initial = papers(&a, &manager).await;
    assert_eq!(
        initial,
        json!({
            "exam":"A4", "prescription":"A4", "lab":"A4", "imaging":"A4",
            "service_receipt":"A4", "drug_receipt":"A4", "cls_order":"A4",
            "cls_receipt":"A4", "refund":"A4", "settlement":"A4"
        })
    );
    let all_f4: Value = initial
        .as_object()
        .unwrap()
        .keys()
        .map(|kind| json!({"kind":kind,"paper":"F4"}))
        .collect();
    let saved = change_papers(&a, &manager, all_f4.clone()).await;
    assert_eq!(saved, a.get(&manager, PAPER_DEFAULTS).await);
    assert_eq!(change_papers(&a, &manager, all_f4).await, saved);
    a.db.batch_execute(include_str!("../../../store/migrations/023.sql"))
        .await
        .unwrap();
    let updated = papers(&a, &manager).await;
    for kind in initial.as_object().unwrap().keys() {
        assert_eq!(updated[kind], "F4");
    }
    let before: Value =
        a.db.query_one(
            "SELECT jsonb_object_agg(c.kind,c.old_paper)
         FROM v2.print_paper_changes c
         JOIN v2.audit_log l ON l.print_paper_change_id=c.id AND l.actor_id=c.actor_id
         WHERE l.action='print.paper_change' AND c.new_paper='F4'
           AND c.actor_id=(SELECT user_id FROM v2.user_roles WHERE role_code='manager')
           AND c.changed_at=v2.clinic_now()",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(before, initial);
    a.check("SELECT count(*)=10 FROM v2.print_paper_changes")
        .await;
    assert!(
        a.db.batch_execute("DELETE FROM v2.print_paper_changes")
            .await
            .is_err()
    );
    no_issues(&a).await;
}

#[tokio::test]
async fn paper_seed_distinguishes_identical_a5_by_each_kinds_own_history() {
    let (a, manager, _, _) = cls::fixture().await;
    change_papers(&a, &manager, json!([{"kind":"prescription","paper":"A5"}])).await;
    // Simulate the other legacy A5 seed, never changed by the manager.
    a.db.batch_execute("UPDATE v2.print_paper_defaults SET paper='A5' WHERE kind='cls_order'")
        .await
        .unwrap();
    a.db.batch_execute(include_str!("../../../store/migrations/023.sql"))
        .await
        .unwrap();
    let after = papers(&a, &manager).await;
    assert_eq!(after["prescription"], "A5");
    assert_eq!(after["cls_order"], "A4");
    a.check("SELECT count(*)=1 FROM v2.print_paper_changes")
        .await;
    no_issues(&a).await;
}

#[tokio::test]
async fn paper_defaults_manager_only_invalid_batch_and_audit_failure_leave_no_changes() {
    let a = App::start().await;
    let manager = a.actor("manager").await;
    let initial = papers(&a, &manager).await;
    let valid = json!({"items":[{"kind":"exam","paper":"F4"},{"kind":"lab","paper":"A5"}]});
    for row in
        a.db.query("SELECT code FROM v2.roles WHERE code <> 'manager'", &[])
            .await
            .unwrap()
    {
        let user = a.actor(row.get(0)).await;
        a.send(&user, "GET", PAPER_DEFAULTS, "", Value::Null, 403)
            .await;
        a.send(&user, "PATCH", PAPER_DEFAULTS, "", valid.clone(), 403)
            .await;
    }
    for (kind, paper, field) in [
        ("lab", "Letter", "paper"),
        ("lab", "a4", "paper"),
        ("lab", "", "paper"),
        ("unknown", "A4", "kind"),
        ("exam", "A5", "kind"),
        ("service_refund", "A5", "kind"),
    ] {
        let batch = json!({"items":[{"kind":"exam","paper":"F4"},{"kind":kind,"paper":paper}]});
        let err = a
            .send(&manager, "PATCH", PAPER_DEFAULTS, "", batch, 400)
            .await;
        assert_eq!(err["code"], "INVALID_FIELD");
        assert_eq!(err["field"], field);
    }
    // Fail the audit at commit, after the server has processed both changes.
    a.db.batch_execute(
        "CREATE CONSTRAINT TRIGGER fail_paper_audit AFTER INSERT ON v2.audit_log
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.action='print.paper_change')
         EXECUTE FUNCTION v2.reject_record_change()",
    )
    .await
    .unwrap();
    a.send(&manager, "PATCH", PAPER_DEFAULTS, "", valid, 503)
        .await;
    assert_eq!(papers(&a, &manager).await, initial);
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.print_paper_changes)
        AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action='print.paper_change')",
    )
    .await;
}

#[tokio::test]
async fn paper_priority_and_stale_preview_preserve_issued_copy_and_audit() {
    let (a, manager, _, doctor) = cls::fixture().await;
    let id = a
        .post(
            &doctor,
            "cls/orders",
            json!({"visit_id":1,"code":"0000001"}),
        )
        .await["id"]
        .as_i64()
        .unwrap();
    let url = path("cls_order", id);
    let original = a.get(&doctor, &url).await;
    assert_eq!(original["paper"], "A4");
    // No configured row yet: the server still has a per-kind fallback.
    a.db.batch_execute("DELETE FROM v2.print_paper_defaults WHERE kind='cls_order'")
        .await
        .unwrap();
    let first = a
        .post(&doctor, "printing/issue", issue("cls_order", id, &original))
        .await;
    assert_eq!(first["paper"], "A4");
    assert!(!text_from_pdf(&first).contains("BẢN IN LẠI"));
    save_evidence(&first, "cls-order-initial-A4");
    let first_log = "SELECT jsonb_build_array(to_jsonb(d),to_jsonb(l))
        FROM v2.document_prints d JOIN v2.audit_log l ON l.document_print_id=d.id
        WHERE d.print_number=1 AND d.paper='A4' AND l.action='print.issue'";
    let frozen: Value = a.db.query_one(first_log, &[]).await.unwrap().get(0);

    let stale = a.get(&doctor, &url).await;
    change_papers(&a, &manager, json!([{"kind":"cls_order","paper":"F4"}])).await;
    let err = a
        .send(
            &doctor,
            "POST",
            "printing/issue",
            "",
            issue("cls_order", id, &stale),
            409,
        )
        .await;
    assert_eq!(err["code"], "PRINT_CHANGED");
    let configured = a.get(&doctor, &url).await;
    assert_eq!(configured["paper"], "F4");
    assert_eq!(configured["print_count"], 1);
    assert!(text_from_pdf(&configured).contains("XEM TRƯỚC"));
    let second = a
        .post(
            &doctor,
            "printing/issue",
            issue("cls_order", id, &configured),
        )
        .await;
    assert_eq!(second["paper"], "F4");
    assert!(text_from_pdf(&second).contains("BẢN IN LẠI"));
    save_evidence(&second, "cls-order-configured-F4");

    let override_preview = a.get(&doctor, &format!("{url}&paper=A5")).await;
    assert_eq!(override_preview["paper"], "A5");
    let mut req = issue("cls_order", id, &override_preview);
    req["paper"] = json!("A5");
    let third = a.post(&doctor, "printing/issue", req).await;
    assert_eq!(third["paper"], "A5");
    assert!(text_from_pdf(&third).contains("BẢN IN LẠI"));
    save_evidence(&third, "cls-order-override-A5");
    assert_eq!(a.get(&doctor, &url).await["paper"], "F4");
    assert_eq!(
        frozen,
        a.db.query_one(first_log, &[])
            .await
            .unwrap()
            .get::<_, Value>(0)
    );
    a.check(
        "SELECT array_agg(d.paper ORDER BY d.print_number)=ARRAY['A4','F4','A5']
        FROM v2.document_prints d JOIN v2.audit_log l ON l.document_print_id=d.id
        WHERE l.action IN ('print.issue','print.reissue')",
    )
    .await;
    a.check(
        "SELECT count(*)=1 AND bool_and(kind='cls_order' AND old_paper='A4' AND new_paper='F4')
        FROM v2.print_paper_changes",
    )
    .await;
}
