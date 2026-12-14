//! KN1: only generated, fictional, blank ECG documents. Script markers are inert.
use super::*;
#[path = "../../../store/tests/fixtures/ecg_pdf.rs"]
mod synthetic;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lopdf::{Document, Object, dictionary};

const UPLOAD: &str = "imaging/ecg";
const ORDER: &str = "imaging/order?order_id=1";
const MAX: usize = 5 * 1024 * 1024;

async fn fixture(modality: &str) -> (App, String, String, String) {
    let (a, m, r, d) = cls::fixture().await;
    let t = a.actor("imaging_tech").await;
    let csv = include_str!("../../../docs/imaging.fake.csv")
        .replace(",imaging,", &format!(",{modality},"));
    catalogs::seed(&a, &m, "import-imaging", &csv).await;
    a.post(&d, "cls/orders", json!({"visit_id":1,"code":"0000001"}))
        .await;
    a.post(&d, "cls/perform", json!({"order_id":1})).await;
    (a, r, d, t)
}
fn fake(pages: i64, mode: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let mut kids = vec![];
    for _ in 0..pages {
        let page = doc.add_object(dictionary! {"Type"=>"Page","Parent"=>tree,
        "MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()],"Resources"=>dictionary!{}});
        kids.push(Object::Reference(page));
    }
    if mode == "duplicate" {
        kids[1] = kids[0].clone();
    }
    doc.objects.insert(
        tree,
        dictionary! {"Type"=>"Pages","Kids"=>kids,"Count"=>if mode=="wrong_count"{1}else{pages}}
            .into(),
    );
    let root = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>tree});
    doc.trailer.set("Root", root);
    if mode == "action" {
        doc.catalog_mut().unwrap().set("OpenAction", Object::Null);
    }
    if mode == "script" {
        let marker =
            doc.add_object(dictionary! {"S"=>"JavaScript","JS"=>Object::string_literal("")});
        doc.catalog_mut()
            .unwrap()
            .set("Names", dictionary! {"JavaScript"=>marker});
    }
    if mode == "encrypted" {
        let synthetic = Object::string_literal("GIATEST000000001");
        doc.trailer.set("ID", vec![synthetic.clone(), synthetic]);
        let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V2 {
            document: &doc,
            owner_password: "GIẢ",
            user_password: "",
            key_length: 128,
            permissions: lopdf::Permissions::default(),
        })
        .unwrap();
        doc.encrypt(&state).unwrap();
    }
    let mut pdf = Vec::new();
    if mode == "compressed" || mode == "script" {
        doc.save_modern(&mut pdf).unwrap();
    } else {
        doc.save_to(&mut pdf).unwrap();
    }
    pdf
}
fn input(bytes: &[u8]) -> Value {
    json!({"order_id":1,"file_name":"dien-tim-GIA.pdf","declared_mime":"application/pdf","data_base64":STANDARD.encode(bytes)})
}
async fn reject(a: &App, u: &str, b: &[u8], status: u16, code: &str) {
    let error = a.send(u, "POST", UPLOAD, &random(), input(b), status).await;
    assert_eq!(error["code"], code);
    assert!(!error["message"].as_str().unwrap().is_ascii());
}

#[tokio::test]
async fn ecg_only_performed_order_role_gate_and_no_partial_write() {
    for modality in ["imaging", "ultrasound"] {
        let (a, _, doctor, _) = fixture(modality).await;
        reject(&a, &doctor, &fake(1, ""), 409, "ECG_ONLY").await;
        a.check("SELECT NOT EXISTS(SELECT FROM v2.imaging_cases) AND NOT EXISTS(SELECT FROM v2.ecg_files)").await;
    }
    let (a, reception, d, t) = fixture("ecg").await;
    reject(&a, &reception, &fake(1, ""), 403, "FORBIDDEN").await;
    for bytes in [
        b"%PDF-1.7\nnot a PDF\n%%EOF".to_vec(),
        fake(2, "wrong_count"),
        fake(2, "duplicate"),
    ] {
        reject(&a, &t, &bytes, 422, "ECG_INVALID_PDF").await;
    }
    for mode in ["encrypted", "script", "action"] {
        reject(&a, &d, &fake(1, mode), 422, "ECG_UNSAFE_PDF").await;
    }
    reject(&a, &d, &fake(21, ""), 422, "ECG_PAGE_LIMIT").await;
    let mut oversized = fake(1, "");
    oversized.resize(MAX + 1, b' ');
    reject(&a, &d, &oversized, 413, "ECG_SIZE_LIMIT").await;
    oversized.resize(MAX + 8192, b' ');
    reject(&a, &d, &oversized, 413, "ECG_SIZE_LIMIT").await;
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.ecg_files)
        AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action='ecg.upload')
        AND NOT EXISTS(SELECT FROM v2.request_receipts WHERE operation='imaging.ecg')",
    )
    .await;
}

