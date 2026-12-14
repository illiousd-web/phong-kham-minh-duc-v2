//! The real K8/K13/K14/K15 router on disposable PostgreSQL.
//! No live medicine, patients, credentials or bank references.
use super::*;
use store::auth::{Permission, Session};

pub(super) struct Fixture {
    pub(super) app: App,
    pub(super) reception: String,
    pub(super) manager: String,
    keeper: String,
    pub(super) doctor: String,
}

pub(super) async fn fixture() -> Fixture {
    let mut app = App::start().await;
    let admin = app.actor("admin").await;
    let s = Session::begin(&mut app.db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_drugs(include_bytes!("../../../docs/drugs.fake.csv"))
        .await
        .unwrap();
    s.import_icd(b"code,name,parent\nFAKE01,Chan doan gia,\n")
        .await
        .unwrap();
    s.commit().await.unwrap();
    app.db.batch_execute("CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz LANGUAGE sql STABLE AS $$ SELECT TIMESTAMPTZ '2029-12-31 17:00:00+00' $$").await.unwrap();
    let reception = app.actor("reception").await;
    let manager = app.actor("manager").await;
    let keeper = app.actor("stockkeeper").await;
    let doctor = app.actor("doctor").await;
    Fixture {
        app,
        reception,
        manager,
        keeper,
        doctor,
    }
}

impl Fixture {
    pub(super) async fn visit(&self, with_rx: bool, finish: bool, qty: i64) -> i64 {
        let a = &self.app;
        let p = a
            .post(
                &self.reception,
                "patients",
                json!({"full_name":"Người bệnh giả K15"}),
            )
            .await;
        let v = a
            .post(&self.reception, "visits", json!({"patient_id":p["id"]}))
            .await;
        let id = v["id"].as_i64().unwrap();
        a.post(&self.reception, "queue", json!({"visit_id":id,"version":1}))
            .await;
        a.send(
            &self.doctor,
            "PATCH",
            "queue",
            "",
            json!({"visit_id":id,"version":2,"status":"in_progress"}),
            200,
        )
        .await;
        if with_rx {
            a.post(
                &self.doctor,
                "patients/allergies",
                json!({"patient_id":p["id"],"version":1,"state":"none"}),
            )
            .await;
            a.send(
                &self.doctor,
                "PATCH",
                "exams",
                "",
                json!({"visit_id":id,"version":0,"content":{"primary":"FAKE01"}}),
                200,
            )
            .await;
            a.send(&self.doctor,"PATCH","prescriptions","",json!({"visit_id":id,"version":0,"items":[{"drug_code":"FAKE01","dosage":"Cách dùng giả","quantity":qty}]}),200).await;
            if finish {
                a.post(
                    &self.doctor,
                    "exams/finish",
                    json!({"visit_id":id,"visit_version":3,"version":1}),
                )
                .await;
            }
        } else if finish {
            a.send(
                &self.doctor,
                "PATCH",
                "queue",
                "",
                json!({"visit_id":id,"version":3,"status":"completed"}),
                200,
            )
            .await;
        }
        id
    }

    pub(super) async fn stock(&self, lot: &str, expiry: &str, qty: i64) {
        self.app.post(&self.keeper,"stock/receive",json!({"drug_code":"FAKE01","catalog_revision":1,
            "unit":"viên","lot_number":lot,"expires_on":expiry,"received_on":"2029-12-31",
            "pack_unit":"viên","pack_count":qty,"units_per_pack":1,"document":format!("K15-GIA-{lot}"),
            "source":"Nguồn hàng giả"})).await;
    }

    pub(super) async fn prices(&self, version: i64, price: i64) -> i64 {
        let book = self.app.get(&self.reception, "drug-sales/prices").await;
        let revision = book["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["drug_code"] == "FAKE01")
            .unwrap()["catalog_revision"]
            .clone();
        assert!(revision.as_i64().is_some_and(|n| n > 0));
        let result = self
            .app
            .post(
                &self.manager,
                "drug-sales/prices",
                json!({"version":version,"items":[{"drug_code":"FAKE01","catalog_revision":revision,"price":price}]}),
            )
            .await;
        let current = self.app.get(&self.reception, "drug-sales/prices").await;
        assert!(current["version"].as_i64().unwrap() > version);
        if let Some(v) = result["version"].as_i64() {
            assert_eq!(current["version"], v);
        }
        current["version"].as_i64().unwrap()
    }

    async fn available(&self) -> i64 {
        self.app.get(&self.keeper, "stock/available?q=FAKE01").await["items"][0]["available"]
            .as_i64()
            .unwrap()
    }

    pub(super) async fn preview(&self, visit: i64, quantity: i64) -> Value {
        self.app
            .send(
                &self.reception,
                "POST",
                "drug-sales/preview",
                "",
                selection(visit, quantity),
                200,
            )
            .await
    }

    async fn receipt(&self, sale: i64) -> Value {
        self.app.get(&self.reception, "drug-sales/receipts").await["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["sale_id"] == sale)
            .unwrap()
            .clone()
    }

    pub(super) async fn service(&self, id: i64, method: &str, code: Value, expect: u16) -> Value {
        let a = &self.app;
        let prices = a.get(&self.reception, "billing/prices").await;
        let pv = if prices["version"] == 0 {
            a.post(
                &self.manager,
                "billing/prices",
                json!({"version":0,"items":[{"code":"KHAM","name":"Khám bệnh","price":250}]}),
            )
            .await["version"]
                .clone()
        } else {
            prices["version"].clone()
        };
        let p = a
            .get(&self.reception, &format!("billing?visit_id={id}"))
            .await;
        a.post(&self.reception,"billing/select",json!({"visit_id":id,"visit_version":p["visit_version"],"version":p["version"],"price_version":pv,"codes":["KHAM"]})).await;
        let p = a
            .get(&self.reception, &format!("billing?visit_id={id}"))
            .await;
        a.send(
            &self.reception,
            "POST",
            "billing/pay",
            &random(),
            json!({"visit_id":id,"visit_version":p["visit_version"],"version":p["version"],
            "amount":250,"method":method,"transaction_code":code}),
            expect,
        )
        .await
    }
}

fn items(qty: i64) -> Value {
    json!([{"drug_code":"FAKE01","quantity":qty}])
}
fn return_lines(qty: i64, returned: i64) -> Value {
    json!([{"drug_code":"FAKE01","quantity":qty,"returned":returned}])
}
fn selection(visit: i64, qty: i64) -> Value {
    json!({"visit_id":visit,"items":items(qty)})
}
pub(super) fn payment(p: &Value, qty: i64, method: &str, code: Value) -> Value {
    json!({"visit_id":p["visit_id"],"items":items(qty),"preview_token":p["preview_token"],
           "amount":p["total"],"method":method,"transaction_code":code})
}

async fn reject(a: &App, actor: &str, path: &str, body: Value) -> Value {
    let (status, r) = call(&a.router, actor, "POST", path, &random(), body).await;
    assert!(
        matches!(status, 400 | 403 | 404 | 409 | 422),
        "{path}: {status}, {:?}",
        r["code"]
    );
    assert!(r["code"].is_string());
    r
}

#[tokio::test]
async fn k15_only_finalized_partial_sale_reuses_fefo_and_keeps_price_snapshot() {
    let f = fixture().await;
    let a = &f.app;
    let draft = f.visit(true, false, 8).await;
    let no_rx = f.visit(false, true, 8).await;
    let visit = f.visit(true, true, 8).await;
    f.stock("XA", "2030-04-02", 10).await;
    f.stock("GAN", "2030-01-05", 2).await;
    let v1 = f.prices(0, 150).await;
    assert_eq!(a.get(&f.reception, "billing/prices").await["version"], 0);
    for invalid in [draft, no_rx] {
        reject(a, &f.reception, "drug-sales/preview", selection(invalid, 1)).await;
    }
    a.send(
        &f.manager,
        "PATCH",
        "visits",
        "",
        json!({"visit_id":draft,"version":3,
        "status":"cancelled","reason":"Hủy lượt thử có đơn nháp"}),
        200,
    )
    .await;
    reject(a, &f.reception, "drug-sales/preview", selection(draft, 1)).await;
    reject(
        a,
        &f.reception,
        "drug-sales/preview",
        json!({"visit_id":visit,"items":[{"drug_code":"FAKE02","quantity":1}]}),
    )
    .await;
    reject(a, &f.reception, "drug-sales/preview", selection(visit, 9)).await;
    let p = f.preview(visit, 4).await;
    assert_eq!(p["total"], 600);
    assert_eq!(p["lines"][0]["lots"][0]["lot_number"], "GAN");
    assert_eq!(p["lines"][0]["lots"][0]["quantity"], 2);
    assert_eq!(p["lines"][0]["lots"][1]["lot_number"], "XA");
    let mut part = payment(&p, 4, "cash", Value::Null);
    part["amount"] = json!(599);
    reject(a, &f.reception, "drug-sales/pay", part).await;
    assert_eq!(f.available().await, 12);
    reject(
        a,
        &f.reception,
        "drug-sales/pay",
        payment(&p, 4, "transfer", json!(" ")),
    )
    .await;
    assert_eq!(f.available().await, 12);
    let key = random();
    let b = payment(&p, 4, "cash", Value::Null);
    let first = a
        .send(&f.reception, "POST", "drug-sales/pay", &key, b.clone(), 200)
        .await;
    assert_eq!(
        a.send(&f.reception, "POST", "drug-sales/pay", &key, b, 200)
            .await,
        first
    );
    assert_eq!(f.available().await, 8);
    let id = first["sale_id"].as_i64().unwrap();
    let orig = f.receipt(id).await;
    assert_eq!(orig["total"], 600);
    assert_eq!(orig["lines"][0]["price"], 150);
    f.prices(v1, 200).await;
    assert_eq!(f.receipt(id).await, orig);
    let next = f.preview(visit, 4).await;
    assert_eq!(next["total"], 800);
    a.post(
        &f.reception,
        "drug-sales/pay",
        payment(&next, 4, "cash", Value::Null),
    )
    .await;
    assert_eq!(f.available().await, 4);
    reject(a, &f.reception, "drug-sales/preview", selection(visit, 1)).await;
    let ledger = a.get(&f.keeper, "stock/ledger?kind=issue").await;
    assert_eq!(
        ledger["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["delta"].as_i64().unwrap())
            .sum::<i64>(),
        -8
    );
    let l = &ledger["items"][0];
    let lot_page = a.get(&f.keeper, "stock/lots?drug_code=FAKE01").await;
    let lot = lot_page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["lot_id"] == l["lot_id"])
        .unwrap();
    reject(a,&f.keeper,"stock/request",json!({"kind":"reverse","lot_id":l["lot_id"],"version":lot["version"],
       "document":"GIA-K15-KHONG-DAO-QUA-K14","reason":"Mã giả thử đường đảo","original_id":l["id"]})).await;
    assert_eq!(f.available().await, 4);
}

#[tokio::test]
async fn k15_transfer_is_unique_across_service_drug_sale_and_void() {
    let f = fixture().await;
    let a = &f.app;
    let v = f.visit(true, true, 6).await;
    let s = f.visit(false, true, 0).await;
    f.service(s, "transfer", json!(" Mã GIA\u{200b}-12.34 "), 200)
        .await;
    f.stock("KIEM-MA", "2030-01-10", 10).await;
    f.prices(0, 100).await;
    let p = f.preview(v, 2).await;
    let duplicate = a
        .send(
            &f.reception,
            "POST",
            "drug-sales/pay",
            &random(),
            payment(&p, 2, "transfer", json!("magiA_1234")),
            409,
        )
        .await;
    assert_eq!(duplicate["code"], "TRANSFER_CODE_DUPLICATE");
    assert_eq!(f.available().await, 10);
    assert_eq!(
        a.get(&f.reception, "drug-sales/receipts").await["items"],
        json!([])
    );
    let collected = a
        .post(
            &f.reception,
            "drug-sales/pay",
            payment(&p, 2, "transfer", json!("  GiẢ K15-X ")),
        )
        .await;
    let id = collected["sale_id"].as_i64().unwrap();
    assert_eq!(f.receipt(id).await["transaction_code"], "  GiẢ K15-X ");
    a.post(
        &f.manager,
        "drug-sales/cancel",
        json!({"sale_id":id,"reason":"Hủy chứng từ thử; không nhập kho"}),
    )
    .await;
    assert_eq!(f.receipt(id).await["status"], "cancelled");
    assert_eq!(f.available().await, 8);
    let another = f.visit(false, true, 0).await;
    assert_eq!(
        f.service(another, "transfer", json!("gia_k15_x"), 409)
            .await["code"],
        "TRANSFER_CODE_DUPLICATE"
    );
    let printed = a
        .post(
            &f.reception,
            "drug-sales/print",
            json!({"sale_id":id,"print_count":0,"status":"cancelled","refunded":0}),
        )
        .await;
    assert_eq!(printed["status"], "cancelled");
    assert_eq!(printed["print_count"], 1);
    assert_eq!(printed["reprint"], true);
}

#[tokio::test]
async fn k15_discount_partial_returns_and_disposal_preserve_ledger_and_payment() {
    let f = fixture().await;
    let a = &f.app;
    let v = f.visit(true, true, 6).await;
    f.stock("TRA-GIA-1", "2030-01-05", 2).await;
    f.stock("TRA-GIA-2", "2030-01-06", 6).await;
    f.prices(0, 101).await;
    // Manager requests their own preview to approve this exact cart, not
    // a potentially forged discount or an unrelated quote from reception.
    let sale_preview = a
        .send(
            &f.manager,
            "POST",
            "drug-sales/preview",
            "",
            selection(v, 3),
            200,
        )
        .await;
    let mut discount = json!({"visit_id":v,"items":items(3),"preview_token":sale_preview["preview_token"],"amount":2,"reason":"  "});
    reject(a, &f.manager, "drug-sales/discount", discount.clone()).await;
    discount["reason"] = json!("Giảm giả được duyệt");
    a.send(
        &f.reception,
        "POST",
        "drug-sales/discount",
        &random(),
        discount.clone(),
        403,
    )
    .await;
    a.post(&f.manager, "drug-sales/discount", discount).await;
    let p = f.preview(v, 3).await;
    assert_eq!(
        (
            p["gross"].as_i64(),
            p["discount"].as_i64(),
            p["total"].as_i64()
        ),
        (Some(303), Some(2), Some(301))
    );
    let sale = a
        .post(
            &f.reception,
            "drug-sales/pay",
            payment(&p, 3, "cash", Value::Null),
        )
        .await["sale_id"]
        .as_i64()
        .unwrap();
    assert_eq!(f.available().await, 5);
    let key = random();
    let orig = json!({"sale_id":sale,"print_count":0,"status":"paid","refunded":0});
    let r = a
        .send(
            &f.reception,
            "POST",
            "drug-sales/print",
            &key,
            orig.clone(),
            200,
        )
        .await;
    assert_eq!(r["print_count"], 1);
    a.send(&f.reception, "POST", "drug-sales/print", &key, orig, 409)
        .await;
    reject(
        a,
        &f.reception,
        "drug-sales/request",
        json!({"sale_id":sale,"items":return_lines(4,0),"reason":"Quá lượng đã mua thử"}),
    )
    .await;
    reject(
        a,
        &f.reception,
        "drug-sales/request",
        json!({"sale_id":sale,"items":return_lines(1,0),"reason":" "}),
    )
    .await;
    let proposed = a
        .post(
            &f.reception,
            "drug-sales/request",
            json!({"sale_id":sale,"items":return_lines(1,0),"reason":"Trả giả một đơn vị"}),
        )
        .await;
    assert_eq!(proposed["amount"], 100);
    let buy_after_preview = f.receipt(sale).await;
    assert_eq!(buy_after_preview["refunded"], 0);
    let approve = json!({"request_id":proposed["request_id"],"reason":"Xác nhận hoàn giả","method":"transfer","transaction_code":"HOAN15 X"});
    a.send(
        &f.reception,
        "POST",
        "drug-sales/approve",
        &random(),
        approve.clone(),
        403,
    )
    .await;
    let approved = a
        .post(&f.manager, "drug-sales/approve", approve.clone())
        .await;
    assert_eq!(approved["amount"], 100);
    a.send(
        &f.manager,
        "POST",
        "drug-sales/approve",
        &random(),
        approve,
        409,
    )
    .await;
    assert_eq!(f.available().await, 5);
    let p = f.receipt(sale).await;
    assert_eq!(
        (
            p["status"].as_str(),
            p["refunded"].as_i64(),
            p["lines"][0]["returned"].as_i64()
        ),
        (Some("partial_return"), Some(100), Some(1))
    );

    let rows = a.get(&f.keeper, "drug-sales/disposals").await;
    assert_eq!(rows["items"][0]["quantity"], 1);
    assert_eq!(rows["items"][0]["lot_number"], "TRA-GIA-1");
    assert_eq!(rows["items"][0]["delta"], 0);
    let dispose =
        json!({"refund_id":approved["refund_id"],"reason":"Thủ kho xác nhận tiêu hủy dữ liệu giả"});
    a.send(
        &f.reception,
        "POST",
        "drug-sales/dispose",
        &random(),
        dispose.clone(),
        403,
    )
    .await;
    a.post(&f.keeper, "drug-sales/dispose", dispose).await;
    assert_eq!(
        a.get(&f.keeper, "drug-sales/disposals").await["items"][0]["acknowledged"],
        true
    );
    assert_eq!(f.available().await, 5);

    let next = a
        .post(
            &f.reception,
            "drug-sales/request",
            json!({"sale_id":sale,"items":return_lines(2,1),"reason":"Trả giả phần cuối"}),
        )
        .await;
    assert_eq!(next["amount"], 201);
    let second = json!({"request_id":next["request_id"],"reason":"Hoàn giả phần cuối","method":"transfer","transaction_code":"hoan-15x"});
    assert_eq!(
        a.send(
            &f.manager,
            "POST",
            "drug-sales/approve",
            &random(),
            second,
            409
        )
        .await["code"],
        "TRANSFER_CODE_DUPLICATE"
    );
    let final_r = a
        .post(
            &f.manager,
            "drug-sales/approve",
            json!({"request_id":next["request_id"],"reason":"Hoàn giả phần cuối","method":"cash"}),
        )
        .await;
    assert_eq!(final_r["amount"], 201);
    let done = f.receipt(sale).await;
    assert_eq!(done["status"], "returned");
    assert_eq!(done["refunded"], 301);
    assert_eq!(done["total"], 301);
    let reprint = a
        .post(
            &f.reception,
            "drug-sales/print",
            json!({"sale_id":sale,"print_count":1,"status":"returned","refunded":301}),
        )
        .await;
    assert_eq!(reprint["print_count"], 2);
    assert_eq!(reprint["status"], "returned");
    assert_eq!(reprint["reprint"], true);
    reject(
        a,
        &f.reception,
        "drug-sales/request",
        json!({"sale_id":sale,"items":return_lines(1,3),"reason":"Gửi lại số lượng đã hoàn giả"}),
    )
    .await;
    reject(a, &f.reception, "drug-sales/preview", selection(v, 4)).await;
    assert_eq!(f.available().await, 5);
}

#[tokio::test]
async fn k15_stock_failure_rolls_back_sale_and_transfer_reservation() {
    let f = fixture().await;
    let a = &f.app;
    let v = f.visit(true, true, 6).await;
    f.stock("GIA-LO-FAIL", "2030-01-06", 10).await;
    f.prices(0, 125).await;
    let p = f.preview(v, 3).await;
    a.db.batch_execute(
        "CREATE TRIGGER fail_drug_sale_stock BEFORE INSERT ON v2.stock_entries
       FOR EACH ROW EXECUTE FUNCTION v2.reject_record_change()",
    )
    .await
    .unwrap();
    let key = random();
    let body = payment(&p, 3, "transfer", json!("K15-MA-CHUA-CAM-KET"));
    a.send(
        &f.reception,
        "POST",
        "drug-sales/pay",
        &key,
        body.clone(),
        503,
    )
    .await;
    a.check(
        "SELECT NOT EXISTS (SELECT FROM v2.transfer_references WHERE code_key='k15machuacamket')",
    )
    .await;
    assert_eq!(
        a.get(&f.reception, "drug-sales/receipts").await["items"],
        json!([])
    );
    assert_eq!(f.available().await, 10);
    a.db.batch_execute("DROP TRIGGER fail_drug_sale_stock ON v2.stock_entries")
        .await
        .unwrap();
    a.send(&f.reception, "POST", "drug-sales/pay", &key, body, 200)
        .await;
    assert_eq!(f.available().await, 7);
}

#[tokio::test]
async fn k15_two_receptionists_contend_for_same_drug_and_only_one_pays() {
    let f = fixture().await;
    let a = &f.app;
    let left = f.visit(true, true, 6).await;
    let right = f.visit(true, true, 6).await;
    let another = a.actor("reception").await;
    f.stock("GIA-TRANH-LO", "2030-01-06", 7).await;
    f.prices(0, 77).await;
    let pa = f.preview(left, 5).await;
    let pb = a
        .send(
            &another,
            "POST",
            "drug-sales/preview",
            "",
            selection(right, 5),
            200,
        )
        .await;
    let ka = random();
    let kb = random();
    let ba = payment(&pa, 5, "cash", Value::Null);
    let bb = payment(&pb, 5, "cash", Value::Null);
    let anchor: i32 =
        a.db.query_one("SELECT pg_backend_pid()", &[])
            .await
            .unwrap()
            .get(0);
    a.db.batch_execute("BEGIN").await.unwrap();
    a.db.query_one(
        "SELECT code FROM v2.drugs WHERE code='FAKE01' FOR NO KEY UPDATE",
        &[],
    )
    .await
    .unwrap();
    let monitor = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let (one, two, ()) = tokio::join!(
        call(
            &a.router,
            &f.reception,
            "POST",
            "drug-sales/pay",
            &ka,
            ba.clone()
        ),
        call(
            &a.router,
            &another,
            "POST",
            "drug-sales/pay",
            &kb,
            bb.clone()
        ),
        async {
            let wait = tokio::time::timeout(std::time::Duration::from_secs(15), async {
                loop {
                    let n: i64 = monitor
                        .query_one(
                            "WITH RECURSIVE waiting(pid) AS (
                      SELECT $1::int UNION SELECT a.pid FROM pg_stat_activity a JOIN waiting w
                        ON w.pid=ANY(pg_blocking_pids(a.pid)) WHERE a.datname=current_database()
                    ) SELECT count(*)-1 FROM waiting",
                            &[&anchor],
                        )
                        .await
                        .unwrap()
                        .get(0);
                    if n >= 2 {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await;
            a.db.batch_execute("COMMIT").await.unwrap();
            wait.expect("both changed stock transactions must wait at the same physical drug lock");
        }
    );
    assert!(
        matches!((one.0, two.0), (200, 409) | (409, 200)),
        "{one:?}, {two:?}"
    );
    let (user, key, body, result) = if one.0 == 200 {
        (&f.reception, ka, ba, one.1)
    } else {
        (&another, kb, bb, two.1)
    };
    assert_eq!(
        a.send(user, "POST", "drug-sales/pay", &key, body, 200)
            .await,
        result
    );
    assert_eq!(f.available().await, 2);
    assert_eq!(
        a.get(&f.reception, "drug-sales/receipts").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn k15_two_actors_cannot_both_exceed_the_same_locked_order() {
    let f = fixture().await;
    let a = &f.app;
    let v = f.visit(true, true, 5).await;
    let another = a.actor("reception").await;
    f.stock("GIA-TRANH-DON", "2030-01-06", 20).await;
    f.prices(0, 90).await;
    let pa = f.preview(v, 4).await;
    let pb = a
        .send(
            &another,
            "POST",
            "drug-sales/preview",
            "",
            selection(v, 4),
            200,
        )
        .await;
    let (first_key, second_key) = (random(), random());
    let (a1, a2) = tokio::join!(
        call(
            &a.router,
            &f.reception,
            "POST",
            "drug-sales/pay",
            &first_key,
            payment(&pa, 4, "cash", Value::Null)
        ),
        call(
            &a.router,
            &another,
            "POST",
            "drug-sales/pay",
            &second_key,
            payment(&pb, 4, "cash", Value::Null)
        )
    );
    assert!(
        matches!((a1.0, a2.0), (200, 409 | 422) | (409 | 422, 200)),
        "{a1:?}, {a2:?}"
    );
    assert_eq!(f.available().await, 16);
    let rest = f.preview(v, 1).await;
    a.post(
        &f.reception,
        "drug-sales/pay",
        payment(&rest, 1, "cash", Value::Null),
    )
    .await;
    assert_eq!(f.available().await, 15);
    reject(a, &f.reception, "drug-sales/preview", selection(v, 1)).await;
}

#[tokio::test]
async fn k15_sale_permission_does_not_leak_order_or_allow_stock_directly() {
    let f = fixture().await;
    let a = &f.app;
    let admin = a.actor("admin").await;
    let nurse = a.actor("nurse").await;
    let pharmacist = a.actor("pharmacy").await;
    let v = f.visit(true, true, 6).await;
    f.stock("GIA-QUYEN", "2030-01-06", 7).await;
    f.prices(0, 99).await;
    let p = f.preview(v, 1).await;
    for user in [&f.keeper, &f.doctor, &f.reception, &f.manager] {
        assert_eq!(a.get(user, "drug-sales/prices").await["version"], 1);
    }
    for user in [&f.doctor, &f.keeper, &admin, &nurse, &pharmacist] {
        a.send(user, "GET", "drug-sales/orders", "", Value::Null, 403)
            .await;
        a.send(user, "GET", "drug-sales/receipts", "", Value::Null, 403)
            .await;
    }
    for user in [
        &f.keeper,
        &f.doctor,
        &f.manager,
        &admin,
        &nurse,
        &pharmacist,
    ] {
        a.send(
            user,
            "POST",
            "drug-sales/pay",
            &random(),
            payment(&p, 1, "cash", Value::Null),
            403,
        )
        .await;
    }
    a.send(
        &f.reception,
        "POST",
        "stock/preview",
        "",
        json!({"drug_code":"FAKE01","quantity":1}),
        403,
    )
    .await;
    a.send("", "GET", "drug-sales/orders", "", Value::Null, 401)
        .await;
    assert_eq!(f.available().await, 7);
    let order = a.get(&f.reception, "drug-sales/orders").await;
    assert!(order["items"][0]["lines"][0].get("dosage").is_none());
}

#[tokio::test]
async fn k15_cross_workflow_race_claims_a_single_transfer_reference() {
    let f = fixture().await;
    let a = &f.app;
    let sale_visit = f.visit(true, true, 3).await;
    let bill_visit = f.visit(false, true, 0).await;
    let other = a.actor("reception").await;
    f.stock("GIA-TRANH-MA", "2030-01-10", 5).await;
    f.prices(0, 77).await;
    let p = f.preview(sale_visit, 2).await;
    let bill_prices = a
        .post(
            &f.manager,
            "billing/prices",
            json!({"version":0,"items":[{"code":"KHAM","name":"Khám bệnh","price":250}]}),
        )
        .await;
    let v = a
        .get(&other, &format!("billing?visit_id={bill_visit}"))
        .await;
    a.post(&other,"billing/select",json!({"visit_id":bill_visit,"visit_version":v["visit_version"],"version":v["version"],"price_version":bill_prices["version"],"codes":["KHAM"]})).await;
    let bill = a
        .get(&other, &format!("billing?visit_id={bill_visit}"))
        .await;
    let bp = json!({"visit_id":bill_visit,"visit_version":bill["visit_version"],"version":bill["version"],"amount":250,
       "method":"transfer","transaction_code":"GIẢ CÙNG-15"});
    let dp = payment(&p, 2, "transfer", json!("gia_cung.15"));
    let (k1, k2) = (random(), random());
    let (service, sale) = tokio::join!(
        call(&a.router, &other, "POST", "billing/pay", &k1, bp),
        call(&a.router, &f.reception, "POST", "drug-sales/pay", &k2, dp)
    );
    assert!(
        matches!((service.0, sale.0), (200, 409) | (409, 200)),
        "{service:?}, {sale:?}"
    );
    assert_eq!(
        if service.0 == 409 {
            service.1["code"].clone()
        } else {
            sale.1["code"].clone()
        },
        "TRANSFER_CODE_DUPLICATE"
    );
    assert_eq!(f.available().await, if sale.0 == 200 { 3 } else { 5 });
    a.check("SELECT count(*)=1 FROM v2.transfer_references WHERE code_key='giacung15'")
        .await;
    assert_eq!(
        a.get(&f.reception, "drug-sales/receipts").await["items"]
            .as_array()
            .unwrap()
            .len(),
        usize::from(sale.0 == 200)
    );
}

#[tokio::test]
async fn k15_old_order_cannot_dispense_incompatible_catalogue_revision() {
    let mut f = fixture().await;
    let v = f.visit(true, true, 3).await;
    f.prices(0, 99).await;
    let admin = f.app.actor("admin").await;
    let s = Session::begin(&mut f.app.db, &admin, Permission::Admin)
        .await
        .unwrap();
    s.import_drugs(
        "code,name,ingredient,strength\nFAKE01,Thuốc Giả Đỏ,Hoạt Chất Giả Mới,Mức giả đổi\n"
            .as_bytes(),
    )
    .await
    .unwrap();
    s.commit().await.unwrap();
    let a = &f.app;
    a.post(&f.keeper,"stock/receive",json!({"drug_code":"FAKE01","catalog_revision":2,"unit":"viên",
       "lot_number":"GIA-REV-MOI","expires_on":"2030-01-06","received_on":"2029-12-31","pack_unit":"viên",
       "pack_count":7,"units_per_pack":1,"document":"GIA-REV-MOI","source":"Nguồn thử"})).await;
    f.prices(1, 100).await;
    reject(a, &f.reception, "drug-sales/preview", selection(v, 1)).await;
    assert_eq!(f.available().await, 7);
    assert_eq!(
        a.get(&f.reception, "drug-sales/receipts").await["items"],
        json!([])
    );
}

#[tokio::test]
async fn k15_multidrug_payment_rolls_back_even_after_the_first_drug_was_posted() {
    let f = fixture().await;
    let a = &f.app;
    let v = f.visit(true, false, 4).await;
    a.send(
        &f.doctor,
        "PATCH",
        "prescriptions",
        "",
        json!({"visit_id":v,"version":1,"items":[
        {"drug_code":"FAKE01","dosage":"Dữ liệu dùng thuốc giả","quantity":4},
        {"drug_code":"FAKE02","dosage":"Dữ liệu dùng thuốc giả","quantity":3}]}),
        200,
    )
    .await;
    a.post(
        &f.doctor,
        "exams/finish",
        json!({"visit_id":v,"visit_version":3,"version":1}),
    )
    .await;
    f.stock("FAKE-GIA-01", "2030-01-06", 8).await;
    a.post(&f.keeper,"stock/receive",json!({"drug_code":"FAKE02","catalog_revision":1,"unit":"viên",
       "lot_number":"FAKE-GIA-02","expires_on":"2030-01-06","received_on":"2029-12-31","pack_unit":"viên",
       "pack_count":7,"units_per_pack":1,"document":"PHIEU-FAKE-GIA-02","source":"Nguồn thử"})).await;
    a.post(&f.manager,"drug-sales/prices",json!({"version":0,"items":[
      {"drug_code":"FAKE01","catalog_revision":1,"price":51},{"drug_code":"FAKE02","catalog_revision":1,"price":99}]})).await;
    // Reverse request order to exercise stable server lock and Rx order.
    let lines = json!([{"drug_code":"FAKE02","quantity":2},{"drug_code":"FAKE01","quantity":1}]);
    let b = json!({"visit_id":v,"items":lines});
    let q = a
        .send(&f.manager, "POST", "drug-sales/preview", "", b.clone(), 200)
        .await;
    a.post(&f.manager,"drug-sales/discount",json!({"visit_id":v,"items":lines,"preview_token":q["preview_token"],"amount":5,"reason":"Giảm thử"})).await;
    let q = a
        .send(&f.reception, "POST", "drug-sales/preview", "", b, 200)
        .await;
    assert_eq!(q["lines"][0]["net"], 49);
    assert_eq!(q["lines"][1]["net"], 195);
    let pay = json!({"visit_id":v,"items":lines,"preview_token":q["preview_token"],"amount":244,"method":"cash"});
    a.db.batch_execute(
        "CREATE TRIGGER fail_second_drug BEFORE INSERT ON v2.stock_entries
        FOR EACH ROW WHEN(NEW.drug_code='FAKE02') EXECUTE FUNCTION v2.reject_record_change()",
    )
    .await
    .unwrap();
    let key = random();
    a.send(
        &f.reception,
        "POST",
        "drug-sales/pay",
        &key,
        pay.clone(),
        503,
    )
    .await;
    a.check(
        "SELECT NOT EXISTS(SELECT FROM v2.drug_sales) AND
     NOT EXISTS(SELECT FROM v2.stock_sale_issues) AND
     (SELECT count(*) FROM v2.stock_entries)=2",
    )
    .await;
    a.db.batch_execute("DROP TRIGGER fail_second_drug ON v2.stock_entries")
        .await
        .unwrap();
    let sale = a
        .send(&f.reception, "POST", "drug-sales/pay", &key, pay, 200)
        .await;
    let receipt = f.receipt(sale["sale_id"].as_i64().unwrap()).await;
    assert_eq!(receipt["total"], 244);
    assert_eq!(f.available().await, 7);
    assert_eq!(
        a.get(&f.keeper, "stock/available?q=FAKE02").await["items"][0]["available"],
        5
    );
}
