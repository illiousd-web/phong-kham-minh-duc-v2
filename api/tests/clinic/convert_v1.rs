//! KD1: prove public converters feed the unchanged real v2 dry-run interfaces.
use super::*;
use std::process::Command;
use store::auth::{Permission, Session};

fn converted(group: &str, input: &str) -> Vec<u8> {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    let columns = input
        .lines()
        .next()
        .unwrap()
        .split(',')
        .map(|x| (x.to_owned(), json!(x)))
        .collect::<serde_json::Map<_, _>>();
    std::fs::write(dir.join("fake.csv"), input).unwrap();
    std::fs::write(dir.join("map.json"), json!({"columns":columns}).to_string()).unwrap();
    let r = Command::new(env!("CARGO_BIN_EXE_api"))
        .current_dir(dir)
        .env_remove("V2_DATABASE_URL")
        .args([
            "convert-v1",
            group,
            "--input",
            "fake.csv",
            "--mapping",
            "map.json",
            "--output",
            "v2.csv",
        ])
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stdout));
    std::fs::read(dir.join("v2.csv")).unwrap()
}
#[tokio::test]
async fn converted_catalogs_pass_three_real_loader_dry_runs_without_persisting_rows() {
    let a = App::start().await;
    let manager = a.actor("manager").await;
    catalogs::seed(
        &a,
        &manager,
        "import-qd1227",
        include_str!("../../../docs/qd1227.fake.csv"),
    )
    .await;
    let bytes = converted(
        "icd",
        "code,name,parent\nKD1,Chẩn đoán GIẢ,\nKD1.1,Phụ GIẢ,KD1\n",
    );
    // App creates an admin through the synthetic bootstrap as it starts.
    let admin = a.actor("admin").await;
    let mut db = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let session = Session::begin(&mut db, &admin, Permission::Admin)
        .await
        .unwrap();
    let report = session.stage_icd_csv(&bytes).await.unwrap();
    assert!(report.issues.is_empty());
    assert_eq!(report.input_rows, 2);
    session.rollback().await.unwrap();
    for (group, command, file) in [
        (
            "lab",
            "import-lab",
            include_str!("../../../docs/lab.fake.csv"),
        ),
        (
            "imaging",
            "import-imaging",
            include_str!("../../../docs/imaging.fake.csv"),
        ),
    ] {
        let data = converted(group, file);
        let ses = Session::begin(&mut db, &manager, Permission::Session)
            .await
            .unwrap();
        let report = ses
            .load_catalog(command, "Chuyển thử GIẢ KD1", "2030-01-01", &data, true)
            .await
            .unwrap();
        assert_eq!(report["errors"], 0, "{report}");
        assert!(report["added"].as_i64().unwrap() > 0);
        assert_eq!(report["versions"], json!([]));
        ses.rollback().await.unwrap();
    }
    a.check("SELECT NOT EXISTS(SELECT FROM v2.icd)
        AND NOT EXISTS(SELECT FROM v2.lab_imports)
        AND NOT EXISTS(SELECT FROM v2.imaging_imports)
        AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action IN ('icd.import','lab.import','imaging.import'))").await;
}

#[tokio::test]
async fn kd1_loader_dry_runs_reject_bare_cr_before_writing_any_catalog_rows() {
    let a = App::start().await;
    let manager = a.actor("manager").await;
    catalogs::seed(
        &a,
        &manager,
        "import-qd1227",
        include_str!("../../../docs/qd1227.fake.csv"),
    )
    .await;
    let admin = a.actor("admin").await;
    let mut db = store::connect(&std::env::var("V2_API_TEST_URL").unwrap())
        .await
        .unwrap();
    let session = Session::begin(&mut db, &admin, Permission::Admin)
        .await
        .unwrap();
    let report = session
        .stage_icd_csv(b"code,name,parent\nKD1,FAKE A,\rKD2,FAKE B,\n")
        .await
        .unwrap();
    assert_eq!(report.input_rows, 0);
    assert_eq!(report.issues.len(), 1);
    assert_eq!(report.issues[0].line, 2);
    assert_eq!(report.issues[0].code, "bare_cr");
    // Commit to prove staging the invalid batch did not write either row.
    session.commit().await.unwrap();
    for (command, valid) in [
        ("import-lab", include_str!("../../../docs/lab.fake.csv")),
        (
            "import-imaging",
            include_str!("../../../docs/imaging.fake.csv"),
        ),
    ] {
        let bad = format!("{}\r", valid.trim_end_matches(['\r', '\n']));
        for dry_run in [true, false] {
            let session = Session::begin(&mut db, &manager, Permission::Session)
                .await
                .unwrap();
            let report = session
                .load_catalog(command, "GIẢ KD1", "2030-01-01", bad.as_bytes(), dry_run)
                .await
                .unwrap();
            assert_eq!(report["errors"], 1, "{report}");
            assert_eq!(report["added"], 0);
            assert_eq!(report["versions"], json!([]));
            assert_eq!(report["issues"][0]["line"], valid.lines().count());
            assert_eq!(report["issues"][0]["field"], "bare_cr");
            session.commit().await.unwrap();
        }
    }
    a.check("SELECT NOT EXISTS(SELECT FROM v2.icd)
        AND NOT EXISTS(SELECT FROM v2.lab_imports)
        AND NOT EXISTS(SELECT FROM v2.imaging_imports)
        AND NOT EXISTS(SELECT FROM v2.audit_log WHERE action IN ('icd.import','lab.import','imaging.import'))").await;
}
