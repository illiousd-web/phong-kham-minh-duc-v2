//! K17. Only synthetic records and manager sessions; no network import.
use super::*;
use store::auth::{Error, Permission, Session};

const AREA: &str = include_str!("../../../docs/dvhc.fake.csv");
const ETH: &str = include_str!("../../../docs/ethnic.fake.csv");
const JOB: &str = include_str!("../../../docs/occupation.fake.csv");
const PL01: &str = include_str!("../../../docs/tt23-pl01.fake.csv");
const PL02: &str = include_str!("../../../docs/tt23-pl02.fake.csv");
const CLS: &str = include_str!("../../../docs/qd1227.fake.csv");

async fn load(user: &str, command: &str, bytes: &[u8], dry_run: bool) -> Result<Value, Error> {
    let mut db = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let session = Session::begin(&mut db, user, Permission::Session).await?;
    let report = session
        .load_catalog(command, "Mẫu GIẢ", "2026-07-01", bytes, dry_run)
        .await?;
    if !dry_run && report["versions"].as_array().is_some_and(|v| !v.is_empty()) {
        session.commit().await?;
    }
    Ok(report)
}
pub(super) async fn seed(_a: &App, manager: &str, command: &str, csv: &str) {
    let report = load(manager, command, csv.as_bytes(), false).await.unwrap();
    assert_eq!(report["errors"], 0, "{command}: {report}");
}

#[tokio::test]
async fn all_local_imports_dry_run_no_mutation_replay_and_read_only_roles() {
    let a = App::start().await;
    let manager = a.actor("manager").await;
    let specs = [
        ("import-dvhc", AREA, 5),
        ("import-ethnic", ETH, 4),
        ("import-occupation", JOB, 10),
        ("import-tt23", PL01, 2),
        ("import-tt23", PL02, 2),
        ("import-qd1227", CLS, 1),
    ];
    for (command, csv, n) in specs {
        let dry = load(&manager, command, csv.as_bytes(), true).await.unwrap();
        assert_eq!(dry["added"], n, "{command}: {dry}");
        assert_eq!(dry["errors"], 0);
    }
    a.check("SELECT NOT EXISTS (SELECT FROM v2.catalog_versions) AND
        NOT EXISTS(SELECT FROM v2.standard_catalog) AND NOT EXISTS(SELECT FROM v2.catalog_version_items)
        AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action='catalog.import')
        AND NOT (SELECT is_called FROM v2.catalog_versions_id_seq)").await;
    for (command, csv, n) in specs {
        let actual = load(&manager, command, csv.as_bytes(), false)
            .await
            .unwrap();
        assert_eq!(actual["added"], n);
        let replay = load(&manager, command, csv.as_bytes(), false)
            .await
            .unwrap();
        assert_eq!(replay["versions"], json!([]));
        assert_eq!(replay["updated"], 0);
    }
    a.check(
        "SELECT count(*)=7 FROM v2.catalog_versions c JOIN v2.audit_log a ON
         c.id=a.catalog_import_id AND c.imported_by=a.actor_id WHERE a.action='catalog.import'",
    )
    .await;
    a.check("SELECT count(*)=24 FROM v2.catalog_version_items")
        .await;
    for role in ["admin", "stockkeeper", "reception", "doctor", "lab"] {
        let actor = a.actor(role).await;
        assert_eq!(
            load(&actor, "import-occupation", JOB.as_bytes(), false).await,
            Err(Error::Forbidden)
        );
        let vers = a.get(&actor, "catalogs/versions?kind=clinical_index").await;
        assert_eq!(
            vers["items"][0]["sha256"],
            hex::encode(Sha256::digest(CLS.as_bytes()))
        );
        assert_eq!(vers["items"][0]["row_count"], 1);
        assert_eq!(vers["items"][0]["effective_from"], "2026-07-01");
        assert_eq!(vers["items"][0]["source_doc"], "Mẫu GIẢ");
        let cls = a
            .get(&actor, "catalogs?kind=clinical_index&q=fake-loinc")
            .await;
        assert_eq!(cls["items"][0]["details"]["component"], "Thành phần GIẢ");
        let linked = a.get(&actor, "catalogs?kind=technical_pl02&limit=1").await;
        assert_eq!(linked["items"][0]["links"][0]["needs_review"], false);
        assert_eq!(linked["items"].as_array().unwrap().len(), 1);
        assert_eq!(linked["total"], 2);
        if role == "lab" {
            a.send(
                &actor,
                "GET",
                "catalogs?kind=province",
                "",
                Value::Null,
                403,
            )
            .await;
        } else {
            assert_eq!(
                a.get(&actor, "catalogs?kind=ethnicity&q=dac%20biet").await["total"],
                1
            );
            assert_eq!(
                a.get(&actor, "catalogs?kind=ethnicity&q=khong%20ro").await["total"],
                1
            );
        }
    }
    for role in ["nurse", "cashier", "ksk", "pharmacy"] {
        let actor = a.actor(role).await;
        a.send(
            &actor,
            "GET",
            "catalogs/versions?kind=province",
            "",
            Value::Null,
            403,
        )
        .await;
        a.send(
            &actor,
            "GET",
            "catalogs?kind=clinical_index",
            "",
            Value::Null,
            403,
        )
        .await;
    }
    for path in ["catalogs/preview", "catalogs/import"] {
        let request = Request::post(format!("/api/v2/{path}"))
            .header("authorization", format!("Bearer {manager}"))
            .body(Body::empty())
            .unwrap();
        let response = a.router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), 404);
    }
}

