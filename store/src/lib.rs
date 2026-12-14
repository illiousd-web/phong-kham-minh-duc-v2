use tokio_postgres::{Client, Error, GenericClient, NoTls};

#[cfg(test)]
mod appointments_migration_tests;
pub mod auth;
pub mod backup;
pub mod clinic;
#[cfg(test)]
mod controlled_migration_tests;
#[cfg(test)]
mod group_exam_migration_tests;
pub mod integrity;
mod local;
pub mod practitioner;
pub mod roles;
mod schema;
pub mod transfer;
pub use schema::{
    StartupError, check_readiness, check_runtime_readiness, open_ready_database,
    open_runtime_database,
};

// Manual migrate() and the lifetime server lease must use the same key.
const MIGRATION_LOCK: (i32, i32) = (20261212, 2);

const STEPS: &[&str] = &[
    include_str!("../migrations/001.sql"),
    include_str!("../migrations/002.sql"),
    include_str!("../migrations/003.sql"),
    include_str!("../migrations/004.sql"),
    include_str!("../migrations/005.sql"),
    include_str!("../migrations/006.sql"),
    include_str!("../migrations/007.sql"),
    include_str!("../migrations/008.sql"),
    include_str!("../migrations/009.sql"),
    include_str!("../migrations/010.sql"),
    include_str!("../migrations/011.sql"),
    include_str!("../migrations/012.sql"),
    include_str!("../migrations/013.sql"),
    include_str!("../migrations/014.sql"),
    include_str!("../migrations/015.sql"),
    include_str!("../migrations/016.sql"),
    include_str!("../migrations/017.sql"),
    include_str!("../migrations/018.sql"),
    include_str!("../migrations/019.sql"),
    include_str!("../migrations/020.sql"),
    include_str!("../migrations/021.sql"),
    concat!(
        include_str!("../migrations/022.sql"),
        include_str!("../migrations/022_print_paper_seed.sql"),
    ),
    include_str!("../migrations/023.sql"),
    concat!(
        include_str!("../migrations/024_kn1_settlement.sql"),
        include_str!("../migrations/024_kn1_imaging.sql"),
        include_str!("../migrations/024_kn1_ecg.sql"),
        include_str!("../migrations/024_kn1_receipts.sql"),
    ),
    concat!(
        include_str!("../migrations/025.sql"),
        include_str!("../migrations/025_k22_appointment_prints.sql"),
    ),
    concat!(
        include_str!("../migrations/026.sql"),
        include_str!("../migrations/026_k25_money.sql"),
        include_str!("../migrations/026_k25_print.sql"),
    ),
    include_str!("../migrations/027.sql"),
    include_str!("../migrations/028.sql"),
    include_str!("../migrations/029.sql"),
    include_str!("../migrations/030.sql"),
];

pub async fn connect(url: &str) -> Result<Client, &'static str> {
    let config = local::config(url)?;
    let (client, connection) = config.connect(NoTls).await.map_err(
        |_| "Không kết nối được PostgreSQL cục bộ. Kiểm tra dịch vụ, cổng và quyền truy cập",
    )?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    Ok(client)
}

#[derive(Debug, PartialEq, Eq)]
pub enum MigrationError {
    Database,
    InvalidHistory,
    Integrity,
    Privileges,
    TransferCodes(transfer::Report),
    Newer(i32),
}
impl From<Error> for MigrationError {
    fn from(_: Error) -> Self {
        Self::Database
    }
}
impl MigrationError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Privileges => {
                "Không áp dụng được quyền owner/app KN2. Kiểm tra vai owner thực và chính sách cấp quyền của vai app."
            }
            Self::Integrity => {
                "Không tạo được ràng buộc toàn vẹn KN2. Kiểm tra khóa toàn vẹn và dùng quy trình K10 nếu cần khôi phục."
            }
            Self::Database => "Không truy cập được siêu dữ liệu migration",
            Self::InvalidHistory => {
                "Lịch sử migration không phải chuỗi liên tục từ 1, có phiên bản thiếu hoặc trùng"
            }
            Self::TransferCodes(_) => {
                "Dừng migration 012. Xử lý thủ công mã giao dịch trùng hoặc không hợp lệ trước khi chạy lại."
            }
            Self::Newer(_) => "CSDL mới hơn phiên bản ứng dụng. Hãy dùng bản ứng dụng tương thích.",
        }
    }
}
fn validate(versions: &[i32]) -> Result<i32, MigrationError> {
    if versions.is_empty() || !versions.iter().copied().eq(1..=versions.len() as i32) {
        return Err(MigrationError::InvalidHistory);
    }
    let current = versions.len() as i32;
    if current > LATEST {
        return Err(MigrationError::Newer(current));
    }
    Ok(current)
}

