//! Two fresh PostgreSQL clusters, not two databases on the same server.
//! Each fixture uses the same sequence of DDL, key and synthetic data.
use super::{Cli, Fixture, key, only_archive, roles};
use std::{net::TcpListener, process::Command};
use tempfile::TempDir;

struct Cluster {
    root: TempDir,
    cli: Cli,
}

impl Drop for Cluster {
    fn drop(&mut self) {
        let _ = Command::new("pg_ctl")
            .arg("-D")
            .arg(self.root.path().join("db"))
            .args(["-m", "fast", "-w", "stop"])
            .status();
    }
}

impl Cluster {
    fn start(backup_key: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("db");
        assert!(
            Command::new("initdb")
                .arg("-D")
                .arg(&data)
                .args(["-U", "postgres", "-A", "trust", "-E", "UTF8", "--locale=C"])
                .output()
                .expect("initdb must be on PATH")
                .status
                .success()
        );
        let addr = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let port = addr.port();
        let sockets = if cfg!(unix) {
            "-c unix_socket_directories=''"
        } else {
            ""
        };
        let options = format!(
            "-h 127.0.0.1 -p {port} {sockets} -c autovacuum=off -c max_parallel_workers_per_gather=0"
        );
        assert!(
            Command::new("pg_ctl")
                .arg("-D")
                .arg(&data)
                .arg("-l")
                .arg(root.path().join("pg.log"))
                .arg("-o")
                .arg(options)
                .args(["-w", "start"])
                .status()
                .unwrap()
                .success()
        );
        let cluster = Self {
            root,
            cli: Cli {
                url: format!("postgresql://postgres@{addr}/v2_api_test"),
                key: backup_key.to_owned(),
            },
        };
        assert!(
            Command::new("createdb")
                .env_remove("PGHOSTADDR")
                .env_remove("PGSERVICE")
                .args([
                    "-h",
                    "127.0.0.1",
                    "-p",
                    &port.to_string(),
                    "-U",
                    "postgres",
                    "v2_api_test"
                ])
                .status()
                .unwrap()
                .success()
        );
        cluster
    }

