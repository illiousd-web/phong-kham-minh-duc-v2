//! H3: synthetic templates only. Exercise the manager's local CLI transaction.
use super::*;

const COMMAND: &str = "import-imaging";
const IMAGING: &str = include_str!("../../../docs/imaging.fake.csv");

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manager_only_full_versions_replay_and_explicit_service_without_template() {
    let a = App::start().await;
    let m = a.actor("manager").await;
    let n = a.actor("manager").await;
    for role in [
        "imaging_tech",
        "doctor",
        "lab_tech",
        "admin",
        "reception",
        "stockkeeper",
    ] {
        let token = a.actor(role).await;
        assert_eq!(
            load(&token, COMMAND, IMAGING.as_bytes(), false).await,
            Err(Error::Forbidden)
        );
    }

    let missing = load(&m, COMMAND, IMAGING.as_bytes(), false).await.unwrap();
    assert_eq!(
        missing["issues"],
        json!([{"line":2,"field":"service_code"}])
    );
    seed(&a, &m, "import-qd1227", CLS).await;
    let dry = load(&m, COMMAND, IMAGING.as_bytes(), true).await.unwrap();
    assert_eq!(
        dry,
        json!({"added":1,"services":1,"errors":0,"versions":[],"dry_run":true})
    );
    a.check(
        "SELECT NOT EXISTS (SELECT FROM v2.imaging_imports)
        AND NOT (SELECT is_called FROM v2.imaging_imports_id_seq)",
    )
    .await;

    let (first, second) = tokio::join!(
        load(&m, COMMAND, IMAGING.as_bytes(), false),
        load(&n, COMMAND, IMAGING.as_bytes(), false)
    );
    let versions = |r: Result<Value, Error>| r.unwrap()["versions"].as_array().unwrap().len();
    assert_eq!(versions(first) + versions(second), 1);
    a.check(
        "SELECT count(*)=1 FROM v2.imaging_imports b JOIN v2.audit_log a
          ON a.imaging_import_id=b.id AND a.actor_id=b.imported_by AND a.action='imaging.import'
          WHERE b.source_doc='Mẫu GIẢ' AND b.effective_from='2026-07-01'
           AND b.imported_at IS NOT NULL AND b.row_count=1 AND b.id=1
           AND to_jsonb(a)::text NOT LIKE '%Kết luận GIẢ%'",
    )
    .await;
    let extra = IMAGING.lines().nth(1).unwrap().replace("FAKE_A", "FAKE_B");
    let updated = format!("{IMAGING}{extra}\n").replace("Mẫu GIẢ A", "Tên GIẢ B");
    seed(&a, &m, COMMAND, &updated).await;
    let no_template = "service_code,modality,code,name,sections\n0000001,imaging,,,\n";
    seed(&a, &m, COMMAND, no_template).await;
    assert_eq!(
        versions(load(&m, COMMAND, IMAGING.as_bytes(), false).await),
        0
    );
    a.check(
        "SELECT count(*)=3 AND count(*) FILTER (WHERE import_id=1 AND name='Mẫu GIẢ A')=1
        AND count(*) FILTER (WHERE import_id=2 AND name='Tên GIẢ B')=2 FROM v2.imaging_templates",
    )
    .await;
    a.check("SELECT count(*)=3 AND max(import_id)=3 AND min(service_code)='0000001' FROM v2.imaging_services").await;
    for sql in [
        "DELETE FROM v2.imaging_imports",
        "UPDATE v2.imaging_templates SET name='GIẢ'",
        "DELETE FROM v2.imaging_services",
        "TRUNCATE v2.imaging_templates CASCADE",
    ] {
        assert_eq!(
            a.db.batch_execute(sql)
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
async fn bad_row_invalid_section_and_late_failure_never_partially_import_or_echo_values() {
    let a = App::start().await;
    let m = a.actor("manager").await;
    seed(&a, &m, "import-qd1227", CLS).await;
    let row = IMAGING.lines().nth(1).unwrap().replace("FAKE_A", "FAKE_B");
    let batches = [
        (row.replace("imaging", "other"), "modality"),
        (row.replace("imaging", "ultrasound"), "modality"),
        (row.replace("FAKE_B", "FAKE_A"), "duplicate_template"),
        (row.replace("Mẫu GIẢ A", ""), "name"),
        (row.replace("conclusion", "absent"), "conclusion_required"),
        (row.replace("true", "false"), "conclusion_required"),
        (
            row.replace("description", "conclusion"),
            "duplicate_section_key",
        ),
        (row.replace("description", "WRONG KEY"), "section_key"),
        (row.replace("Kết luận GIẢ", "   "), "section_label"),
        (row.replace("required", "FAKE_PRIVATE"), "sections"),
        (row.replace("true", "FAKE_PRIVATE"), "sections"),
        ("0000001,imaging,,,".into(), "duplicate_service_declaration"),
        ("0000002,imaging,,,".into(), "service_code"),
    ];
    let mut invalid = IMAGING.to_owned();
    let mut issues = Vec::new();
    for (i, (bad, field)) in batches.iter().enumerate() {
        invalid.push_str(bad);
        invalid.push('\n');
        issues.push(json!({"line":i+3,"field":field}));
    }
    let report = load(&m, COMMAND, invalid.as_bytes(), false).await.unwrap();
    assert_eq!(report["issues"], json!(issues));
    assert_eq!(report["versions"], json!([]));
    assert!(!report.to_string().contains("FAKE_PRIVATE"));
    assert!(!report.to_string().contains("GIẢ"));
    let mut malformed = IMAGING.as_bytes().to_vec();
    malformed.extend_from_slice(b"\xff\n\"unfinished\n");
    let report = load(&m, COMMAND, &malformed, false).await.unwrap();
    assert_eq!(
        report["issues"],
        json!([{"line":3,"field":"utf8"},{"line":4,"field":"csv"}])
    );
    a.check("SELECT NOT EXISTS (SELECT FROM v2.imaging_imports)")
        .await;
    // Fail on the final audit insert, after all catalogue rows have been written.
    a.db.batch_execute("ALTER TABLE v2.audit_log ADD CHECK (action <> 'imaging.import')")
        .await
        .unwrap();
    assert!(load(&m, COMMAND, IMAGING.as_bytes(), false).await.is_err());
    a.check(
        "SELECT NOT EXISTS (SELECT FROM v2.imaging_imports)
         AND NOT EXISTS (SELECT FROM v2.imaging_services)
         AND NOT EXISTS (SELECT FROM v2.imaging_templates)
         AND NOT EXISTS (SELECT FROM v2.audit_log WHERE action='imaging.import')",
    )
    .await;
}