pub async fn version(c: &impl GenericClient) -> Result<i32, MigrationError> {
    if !c
        .query_one(
            "SELECT to_regclass('v2.schema_migrations') IS NOT NULL",
            &[],
        )
        .await?
        .try_get::<_, bool>(0)?
    {
        return Ok(0);
    }
    let rows = c
        .query(
            "SELECT version FROM v2.schema_migrations ORDER BY version",
            &[],
        )
        .await?;
    let versions = rows
        .iter()
        .map(|row| row.try_get(0))
        .collect::<Result<Vec<i32>, Error>>()?;
    validate(&versions)
}

pub const LATEST: i32 = STEPS.len() as i32;

pub async fn migrate(c: &mut Client) -> Result<(), MigrationError> {
    apply(c, STEPS).await
}

/// The administrative CLI verifies owner identity and provisions the
/// dedicated role in the same transaction that installs migration 030.
pub async fn migrate_as_owner(c: &mut Client) -> Result<(), MigrationError> {
    roles::owner(c)
        .await
        .map_err(|_| MigrationError::Privileges)?;
    apply_with_acl(c, STEPS, true).await
}

// Only the unreleased, pre-review K24 draft can have the old v27 layout.
// Keep this in the explicit migration command, never in version()/startup.
const K24_BINDING: &str = "-- K24_IDENTITY_BINDING";
async fn upgrade_draft_027(
    tx: &tokio_postgres::Transaction<'_>,
    sql: &str,
) -> Result<(), MigrationError> {
    let layout = tx
        .query_one(
            "SELECT to_regclass('v2.controlled_identity_events') IS NOT NULL,
                    to_regclass('v2.controlled_ledger') IS NOT NULL,
                    ARRAY(SELECT attname::text FROM pg_catalog.pg_attribute
                          WHERE attrelid=to_regclass('v2.controlled_policies')
                            AND attnum>0 AND NOT attisdropped ORDER BY attnum)",
            &[],
        )
        .await?;
    let (events, ledger, columns): (bool, bool, Vec<String>) =
        (layout.get(0), layout.get(1), layout.get(2));
    let mut expected = vec![
        "drug_code",
        "version",
        "group_code",
        "max_quantity",
        "reason",
        "actor_id",
        "created_at",
    ];
    if events {
        expected.extend(["catalog_revision", "identity_snapshot", "reconfirmed"]);
    }
    if !ledger || columns != expected {
        return Err(MigrationError::InvalidHistory);
    }
    if !events {
        let (_, binding) = sql
            .split_once(K24_BINDING)
            .ok_or(MigrationError::InvalidHistory)?;
        tx.batch_execute(binding).await?;
    }
    Ok(())
}

async fn apply(c: &mut Client, steps: &[&str]) -> Result<(), MigrationError> {
    apply_with_acl(c, steps, false).await
}

