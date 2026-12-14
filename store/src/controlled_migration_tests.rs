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
         INSERT INTO v2.drugs(code,name,name_key,strength) VALUES('FAKE','Thuốc GIẢ','thuoc gia','GIẢ');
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