#[tokio::test]
async fn catalog_versions_freeze_old_names_and_retire_missing_codes_without_rolling_back_on_replay()
{
    let a = App::start().await;
    let manager = a.actor("manager").await;
    let stock = a.actor("stockkeeper").await;
    seed(&a, &manager, "import-occupation", JOB).await;
    let old = a.get(&stock, "catalogs/versions?kind=occupation").await["items"][0]["id"]
        .as_i64()
        .unwrap();
    let updated = "code,name\nFAKE01,Tên mới GIẢ\nFAKE11,Nghề GIẢ 11\n";
    for dry in [true, false] {
        let report = load(&manager, "import-occupation", updated.as_bytes(), dry)
            .await
            .unwrap();
        assert_eq!(report["added"], 1);
        assert_eq!(report["updated"], 1);
        assert_eq!(report["inactive"], 9);
    }
    seed(&a, &manager, "import-occupation", JOB).await;
    assert_eq!(
        a.get(&stock, "catalogs/versions?kind=occupation").await["total"],
        2
    );
    let history = a
        .get(
            &stock,
            &format!("catalogs?kind=occupation&version_id={old}&q=nghe%20gia"),
        )
        .await;
    assert_eq!(history["total"], 10);
    assert_eq!(history["items"][0]["name"], "Nghề giả 01");
    assert_eq!(history["items"][1]["active"], false);
    assert_eq!(
        a.get(&stock, "catalogs?kind=occupation&q=ten%20moi").await["total"],
        1
    );
    assert_eq!(
        a.get(&stock, "catalogs?kind=occupation&q=FAKE02").await["total"],
        0
    );
    assert_eq!(
        a.get(
            &stock,
            "catalogs?kind=occupation&include_inactive=true&q=FAKE02"
        )
        .await["total"],
        1
    );
    for sql in [
        "UPDATE v2.catalog_versions SET row_count=1",
        "DELETE FROM v2.catalog_version_items",
        "TRUNCATE v2.catalog_version_items",
        "DELETE FROM v2.standard_catalog",
    ] {
        assert!(a.db.batch_execute(sql).await.is_err());
    }
}

