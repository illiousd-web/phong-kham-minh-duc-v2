//! Synthetic, local CI cluster only. Never use a supplied operating role.
pub async fn prepare(url: &str) -> String {
    assert!(url.ends_with("/v2_api_test"));
    let mut db = store::connect(url).await.unwrap();
    let tx = db.transaction().await.unwrap();
    tx.batch_execute(
        "DO $$ BEGIN
            IF current_database() <> 'v2_api_test' THEN RAISE EXCEPTION 'wrong test DB'; END IF;
            IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname='v2_api_test_app') THEN
                CREATE ROLE v2_api_test_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE
                    NOINHERIT NOREPLICATION NOBYPASSRLS;
            END IF;
        END $$;
        REVOKE CREATE ON SCHEMA public FROM PUBLIC;
        GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system() TO v2_api_test_app",
    )
    .await
    .unwrap();
    if store::version(&tx).await == Ok(store::LATEST) {
        store::roles::provision(&tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    let (_, endpoint) = url.rsplit_once('@').expect("CI requires a PostgreSQL URI");
    format!("postgresql://v2_api_test_app@{endpoint}")
}
