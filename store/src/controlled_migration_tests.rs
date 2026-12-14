//! K24: only synthetic inventory in the dedicated PostgreSQL test database.
use super::*;

#[tokio::test]
async fn k24_upgrade_027_rolls_back_and_guards_stock_at_the_database_boundary() {
    let url = std::env::var("V2_STORE_TEST_URL").unwrap();
    assert_eq!(
        url.parse::<tokio_postgres::Config>().unwrap().get_dbname(),
        Some("v2_store_test")
    );
    let mut db = connect(&url).await.unwrap();
    db.query_one("SELECT pg_advisory_lock(20261212,4)", &[])
        .await
        .unwrap();
    db.batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
        .await
        .unwrap();
    apply(&mut db, &STEPS[..26]).await.unwrap();
    db.batch_execute(
        "INSERT INTO v2.users(username,display_name,password_hash)
           VALUES('k24_fake','Người GIẢ','$argon2id$fixture');
         INSERT INTO v2.drugs(code,name,name_key,strength,ingredient_count,ingredients_verified)
             VALUES('FAKE','Thuốc GIẢ','thuoc gia','GIẢ',1,true);
         INSERT INTO v2.drug_ingredients(drug_code,position,name,name_key)
             VALUES('FAKE',1,'Chất GIẢ','chat gia');
         INSERT INTO v2.stock_units VALUES('FAKE','viên',1);
         INSERT INTO v2.stock_lots(drug_code,lot_number,expires_on) VALUES('FAKE','Lô GIẢ','2099-01-01');
         INSERT INTO v2.stock_documents(document,document_key,kind,actor_id,drug_code,name,
             lot_id,delta,received_on,source,pack_unit,pack_count,units_per_pack)
             VALUES('NHAP-GIA','nhap-gia','receive',1,'FAKE','Thuốc GIẢ',1,9,'2030-01-01','GIẢ','hộp',1,9);
         INSERT INTO v2.stock_entries(document_id,drug_code,lot_id,delta,balance,prior_balance)
             VALUES(1,'FAKE',1,9,9,0);",
    )
    .await
    .unwrap();

    let broken = format!("{}\nSELECT 1/0;", STEPS[26]);
    let mut steps = STEPS[..27].to_vec();
    steps[26] = &broken;
    assert!(apply(&mut db, &steps).await.is_err());
    assert_eq!(version(&db).await.unwrap(), 26);
    db.query_one(
        "SELECT FROM v2.stock_entries WHERE balance=9
           AND to_regclass('v2.controlled_policies') IS NULL
           AND to_regclass('v2.controlled_ledger') IS NULL
           AND to_regprocedure('v2.controlled_issue_status(text,bigint)') IS NULL",
        &[],
    )
    .await
    .unwrap();

    apply(&mut db, &STEPS[..27]).await.unwrap();
    apply(&mut db, &STEPS[..27]).await.unwrap();
    assert_eq!(version(&db).await.unwrap(), 27);
    db.query_one(
        "SELECT FROM v2.stock_entries WHERE balance=9
           AND NOT EXISTS(SELECT FROM v2.controlled_policies)
           AND NOT EXISTS(SELECT FROM v2.controlled_ledger)",
        &[],
    )
    .await
    .unwrap();
    db.batch_execute(
        "INSERT INTO v2.controlled_policies(drug_code,version,group_code,reason,actor_id)
            VALUES('FAKE',1,'restricted','Phân loại GIẢ',1);",
    )
    .await
    .unwrap();
    db.query_one(
        "SELECT FROM v2.controlled_ledger WHERE kind='opening' AND balance=9 AND delta=9
           AND prior_balance=0 AND opening_entry_id=1 AND policy_version=1",
        &[],
    )
    .await
    .unwrap();
    // The first FEFO row would be below the test cap. Even direct SQL must
    // validate the whole issue, before committing any part of that document.
    let issue = "WITH doc AS (
       INSERT INTO v2.stock_documents(document,document_key,kind,actor_id,drug_code,name,delta)
           VALUES('XUAT-GIA','xuat-gia','issue',1,'FAKE','Thuốc GIẢ',-6) RETURNING id)
       INSERT INTO v2.stock_entries(document_id,drug_code,lot_id,delta,balance,prior_balance,previous_id)
           SELECT id,'FAKE',1,-1,8,9,1 FROM doc";
    assert_eq!(
        db.batch_execute(issue)
            .await
            .unwrap_err()
            .code()
            .unwrap()
            .code(),
        "MD024"
    );
    db.batch_execute(
        "INSERT INTO v2.controlled_policies(drug_code,version,group_code,max_quantity,reason,actor_id)
            VALUES('FAKE',2,'restricted',2,'Trần GIẢ cho test',1);",
    )
    .await
    .unwrap();
    assert_eq!(
        db.batch_execute(issue)
            .await
            .unwrap_err()
            .code()
            .unwrap()
            .code(),
        "MD025"
    );
    assert!(
        db.batch_execute(
            "INSERT INTO v2.controlled_ledger(drug_code,lot_id,policy_version,entry_id,kind,
                  prior_balance,delta,balance,actor_id,created_at)
               VALUES('FAKE',1,2,999,'issue',9,-1,8,1,v2.clinic_now())"
        )
        .await
        .is_err()
    );
    db.query_one(
        "SELECT FROM v2.stock_entries WHERE balance=9
           AND (SELECT count(*) FROM v2.stock_documents)=1
           AND (SELECT count(*) FROM v2.controlled_ledger)=1",
        &[],
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn k24_pre_review_027_upgrade_is_atomic_freezes_snapshot_and_requires_reconfirmation() {
    let url = std::env::var("V2_STORE_TEST_URL").unwrap();
    assert_eq!(
        url.parse::<tokio_postgres::Config>().unwrap().get_dbname(),
        Some("v2_store_test")
    );
    let mut db = connect(&url).await.unwrap();
    db.query_one("SELECT pg_advisory_lock(20261212,4)", &[])
        .await
        .unwrap();
    db.batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
        .await
        .unwrap();
    apply(&mut db, &STEPS[..26]).await.unwrap();
    // Recreate the draft tables and its already-recorded schema number.
    let (draft, _) = STEPS[26].split_once(K24_BINDING).unwrap();
    let tx = db.transaction().await.unwrap();
    tx.batch_execute(draft).await.unwrap();
    tx.batch_execute(
        "INSERT INTO v2.schema_migrations(version) VALUES(27);
         INSERT INTO v2.users(username,display_name,password_hash)
           VALUES('k24_fake','Người GIẢ','$argon2id$fixture');
         INSERT INTO v2.drugs(code,name,name_key,strength,ingredients_verified,revision)
           VALUES('FAKE','Thuốc GIẢ','thuoc gia','Mức GIẢ A',true,4);
         INSERT INTO v2.drug_ingredients VALUES('FAKE',1,'Chất GIẢ','chat gia');
         INSERT INTO v2.stock_units VALUES('FAKE','viên',4);
         INSERT INTO v2.controlled_policies(drug_code,version,group_code,max_quantity,reason,actor_id)
           VALUES ('FAKE',1,'restricted',NULL,'Phân loại GIẢ',1),
                  ('FAKE',2,'restricted',2,'Trần GIẢ',1);",
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let broken = format!("{}\nSELECT 1/0;", STEPS[26]);
    let mut steps = STEPS[..27].to_vec();
    steps[26] = &broken;
    assert!(apply(&mut db, &steps).await.is_err());
    db.query_one(
        "SELECT FROM v2.controlled_policies p WHERE p.version=2 AND p.max_quantity=2
           AND NOT (to_jsonb(p) ? 'identity_snapshot')
           AND to_regclass('v2.controlled_identity_events') IS NULL",
        &[],
    )
    .await
    .unwrap();

    apply(&mut db, &STEPS[..27]).await.unwrap();
    apply(&mut db, &STEPS[..27]).await.unwrap();
    assert_eq!(version(&db).await.unwrap(), 27);
    db.query_one(
        "SELECT FROM v2.controlled_identity_events e
           WHERE e.reason='legacy_binding' AND e.policy_version=2 AND e.observed_revision=4
             AND (SELECT count(*) FROM v2.controlled_identity_events)=1
             AND (SELECT count(*) FROM v2.controlled_policies
                   WHERE catalog_revision=4 AND identity_snapshot=e.observed_identity)=2
             AND e.observed_identity->>'strength'='Mức GIẢ A'
             AND e.observed_identity#>>'{ingredients,0}'='Chất GIẢ'
             AND e.observed_identity->>'stock_unit'='viên'
             AND v2.controlled_issue_status('FAKE',1)='CONTROLLED_RECONFIRM'",
        &[],
    )
    .await
    .unwrap();
    assert!(
        db.batch_execute("DELETE FROM v2.controlled_identity_events")
            .await
            .is_err()
    );
    assert!(
        db.batch_execute(
            "UPDATE v2.drug_ingredients SET name='Tên khác GIẢ' WHERE drug_code='FAKE'"
        )
        .await
        .is_err()
    );
    db.batch_execute(
        "INSERT INTO v2.controlled_policies(drug_code,version,group_code,max_quantity,reason,actor_id,reconfirmed)
         VALUES ('FAKE',3,'restricted',2,'Xác nhận lại GIẢ',1,true)",
    )
    .await
    .unwrap();
    apply(&mut db, &STEPS[..27]).await.unwrap();
    db.query_one(
        "SELECT FROM v2.controlled_policies WHERE version=3 AND reconfirmed
           AND v2.controlled_issue_status('FAKE',1) IS NULL
           AND (SELECT count(*) FROM v2.controlled_identity_events)=1",
        &[],
    )
    .await
    .unwrap();
    // 030 authenticates the immutable pre-review legacy events, not just
    // their count. Later edits to their snapshots must invalidate the tag.
    apply(&mut db, STEPS).await.unwrap();
    let tx = db.transaction().await.unwrap();
    tx.batch_execute("SET LOCAL TIME ZONE 'Pacific/Honolulu'")
        .await
        .unwrap();
    integrity::verify_integrity(&tx).await.unwrap();
    let original = std::env::var("V2_INTEGRITY_KEY").unwrap();
    let mut wrong = hex::decode(original).unwrap();
    wrong[0] ^= 1;
    let wrong = integrity::Key::parse(&hex::encode(wrong)).unwrap();
    assert!(integrity::verify_with_key(&tx, &wrong).await.is_err());
    tx.batch_execute(
        "ALTER TABLE v2.controlled_identity_events DISABLE TRIGGER keep_controlled_identity_events;
         UPDATE v2.controlled_identity_events SET occurred_at=occurred_at + interval '1 second'
         WHERE reason='legacy_binding';
         ALTER TABLE v2.controlled_identity_events ENABLE TRIGGER keep_controlled_identity_events",
    )
    .await
    .unwrap();
    assert!(integrity::verify_integrity(&tx).await.is_err());
    tx.rollback().await.unwrap();
    integrity::verify_integrity(&db.transaction().await.unwrap())
        .await
        .unwrap();
}