#[tokio::test]
async fn ecg_exact_5_mib_twenty_pages_parallel_third_slot_and_audited_reads() {
    let (a, r, d, t) = fixture("ecg").await;
    let largest = synthetic::blank_pdf(20, MAX);
    a.post(&t, UPLOAD, input(&largest)).await;
    let pdf = fake(1, "compressed");
    let id = a.post(&d, UPLOAD, input(&pdf)).await;
    assert_eq!(id, a.post(&d, UPLOAD, input(&pdf)).await);
    let id = id["id"].as_str().unwrap();
    let read = format!("imaging/ecg-file?file_id={id}&purpose=view");
    a.send(&r, "GET", &read, "", Value::Null, 403).await;
    let data = a.get(&t, &read).await;
    assert_eq!(data["file"]["sha256"], hex::encode(Sha256::digest(&pdf)));
    assert_eq!(data["data_base64"], STANDARD.encode(&pdf));
    assert_eq!(a.get(&d, &read.replace("view", "download")).await, data);
    let (left, right) = (random(), random());
    let (l, r) = tokio::join!(
        call(&a.router, &d, "POST", UPLOAD, &left, input(&fake(2, ""))),
        call(&a.router, &t, "POST", UPLOAD, &right, input(&fake(3, "")))
    );
    let (win, loss) = if l.0 == 200 { (l, r) } else { (r, l) };
    assert_eq!((win.0, loss.0), (200, 422));
    assert_eq!(loss.1["code"], "ECG_FILE_LIMIT");
    let info = a.get(&d, ORDER).await;
    assert_eq!(info["ecg_files"].as_array().unwrap().len(), 3);
    assert_eq!(info["ecg_files"][0]["byte_size"], MAX);
    assert_eq!(info["ecg_files"][0]["pages"], 20);
    a.check(
        "SELECT count(*)=3 AND bool_and(e.uploaded_by=a.actor_id AND a.occurred_at IS NOT NULL
        AND e.file_name='dien-tim-GIA.pdf' AND e.order_id=1 AND a.visit_id=1
        AND e.sha256=encode(sha256(decode(data_base64,'base64')),'hex'))
        FROM v2.audit_log a JOIN v2.ecg_files e ON e.id=a.ecg_file_id WHERE action='ecg.upload'",
    )
    .await;
    a.check("SELECT count(*)=2 FROM v2.audit_log WHERE action IN ('ecg.view','ecg.download')")
        .await;
}

#[tokio::test]
async fn ecg_pdf_submission_bookmarks_sha_and_has_no_ultrasound_self_approval() {
    let (a, _, d, t) = fixture("ecg").await;
    a.post(&t, UPLOAD, input(&fake(1, ""))).await;
    let file = a.get(&d, ORDER).await["ecg_files"].clone();
    let id = a
        .post(
            &d,
            "imaging/reports",
            json!({"order_id":1,"expected_template_id":1,"template_code":"FAKE_A",
        "fields":{"conclusion":"Kết luận GIẢ"},"image_ids":[],"submit":true}),
        )
        .await;
    let approval = json!({"order_id":1,"version_id":id["id"]});
    reject(&a, &t, &fake(2, ""), 409, "ECG_LOCKED").await;
    a.send(
        &d,
        "POST",
        "imaging/approve",
        &random(),
        approval.clone(),
        403,
    )
    .await;
    let peer = a.actor("doctor").await;
    a.post(&peer, "imaging/approve", approval).await;
    assert_eq!(
        a.get(&d, ORDER).await["official"]["snapshot"]["ecg_files"],
        file
    );
}
