//! Real K10 CLI + disposable local PostgreSQL only. No operational credentials
//! or patient data, no archive artifacts outside the private temporary vault.
use axum::{
    body::{Body, Bytes},
    http::Request,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::{net::TcpStream, task::JoinHandle};
use tokio_postgres::{Client, Config, NoTls, config::Host};
use tower::ServiceExt;

#[path = "backup/kn2_clusters.rs"]
mod kn2_clusters;
#[path = "common/roles.rs"]
mod roles;
#[path = "../../store/tests/fixtures/ecg_pdf.rs"]
mod synthetic;

const DB: &str = "v2_api_test";
const MARKER: &str = "K10-CHỈ-DỮ-LIỆU-GIẢ";

fn key() -> String {
    let mut buf = [0; 32];
    getrandom::fill(&mut buf).unwrap();
    hex::encode(buf)
}

// A finished client task does not imply the PostgreSQL backend has exited.
struct Fixture {
    db: Client,
    driver: JoinHandle<Result<(), tokio_postgres::Error>>,
    config: Config,
}

impl Fixture {
    async fn open(url: &str) -> Self {
        let config: Config = url.parse().unwrap();
        assert_eq!(config.get_dbname(), Some(DB));
        assert!(
            matches!(config.get_hosts(),[Host::Tcp(ip)] if ip.parse::<std::net::IpAddr>().is_ok_and(|i| i.is_loopback()))
        );
        assert!(config.get_hostaddrs().is_empty());
        let (db, conn) = config.connect(NoTls).await.unwrap();
        let driver = tokio::spawn(conn);
        assert_eq!(
            db.query_one("SELECT current_database()::text", &[])
                .await
                .unwrap()
                .get::<_, &str>(0),
            DB
        );
        db.batch_execute("SET TIME ZONE 'UTC'; SET bytea_output='hex'")
            .await
            .unwrap();
        Self { db, driver, config }
    }

    async fn close(mut self) {
        drop(self.db);
        self.driver.await.unwrap().unwrap();
        // On Windows in particular, the server can still be cleaning up this
        // connection and the per-request clients. Observe from a *different*
        // database; never terminate a session or retry the restore command.
        let (observer, connection) = self.config.dbname("postgres").connect(NoTls).await.unwrap();
        let driver = tokio::spawn(connection);
        tokio::time::timeout(Duration::from_secs(15), async {
            let mut poll = tokio::time::interval(Duration::from_millis(20));
            loop {
                poll.tick().await;
                let row = observer.query_one(
                    "SELECT NOT EXISTS (SELECT FROM pg_catalog.pg_stat_activity WHERE datid=d.oid)
                        AND NOT EXISTS (SELECT FROM pg_catalog.pg_locks WHERE locktype='object'
                            AND classid='pg_catalog.pg_database'::regclass AND objid=d.oid)
                     FROM pg_catalog.pg_database d WHERE d.datname=$1",
                    &[&DB],
                ).await.unwrap();
                if row.get::<_, bool>(0) {
                    break;
                }
            }
        })
        .await
        .expect("PostgreSQL did not finish disconnecting the isolated backup fixture");
        drop(observer);
        driver.await.unwrap().unwrap();
    }

    async fn seed(&mut self, url: &str) {
        self.db
            .query_one("SELECT pg_advisory_lock(20261212,4)", &[])
            .await
            .unwrap();
        self.db
            .batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
            .await
            .unwrap();
        store::migrate(&mut self.db).await.unwrap();
        store::auth::bootstrap(&mut self.db, "k10_synthetic", key())
            .await
            .unwrap();
        self.db
            .execute(
                "INSERT INTO v2.patients(full_name,search_name,birth_date,phone)
                         VALUES ($1,'k10',DATE '2000-02-29','+84000000000')",
                &[&MARKER],
            )
            .await
            .unwrap();
        self.db.batch_execute(r#"
            -- Freeze the posting day in this private test DB only.
            CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz LANGUAGE sql STABLE
                AS $$ SELECT TIMESTAMPTZ '2030-01-01 04:00:00+00' $$;
            INSERT INTO v2.user_roles VALUES (1,'doctor');
            INSERT INTO v2.sessions(user_id,token_hash) VALUES (1,decode(repeat('01',32),'hex'));
            INSERT INTO v2.patients(full_name,search_name) VALUES ('Giả lập B','gia lap b');
            INSERT INTO v2.allergy_history(patient_id,actor_id,state,details)
                VALUES (1,1,'present',E'Chất mẫu\nA'),(2,1,'none',NULL);
            INSERT INTO v2.visits(patient_id,registered_at,status,queue_number,doctor_id)
                VALUES (1,'2024-12-31 17:00:00.123456+00','completed',1,1),
                       (2,'2024-12-31 17:01:00+00','in_progress',2,1);
            INSERT INTO v2.queue_counters VALUES ('2025-01-01',2);
            INSERT INTO v2.request_receipts VALUES
                (1,'patients',decode(repeat('00',32),'hex'),decode(repeat('ff',32),'hex'),'{"id":1}');
            INSERT INTO v2.icd VALUES ('FAKE01','Mẫu con','mau con','FAKE02'),('FAKE02','Mẫu gốc','mau goc',NULL);
            INSERT INTO v2.exam_drafts VALUES (2,3,'{"reason":"Thử\tmẫu","temperature_c":36.5}');
            INSERT INTO v2.exam_snapshots(visit_id,revision,doctor_id,content)
                VALUES (1,1,1,'{"diagnoses":[{"code":"FAKE01"}]}');
            INSERT INTO v2.drugs(code,name,name_key,strength,ingredient_count,ingredients_verified)
                VALUES ('FAKE01','Thuốc mẫu','thuoc mau','Mức giả',2,true);
            INSERT INTO v2.drug_ingredients VALUES
                ('FAKE01',1,'Chất X','chat x'),('FAKE01',2,'Chất Y','chat y');
            INSERT INTO v2.prescriptions VALUES
                (1,2,'[{"drug_code":"FAKE01","name":"Thuốc mẫu","strength":"Mức giả","catalog_revision":1,"ingredients":["Chất X","Chất Y"],"quantity":1,"dosage":"Liều mẫu"}]');
            INSERT INTO v2.audit_log(actor_id,action,patient_id,reviewed_patient_ids)
                VALUES (1,'patient.create',1,ARRAY[2]::bigint[]);
            INSERT INTO v2.audit_log(actor_id,action,visit_id,prescription_id,rx_review)
                SELECT 1,'rx.review',1,1,jsonb_build_object('result','NO_AUTOMATIC_MATCH',
                    'allergy',jsonb_build_object('state','present','id',1,'details',E'Chất mẫu\nA'),
                    'prescription_version',version,'review_items',items) FROM v2.prescriptions;
            -- K13 ledger fixture: only fabricated service prices and codes.
            INSERT INTO v2.price_books(version,created_by) VALUES (1,1),(2,1);
            INSERT INTO v2.service_prices VALUES (1,'KHAM','Khám bệnh',123),(2,'KHAM','Khám bệnh',456);
            INSERT INTO v2.bills(visit_id,patient_id,patient_code,patient_name,exam_revision,price_version,version,total,actor_id)
                SELECT 1,id,code,full_name,1,1,1,123,1 FROM v2.patients WHERE id=1;
            INSERT INTO v2.bill_items VALUES(1,1,'KHAM','Khám bệnh',123);
            INSERT INTO v2.transfer_references VALUES ('k13backupgia','K13-BACKUP-GIA','service_payment',1);
            INSERT INTO v2.payments(visit_id,bill_id,amount,method,transaction_code,collector_id,collector_name)
                VALUES(1,1,110,'transfer','K13-BACKUP-GIA',1,'Người thu giả');
            INSERT INTO v2.bill_adjustments(visit_id,bill_id,kind,actor_id,amount_before,amount_after,reason,method)
                VALUES (1,1,'discount',1,123,110,'Giảm giả',NULL),(1,1,'refund',1,110,10,'Hoàn giả','cash');
            INSERT INTO v2.bill_prints(visit_id,bill_id,print_number,actor_id,status)
                VALUES (1,1,1,1,'paid'),(1,1,2,1,'refunded');
            INSERT INTO v2.audit_log(actor_id,action,visit_id,bill_id,amount_before,amount_after,billing_reason)
                VALUES (1,'billing.refund',1,1,110,10,'Hoàn giả');
            INSERT INTO v2.audit_log(actor_id,action,visit_id,bill_id,print_number)
                VALUES (1,'billing.reprint',1,1,2);
            -- A second, unadjusted cash receipt for the next day's correction.
            INSERT INTO v2.visits(patient_id,status,queue_number,doctor_id)
                VALUES (1,'completed',1,1);
            INSERT INTO v2.audit_log(actor_id,action,visit_id) VALUES (1,'queue.complete',3);
            INSERT INTO v2.queue_counters VALUES ('2030-01-01',1);
            INSERT INTO v2.bills(visit_id,patient_id,patient_code,patient_name,price_version,version,total,actor_id)
                SELECT 3,id,code,full_name,2,1,456,1 FROM v2.patients WHERE id=1;
            INSERT INTO v2.bill_items VALUES(2,1,'KHAM','Khám bệnh',456);
            INSERT INTO v2.payments(visit_id,bill_id,amount,method,collector_id,collector_name)
                VALUES(3,2,456,'cash',1,'Người thu giả');
            SELECT setval('v2.bills_id_seq',89,false);
            SELECT setval('v2.patients_id_seq',77,false);
            -- K17: all sample catalog and administrative rows are synthetic.
            INSERT INTO v2.catalog_versions(kind,source_doc,effective_from,sha256,imported_by,row_count)
                VALUES ('province','Văn bản giả','2030-01-01',repeat('1',64),1,1),
                       ('commune','Văn bản giả','2030-01-01',repeat('2',64),1,1);
            INSERT INTO v2.standard_catalog(kind,code,name,search_key,active,import_id)
                VALUES ('province','99','Tỉnh giả','tinh gia',true,1);
            INSERT INTO v2.standard_catalog(kind,code,name,search_key,active,import_id,parent_kind,parent_code,official_code)
                VALUES ('commune','00017','Xã giả','xa gia',false,2,'province','99','00017');
            INSERT INTO v2.catalog_version_items(import_id,kind,code,name,parent_code,aliases,official_code,details)
                VALUES (2,'commune','00017','Xã giả','99','','00017','{}');
            INSERT INTO v2.patient_administrative_history(patient_id,actor_id,before_profile,after_profile)
                VALUES(1,1,'{}','{"province_code":"99"}');
            UPDATE v2.patients SET administrative_version=1,province_code='99',province='Tỉnh giả lúc chọn',
                commune_code='00017',commune='Xã giả lúc chọn',emergency_name='Liên hệ giả' WHERE id=1;
            INSERT INTO v2.practitioner_profiles(user_id,version,print_name,professional_title,license_number,scope,issued_on,issued_at,actor_id)
                VALUES(1,1,'BS Mẫu','Chức danh giả','GP GIA K17','Phạm vi giả','2030-01-01','Nơi cấp giả',1);
            INSERT INTO v2.clinic_profile(version,name,reason,actor_id)
                VALUES(1,'Phòng khám giả','Chạy thử giả',1);
            INSERT INTO v2.audit_log(actor_id,action,catalog_import_id)
                VALUES(1,'catalog.import',2);
            -- K18: a synthetic index with a reserved price key.
            INSERT INTO v2.catalog_versions(kind,source_doc,effective_from,sha256,imported_by,row_count)
                VALUES ('clinical_index','CLS giả','2030-01-01',repeat('3',64),1,1);
            INSERT INTO v2.standard_catalog(kind,code,name,search_key,import_id)
                VALUES ('clinical_index','9900018','CLS giả','cls gia',3);
            INSERT INTO v2.service_prices VALUES (2,'CLS_9900018','CLS giả',90);
            SELECT setval('v2.catalog_versions_id_seq',75,false);

        "#).await.unwrap();
        self.seed_stock(url).await;
        // K20 synthetic imaging data; the previous accounting assertions are
        // unchanged. An approved report and its continued draft survive K10.
        self.db.batch_execute(r#"
            INSERT INTO v2.imaging_imports(source_doc,effective_from,imported_by,row_count,sha256)
              VALUES ('Mẫu GIẢ K20','2030-01-01',1,1,repeat('5',64));
            INSERT INTO v2.imaging_services(import_id,service_code,modality) VALUES(1,'9900018','ecg');
            INSERT INTO v2.imaging_templates VALUES(1,'9900018','FAKE_K20','Phôi GIẢ',
              '[{"key":"conclusion","label":"Kết luận GIẢ","required":true}]');
            INSERT INTO v2.imaging_cases VALUES(1,1,'9900018');
            INSERT INTO v2.imaging_images(id,order_id,position,mime,width,height,sha256,uploaded_by)
              VALUES (repeat('a',32),1,1,'image/png',1,1,encode(sha256(decode('89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de0000000c49444154789c6310f6ac0400014800d6a6fca5a90000000049454e44ae426082','hex')),'hex'),1);
            INSERT INTO v2.imaging_blobs VALUES(repeat('a',32),decode('89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de0000000c49444154789c6310f6ac0400014800d6a6fca5a90000000049454e44ae426082','hex'));
        "#).await.unwrap();
        let pdf = synthetic::blank_pdf(1, 0);
        self.db.execute(
            "INSERT INTO v2.ecg_files(id,order_id,position,file_name,byte_size,pages,sha256,uploaded_by,data_base64)
            SELECT repeat('b',32),1,1,'dien-tim-GIA.pdf',octet_length($1::bytea),1,
               encode(sha256($1),'hex'),1,replace(encode($1,'base64'),chr(10),'')", &[&pdf]).await.unwrap();
        self.db.batch_execute(r#"
            UPDATE v2.ultrasound_settings SET enabled=false,version=2 WHERE id=1;
            INSERT INTO v2.audit_log(actor_id,action,ultrasound_event)
                VALUES(2,'imaging.settings','{"before":true,"enabled":false,"version":2}');
            INSERT INTO v2.audit_log(actor_id,action,visit_id,ecg_file_id)
              VALUES(1,'ecg.upload',2,repeat('b',32));
            INSERT INTO v2.imaging_reports(order_id,template,fields,stage,entered_by)
              VALUES (1,'{"code":"FAKE_K20"}','{"conclusion":"GIẢ"}','submitted',1);
            INSERT INTO v2.imaging_report_images VALUES(1,1,repeat('a',32),1);
            INSERT INTO v2.imaging_approvals(version_id,entered_by,approved_by,snapshot)
              SELECT 1,1,2,jsonb_build_object('images',jsonb_build_array(jsonb_build_object(
                'id',id,'mime',mime,'width',width,'height',height,'sha256',sha256))) FROM v2.imaging_images;
            INSERT INTO v2.imaging_reports(order_id,template,fields,stage,reason,entered_by)
              VALUES(1,'{"code":"FAKE_K20"}','{}','draft','Sửa GIẢ',2);
            INSERT INTO v2.audit_log(actor_id,action,imaging_import_id) VALUES(1,'imaging.import',1);
            INSERT INTO v2.audit_log(actor_id,action,visit_id,imaging_image_id)
              VALUES(1,'imaging.view',2,repeat('a',32));
            INSERT INTO v2.document_prints(kind,document_id,visit_id,revision,print_number,actor_id,snapshot,paper)
              VALUES('imaging',1,2,'1',1,1,'{"title":"K21 GIẢ","lines":["Phiếu GIẢ"]}','A5');
            INSERT INTO v2.audit_log(actor_id,action,visit_id,document_print_id) VALUES(1,'print.issue',2,1);
            UPDATE v2.print_paper_defaults SET paper='F4' WHERE kind='imaging';
            INSERT INTO v2.print_paper_changes(actor_id,kind,old_paper,new_paper) VALUES(1,'imaging','A4','F4');
            INSERT INTO v2.audit_log(actor_id,action,print_paper_change_id) VALUES(1,'print.paper_change',1);
            -- K22: keep the current appointment, its immutable events and paper issue together.
            INSERT INTO v2.appointments(patient_id,visit_id,scheduled_at,reason,preparation,status,
                version,created_by,updated_by)
              VALUES(1,1,'2030-02-01 10:30+07','Hẹn GIẢ','Chuẩn bị GIẢ','cancelled',3,1,2);
            INSERT INTO v2.appointment_events(appointment_id,version,actor_id,occurred_at,action,
                old_scheduled_at,new_scheduled_at,old_status,new_status,cancel_reason)
              VALUES (1,1,1,'2030-01-01 08:00+07','create',NULL,'2030-02-01 09:30+07',NULL,'scheduled',NULL),
                     (1,2,2,'2030-01-01 08:01+07','reschedule','2030-02-01 09:30+07','2030-02-01 10:30+07','scheduled','scheduled',NULL),
                     (1,3,2,'2030-01-01 08:02+07','cancel','2030-02-01 10:30+07','2030-02-01 10:30+07','scheduled','cancelled','Hủy GIẢ');
            INSERT INTO v2.audit_log(actor_id,action,visit_id)
              VALUES(1,'appointment.create',1),(2,'appointment.reschedule',1),(2,'appointment.cancel',1);
            INSERT INTO v2.document_prints(kind,document_id,visit_id,revision,print_number,actor_id,snapshot,paper)
              VALUES('appointment',1,1,'3',1,2,'{"title":"GIẤY HẸN","lines":["Giấy hẹn GIẢ"],"appointment_cancelled":true}','A4');
            INSERT INTO v2.audit_log(actor_id,action,visit_id,document_print_id)
              SELECT 2,'print.issue',1,id FROM v2.document_prints WHERE kind='appointment';

        "#).await.unwrap();
        self.seed_group_exam().await;
    }

    async fn seed_group_exam(&self) {
        // K25: all names, services, amounts and references are synthetic. The
        // contract was signed before the current package changed price.
        self.db.batch_execute(r#"
            INSERT INTO v2.ksk_companies(code,name,active,search)
              VALUES('DN_GIA','Doanh nghiệp GIẢ',true,'dn_gia doanh nghiep gia');
            INSERT INTO v2.ksk_packages(code,name,items,amount,active,search)
              VALUES('GOI_GIA','Gói GIẢ','[{"code":"DV_GIA","name":"Dịch vụ GIẢ","price":250}]',250,true,'goi gia');
            INSERT INTO v2.ksk_contracts(company_id,package_id,package_version,number,signed_on,
                valid_from,valid_to,value,status,snapshot,amount)
              SELECT 1,id,version,'HD-GIA','2030-01-01','2030-01-01','2030-01-31',250,
                  'active',jsonb_build_object('code',code,'name',name,'items',items),amount
              FROM v2.ksk_packages;
            UPDATE v2.ksk_packages SET amount=333,items=jsonb_set(items,'{0,price}','333'),version=2;
            INSERT INTO v2.ksk_batches(contract_id,name,exam_date,amount)
              VALUES(1,'Đợt GIẢ','2030-01-02',250);
            INSERT INTO v2.visits(patient_id,registered_at) VALUES(1,v2.clinic_now());
            INSERT INTO v2.ksk_members(batch_id,member_code,full_name,search_name,birth_date,
                patient_id,visit_id,amount,admitted_at,admitted_by)
              SELECT 1,'NV_GIA',p.full_name,p.search_name,p.birth_date,p.id,v.id,250,v.registered_at,2
              FROM v2.patients p JOIN v2.visits v ON v.patient_id=p.id WHERE v.status='registered';
            INSERT INTO v2.ksk_events(actor_id,action,entity_id,details)
              SELECT admitted_by,'ksk.admit',id,jsonb_build_object('id',id,'visit_id',visit_id)
              FROM v2.ksk_members;
            INSERT INTO v2.transfer_references VALUES
              ('k25thugia','K25-THU-GIA','ksk_payment',1),('k25hoangia','K25-HOAN-GIA','ksk_refund',2);
            INSERT INTO v2.ksk_postings(batch_id,kind,original_id,amount,method,transaction_code,
                note,actor_id,actor_name,due,paid_before,paid_after,company_name,contract_number,batch_name)
              VALUES(1,'pay',NULL,200,'transfer','K25-THU-GIA',NULL,2,'Quản lý GIẢ',250,0,200,'Doanh nghiệp GIẢ','HD-GIA','Đợt GIẢ'),
                    (1,'refund',1,50,'transfer','K25-HOAN-GIA','Hoàn GIẢ',2,'Quản lý GIẢ',250,200,150,'Doanh nghiệp GIẢ','HD-GIA','Đợt GIẢ');
            INSERT INTO v2.audit_log(actor_id,action,ksk_posting_id,amount_before,amount_after)
              SELECT actor_id,'ksk.'||kind,id,paid_before,paid_after FROM v2.ksk_postings;
            INSERT INTO v2.settlement_matches(day,code_key,matched,actor_id)
              VALUES('2030-01-02','k25thugia',true,2),('2030-01-02','k25hoangia',true,2);
            INSERT INTO v2.document_prints(kind,document_id,revision,print_number,actor_id,snapshot,paper)
              VALUES('ksk_receipt',1,'1',1,2,'{"title":"K25 GIẢ","lines":["Thu GIẢ"]}','A4');
            INSERT INTO v2.audit_log(actor_id,action,document_print_id)
              SELECT 2,'print.issue',id FROM v2.document_prints WHERE kind='ksk_receipt';
            -- K27 synthetic snapshot from before the refund. Restore the
            -- confirmed values, not a fresh calculation from the live ledger.
            UPDATE v2.ksk_contracts SET status='closed',version=version+1 WHERE id=1;
            INSERT INTO v2.ksk_contract_settlements(contract_id,actor_id,snapshot,source_version)
              VALUES(1,2,'{"company_id":1,"contract_number":"HD-GIA","planned_count":1,
                "admitted_count":1,"examined_count":0,"unit_price":250,"due":250,
                "collected":200,"refunded":0,"cancelled":0,"paid":200,"remaining":50}',repeat('a',64));
            INSERT INTO v2.ksk_events(actor_id,action,entity_id,details)
              SELECT actor_id,'ksk.confirm_settlement',contract_id,
                jsonb_build_object('source_version',source_version,'from','draft','to','confirmed')
              FROM v2.ksk_contract_settlements;
            INSERT INTO v2.audit_log(actor_id,action) VALUES(2,'ksk.confirm_settlement');
            INSERT INTO v2.request_receipts
              SELECT actor_id,'ksk.confirm_settlement',decode(repeat('66',32),'hex'),
                decode(repeat('77',32),'hex'),jsonb_build_object(
                'contract_id',contract_id,'status','confirmed','snapshot',snapshot,
                'confirmed_by',actor_id,'confirmed_at',confirmed_at,
                'can_confirm',false,'source_version',source_version)
              FROM v2.ksk_contract_settlements;
            SELECT setval('v2.ksk_postings_id_seq',81,false);
        "#).await.unwrap();
        // Physical order is not a replay order. Rebuild the heap so the
        // reversal comes before the payment; restore must still replay by ID.
        self.db
            .batch_execute(
                "CREATE INDEX k25_reverse_heap ON v2.ksk_postings(id DESC);
                 CLUSTER v2.ksk_postings USING k25_reverse_heap;
                 DROP INDEX v2.k25_reverse_heap;",
            )
            .await
            .unwrap();
    }

    async fn seed_stock(&self, url: &str) {
        // Exercise stock API in the same scratch DB so round-trip includes
        // real stock projections, pending approvals, allocations and audit.
        let manager: i64 = self.db.query_one(
            "INSERT INTO v2.users(username,display_name,password_hash)
                SELECT 'k14_ql_gia','Quản lý kho giả',password_hash FROM v2.users WHERE id=1 RETURNING id",
            &[],
        ).await.unwrap().get(0);
        self.db
            .execute(
                "INSERT INTO v2.user_roles VALUES (1,'stockkeeper'),(1,'reception'),($1,'manager')",
                &[&manager],
            )
            .await
            .unwrap();
        let keeper_token = key();
        let manager_token = key();
        let keeper_hash = Sha256::digest(keeper_token.as_bytes());
        let manager_hash = Sha256::digest(manager_token.as_bytes());
        self.db
            .execute(
                "INSERT INTO v2.sessions(user_id,token_hash) VALUES (1,$1),($2,$3)",
                &[&&keeper_hash[..], &manager, &&manager_hash[..]],
            )
            .await
            .unwrap();
        let router = api::router(url.into());
        let send = |token: &str, method: &str, path: &str, json: serde_json::Value| {
            let req = Request::builder()
                .method(method)
                .uri(format!("/api/v2/{path}"))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .header("idempotency-key", key())
                .body(Body::from(json.to_string()))
                .unwrap();
            let r = router.clone();
            async move {
                let response = r.oneshot(req).await.unwrap();
                let status = response.status();
                let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
                    .await
                    .unwrap();
                let result: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(status, 200, "backup fixture: {:?}", result["code"]);
                result
            }
        };
        let j = serde_json::Value::Null;
        use serde_json::json;
        send(
            &keeper_token,
            "POST",
            "stock/receive",
            json!({"drug_code":"FAKE01","catalog_revision":1,"unit":"viên",
          "lot_number":"K14-BACKUP-GIA","expires_on":"2099-01-01","received_on":"2026-01-01",
          "pack_unit":"hộp","pack_count":3,"units_per_pack":6,
          "document":"K14-BACKUP-GIA-NHAP","source":"Nguồn kho giả"}),
        )
        .await;
        // K24: synthetic policy in two versions, activated after the K14
        // receipt. Its opening is 18, not the final quantity 10 at backup.
        for (version, max_quantity) in [(0, None), (1, Some(5))] {
            send(
                &manager_token,
                "POST",
                "controlled-stock/policy",
                json!({"drug_code":"FAKE01","version":version,"catalog_revision":1,"group_code":"restricted",
                    "max_quantity":max_quantity,"reason":"Cấu hình GIẢ cho K10"}),
            )
            .await;
        }
        let plan = send(
            &keeper_token,
            "POST",
            "stock/preview",
            json!({"drug_code":"FAKE01","quantity":5}),
        )
        .await;
        send(
            &keeper_token,
            "POST",
            "stock/issue",
            json!({"drug_code":"FAKE01","quantity":5,
          "preview_token":plan["preview_token"],"document":"K14-BACKUP-GIA-XUAT"}),
        )
        .await;
        let list = send(
            &keeper_token,
            "GET",
            "stock/lots?drug_code=FAKE01",
            j.clone(),
        )
        .await;
        let lot = &list["items"][0];
        assert_eq!(lot["balance"], 13);
        send(
            &keeper_token,
            "POST",
            "stock/request",
            json!({"kind":"dispose","lot_id":lot["lot_id"],"version":lot["version"],
          "quantity":2,"document":"K14-BACKUP-GIA-HUY","reason":"Kiểm kê dữ liệu giả"}),
        )
        .await;
        let q = send(&manager_token, "GET", "stock/requests", j.clone()).await;
        send(
            &manager_token,
            "POST",
            "stock/approve",
            json!({"request_id":q["items"][0]["request_id"]}),
        )
        .await;
        let list = send(
            &keeper_token,
            "GET",
            "stock/lots?drug_code=FAKE01",
            j.clone(),
        )
        .await;
        let lot = &list["items"][0];
        assert_eq!(lot["balance"], 11);
        send(&keeper_token,"POST","stock/request",json!({"kind":"adjust","lot_id":lot["lot_id"],"version":lot["version"],
          "quantity":10,"document":"K14-BACKUP-GIA-DEM","reason":"Điều chỉnh dữ liệu giả chưa duyệt"})).await;
        // K15: real purchase, return, stock-disposal and separate print
        // issuances. Preserve both raw transfer references and their keys.
        send(
            &manager_token,
            "POST",
            "drug-sales/prices",
            json!({"version":0,"items":[{"drug_code":"FAKE01","catalog_revision":1,"price":321}]}),
        )
        .await;
        let pick = json!({"visit_id":1,"items":[{"drug_code":"FAKE01","quantity":1}]});
        let offer = send(&keeper_token, "POST", "drug-sales/preview", pick).await;
        let sale=send(&keeper_token,"POST","drug-sales/pay",json!({"visit_id":1,"items":[{"drug_code":"FAKE01","quantity":1}],
          "preview_token":offer["preview_token"],"method":"transfer","transaction_code":" K15-BACKUP GIA BAN ","amount":321})).await;
        send(
            &keeper_token,
            "POST",
            "drug-sales/print",
            json!({"sale_id":sale["sale_id"],"print_count":0,"refunded":0,"status":"paid"}),
        )
        .await;
        let req=send(&keeper_token,"POST","drug-sales/request",json!({"sale_id":sale["sale_id"],
          "items":[{"drug_code":"FAKE01","quantity":1,"returned":0}],"reason":"Trả thuốc dữ liệu giả"})).await;
        let refund=send(&manager_token,"POST","drug-sales/approve",json!({"request_id":req["request_id"],
          "reason":"Hoàn tiền dữ liệu giả","method":"transfer","transaction_code":"K15-BACKUP GIA HOAN"})).await;
        send(
            &keeper_token,
            "POST",
            "drug-sales/dispose",
            json!({"refund_id":refund["refund_id"],"reason":"Xác nhận hủy dữ liệu giả"}),
        )
        .await;
        send(
            &keeper_token,
            "POST",
            "drug-sales/print",
            json!({"sale_id":sale["sale_id"],"print_count":1,"refunded":321,"status":"returned"}),
        )
        .await;
        let after = send(&keeper_token, "GET", "stock/lots?drug_code=FAKE01", j).await;
        assert_eq!(after["items"][0]["balance"], 10);
        self.seed_settlement(&keeper_token, &manager_token, send)
            .await;
        self.db
            .execute(
                "DELETE FROM v2.sessions WHERE token_hash IN ($1,$2)",
                &[&&keeper_hash[..], &&manager_hash[..]],
            )
            .await
            .unwrap();
    }

    async fn seed_settlement<Fut>(
        &self,
        reception: &str,
        manager: &str,
        send: impl Fn(&str, &str, &str, serde_json::Value) -> Fut,
    ) where
        Fut: std::future::Future<Output = serde_json::Value>,
    {
        // Exercise real K16 routes: historical handovers, one manual match,
        // a closed snapshot, immutable audit and a linked next-day correction.
        use serde_json::{Value, json};
        let read = || send(manager, "GET", "settlement", Value::Null);
        let post = |actor: &str, op: &str, day: &Value, mut args: Value| {
            args["day"] = day["day"].clone();
            args["version"] = day["version"].clone();
            send(actor, "POST", &format!("settlement/{op}"), args)
        };
        // CLS: discount approved before a single full payment. A pending
        // refund must not change the receipt or the day's settlement.
        let order = send(
            reception,
            "POST",
            "cls/orders",
            json!({"visit_id":2,"code":"9900018"}),
        )
        .await;
        let id = &order["id"];
        let discount = send(
            reception,
            "POST",
            "cls/adjustments",
            json!({"order_id":id,"kind":"discount","amount":20,"reason":"Giảm giả"}),
        )
        .await;
        send(
            manager,
            "POST",
            "cls/adjustments/decide",
            json!({"request_id":discount["id"],"decision":"approve"}),
        )
        .await;
        let payment = send(
            reception,
            "POST",
            "cls/payments",
            json!({"order_id":id,"expected_remaining":70,"amount":70,
                "method":"transfer","transaction_code":"K18-BACKUP-GIA"}),
        )
        .await;
        assert_eq!(payment["remaining"], 0);
        send(reception, "POST", "cls/perform", json!({"order_id":id})).await;
        // K19 synthetic catalogue and approved/pending versions, independent of K18 money.
        self.db.batch_execute(r#"
            INSERT INTO v2.lab_imports(source_doc,effective_from,imported_by,row_count,sha256)
              VALUES ('Tệp GIẢ K19','2030-01-01',1,1,repeat('4',64));
            INSERT INTO v2.lab_indicators(import_id,service_code,code,name,unit,value_type,decimals,display_order,active)
              VALUES (1,'9900018','FAKE_K19','Chỉ số GIẢ','đơn vị GIẢ','number',2,1,true);
            INSERT INTO v2.lab_ranges(import_id,service_code,code,low,high,critical_low,critical_high)
              VALUES (1,'9900018','FAKE_K19',800000.25,850000.75,700000,950000);
            INSERT INTO v2.lab_result_versions(order_id,import_id,service_code,code,name,unit,value,flag,reference,entered_by)
              VALUES (1,1,'9900018','FAKE_K19','Chỉ số GIẢ','đơn vị GIẢ','950000','critical',
                     '{"low":"800000.25","high":"850000.75","critical_high":"950000"}',1);
            INSERT INTO v2.lab_result_approvals(version_id,entered_by,approved_by) VALUES (1,1,2);
            INSERT INTO v2.lab_result_versions(order_id,import_id,service_code,code,name,unit,value,flag,reference,reason,entered_by)
              VALUES(1,1,'9900018','FAKE_K19','Chỉ số GIẢ','đơn vị GIẢ','810000','normal',
                     '{"low":"800000.25","high":"850000.75","critical_high":"950000"}','Điều chỉnh GIẢ',2);
            INSERT INTO v2.audit_log(actor_id,action,lab_import_id) VALUES(1,'lab.import',1);
        "#).await.unwrap();

        let refund = send(
            reception,
            "POST",
            "cls/adjustments",
            json!({"order_id":id,"kind":"refund","reason":"Hoàn giả","amount":30,
                "method":"transfer","transaction_code":"K18-HOAN-GIA"}),
        )
        .await;
        let first = read().await;
        assert_eq!(first["service_revenue"], 536);
        assert_eq!(first["pending"], 0);
        assert_eq!(first["cash"], 356);
        assert_eq!(first["transfer"], 180);
        assert!(
            first["transfers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["source"] == "cls_payment"
                    && t["record_id"] == payment["id"]
                    && t["receipt_id"] == *id)
        );
        assert_eq!(first["day"], "2030-01-01");
        post(
            reception,
            "match",
            &first,
            json!({"code_key":"k13backupgia","matched":true}),
        )
        .await;
        let day = read().await;
        post(
            reception,
            "match",
            &day,
            json!({"code_key":"k18backupgia","matched":true}),
        )
        .await;
        let day = read().await;
        post(reception, "handover", &day, json!({"counted_cash":350})).await;
        let day = read().await;
        post(
            manager,
            "return",
            &day,
            json!({"handover_id":day["handover_id"],"reason":"Đếm lại tiền mẫu"}),
        )
        .await;
        let day = read().await;
        post(reception, "handover", &day, json!({"counted_cash":355})).await;
        self.db
            .batch_execute(
                "SELECT setval('v2.settlement_assignments_id_seq',73,false);
                 CREATE OR REPLACE FUNCTION v2.clinic_now() RETURNS timestamptz LANGUAGE sql STABLE
                 AS $$ SELECT TIMESTAMPTZ '2030-01-02 04:00:00+00' $$",
            )
            .await
            .unwrap();
        let previous = || send(manager, "GET", "settlement?day=2030-01-01", Value::Null);
        let day = previous().await;
        post(
            manager,
            "close",
            &day,
            json!({"handover_id":day["handover_id"],"reason":"Lệch giả, còn mã thử chưa khớp"}),
        )
        .await;
        let closed = previous().await;
        assert_eq!(closed["status"], "closed");
        assert_eq!(closed["unmatched"], 2);
        assert_eq!(closed["cash_difference"], -1);
        // No collector on the new day: only an explicit assignment gives
        // reception access. The decision must survive a restore as well.
        let today = read().await;
        post(
            manager,
            "assign",
            &today,
            json!({"receptionist_id":1,"reason":"Phân công bàn giao ngày thử"}),
        )
        .await;
        let today = read().await;
        assert_eq!(today["assigned_to"], 1);
        post(
            manager,
            "correct",
            &today,
            json!({"original_day":first["day"],"source":"service",
            "record_id":2,"amount":-1,"reason":"Điều chỉnh phiếu giả"}),
        )
        .await;
        assert_eq!(read().await["correction"], -1);
        // Refund on the approval date. Match its own transfer reference
        // and leave both the original payment and the closed day untouched.
        send(
            manager,
            "POST",
            "cls/adjustments/decide",
            json!({"request_id":refund["id"],"decision":"approve"}),
        )
        .await;
        let today = read().await;
        assert_eq!(today["pending"], 0);
        assert_eq!(today["refund"], 30);
        assert_eq!(today["transfer"], -30);
        assert_eq!(today["service_revenue"], -31);
        assert_eq!(today["transfers"][0]["source"], "cls_refund");
        assert_eq!(today["transfers"][0]["record_id"], refund["id"]);
        assert_eq!(today["transfers"][0]["receipt_id"], *id);
        post(
            reception,
            "match",
            &today,
            json!({"code_key":"k18hoangia","matched":true}),
        )
        .await;
        assert_eq!(read().await["unmatched"], 0);
        assert_eq!(previous().await, closed);

        // A synthetic independent K8 code, edited and then reverted. K10
        // must restore the FIRST mismatch as well as the locked snapshot:
        // comparing just the current catalog would incorrectly re-arm it.
        self.db
            .batch_execute(
                "INSERT INTO v2.drugs(code,name,name_key,strength,ingredients_verified)
               VALUES('FAKE24','Thuốc GIẢ K24','thuoc gia k24','Mức GIẢ A',true);
             INSERT INTO v2.drug_ingredients VALUES('FAKE24',1,'Chất GIẢ','chat gia');
             INSERT INTO v2.controlled_policies(drug_code,version,group_code,reason,actor_id)
               VALUES('FAKE24',1,'restricted','Phân loại GIẢ K24',1);",
            )
            .await
            .unwrap();
        for strength in ["Mức GIẢ B", "Mức GIẢ A"] {
            self.db
                .execute(
                    "UPDATE v2.drugs SET strength=$1,revision=revision+1 WHERE code='FAKE24'",
                    &[&strength],
                )
                .await
                .unwrap();
        }
    }

    // Independent digest of every business table (including generated columns)
    // and the next-ID state. No old session may be revived. The KN2 source
    // seal is intentionally rebound to the target and checked separately.
    async fn digest(&self) -> String {
        let mut hash = Sha256::new();
        for table in [
            "schema_migrations",
            "roles",
            "users",
            "user_roles",
            "patients",
            "allergy_history",
            "visits",
            "appointments",
            "appointment_events",
            "ksk_companies",
            "ksk_packages",
            "ksk_contracts",
            "ksk_batches",
            "ksk_members",
            "ksk_events",
            "ksk_postings",
            "ksk_contract_settlements",
            "queue_counters",
            "request_receipts",
            "icd",
            "exam_drafts",
            "exam_snapshots",
            "drugs",
            "drug_ingredients",
            "prescriptions",
            "price_books",
            "service_prices",
            "bills",
            "bill_items",
            "cls_orders",
            "cls_payments",
            "cls_performed",
            "lab_imports",
            "lab_indicators",
            "lab_ranges",
            "lab_result_versions",
            "lab_result_approvals",
            "imaging_imports",
            "imaging_services",
            "imaging_templates",
            "imaging_cases",
            "imaging_images",
            "imaging_blobs",
            "ecg_files",
            "ultrasound_settings",
            "imaging_reports",
            "document_prints",
            "print_paper_defaults",
            "print_paper_changes",
            "imaging_report_images",
            "imaging_approvals",
            "cls_adjustment_requests",
            "cls_adjustment_decisions",
            "transfer_references",
            "payments",
            "bill_adjustments",
            "bill_prints",
            "stock_units",
            "stock_lots",
            "stock_documents",
            "stock_entries",
            "stock_approvals",
            "controlled_policies",
            "controlled_identity_events",
            "controlled_ledger",
            "drug_price_books",
            "drug_prices",
            "drug_discounts",
            "drug_sales",
            "drug_return_requests",
            "drug_refunds",
            "drug_rejections",
            "drug_cancellations",
            "drug_prints",
            "stock_sale_issues",
            "stock_return_disposals",
            "stock_disposal_acknowledgments",
            "settlement_assignments",
            "settlement_handovers",
            "settlement_returns",
            "settlement_matches",
            "settlement_closures",
            "settlement_corrections",
            "catalog_versions",
            "standard_catalog",
            "catalog_version_items",
            "patient_administrative_history",
            "clinic_profile",
            "practitioner_profiles",
            "audit_log",
        ] {
            hash.update(table);
            let sql = format!("SELECT to_jsonb(t)::text FROM v2.{table} t ORDER BY 1");
            for row in self.db.query(&sql, &[]).await.unwrap() {
                hash.update(row.get::<_, &str>(0));
                hash.update([0]);
            }
        }
        for table in [
            "users",
            "patients",
            "visits",
            "appointments",
            "ksk_companies",
            "ksk_packages",
            "ksk_contracts",
            "ksk_batches",
            "ksk_members",
            "ksk_events",
            "ksk_postings",
            "allergy_history",
            "cls_orders",
            "cls_payments",
            "lab_imports",
            "lab_ranges",
            "lab_result_versions",
            "imaging_imports",
            "imaging_reports",
            "document_prints",
            "print_paper_changes",
            "cls_adjustment_requests",
            "bills",
            "stock_lots",
            "stock_documents",
            "stock_entries",
            "controlled_ledger",
            "drug_discounts",
            "drug_sales",
            "drug_return_requests",
            "drug_refunds",
            "settlement_assignments",
            "settlement_handovers",
            "settlement_matches",
            "settlement_corrections",
            "catalog_versions",
            "patient_administrative_history",
            "audit_log",
        ] {
            let sql = format!("SELECT last_value,is_called FROM v2.{table}_id_seq");
            let row = self.db.query_one(&sql, &[]).await.unwrap();
            hash.update(row.get::<_, i64>(0).to_be_bytes());
            hash.update([u8::from(row.get::<_, bool>(1))]);
        }
        hex::encode(hash.finalize())
    }

    async fn check(&self, expected: &str, sessions: i64) {
        assert_eq!(self.digest().await, expected);
        let n: i64 = self
            .db
            .query_one("SELECT count(*) FROM v2.sessions", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(n, sessions);
    }
}

struct Cli {
    url: String,
    key: String,
}

impl Cli {
    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_api"));
        cmd.env("V2_DATABASE_URL", &self.url)
            .env_remove("V2_TLS_DIR")
            .env_remove("V2_TLS_NAME")
            .env_remove("V2_BACKUP_KEY")
            .stdin(Stdio::null());
        cmd
    }

    #[track_caller]
    fn run(&self, command: &str, path: &Path, extra: &[&str], succeeds: bool) -> String {
        let mut cmd = self.command();
        if command == "backup-verify" {
            cmd.env_remove("V2_DATABASE_URL");
        }
        let out = cmd
            .env("V2_BACKUP_KEY", &self.key)
            .arg(command)
            .arg(path)
            .args(extra)
            .output()
            .unwrap();
        for output in [&out.stderr, &out.stdout] {
            let text = String::from_utf8_lossy(output);
            for private in [self.url.as_str(), self.key.as_str(), MARKER] {
                assert!(!text.contains(private), "{command} disclosed private data");
            }
        }
        assert_eq!(
            out.status.success(),
            succeeds,
            "{command} unexpected outcome: {} ({})",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    #[track_caller]
    fn replace(&self, source: &Path, safety: &Path, succeeds: bool) -> String {
        self.run(
            "restore",
            source,
            &["--replace", DB, "--safety-dir", safety.to_str().unwrap()],
            succeeds,
        )
    }
}

fn archives(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("mdv2-")
        })
        .collect()
}

fn only_archive(dir: &Path) -> PathBuf {
    let entries = archives(dir);
    assert_eq!(entries.len(), 1);
    entries.into_iter().next().unwrap()
}

#[tokio::test]
async fn backup_and_restore_are_not_network_routes() {
    for router in [
        api::router(String::new()),
        api::https_router(String::new(), 0),
    ] {
        for path in ["backup-init", "backup", "backup-verify", "restore"] {
            for method in ["GET", "POST"] {
                let req = Request::builder()
                    .uri(format!("/api/v2/{path}"))
                    .method(method)
                    .body(Body::empty())
                    .unwrap();
                let response = router.clone().oneshot(req).await.unwrap();
                assert_eq!(response.status(), 404);
            }
        }
    }
}

struct TestServer(Child);

impl Drop for TestServer {
    fn drop(&mut self) {
        // Only the child started here, never PostgreSQL or a client session.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn running_service_blocks_replace(cli: &Cli, runtime: &str, archive: &Path, safety: &Path) {
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = socket.local_addr().unwrap();
    drop(socket);
    let mut server = TestServer(
        cli.command()
            .env("V2_DATABASE_URL", runtime)
            .env("V2_BIND", addr.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            assert!(
                server.0.try_wait().unwrap().is_none(),
                "test service exited during startup"
            );
            if TcpStream::connect(addr).await.is_ok() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("test service did not start");
    assert!(cli.replace(archive, safety, false).contains("còn kết nối"));
    assert!(server.0.try_wait().unwrap().is_none());
    TcpStream::connect(addr).await.unwrap();
    assert!(archives(safety).is_empty());
}

async fn busy_connections_block_replace(cli: &Cli, archive: &Path, safety: &Path) {
    let fixture = Fixture::open(&cli.url).await;
    // A plain idle connection is enough. The original connection must survive.
    assert!(cli.replace(archive, safety, false).contains("còn kết nối"));
    fixture
        .db
        .batch_execute("CREATE TEMP TABLE k10_busy (n int)")
        .await
        .unwrap();
    // COPY keeps a real statement active until the client releases the stream.
    let copy = fixture
        .db
        .copy_in::<_, Bytes>("COPY k10_busy FROM STDIN")
        .await
        .unwrap();
    assert!(cli.replace(archive, safety, false).contains("còn kết nối"));
    drop(copy);
    fixture.db.query_one("SELECT 1", &[]).await.unwrap();
    fixture.close().await;
    assert!(archives(safety).is_empty());
}

fn rejected_archives(cli: &Cli, archive: &Path, safety: &Path) {
    let wrong = Cli {
        url: cli.url.clone(),
        key: key(),
    };
    wrong.run("backup-verify", archive, &[], false);
    assert!(
        wrong
            .replace(archive, safety, false)
            .contains("Không xác thực")
    );
    let path = archive.join("data.enc");
    let metadata = archive.join("manifest.json");
    let mut ciphertext = fs::read(&path).unwrap();
    let original = fs::read(&metadata).unwrap();
    let mut manifest: serde_json::Value = serde_json::from_slice(&original).unwrap();
    assert_eq!(manifest["migration"], store::LATEST);
    assert_eq!(manifest["sha256"], hex::encode(Sha256::digest(&ciphertext)));
    for bytes in [&original, &ciphertext] {
        assert!(!bytes.windows(MARKER.len()).any(|w| w == MARKER.as_bytes()));
        assert!(
            !bytes
                .windows(cli.key.len())
                .any(|w| w == cli.key.as_bytes())
        );
    }
    // Validate both the ciphertext hash and the authenticated decryption.
    let index = ciphertext.len() / 2;
    ciphertext[index] ^= 1;
    fs::write(&path, &ciphertext).unwrap();
    cli.run("backup-verify", archive, &[], false);
    assert!(cli.replace(archive, safety, false).contains("SHA-256"));
    manifest["sha256"] = serde_json::json!(hex::encode(Sha256::digest(&ciphertext)));
    fs::write(&metadata, serde_json::to_vec(&manifest).unwrap()).unwrap();
    cli.run("backup-verify", archive, &[], false);
    assert!(
        cli.replace(archive, safety, false)
            .contains("Không xác thực")
    );
    ciphertext[index] ^= 1;
    fs::write(&path, ciphertext).unwrap();
    let mut future: serde_json::Value = serde_json::from_slice(&original).unwrap();
    future["migration"] = serde_json::json!(store::LATEST + 1);
    fs::write(&metadata, serde_json::to_vec(&future).unwrap()).unwrap();
    cli.run("backup-verify", archive, &[], false);
    cli.replace(archive, safety, false);
    fs::write(&metadata, original).unwrap();
    assert!(archives(safety).is_empty());
    cli.run("backup-verify", archive, &[], true);
}

// One sequential CLI lifecycle: no idle test-suite guard connection can remain
// attached while the restore subprocess takes its exclusive database fence.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_roundtrip_refusals_and_recovery_from_the_automatic_safety_backup() {
    let cli = Cli {
        url: std::env::var("V2_API_TEST_URL").unwrap(),
        key: key(),
    };
    let mut db = Fixture::open(&cli.url).await;
    db.seed(&cli.url).await;
    let app = roles::prepare(&cli.url).await;
    let source_seal: Vec<u8> = db
        .db
        .query_one("SELECT tag FROM v2.legacy_binding", &[])
        .await
        .unwrap()
        .get(0);
    let original = db.digest().await;
    let tmp = tempfile::tempdir().unwrap();
    let vault = tmp.path().join("vault");
    let safety = tmp.path().join("safety");
    let recovery = tmp.path().join("recovery");
    for dir in [&vault, &safety, &recovery] {
        cli.run("backup-init", dir, &[], true);
    }

    assert!(
        !cli.command()
            .arg("backup")
            .arg(&vault)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(archives(&vault).is_empty());
    // Valid backup key does not let the runtime login do owner maintenance.
    let app_cli = Cli {
        url: app.clone(),
        key: cli.key.clone(),
    };
    assert!(app_cli.run("backup", &vault, &[], false).contains("owner"));
    // The canonical KN2 lock-key grants must be reproducible by K10.
    // Any extra per-column grant must be rejected rather than silently lost.
    db.db
        .batch_execute("GRANT UPDATE(version) ON v2.schema_migrations TO v2_api_test_app")
        .await
        .unwrap();
    cli.run("backup", &vault, &[], false);
    db.db
        .batch_execute("REVOKE UPDATE(version) ON v2.schema_migrations FROM v2_api_test_app")
        .await
        .unwrap();
    assert!(archives(&vault).is_empty());
    cli.run("backup", &vault, &[], true);
    let source = only_archive(&vault);
    cli.run("backup-verify", &source, &[], true);
    db.check(&original, 1).await;

    // A copied logical dataset without its proof cannot be blessed by
    // publishing it through K10. Nor is missing state repaired by startup.
    db.db
        .execute("DELETE FROM v2.legacy_binding", &[])
        .await
        .unwrap();
    assert!(store::open_runtime_database(&app).await.is_err());
    cli.run("backup", &vault, &[], false);
    assert_eq!(only_archive(&vault), source);
    assert_eq!(
        db.db
            .query_one("SELECT count(*) FROM v2.legacy_binding", &[])
            .await
            .unwrap()
            .get::<_, i64>(0),
        0
    );

    // A public object alone disqualifies an otherwise empty destination.
    db.db
        .batch_execute("DROP SCHEMA v2 CASCADE; CREATE TABLE public.k10_sentinel (n int)")
        .await
        .unwrap();
    db.close().await;
    cli.run("restore", &source, &[], false);
    let empty = Fixture::open(&cli.url).await;
    assert_eq!(store::version(&empty.db).await.unwrap(), 0);
    empty
        .db
        .batch_execute("DROP TABLE public.k10_sentinel")
        .await
        .unwrap();
    empty.close().await;
    // Decrypting a valid archive is insufficient to trust the source:
    // wrong integrity key must roll back even after replaying the rows.
    let wrong_integrity = key();
    let bad = cli
        .command()
        .env("V2_BACKUP_KEY", &cli.key)
        .env("V2_INTEGRITY_KEY", &wrong_integrity)
        .arg("restore")
        .arg(&source)
        .output()
        .unwrap();
    assert!(!bad.status.success());
    for output in [&bad.stderr, &bad.stdout] {
        let text = String::from_utf8_lossy(output);
        assert!(
            !text.contains(&wrong_integrity)
                && !text.contains(&cli.key)
                && !text.contains(&cli.url)
        );
    }
    let still_empty = Fixture::open(&cli.url).await;
    assert_eq!(store::version(&still_empty.db).await.unwrap(), 0);
    assert!(
        still_empty
            .db
            .query_one("SELECT to_regnamespace('v2') IS NULL", &[])
            .await
            .unwrap()
            .get::<_, bool>(0)
    );
    still_empty.close().await;
    cli.run("restore", &source, &[], true);

    let restored = Fixture::open(&cli.url).await;
    restored.check(&original, 0).await;
    let rebound: bool = restored.db.query_one(
        "SELECT tag<>$1 AND database_name=current_database() AND schema_oid='v2'::regnamespace::oid::bigint
             AND database_oid=(SELECT oid::bigint FROM pg_database WHERE datname=current_database())
             AND system_identifier=(SELECT system_identifier FROM pg_catalog.pg_control_system())
           FROM v2.legacy_binding WHERE singleton",
        &[&source_seal]).await.unwrap().get(0);
    assert!(
        rebound,
        "K10 must rebind to the new schema, not blindly copy the source proof"
    );
    drop(
        store::open_runtime_database(&app)
            .await
            .expect("K10 target starts as the app role"),
    );
    let pdf = synthetic::blank_pdf(1, 0);
    let setting = restored
        .db
        .query_one(
            "SELECT u.enabled,u.version FROM v2.ultrasound_settings u JOIN v2.audit_log a
           ON a.action='imaging.settings' AND a.actor_id=2 AND a.ultrasound_event=
              jsonb_build_object('before',true,'enabled',u.enabled,'version',u.version)
           WHERE u.id=1",
            &[],
        )
        .await
        .unwrap();
    assert!(!setting.get::<_, bool>(0));
    assert_eq!(setting.get::<_, i64>(1), 2);
    let restored_pdf = restored.db.query_one(
        "SELECT decode(data_base64,'base64'),sha256,byte_size,pages,file_name FROM v2.ecg_files e
           JOIN v2.audit_log a ON a.ecg_file_id=e.id AND a.actor_id=e.uploaded_by AND a.action='ecg.upload'", &[]).await.unwrap();
    assert_eq!(restored_pdf.get::<_, Vec<u8>>(0), pdf);
    assert_eq!(
        restored_pdf.get::<_, &str>(1),
        hex::encode(Sha256::digest(&pdf))
    );
    assert_eq!(restored_pdf.get::<_, i32>(2), pdf.len() as i32);
    assert_eq!(restored_pdf.get::<_, i32>(3), 1);
    assert_eq!(restored_pdf.get::<_, &str>(4), "dien-tim-GIA.pdf");
    // The audit reference is the assignment ID, not either participant.
    let assignment = restored
        .db
        .query_one(
            "SELECT s.id FROM v2.audit_log a
             JOIN v2.settlement_assignments s ON s.id=a.settlement_id
             WHERE a.action='settlement.assign' AND a.actor_id=s.actor_id AND s.receptionist_id=1",
            &[],
        )
        .await
        .expect("one restored audit record must identify the assignment");
    assert_eq!(assignment.get::<_, i64>(0), 73);
    let restored_appointment: bool = restored
        .db
        .query_one(
            "SELECT EXISTS (
                SELECT FROM v2.appointments a
                JOIN v2.appointment_events e ON e.appointment_id=a.id AND e.version=a.version
                JOIN v2.document_prints d ON d.kind='appointment' AND d.document_id=a.id
                JOIN v2.audit_log l ON l.document_print_id=d.id AND l.action='print.issue'
                WHERE a.visit_id=1 AND a.patient_id=1 AND a.status='cancelled'
                  AND e.cancel_reason='Hủy GIẢ' AND d.paper='A4'
                  AND d.snapshot->>'appointment_cancelled'='true'
             )",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(restored_appointment);
    restored
        .db
        .query_one(
            "SELECT FROM v2.controlled_policies p JOIN v2.controlled_identity_events e
                ON (e.drug_code,e.policy_version)=(p.drug_code,p.version)
             WHERE p.drug_code='FAKE24' AND p.catalog_revision=1 AND e.observed_revision=2
               AND p.identity_snapshot->>'strength'='Mức GIẢ A'
               AND e.observed_identity->>'strength'='Mức GIẢ B'
               AND v2.controlled_same_identity(p.identity_snapshot,v2.controlled_identity('FAKE24'))
               AND v2.controlled_issue_status('FAKE24',1)='CONTROLLED_RECONFIRM'
               AND EXISTS (SELECT FROM pg_trigger WHERE tgrelid='v2.controlled_policies'::regclass
                           AND tgname='bind_controlled_policy' AND tgenabled='O')",
            &[],
        )
        .await
        .expect("K24 pending latch must survive K10 after a revert");
    restored
        .db
        .query_one(
            "SELECT FROM v2.controlled_ledger o
             JOIN v2.controlled_ledger i ON i.lot_id=o.lot_id AND i.kind='issue'
             JOIN v2.stock_entries e ON e.id=i.entry_id
             JOIN v2.stock_sale_issues s ON s.document_id=e.document_id
             WHERE o.kind='opening' AND o.balance=18 AND o.policy_version=1
               AND i.balance=10 AND i.policy_version=2
               AND (SELECT count(*) FROM v2.controlled_ledger)=4
               AND v2.controlled_issue_status('FAKE01',6)='CONTROLLED_LIMIT'
               AND EXISTS (SELECT FROM pg_trigger WHERE tgrelid='v2.controlled_policies'::regclass
                           AND tgname='open_controlled_lots' AND tgenabled='O')",
            &[],
        )
        .await
        .unwrap();
    restored
        .db
        .query_one(
            "SELECT FROM v2.ksk_members m
         JOIN v2.visits v ON v.id=m.visit_id AND v.patient_id=m.patient_id
         JOIN v2.ksk_events e ON e.action='ksk.admit' AND e.entity_id=m.id
         JOIN v2.ksk_batches b ON b.id=m.batch_id
         JOIN v2.ksk_contracts c ON c.id=b.contract_id
         JOIN v2.ksk_companies o ON o.id=c.company_id
         JOIN v2.ksk_packages k ON k.id=c.package_id
         JOIN v2.ksk_postings p ON p.batch_id=b.id AND p.kind='pay'
         JOIN v2.ksk_postings r ON r.original_id=p.id AND r.kind='refund'
         JOIN v2.transfer_references t ON t.record_id=r.id AND t.source='ksk_refund'
         JOIN v2.settlement_matches s ON s.code_key=t.code_key AND s.matched
         JOIN v2.audit_log a ON a.ksk_posting_id=r.id AND a.action='ksk.refund'
         JOIN v2.document_prints d ON d.kind='ksk_receipt' AND d.document_id=p.id
         JOIN v2.audit_log l ON l.document_print_id=d.id AND l.action='print.issue'
         WHERE e.details->>'visit_id'=v.id::text AND o.name=p.company_name AND d.paper='A4'
           AND c.snapshot#>>'{items,0,price}'='250' AND k.amount=333 AND m.amount=250
           AND p.due=250 AND p.paid_after=200 AND r.paid_after=150
           AND a.amount_before=200 AND a.amount_after=150",
            &[],
        )
        .await
        .expect("K25 must restore admission, frozen package, transfer, reversal, print and audit");
    restored
        .db
        .query_one(
            "SELECT FROM v2.ksk_contract_settlements s
         JOIN v2.ksk_events e ON e.action='ksk.confirm_settlement' AND e.entity_id=s.contract_id
         JOIN v2.audit_log a ON a.action=e.action AND a.actor_id=s.actor_id
         JOIN v2.request_receipts r ON r.operation=e.action AND r.actor_id=s.actor_id
         WHERE s.actor_id=e.actor_id AND s.source_version=e.details->>'source_version'
           AND s.snapshot=r.receipt->'snapshot' AND s.snapshot->>'paid'='200'
           AND s.snapshot->>'remaining'='50' AND s.contract_id=1",
            &[],
        )
        .await
        .expect("K27 must restore the immutable confirmation, event, audit and replay receipt");
    // The restored closure is still effective even for direct SQL writes.
    let blocked = restored
        .db
        .batch_execute(
            "INSERT INTO v2.bill_adjustments(visit_id,bill_id,kind,actor_id,
                amount_before,amount_after,reason,created_at)
             VALUES (3,2,'cancel',2,456,0,'Thử ghi ngược',TIMESTAMPTZ '2030-01-01 10:00:00+07')",
        )
        .await
        .unwrap_err();
    assert_eq!(blocked.code().unwrap().code(), "MD016");
    for table in [
        "audit_log",
        "controlled_policies",
        "controlled_identity_events",
        "controlled_ledger",
        "appointments",
        "appointment_events",
        "ksk_companies",
        "ksk_packages",
        "ksk_contracts",
        "ksk_batches",
        "ksk_members",
        "ksk_events",
        "ksk_postings",
        "ksk_contract_settlements",
        "cls_orders",
        "cls_payments",
        "cls_performed",
        "lab_imports",
        "lab_indicators",
        "lab_ranges",
        "lab_result_versions",
        "lab_result_approvals",
        "imaging_imports",
        "imaging_services",
        "imaging_templates",
        "imaging_cases",
        "imaging_images",
        "imaging_blobs",
        "ecg_files",
        "imaging_reports",
        "imaging_report_images",
        "imaging_approvals",
        "document_prints",
        "print_paper_changes",
        "cls_adjustment_requests",
        "cls_adjustment_decisions",
        "settlement_assignments",
        "settlement_handovers",
        "settlement_returns",
        "settlement_matches",
        "settlement_closures",
        "settlement_corrections",
        "catalog_versions",
        "catalog_version_items",
        "patient_administrative_history",
        "clinic_profile",
        "practitioner_profiles",
    ] {
        let error = restored
            .db
            .batch_execute(&format!("DELETE FROM v2.{table}"))
            .await
            .unwrap_err();
        assert_eq!(error.code().unwrap().code(), "42501", "{table}");
    }
    // Advance the live database beyond the source, including the next ID.
    let id:i64 = restored.db.query_one(
        "INSERT INTO v2.patients(full_name,search_name) VALUES ('Giả lập C','gia lap c') RETURNING id",
        &[]
    ).await.unwrap().get(0);
    assert_eq!(id, 77);
    let live = restored.digest().await;
    assert_ne!(live, original);
    restored.close().await;

    assert!(
        cli.run("restore", &source, &[], false)
            .contains("không trống")
    );
    cli.run("restore", &source, &["--replace", DB], false);
    let wrong_name = cli.run(
        "restore",
        &source,
        &[
            "--replace",
            "v2_store_test",
            "--safety-dir",
            safety.to_str().unwrap(),
        ],
        false,
    );
    assert!(wrong_name.contains("--replace phải đúng"));
    rejected_archives(&cli, &source, &safety);
    running_service_blocks_replace(&cli, &app, &source, &safety).await;
    busy_connections_block_replace(&cli, &source, &safety).await;
    let unusable = tmp.path().join("not-a-directory");
    fs::write(&unusable, b"synthetic").unwrap();
    assert!(
        cli.replace(&source, &unusable, false)
            .contains("sao lưu tự động thất bại")
    );
    assert_eq!(fs::read(&unusable).unwrap(), b"synthetic");
    let preserved = Fixture::open(&cli.url).await;
    preserved.check(&live, 0).await;
    // Force a transactional failure after taking the safety copy: an extra
    // type prevents dropping the schema after the migration tables are gone.
    preserved
        .db
        .batch_execute("CREATE TYPE v2.k10_sentinel AS ENUM ('synthetic')")
        .await
        .unwrap();
    preserved.close().await;

    let rollback = tmp.path().join("rollback");
    cli.run("backup-init", &rollback, &[], true);
    let error = cli.replace(&source, &rollback, false);
    assert!(error.contains("Đã hoàn tác"));
    cli.run("backup-verify", &only_archive(&rollback), &[], true);
    let intact = Fixture::open(&cli.url).await;
    intact.check(&live, 0).await;
    intact
        .db
        .batch_execute("DROP TYPE v2.k10_sentinel")
        .await
        .unwrap();
    intact.close().await;

    cli.replace(&source, &safety, true);
    let previous = only_archive(&safety);
    cli.run("backup-verify", &previous, &[], true);
    let replaced = Fixture::open(&cli.url).await;
    replaced.check(&original, 0).await;
    replaced.close().await;

    // The safety directory contains the exact pre-replacement database,
    // not a duplicate of the incoming backup. It is itself restorable.
    cli.replace(&previous, &recovery, true);
    cli.run("backup-verify", &only_archive(&recovery), &[], true);
    let recovered = Fixture::open(&cli.url).await;
    recovered.check(&live, 0).await;
    recovered.close().await;
}