async fn apply_with_acl(
    c: &mut Client,
    steps: &[&str],
    provision: bool,
) -> Result<(), MigrationError> {
    loop {
        // Do not pin a snapshot before waiting for another migrator or a
        // legacy till. The v12 backfill must see every payment committed
        // before its table locks were granted, even on REPEATABLE READ hosts.
        let tx = c
            .build_transaction()
            .isolation_level(tokio_postgres::IsolationLevel::ReadCommitted)
            .start()
            .await?;
        // Re-read after obtaining the database-wide lock on every step.
        tx.query_one(
            "SELECT pg_advisory_xact_lock($1,$2)",
            &[&MIGRATION_LOCK.0, &MIGRATION_LOCK.1],
        )
        .await?;
        let current = version(&tx).await?;
        if current == 27 && steps.len() >= 27 {
            upgrade_draft_027(&tx, steps[26]).await?;
        }
        let Some(sql) = steps.get(current as usize) else {
            if provision && current == 30 {
                schema::inspect_catalog(&tx)
                    .await
                    .map_err(|error| match error {
                        StartupError::Kn2Layout => MigrationError::Database,
                        _ => MigrationError::Integrity,
                    })?;
                roles::provision(&tx)
                    .await
                    .map_err(|_| MigrationError::Privileges)?;
            }
            tx.commit().await?;
            return Ok(());
        };
        if current + 1 == 12 {
            transfer::upgrade(&tx, sql).await?;
        } else {
            tx.batch_execute(sql).await?;
        }
        if current + 1 == 30 {
            integrity::initialize_integrity(&tx)
                .await
                .map_err(|_| MigrationError::Integrity)?;
        }
        tx.execute(
            "INSERT INTO v2.schema_migrations(version) VALUES ($1)",
            &[&(current + 1)],
        )
        .await?;
        if current + 1 == 30 {
            // Do not mark a structurally different or corrupt database as
            // successfully upgraded. Check before publishing 030.
            schema::inspect_catalog(&tx)
                .await
                .map_err(|_| MigrationError::Integrity)?;
            if provision {
                roles::provision(&tx)
                    .await
                    .map_err(|_| MigrationError::Privileges)?;
            }
            tx.commit().await?;
            return Ok(());
        }
        tx.commit().await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_postgres::Config;

    #[test]
    fn rejects_duplicates() {
        assert_eq!(validate(&[1, 1]), Err(MigrationError::InvalidHistory));
    }

    #[tokio::test]
    async fn postgres_migration() {
        let url = std::env::var("V2_STORE_TEST_URL").unwrap();
        assert_eq!(
            url.parse::<Config>().unwrap().get_dbname(),
            Some("v2_store_test")
        );
        let mut a = connect(&url).await.unwrap();
        let mut b = connect(&url).await.unwrap();
        // Serialize schema-recreating tests against the K16 lock fixture.
        a.query_one("SELECT pg_advisory_lock(20261212,4)", &[])
            .await
            .unwrap();
        a.batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
            .await
            .unwrap();
        assert_eq!(version(&a).await.unwrap(), 0);
        assert!(
            apply(
                &mut a,
                &[concat!(
                    include_str!("../migrations/001.sql"),
                    " SELECT 1/0;"
                )]
            )
            .await
            .is_err()
        );
        assert!(
            a.query_one("SELECT to_regnamespace('v2') IS NULL", &[])
                .await
                .unwrap()
                .get::<_, bool>(0)
        );
        // Upgrade an occupied K2 database without losing existing audit rows.
        apply(&mut a, &STEPS[..2]).await.unwrap();
        a.execute(
            "INSERT INTO v2.audit_log(action) VALUES ('login.failed')",
            &[],
        )
        .await
        .unwrap();
        apply(&mut a, &STEPS[..3]).await.unwrap();
        a.batch_execute(
            "INSERT INTO v2.patients(full_name,search_name,phone) VALUES
            ('Đỗ Mẫu','do mau','+84900000000'), ('Do Mau','do mau','0900000000')",
        )
        .await
        .unwrap();
        // Upgrade a started K4 visit and preserve a legacy cancellation audit.
        apply(&mut a, &STEPS[..5]).await.unwrap();
        a.batch_execute(
            "INSERT INTO v2.users(username,display_name,password_hash)
                VALUES ('doctor_fixture','Giả lập','$argon2id$fixture');
             INSERT INTO v2.user_roles(user_id,role_code) VALUES (1,'doctor');
             INSERT INTO v2.visits(patient_id,status,queue_number) VALUES (1,'in_progress',1);
             INSERT INTO v2.audit_log(actor_id,action,visit_id) VALUES (1,'queue.start',1);
             INSERT INTO v2.visits(patient_id,status) VALUES (2,'cancelled');
             INSERT INTO v2.audit_log(actor_id,action,visit_id,cancel_role,from_status,to_status)
                VALUES (1,'visit.cancel',2,'reception','registered','cancelled');",
        )
        .await
        .unwrap();
        // A v7 ingredient was free text, even for compounds. Backfill the
        // exact legacy value but never treat it as a verified ingredient list.
        apply(&mut a, &STEPS[..7]).await.unwrap();
        a.batch_execute(
            "INSERT INTO v2.drugs(code,name,name_key,ingredient,ingredient_key,strength,revision)
             VALUES ('OLD1','Mẫu Một','mau mot','Mẫu A','mau a','Mức giả',3),
                    ('OLD2','Mẫu Hai','mau hai','Đỏ + Xanh','do + xanh','Mức giả',4);",
        )
        .await
        .unwrap();
        apply(&mut a, &STEPS[..9]).await.unwrap();
        a.batch_execute(
            "INSERT INTO v2.visits(patient_id,status,queue_number) VALUES
               (2,'completed',2),(2,'waiting',3);",
        )
        .await
        .unwrap();
        tokio::try_join!(apply(&mut a, &STEPS[..15]), apply(&mut b, &STEPS[..15])).unwrap();
        // Do not collect twice for historical completions. Active visits
        // through the cutover are eligible when they complete in K13.
        assert!(
            a.query_one(
                "SELECT count(*) FILTER (WHERE completed_before_k13)=1
                AND bool_and(completed_before_k13=(status='completed'))
                AND count(*) FILTER (WHERE status='waiting')=1
                AND count(*) FILTER (WHERE status='in_progress')=1
             FROM v2.visits",
                &[]
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
        );
        a.execute(
            "INSERT INTO v2.visits(patient_id,status,queue_number) VALUES (2,'completed',4)",
            &[],
        )
        .await
        .unwrap();
        upgrade_k17(&mut a, &mut b).await;
        let existing = "SELECT jsonb_build_array(
            (SELECT jsonb_agg(to_jsonb(v) ORDER BY id) FROM v2.visits v),
            (SELECT jsonb_agg(to_jsonb(p) ORDER BY id) FROM v2.patients p),
            (SELECT jsonb_agg(to_jsonb(c)-'lab_import_id'-'imaging_import_id'-'imaging_image_id'-'document_print_id'-'print_paper_change_id'-'ultrasound_event'-'ecg_file_id'-'ksk_posting_id' ORDER BY action,id) FROM v2.audit_log c))";
        let before: serde_json::Value = a.query_one(existing, &[]).await.unwrap().get(0);
        tokio::try_join!(migrate(&mut a), migrate(&mut b)).unwrap();
        assert_eq!(version(&a).await.unwrap(), LATEST);
        assert_eq!(
            a.query_one(existing, &[])
                .await
                .unwrap()
                .get::<_, serde_json::Value>(0),
            before
        );
        assert!(
            a.query_one(
                "SELECT NOT EXISTS (SELECT FROM v2.cls_orders)
           AND NOT EXISTS (SELECT FROM v2.cls_payments)
           AND NOT EXISTS (SELECT FROM v2.cls_performed)
           AND NOT EXISTS (SELECT FROM v2.lab_result_versions)
           AND NOT EXISTS (SELECT FROM v2.lab_imports)
           AND NOT EXISTS (SELECT FROM v2.document_prints)
           AND NOT EXISTS (SELECT FROM v2.print_paper_changes)
           AND (SELECT count(*) FROM v2.print_paper_defaults)=10
           AND NOT EXISTS (SELECT FROM v2.audit_log WHERE document_print_id IS NOT NULL OR print_paper_change_id IS NOT NULL OR ksk_posting_id IS NOT NULL)",
                &[]
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
        );
        assert!(
            !a.query_one(
                "SELECT completed_before_k13 FROM v2.visits WHERE queue_number=4",
                &[]
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
        );
        let rows = a
            .query(
                "SELECT d.code,i.name,i.name_key,d.revision FROM v2.drugs d
             JOIN v2.drug_ingredients i ON i.drug_code=d.code
             WHERE NOT d.ingredients_verified AND d.ingredient_count=1 AND i.position=1
             ORDER BY d.code",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        for (row, (code, name, key, rev)) in rows.iter().zip([
            ("OLD1", "Mẫu A", "mau a", 3),
            ("OLD2", "Đỏ + Xanh", "do + xanh", 4),
        ]) {
            assert_eq!(row.get::<_, &str>(0), code);
            assert_eq!(row.get::<_, &str>(1), name);
            assert_eq!(row.get::<_, &str>(2), key);
            assert_eq!(row.get::<_, i64>(3), rev);
        }
        assert_eq!(
            a.query_one("SELECT doctor_id FROM v2.visits WHERE patient_id=1", &[])
                .await
                .unwrap()
                .get::<_, Option<i64>>(0),
            Some(1)
        );
        assert_eq!(
            a.query_one(
                "SELECT from_status FROM v2.audit_log WHERE action='visit.cancel'",
                &[]
            )
            .await
            .unwrap()
            .get::<_, String>(0),
            "registered"
        );
        assert_eq!(
            a.query_one(
                "SELECT count(*) FROM v2.patients WHERE phone_key='0900000000'",
                &[]
            )
            .await
            .unwrap()
            .get::<_, i64>(0),
            2
        );
        assert_eq!(
            a.query_one(
                "SELECT count(*) FROM v2.audit_log
            WHERE action='login.failed' AND patient_id IS NULL AND visit_id IS NULL",
                &[]
            )
            .await
            .unwrap()
            .get::<_, i64>(0),
            1
        );
        migrate(&mut a).await.unwrap();
        assert_eq!(version(&a).await.unwrap(), LATEST);
        let mut future = STEPS.to_vec();
        future.push("CREATE TABLE v2.partial_step(id int); SELECT 1/0;");
        assert!(apply(&mut a, &future).await.is_err());
        assert!(
            a.query_one("SELECT to_regclass('v2.partial_step') IS NULL", &[])
                .await
                .unwrap()
                .get::<_, bool>(0)
        );
        assert_eq!(version(&a).await.unwrap(), LATEST);
        assert_eq!(
            a.query("SELECT version FROM v2.schema_migrations", &[])
                .await
                .unwrap()
                .len(),
            LATEST as usize
        );
        crate::clinic::settlement::report::projection_test(&mut a).await;
    }

    #[tokio::test]
    async fn k19_through_schema_24_upgrade_keeps_performed_orders_and_issued_pdfs() {
        let url = std::env::var("V2_STORE_TEST_URL").unwrap();
        assert_eq!(
            url.parse::<Config>().unwrap().get_dbname(),
            Some("v2_store_test")
        );
        let mut db = connect(&url).await.unwrap();
        db.query_one("SELECT pg_advisory_lock(20261212,4)", &[])
            .await
            .unwrap();
        db.batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
            .await
            .unwrap();
        apply(&mut db, &STEPS[..18]).await.unwrap();
        let sample = "mau-gia-K19-deny-production".to_string();
        crate::auth::bootstrap(&mut db, "k19_migration_fake", sample)
            .await
            .unwrap();
        db.batch_execute("
            INSERT INTO v2.patients(full_name,search_name) VALUES ('Người GIẢ K19','nguoi gia k19');
            INSERT INTO v2.visits(patient_id,status,queue_number,doctor_id) VALUES(1,'in_progress',1,1);
            INSERT INTO v2.price_books(version,created_by) VALUES(1,1);
            INSERT INTO v2.service_prices(version,code,name,price) VALUES(1,'CLS_9900019','Giá GIẢ',190);
            INSERT INTO v2.cls_orders(visit_id,code,name,price_version,price_key,total,actor_id)
               VALUES(1,'9900019','Chỉ định GIẢ',1,'CLS_9900019',190,1);
            INSERT INTO v2.cls_performed(order_id,actor_id) VALUES(1,1);")
            .await.unwrap();
        assert_eq!(version(&db).await.unwrap(), 18);
        let query = "SELECT jsonb_build_array(to_jsonb(o),to_jsonb(f)) FROM v2.cls_orders o
                     JOIN v2.cls_performed f ON f.order_id=o.id";
        let before: serde_json::Value = db.query_one(query, &[]).await.unwrap().get(0);
        apply(&mut db, &STEPS[..19]).await.unwrap();
        assert_eq!(version(&db).await.unwrap(), 19);
        assert_eq!(
            db.query_one(query, &[])
                .await
                .unwrap()
                .get::<_, serde_json::Value>(0),
            before
        );
        assert!(db.query_one("SELECT EXISTS(SELECT FROM v2.roles WHERE code='lab_tech')
            AND NOT EXISTS(SELECT FROM v2.lab_imports) AND NOT EXISTS(SELECT FROM v2.lab_result_versions)",&[])
            .await.unwrap().get::<_,bool>(0));
        apply(&mut db, &STEPS[..20]).await.unwrap();
        assert_eq!(version(&db).await.unwrap(), 20);
        assert_eq!(
            db.query_one(query, &[])
                .await
                .unwrap()
                .get::<_, serde_json::Value>(0),
            before
        );
        assert!(db.query_one("SELECT EXISTS(SELECT FROM v2.roles WHERE code='imaging_tech')
            AND NOT EXISTS(SELECT FROM v2.imaging_imports) AND NOT EXISTS(SELECT FROM v2.imaging_images)",&[])
            .await.unwrap().get::<_,bool>(0));
        apply(&mut db, &STEPS[..21]).await.unwrap();
        assert_eq!(version(&db).await.unwrap(), 21);
        db.batch_execute(r#"
            INSERT INTO v2.document_prints(kind,document_id,visit_id,revision,print_number,actor_id,snapshot,paper)
            VALUES('cls_order',1,1,'1',1,1,'{"title":"GIẢ","lines":["K21 trước cấu hình"]}','F4');
            INSERT INTO v2.audit_log(actor_id,action,visit_id,document_print_id)
            VALUES(1,'print.issue',1,1);
        "#).await.unwrap();
        let issue = "SELECT to_jsonb(d), to_jsonb(a)-'print_paper_change_id'-'ultrasound_event'-'ecg_file_id'-'ksk_posting_id'
                     FROM v2.document_prints d JOIN v2.audit_log a ON a.document_print_id=d.id";
        // Later migrations add nullable audit references. Compare the historical payload;
        // subtracting a missing JSON key at schema 021 is a no-op.
        let pack = |row: tokio_postgres::Row| {
            (
                row.get::<_, serde_json::Value>(0),
                row.get::<_, serde_json::Value>(1),
            )
        };
        let issued = pack(db.query_one(issue, &[]).await.unwrap());
        apply(&mut db, &STEPS[..22]).await.unwrap();
        assert!(
            db.query_one(
                "SELECT array_agg(kind ORDER BY kind)=ARRAY['cls_order','prescription']
                 FROM v2.print_paper_defaults WHERE paper='A5'",
                &[]
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
        );
        migrate(&mut db).await.unwrap();
        assert_eq!(version(&db).await.unwrap(), LATEST);
        assert_eq!(pack(db.query_one(issue, &[]).await.unwrap()), issued);
        assert_eq!(
            db.query_one(query, &[])
                .await
                .unwrap()
                .get::<_, serde_json::Value>(0),
            before
        );
        assert!(
            db.query_one(
                "SELECT (SELECT count(*) FROM v2.print_paper_defaults)=10
                AND NOT EXISTS(SELECT FROM v2.print_paper_defaults WHERE paper<>'A4')
                AND NOT EXISTS(SELECT FROM v2.print_paper_changes)",
                &[]
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
        );
        assert!(
            db.query_one(
                "SELECT enabled AND version=1 FROM v2.ultrasound_settings WHERE id=1",
                &[]
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
        );
        db.execute(
            "UPDATE v2.ultrasound_settings SET enabled=false,version=2 WHERE id=1",
            &[],
        )
        .await
        .unwrap();
        db.batch_execute(include_str!("../migrations/024_kn1_imaging.sql"))
            .await
            .unwrap();
        assert!(
            db.query_one(
                "SELECT NOT enabled AND version=2 FROM v2.ultrasound_settings WHERE id=1",
                &[]
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
        );
    }

    #[tokio::test]
    async fn schema_23_preserves_audited_a5_and_f4_on_upgrade_and_reseed() {
        let url = std::env::var("V2_STORE_TEST_URL").unwrap();
        assert_eq!(
            url.parse::<Config>().unwrap().get_dbname(),
            Some("v2_store_test")
        );
        let mut db = connect(&url).await.unwrap();
        db.query_one("SELECT pg_advisory_lock(20261212,4)", &[])
            .await
            .unwrap();
        db.batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
            .await
            .unwrap();
        apply(&mut db, &STEPS[..22]).await.unwrap();
        // A manager changed the old prescription default away from A5 and
        // back, and set orders to F4. Neither is an untouched seed.
        db.batch_execute(
            "INSERT INTO v2.users(username,display_name,password_hash)
                VALUES ('manager_fixture','Quản lý GIẢ','$argon2id$fixture');
             INSERT INTO v2.user_roles(user_id,role_code) VALUES (1,'manager');
             UPDATE v2.print_paper_defaults SET paper='F4' WHERE kind='cls_order';
             WITH changes AS (
                 INSERT INTO v2.print_paper_changes(actor_id,kind,old_paper,new_paper)
                 VALUES (1,'prescription','A5','A4'), (1,'prescription','A4','A5'),
                        (1,'cls_order','A5','F4') RETURNING id)
             INSERT INTO v2.audit_log(actor_id,action,print_paper_change_id)
                SELECT 1,'print.paper_change',id FROM changes;
             DELETE FROM v2.print_paper_defaults WHERE kind='lab';",
        )
        .await
        .unwrap();
        let verify = "SELECT count(*)=10 AND bool_and(paper=CASE kind
            WHEN 'prescription' THEN 'A5' WHEN 'cls_order' THEN 'F4' ELSE 'A4' END)
            AND (SELECT count(*) FROM v2.print_paper_changes)=3
            AND (SELECT count(*) FROM v2.audit_log WHERE action='print.paper_change')=3
            FROM v2.print_paper_defaults";
        migrate(&mut db).await.unwrap();
        assert!(db.query_one(verify, &[]).await.unwrap().get::<_, bool>(0));
        db.batch_execute(include_str!("../migrations/023.sql"))
            .await
            .unwrap();
        assert!(db.query_one(verify, &[]).await.unwrap().get::<_, bool>(0));
    }

    // Continue the occupied synthetic database fixture from the exact K16 boundary.
    // No extra schema drops; the caller holds the same lock as settlement_lock.
    async fn upgrade_k17(a: &mut Client, b: &mut Client) {
        assert_eq!(version(a).await.unwrap(), 15);
        a.batch_execute(
            r#"INSERT INTO v2.exam_snapshots(visit_id,revision,doctor_id,content)
               SELECT id,1,1,'{"patient":{"full_name":"Mẫu K16"},"content":{}}'
               FROM v2.visits WHERE queue_number=4;
               INSERT INTO v2.request_receipts(actor_id,operation,key_hash,payload_mac,receipt)
               VALUES(1,'exam.finish',decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex'),
                      '{"revision":1}');"#,
        )
        .await
        .unwrap();
        // Compare all pre-existing fields, including the original snapshot and the
        // prior idempotency receipt. New optional fields must not be inferred.
        let legacy = "SELECT jsonb_build_array(
            (SELECT jsonb_agg(jsonb_build_array(id,code,full_name,search_name,birth_date,phone,
                version,phone_key) ORDER BY id) FROM v2.patients),
            (SELECT jsonb_agg(to_jsonb(s) ORDER BY visit_id,revision) FROM v2.exam_snapshots s),
            (SELECT jsonb_agg(to_jsonb(r) ORDER BY actor_id,operation,key_hash) FROM v2.request_receipts r)
        )";
        let before: serde_json::Value = a.query_one(legacy, &[]).await.unwrap().get(0);
        assert_eq!(before[1].as_array().unwrap().len(), 1);
        tokio::try_join!(apply(a, &STEPS[..16]), apply(b, &STEPS[..16])).unwrap();
        apply(a, &STEPS[..16]).await.unwrap();
        assert_eq!(version(a).await.unwrap(), 16);
        assert_eq!(
            a.query_one(legacy, &[])
                .await
                .unwrap()
                .get::<_, serde_json::Value>(0),
            before
        );
        let empty = a.query_one(
            "SELECT NOT EXISTS (SELECT FROM v2.catalog_versions)
             AND NOT EXISTS (SELECT FROM v2.catalog_version_items)
             AND NOT EXISTS (SELECT FROM v2.standard_catalog)
             AND NOT EXISTS (SELECT FROM v2.clinic_profile)
             AND NOT EXISTS (SELECT FROM v2.practitioner_profiles)
             AND NOT EXISTS (SELECT FROM v2.patient_administrative_history)
             AND NOT EXISTS (SELECT FROM v2.patients
                WHERE administrative_version IS DISTINCT FROM 0 OR
                    num_nonnulls(sex,ethnicity_code,ethnicity,occupation_code,occupation,
                        province_code,province,commune_code,commune,address_detail,
                        emergency_name,emergency_relationship,emergency_phone)<>0)
             AND NOT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='v2'
                 AND table_name IN ('patients','patient_administrative','patient_administrative_history')
                 AND column_name IN ('document_number','document_type','citizen_id','cccd','identity_number'))",
            &[],
        ).await.unwrap();
        assert!(empty.get::<_, bool>(0));
    }
}