#[tokio::test]
async fn catalog_malformed_csv_invalid_utf8_missing_parent_and_mid_transaction_fault_leave_no_change()
 {
    let a = App::start().await;
    let manager = a.actor("manager").await;
    for (command, bytes, field) in [
        (
            "import-occupation",
            &b"code,name\nFAKE,A\nFAKE,B"[..],
            "duplicate_code",
        ),
        ("import-occupation", b"code,name\nF,\xff", "utf8"),
        ("import-occupation", b"code,name\nF,\"oops", "csv"),
        ("import-ethnic", b"code,name\nX,Y", "header"),
        ("import-tt23", b"stt,ten_chuong\n1,X", "header"),
        ("import-qd1227", b"code,name\n000001,X", "header"),
        (
            "import-dvhc",
            b"stt,ma_xa,ten_xa,ten_tinh\n1,00001,Test,Unknown",
            "parent_code",
        ),
    ] {
        for dry in [true, false] {
            let report = load(&manager, command, bytes, dry).await.unwrap();
            assert_eq!(report["errors"], 1);
            assert_eq!(report["issues"][0]["field"], field);
        }
    }
    let duplicate = AREA.replace("98,Tỉnh giả A,002", "98,Tỉnh giả khác,002");
    assert_eq!(
        load(&manager, "import-dvhc", duplicate.as_bytes(), false)
            .await
            .unwrap()["errors"],
        1
    );
    a.check("SELECT NOT EXISTS(SELECT FROM v2.catalog_versions)")
        .await;
    a.db.batch_execute("ALTER TABLE v2.catalog_versions ADD CONSTRAINT test_fail_second_level CHECK (kind <> 'province')").await.unwrap();
    assert!(
        load(&manager, "import-dvhc", AREA.as_bytes(), false)
            .await
            .is_err()
    );
    a.check("SELECT NOT EXISTS(SELECT FROM v2.catalog_versions) AND NOT EXISTS(SELECT FROM v2.standard_catalog)
        AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action='catalog.import')").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_same_csv_is_idempotent_and_search_preserves_leading_zeroes() {
    let a = App::start().await;
    let x = a.actor("manager").await;
    let y = a.actor("manager").await;
    // The requested literal lookup is paired with a synthetic parent and child.
    let synthetic = AREA
        .replace("Tỉnh giả A", "Ninh Bình")
        .replace("98001", "00001");
    let (one, two) = tokio::join!(
        load(&x, "import-dvhc", synthetic.as_bytes(), false),
        load(&y, "import-dvhc", synthetic.as_bytes(), false)
    );
    let n = |result: Result<Value, Error>| result.unwrap()["added"].as_i64().unwrap();
    assert_eq!(n(one) + n(two), 5);
    let matched = a.get(&x, "catalogs?kind=province&q=Ninh%20Binh").await;
    assert_eq!(matched["items"][0]["name"], "Ninh Bình");
    let communes = a.get(&x, "catalogs?kind=commune&parent_code=98").await;
    assert_eq!(communes["items"][0]["code"], "00001");
    assert_eq!(communes["items"][0]["parent_code"], "98");
    let official = "stt,ma_xa,ten_xa,ten_tinh\n1,00001,Xã GIẢ đổi tên,Ninh Bình\n";
    seed(&a, &x, "import-dvhc", official).await;
    assert_eq!(
        a.get(&x, "catalogs?kind=commune&parent_code=98&q=doi")
            .await["items"][0]["name"],
        "Xã GIẢ đổi tên"
    );
    assert_eq!(a.get(&x, "catalogs?kind=province&q=%25").await["total"], 0);
}

// K19. Fictional labels, units, ages and magnitudes; not clinical reference data.
const LAB: &str = include_str!("../../../docs/lab.fake.csv");

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lab_import_is_manager_only_versioned_and_idempotent_even_concurrently() {
    let a = App::start().await;
    let x = a.actor("manager").await;
    let y = a.actor("manager").await;
    let command = "import-lab";
    for role in ["admin", "doctor", "lab_tech", "reception", "stockkeeper"] {
        let token = a.actor(role).await;
        assert_eq!(
            load(&token, command, LAB.as_bytes(), false).await,
            Err(Error::Forbidden)
        );
    }
    let missing = load(&x, command, LAB.as_bytes(), false).await.unwrap();
    assert_eq!(
        missing["issues"][0],
        json!({"line":2,"field":"service_code"})
    );
    seed(&a, &x, "import-qd1227", CLS).await;
    let dry = load(&x, command, LAB.as_bytes(), true).await.unwrap();
    assert_eq!(dry["errors"], 0);
    assert_eq!(dry["added"], 4);
    assert_eq!(dry["ranges"], 3);
    a.check("SELECT NOT EXISTS (SELECT FROM v2.lab_imports) AND NOT (SELECT is_called FROM v2.lab_imports_id_seq)").await;
    let (first, second) = tokio::join!(
        load(&x, command, LAB.as_bytes(), false),
        load(&y, command, LAB.as_bytes(), false)
    );
    let imported = |r: Result<Value, Error>| r.unwrap()["versions"].as_array().unwrap().len();
    assert_eq!(imported(first) + imported(second), 1);
    a.check(
        "SELECT count(*)=1 FROM v2.lab_imports b JOIN v2.audit_log a
      ON a.lab_import_id=b.id AND a.actor_id=b.imported_by AND a.action='lab.import'
      WHERE b.source_doc='Mẫu GIẢ' AND b.effective_from='2026-07-01'
        AND b.imported_at IS NOT NULL AND b.row_count=6",
    )
    .await;
    a.check("SELECT count(*)=4 AND count(*) FILTER (WHERE active)=3 FROM v2.lab_indicators")
        .await;
    a.check("SELECT count(*)=3 FROM v2.lab_ranges").await;
    let changed = LAB.replace("810000,", "810000.123456789,");
    seed(&a, &x, command, &changed).await;
    assert_eq!(imported(load(&x, command, LAB.as_bytes(), false).await), 0);
    a.check(
        "SELECT count(*)=2 AND min(low)=810000 AND max(low)=810000.123456789
             FROM v2.lab_ranges WHERE sex IS NULL",
    )
    .await;
    for sql in [
        "DELETE FROM v2.lab_imports",
        "UPDATE v2.lab_ranges SET high=low",
        "UPDATE v2.lab_indicators SET active=false",
    ] {
        assert_eq!(
            a.db.execute(sql, &[])
                .await
                .unwrap_err()
                .code()
                .unwrap()
                .code(),
            "42501"
        );
    }
}

