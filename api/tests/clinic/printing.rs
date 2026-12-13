//! Synthetic K21 fixtures on the real router and PostgreSQL.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::HashMap;

fn path(kind: &str, id: i64) -> String {
    format!("printing/preview?kind={kind}&id={id}")
}
fn issue(kind: &str, id: i64, preview: &Value) -> Value {
    json!({"kind":kind,"id":id,"expected_count":preview["print_count"],"preview_version":preview["preview_version"],
        "reprint":preview["print_count"].as_i64().unwrap()>0})
}

// Inspect actual PDF text operators and ToUnicode mapping, not the envelope.
fn text_from_pdf(reply: &Value) -> String {
    assert_eq!(reply["media_type"], "application/pdf");
    let bytes = STANDARD
        .decode(reply["data_base64"].as_str().unwrap())
        .unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    let pdf = String::from_utf8_lossy(&bytes);
    assert!(pdf.contains("/FontFile2") && pdf.contains("/ToUnicode"));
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
        assert!((bounds[2] * 25.4 / 72.0 - 210.0).abs() < 0.01);
        assert!((bounds[3] * 25.4 / 72.0 - 330.0).abs() < 0.01);
        pages += 1;
    }
    assert!(pages > 0);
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
    text
}

async fn two_copies(a: &App, user: &str, kind: &str, id: i64, title: &str, content: &str) {
    let p = a.get(user, &path(kind, id)).await;
    assert_eq!(p["issued"], false);
    assert_eq!(p["print_count"], 0);
    assert!(text_from_pdf(&p).contains("XEM TRƯỚC"));
    let req = issue(kind, id, &p);
    let first = a.post(user, "printing/issue", req.clone()).await;
    assert_eq!(first["print_count"], 1);
    assert_eq!(first["reprint"], false);
    let text = text_from_pdf(&first);
    assert!(text.contains(title) && text.contains(content), "{text}");
    assert!(!text.contains("BẢN IN LẠI"));
    let error = a
        .send(user, "POST", "printing/issue", &random(), req, 409)
        .await;
    assert_eq!(error["code"], "PRINT_CHANGED");
    let p = a.get(user, &path(kind, id)).await;
    assert_eq!(p["print_count"], 1);
    let second = a.post(user, "printing/issue", issue(kind, id, &p)).await;
    assert_eq!(second["print_count"], 2);
    assert_eq!(second["reprint"], true);
    if let Some(dir) = std::env::var_os("V2_K21_FAKE_PDF_DIR") {
        let dir = std::path::PathBuf::from(dir);
        for (reply, label) in [(&first, "first"), (&second, "reprint")] {
            std::fs::write(
                dir.join(format!("{kind}-{label}.pdf")),
                STANDARD
                    .decode(reply["data_base64"].as_str().unwrap())
                    .unwrap(),
            )
            .unwrap();
        }
    }
    let text = text_from_pdf(&second);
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
                      AND strpos(query,'SELECT * FROM v2.visits WHERE id=$1 FOR UPDATE')>0",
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

#[tokio::test]
async fn lab_and_imaging_print_only_the_official_results() {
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
        "image_ids":[image],"fields":{"conclusion":"Kết quả ảnh GIẢ đã duyệt"},"submit":true}),
        )
        .await["id"]
        .clone();
    for (kind, user) in [("lab", &lab), ("imaging", &tech)] {
        assert_eq!(
            a.send(user, "GET", &path(kind, order), "", Value::Null, 409)
                .await["code"],
            "PRINT_NOT_READY"
        );
        a.send(&reception, "GET", &path(kind, order), "", Value::Null, 403)
            .await;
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
