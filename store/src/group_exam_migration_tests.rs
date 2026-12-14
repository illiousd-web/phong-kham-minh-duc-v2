//! K25 migration preserves previous appointments and leaves no partial schema.
use super::*;

#[tokio::test]
async fn k25_upgrade_026_keeps_k22_appointments_and_rolls_back_failed_upgrade() {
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
    assert_eq!(LATEST, 26);
    apply(&mut db, &STEPS[..25]).await.unwrap();
    db.batch_execute(
        "INSERT INTO v2.users(username,display_name,password_hash) VALUES ('gia_k25','Người GIẢ','$argon2id$fixture');
         INSERT INTO v2.patients(full_name, search_name) VALUES ('Bệnh nhân GIẢ','benh nhan gia');
         INSERT INTO v2.visits(patient_id,status,registered_at) VALUES(1,'registered','2031-01-01T08:00:00+07');
         INSERT INTO v2.appointments(patient_id,visit_id,scheduled_at,reason,created_by,updated_by)
            VALUES(1,1,'2031-01-10T08:00:00+07','Lịch hẹn GIẢ',1,1);
         INSERT INTO v2.appointment_events(appointment_id,version,actor_id,occurred_at,action,new_scheduled_at,new_status)
            VALUES(1,1,1,'2031-01-01T08:00:00+07','create','2031-01-10T08:00:00+07','scheduled');"
    ).await.unwrap();
    let broken = format!("{}\nSELECT 1/0;", STEPS[25]);
    let mut steps = STEPS.to_vec();
    steps[25] = &broken;
    assert!(apply(&mut db, &steps).await.is_err());
    assert_eq!(version(&db).await.unwrap(), 25);
    assert!(db.query_one("SELECT to_regclass('v2.ksk_companies') IS NULL AND to_regclass('v2.ksk_postings') IS NULL",&[]).await.unwrap().get::<_,bool>(0));
    migrate(&mut db).await.unwrap();
    migrate(&mut db).await.unwrap();
    assert_eq!(version(&db).await.unwrap(), 26);
    assert!(
        db.query_one(
            "SELECT EXISTS (SELECT FROM v2.appointments WHERE id=1 AND reason='Lịch hẹn GIẢ')
            AND EXISTS (SELECT FROM v2.appointment_events WHERE appointment_id=1 AND version=1)
            AND EXISTS (SELECT FROM v2.visits WHERE id=1 AND patient_id=1)
            AND NOT EXISTS (SELECT FROM v2.ksk_companies)
            AND NOT EXISTS (SELECT FROM v2.ksk_postings)",
            &[]
        )
        .await
        .unwrap()
        .get::<_, bool>(0)
    );
}