#[tokio::test]
async fn lab_import_reports_each_bad_line_without_values_and_rolls_back_all_writes() {
    let a = App::start().await;
    let manager = a.actor("manager").await;
    seed(&a, &manager, "import-qd1227", CLS).await;
    let command = "import-lab";
    let broken = LAB
        .replace("810000,", "FAKE_PRIVATE,")
        .replace("1000,,", "999,,")
        .replace("GIẢ-B,text,,", "GIẢ-B,text,1,");
    let report = load(&manager, command, broken.as_bytes(), false)
        .await
        .unwrap();
    assert_eq!(
        report["issues"],
        json!([
            {"line":2,"field":"low"},
            {"line":4,"field":"overlapping_age"},
            {"line":5,"field":"decimals"}
        ])
    );
    assert!(!report.to_string().contains("FAKE_PRIVATE"));
    assert!(!report.to_string().contains("833333"));
    for invalid in [
        LAB.replace("GIẢ-A,number,2", "GIẢ-A,number,12"),
        LAB.replace("810000,", "830001,"),
        LAB.replace("830000", "820000"),
        LAB.replace("800000,", "810000,"),
        LAB.replace("810000,", "NaN,"),
        LAB.replace("810000,", "810000.1234567890,"),
        LAB.replace("Nam,0", "Nam,-1"),
        LAB.replace("Nam,0", "Nam,1001"),
        LAB.replace("Nam,0", "M,0"),
        LAB.replacen("GIẢ-A,", "GIẢ-X,", 1),
        LAB.replace("number,2,1,true", "number,2,1,yes"),
        LAB.replace(
            "GIẢ-B,text,,2,true,,,,,,,",
            "GIẢ-B,text,,2,true,,,,810000,820000,,",
        ),
        format!("{LAB}{}\n", LAB.lines().last().unwrap()),
    ] {
        let report = load(&manager, command, invalid.as_bytes(), false)
            .await
            .unwrap();
        assert!(report["errors"].as_u64().unwrap() > 0);
        assert_eq!(report["versions"], json!([]));
    }
    let mut malformed = LAB.as_bytes().to_vec();
    malformed.extend_from_slice(b"\xff\n\"unclosed\n");
    let report = load(&manager, command, &malformed, false).await.unwrap();
    assert_eq!(
        report["issues"],
        json!([{"line":8,"field":"utf8"},{"line":9,"field":"csv"}])
    );
    a.check("SELECT NOT EXISTS (SELECT FROM v2.lab_imports)")
        .await;
    // Inject a DB failure after the import metadata and indicators were inserted.
    a.db.batch_execute("ALTER TABLE v2.lab_ranges ADD CONSTRAINT fail_test_import CHECK (false)")
        .await
        .unwrap();
    assert!(
        load(&manager, command, LAB.as_bytes(), false)
            .await
            .is_err()
    );
    a.check(
        "SELECT NOT EXISTS (SELECT FROM v2.lab_imports)
           AND NOT EXISTS (SELECT FROM v2.lab_indicators)
           AND NOT EXISTS (SELECT FROM v2.lab_ranges)
           AND NOT EXISTS (SELECT FROM v2.audit_log WHERE action='lab.import')",
    )
    .await;
}

#[path = "imaging_catalog.rs"]
mod imaging_catalog;
