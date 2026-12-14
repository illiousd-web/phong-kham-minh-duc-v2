//! Disposable PostgreSQL test database only. The two roles below are real
//! distinct logins on the test cluster, not SET ROLE in a privileged session.
#[path = "common/roles.rs"]
mod roles;

use tokio_postgres::error::SqlState;

#[tokio::test]
async fn dedicated_owner_and_runtime_login_enforce_least_privilege() {
    let url = std::env::var("V2_API_TEST_URL").unwrap();
    assert!(url.ends_with("/v2_api_test"));
    let admin = store::connect(&url).await.unwrap();
    admin
        .query_one("SELECT pg_advisory_lock(20261212,4)", &[])
        .await
        .unwrap();
    admin
        .batch_execute(
            "DO $$ BEGIN
           IF current_database() <> 'v2_api_test' THEN RAISE EXCEPTION 'wrong test DB'; END IF;
           IF NOT EXISTS(SELECT FROM pg_roles WHERE rolname='v2_api_test_owner') THEN
              CREATE ROLE v2_api_test_owner LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE;
           END IF;
         END $$;
         GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system() TO v2_api_test_owner;
         DROP SCHEMA IF EXISTS v2 CASCADE;
         ALTER DATABASE v2_api_test OWNER TO v2_api_test_owner;",
        )
        .await
        .unwrap();
    let app_url = roles::prepare(&url).await;
    let owner_url = app_url.replace("v2_api_test_app@", "v2_api_test_owner@");
    let mut owner = store::connect(&owner_url).await.unwrap();
    store::roles::owner(&owner).await.unwrap();
    for _ in 0..2 {
        store::migrate_as_owner(&mut owner).await.unwrap();
        assert!(store::roles::acl_supported(&owner).await.unwrap());
    }
    assert!(store::roles::runtime(&owner).await.is_err());
    let mut app = store::open_runtime_database(&app_url).await.unwrap();
    assert_eq!(
        store::migrate_as_owner(&mut app).await,
        Err(store::MigrationError::Privileges),
    );
    for sql in [
        "ALTER TABLE v2.controlled_ledger DISABLE TRIGGER keep_controlled_ledger",
        "ALTER TABLE v2.audit_log DISABLE TRIGGER audit_append_only",
        "DROP TABLE v2.controlled_ledger",
        "DROP TABLE v2.audit_log",
        "DELETE FROM v2.audit_log",
        "TRUNCATE v2.audit_log",
        "UPDATE v2.legacy_binding SET tag=tag",
        "SET session_replication_role='replica'",
        "INSERT INTO v2.schema_migrations VALUES(31)",
        "SET ROLE v2_api_test_owner",
    ] {
        let err = app.batch_execute(sql).await.unwrap_err();
        assert_eq!(err.code(), Some(&SqlState::INSUFFICIENT_PRIVILEGE), "{sql}");
    }
    let mut random = [0u8; 24];
    getrandom::fill(&mut random).unwrap();
    store::auth::bootstrap(&mut app, "kn2_gia", hex::encode(random))
        .await
        .unwrap();
    store::auth::login(&mut app, "kn2_gia", hex::encode(random))
        .await
        .unwrap();
    assert_eq!(
        app.query_one(
            "SELECT count(*) FROM v2.audit_log WHERE actor_id IS NOT NULL",
            &[]
        )
        .await
        .unwrap()
        .get::<_, i64>(0),
        2
    );
    app.batch_execute(
        "BEGIN;
        LOCK TABLE v2.drugs,v2.drug_ingredients IN SHARE ROW EXCLUSIVE MODE;
        SELECT * FROM v2.bills,v2.bill_adjustments,v2.cls_orders,v2.drug_sales,
                      v2.settlement_closures,v2.ksk_batches,v2.user_roles FOR UPDATE;
        ROLLBACK",
    )
    .await
    .unwrap();
    assert!(
        app.batch_execute("UPDATE v2.price_books SET version=version")
            .await
            .is_err()
    );
    assert!(store::roles::acl_supported(&owner).await.unwrap());
    // K10 must not silently discard any other grant on tables or columns.
    for grant in [
        "GRANT TRIGGER ON v2.audit_log TO v2_api_test_app",
        "GRANT UPDATE(action) ON v2.audit_log TO v2_api_test_app",
        "GRANT UPDATE ON v2.legacy_binding TO PUBLIC",
    ] {
        let tx = owner.transaction().await.unwrap();
        tx.batch_execute(grant).await.unwrap();
        assert!(!store::roles::acl_supported(&tx).await.unwrap(), "{grant}");
        assert!(store::roles::provision(&tx).await.is_err());
        tx.rollback().await.unwrap();
    }
    admin
        .batch_execute("GRANT v2_api_test_owner TO v2_api_test_app")
        .await
        .unwrap();
    assert!(store::roles::runtime(&app).await.is_err());
    admin
        .batch_execute("REVOKE v2_api_test_owner FROM v2_api_test_app")
        .await
        .unwrap();
    store::roles::runtime(&app).await.unwrap();
    if admin
        .query_one(
            "SELECT current_setting('server_version_num')::int>=150000",
            &[],
        )
        .await
        .unwrap()
        .get(0)
    {
        admin
            .batch_execute("GRANT SET ON PARAMETER session_replication_role TO v2_api_test_app")
            .await
            .unwrap();
        assert!(store::roles::runtime(&app).await.is_err());
        admin
            .batch_execute("REVOKE SET ON PARAMETER session_replication_role FROM v2_api_test_app")
            .await
            .unwrap();
        store::roles::runtime(&app).await.unwrap();
    }
    drop(app);
    admin
        .batch_execute("DROP SCHEMA v2 CASCADE; ALTER DATABASE v2_api_test OWNER TO CURRENT_USER")
        .await
        .unwrap();
}