    async fn prepare(&self) -> (Fixture, String, tokio_postgres::Row) {
        let app = roles::prepare(&self.cli.url).await;
        let mut owner = Fixture::open(&self.cli.url).await;
        store::migrate_as_owner(&mut owner.db).await.unwrap();
        drop(store::open_runtime_database(&app).await.unwrap());
        let row = owner.db.query_one(
            "SELECT database_name,database_oid,schema_oid,system_identifier,nonce,tag
               FROM v2.legacy_binding
              WHERE system_identifier=(SELECT system_identifier FROM pg_catalog.pg_control_system())",
            &[],
        ).await.unwrap();
        (owner, app, row)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn identical_oids_on_independent_clusters_require_k10_rebinding() {
    let backup_key = key();
    let source = Cluster::start(&backup_key);
    let dest = Cluster::start(&backup_key);
    let (a, _, from) = source.prepare().await;
    let (mut b, app, to) = dest.prepare().await;
    assert_eq!(from.get::<_, &str>(0), to.get::<_, &str>(0));
    for column in [1, 2] {
        assert_eq!(from.get::<_, i64>(column), to.get::<_, i64>(column));
    }
    let source_cluster: i64 = from.get(3);
    let target_cluster: i64 = to.get(3);
    assert_ne!(source_cluster, target_cluster);

    let vault = source.root.path().join("vault");
    source.cli.run("backup-init", &vault, &[], true);
    source.cli.run("backup", &vault, &[], true);
    let archive = only_archive(&vault);
    a.close().await;

    // A valid source tag with ALL old dimensions matching is not a permit
    // to serve on another cluster. Substituting its local ID must fail too:
    // this second case fails only if the ID is covered by the MAC.
    let nonce: &[u8] = from.get(4);
    let tag: &[u8] = from.get(5);
    for cluster_id in [source_cluster, target_cluster] {
        b.db.execute(
            "UPDATE v2.legacy_binding SET system_identifier=$1,nonce=$2,tag=$3",
            &[&cluster_id, &nonce, &tag],
        )
        .await
        .unwrap();
        assert!(matches!(
            store::open_runtime_database(&app).await,
            Err(store::StartupError::Integrity)
        ));
        assert!(matches!(
            store::check_runtime_readiness(&app).await,
            Err(store::StartupError::Integrity)
        ));
        let mut runtime = store::connect(&app).await.unwrap();
        let tx = runtime.transaction().await.unwrap();
        assert!(store::integrity::verify_integrity(&tx).await.is_err());
        tx.rollback().await.unwrap();
        drop(runtime);
        // If the real binary tries binding before verification it would
        // report this occupied port instead of the integrity error.
        let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
        let out = dest
            .cli
            .command()
            .env("V2_DATABASE_URL", &app)
            .env("V2_BIND", occupied.local_addr().unwrap().to_string())
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("toàn vẹn KN2"));
        drop(occupied);
        assert_eq!(
            store::migrate_as_owner(&mut b.db).await,
            Err(store::MigrationError::Integrity)
        );
        dest.cli.run("backup", &vault, &[], false);
        assert_eq!(only_archive(&vault), archive);
    }
    b.db.batch_execute("DROP SCHEMA v2 CASCADE").await.unwrap();
    b.close().await;
    dest.cli.run("restore", &archive, &[], true);
    let restored = store::open_runtime_database(&app).await.unwrap();
    restored
        .query_one(
            "SELECT FROM v2.legacy_binding WHERE system_identifier=$1 AND nonce<>$2 AND tag<>$3",
            &[&target_cluster, &nonce, &tag],
        )
        .await
        .unwrap();
    drop(restored);
    assert_eq!(
        store::check_runtime_readiness(&app).await.unwrap(),
        store::LATEST
    );

    // Loss of native system-ID access must never fall back to OID checks.
    let owner = Fixture::open(&dest.cli.url).await;
    owner
        .db
        .batch_execute(
            "REVOKE EXECUTE ON FUNCTION pg_catalog.pg_control_system() FROM PUBLIC, v2_api_test_app",
        )
        .await
        .unwrap();
    assert!(store::open_runtime_database(&app).await.is_err());
    // A pre-review 030 is not allowed to synthesize a trusted cluster ID.
    owner
        .db
        .batch_execute(
            "GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system() TO v2_api_test_app;
         ALTER TABLE v2.legacy_binding DROP COLUMN system_identifier",
        )
        .await
        .unwrap();
    assert!(matches!(
        store::open_runtime_database(&app).await,
        Err(store::StartupError::Kn2Layout)
    ));
    owner.close().await;
}

// KE1: two individually healthy deployments with the same database name,
// roles, key, schema and OIDs. A proof from one must not attest the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ke1_read_only_challenge_requires_listener_lease_and_config_to_agree() {
    use axum::{
        Extension,
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use serde_json::Value;
    use store::integrity::deployment::RuntimeLease;
    use tower::ServiceExt;

    let synthetic = key();
    let first = Cluster::start(&synthetic);
    let second = Cluster::start(&synthetic);
    let (a, url, _) = first.prepare().await;
    let (b, other, _) = second.prepare().await;
    a.close().await;
    b.close().await;
    let fresh = || {
        let out = first
            .cli
            .command()
            .env("V2_DATABASE_URL", &url)
            .args(["runtime-readiness", "--challenge"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let data: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(data["schema"], store::LATEST);
        assert_eq!(data["challenge"].as_str().unwrap().len(), 128);
        assert_eq!(data["expected"].as_str().unwrap().len(), 64);
        data
    };
    let challenge = fresh();
    let next = fresh();
    assert_ne!(challenge["challenge"], next["challenge"]);
    assert_ne!(challenge["expected"], next["expected"]);
    let live = RuntimeLease::new(store::open_runtime_database(&url).await.unwrap());
    let other_live = RuntimeLease::new(store::open_runtime_database(&other).await.unwrap());
    let protected = |url: &str, lease: RuntimeLease| {
        api::https_router(url.to_owned(), i64::from(i32::MAX)).layer(Extension(lease))
    };
    let query = async |router: axum::Router, challenge: Option<&str>, status: StatusCode| {
        let mut request = Request::get("/api/v2/health");
        if let Some(challenge) = challenge {
            request = request.header("X-MinhDuc-Runtime-Challenge", challenge);
        }
        let res = router
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), status);
        assert_eq!(res.headers()["cache-control"], "no-store");
        let raw = to_bytes(res.into_body(), 16384).await.unwrap();
        let text = std::str::from_utf8(&raw).unwrap();
        for private in [
            "postgresql:",
            "v2_api_test",
            "127.0.0.1",
            "system_identifier",
            "V2_INTEGRITY_KEY",
        ] {
            assert!(!text.contains(private));
        }
        serde_json::from_slice::<Value>(&raw).unwrap()
    };
    let probe = challenge["challenge"].as_str();
    let ok = query(protected(&url, live.clone()), probe, StatusCode::OK).await;
    assert_eq!(ok["runtime_proof"], challenge["expected"]);
    assert_ne!(ok["runtime_proof"], next["expected"]);
    let plain = query(protected(&other, other_live.clone()), None, StatusCode::OK).await;
    assert_eq!(plain["migration_version"], store::LATEST);
    assert!(plain.get("runtime_proof").is_none());
    for (router, challenge) in [
        (protected(&other, other_live.clone()), probe), // running on another healthy DB
        (protected(&url, other_live), probe),           // URL matches, startup lease does not
        (protected(&url, live), Some("invalid")),       // unauthenticated request
        (api::https_router(url, i64::from(i32::MAX)), probe), // no listener lease
    ] {
        let rejected = query(router, challenge, StatusCode::SERVICE_UNAVAILABLE).await;
        assert!(rejected.get("runtime_proof").is_none());
    }
}
