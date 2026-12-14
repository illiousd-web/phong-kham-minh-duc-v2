//! K22: additive upgrade and atomic rollback on a disposable database only.
use super::*;

#[tokio::test]
async fn k22_upgrade_025_preserves_existing_patient_and_visit_and_rolls_back_on_error() {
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
    apply(&mut db, &STEPS[..24]).await.unwrap();
    assert_eq!(version(&db).await.unwrap(), 24);
    db.batch_execute(
        "INSERT INTO v2.patients(full_name,search_name) VALUES ('Người GIẢ','nguoi gia');
         INSERT INTO v2.visits(patient_id,status,registered_at)
         VALUES (1,'registered','2032-02-29 09:00+07');
         INSERT INTO v2.audit_log(action) VALUES ('login.failed');",
    )
    .await
    .unwrap();
    let broken = format!("{}\nSELECT 1/0;", STEPS[24]);
    let mut steps = STEPS[..25].to_vec();
    steps[24] = &broken;
    assert!(apply(&mut db, &steps).await.is_err());
    assert_eq!(version(&db).await.unwrap(), 24);
    assert!(
        db.query_one("SELECT to_regclass('v2.appointments') IS NULL", &[])
            .await
            .unwrap()
            .get::<_, bool>(0)
    );
    apply(&mut db, &STEPS[..25]).await.unwrap();
    apply(&mut db, &STEPS[..25]).await.unwrap();
    assert_eq!(version(&db).await.unwrap(), 25);
    assert!(
        db.query_one(
            "SELECT EXISTS(SELECT FROM v2.patients WHERE id=1 AND search_name='nguoi gia')
                 AND EXISTS(SELECT FROM v2.visits WHERE id=1 AND patient_id=1
                            AND service_date=DATE '2032-02-29')
                 AND EXISTS(SELECT FROM v2.audit_log WHERE action='login.failed')
                 AND NOT EXISTS(SELECT FROM v2.appointments)
                 AND NOT EXISTS(SELECT FROM v2.appointment_events)",
            &[],
        )
        .await
        .unwrap()
        .get::<_, bool>(0)
    );
}
