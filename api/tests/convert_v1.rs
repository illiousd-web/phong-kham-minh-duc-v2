//! KD1: only synthetic fixtures, no database configuration available to CLI.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn call(dir: &Path, group: &str, csv: &[u8], map: &str, output: Option<&str>) -> (Output, Value) {
    fs::write(dir.join("nguon-gia.csv"), csv).unwrap();
    fs::write(dir.join("map-gia.json"), map).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_api"));
    cmd.current_dir(dir).env_remove("V2_DATABASE_URL");
    cmd.args([
        "convert-v1",
        group,
        "--input",
        "nguon-gia.csv",
        "--mapping",
        "map-gia.json",
    ]);
    if let Some(out) = output {
        cmd.args(["--output", out]);
    } else {
        cmd.arg("--validate-only");
    }
    let out = cmd.output().unwrap();
    let report = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
    (out, report)
}
fn icd_map() -> String {
    json!({"columns":{"code":"Mã GIẢ","name":"Tên GIẢ","parent":"Cha GIẢ"}}).to_string()
}
fn check_total(v: &Value) {
    assert_eq!(
        v["input_rows"].as_u64().unwrap(),
        v["accepted_rows"].as_u64().unwrap() + v["rejected_rows"].as_u64().unwrap()
    );
}
#[test]
fn quoted_vietnamese_bom_and_repeat_are_deterministic_no_overwrite() {
    let d = tempfile::tempdir().unwrap();
    let csv = "\u{feff}Tên GIẢ,Cha GIẢ,Mã GIẢ\r\n\"Chẩn đoán, GIẢ\r\ncó dấu\",, KG01 \r\nBệnh GIẢ,KG01,KG01.1\r\n";
    let (a, r) = call(d.path(), "icd", csv.as_bytes(), &icd_map(), Some("ra.csv"));
    assert!(a.status.success(), "{r}");
    check_total(&r);
    assert_eq!(r["output_rows"], 2);
    let first = fs::read(d.path().join("ra.csv")).unwrap();
    assert!(
        std::str::from_utf8(&first)
            .unwrap()
            .contains("\"Chẩn đoán, GIẢ có dấu\"")
    );
    let (b, r) = call(d.path(), "icd", csv.as_bytes(), &icd_map(), Some("ra.csv"));
    assert!(b.status.success());
    assert_eq!(r["output"], "identical_exists");
    let (c, _r) = call(
        d.path(),
        "icd",
        csv.as_bytes(),
        &icd_map(),
        Some("lan2.csv"),
    );
    assert!(c.status.success());
    assert_eq!(a.stdout, c.stdout);
    assert_eq!(first, fs::read(d.path().join("lan2.csv")).unwrap());
    let changed = csv.replace("Bệnh GIẢ", "Mục GIẢ khác");
    let (b, r) = call(
        d.path(),
        "icd",
        changed.as_bytes(),
        &icd_map(),
        Some("ra.csv"),
    );
    assert!(!b.status.success());
    assert_eq!(r["output_rows"], 0);
    assert_eq!(r["rejected_rows"], 2);
    assert_eq!(first, fs::read(d.path().join("ra.csv")).unwrap());
}
#[test]
fn strict_headers_duplicate_mapping_blank_and_utf8_never_emit_partial() {
    let d = tempfile::tempdir().unwrap();
    for csv in [
        "Mã GIẢ,Tên GIẢ\nKD1,Mục GIẢ",
        "Mã GIẢ,Tên GIẢ,Cha GIẢ,CHA LẠ\nKD1,Mục GIẢ,,a",
        "Mã GIẢ,Tên GIẢ,Cha GIẢ,Cha GIẢ\nKD1,Mục GIẢ,,",
        "Mã GIẢ,Tên GIẢ,Tên cha đã đổi\nKD1,Mục GIẢ,",
        "Mã GIẢ,Tên GIẢ,Cha GIẢ\n",
        "",
        "Mã GIẢ,Tên GIẢ,Cha GIẢ\nKD1,\"Mục GIẢ,",
    ] {
        let (res, r) = call(d.path(), "icd", csv.as_bytes(), &icd_map(), Some("ra.csv"));
        assert!(!res.status.success());
        assert!(!r["issues"].as_array().unwrap().is_empty());
        assert_eq!(r["output_rows"], 0);
        assert!(!d.path().join("ra.csv").exists());
        check_total(&r);
    }
    let mut csv = "Mã GIẢ,Tên GIẢ,Cha GIẢ\nKD1,".as_bytes().to_vec();
    csv.extend_from_slice(&[255, b',']);
    let (res, r) = call(d.path(), "icd", &csv, &icd_map(), Some("ra.csv"));
    assert!(!res.status.success());
    assert!(
        r["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["line"] == 2 && x["source_column"] == 2)
    );
    let (res, r) = call(
        d.path(),
        "icd",
        b"Code,Name,Parent\nKD1,FAKE,",
        r#"{"columns":{"code":"Code","code":"Name","name":"Name","parent":"Parent"}}"#,
        Some("ra.csv"),
    );
    assert!(!res.status.success());
    assert_eq!(r["issues"][0]["file"], "JSON ánh xạ");
    let (res, _) = call(
        d.path(),
        "icd",
        b"Code,Parent\nKD1,",
        r#"{"columns":{"code":"Code","parent":"Parent"},"blank":["name"]}"#,
        Some("ra.csv"),
    );
    assert!(!res.status.success());
}
#[test]
fn legacy_known_metadata_may_be_excluded_only_by_explicit_approval() {
    let d = tempfile::tempdir().unwrap();
    let csv = b"ma_benh,ten_benh_vi,ma_nhom_3_ky_tu\nKD1,GIU LIEU GIA,NHOM-GIA\n";
    let m = json!({"columns":{"code":"ma_benh","name":"ten_benh_vi"},"blank":["parent"],
        "acknowledge_no_target":["ma_nhom_3_ky_tu"]});
    let (res, r) = call(d.path(), "icd", csv, &m.to_string(), None);
    assert!(res.status.success(), "{r}");
    check_total(&r);
    assert_eq!(r["accepted_rows"], 1);
    assert_eq!(r["output_rows"], 0);
    let csv = b"ma_benh,ten_benh_vi,ma-khong-biet\nKD1,DU LIEU GIA,XX\n";
    let mut wrong = m;
    wrong["acknowledge_no_target"] = json!(["ma-khong-biet"]);
    let (res, r) = call(d.path(), "icd", csv, &wrong.to_string(), Some("ra.csv"));
    assert!(!res.status.success(), "{r}");
}

fn identity(cols: &str) -> String {
    let columns = cols
        .split(',')
        .map(|c| (c.to_string(), json!(c)))
        .collect::<serde_json::Map<_, _>>();
    json!({"columns":columns}).to_string()
}
const LAB_HEADING: &str = "service_code,code,name,unit,value_type,decimals,display_order,active,sex,min_age_days,max_age_days,low,high,critical_low,critical_high";
const IMG_HEADING: &str = "service_code,modality,code,name,sections";
#[test]
fn lab_pure_checks_allowed_multiple_ranges_and_reject_bad_rows() {
    let d = tempfile::tempdir().unwrap();
    let file = include_str!("../../docs/lab.fake.csv");
    let (res, rep) = call(
        d.path(),
        "lab",
        file.as_bytes(),
        &identity(LAB_HEADING),
        Some("lab.csv"),
    );
    assert!(res.status.success(), "{rep}");
    assert_eq!(rep["input_rows"], 6);
    check_total(&rep);
    let base = "0000001,KD1,Chỉ số GIẢ GIỮ KÍN,GIẢ,number,0,1,true,,,,8,9,,";
    for (row, field) in [
        (base.replace(",true,", ",yes,"), "active"),
        (base.replace(",number,", ",unknown,"), "value_type"),
        (base.replace(",8,9,", ",8.1.1,9,"), "low"),
        (base.replace(",GIẢ,", ",,"), "unit"),
        (base.replace("0000001", "MYSECRET"), "service_code"),
    ] {
        let (res, r) = call(
            d.path(),
            "lab",
            format!("{LAB_HEADING}\n{row}\n").as_bytes(),
            &identity(LAB_HEADING),
            Some("fail.csv"),
        );
        assert!(!res.status.success(), "{r}");
        assert!(
            r["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["line"] == 2 && x["target_field"] == field),
            "{r}"
        );
        assert!(!r.to_string().contains("GIỮ KÍN") && !r.to_string().contains("MYSECRET"));
    }
    let (res, r) = call(
        d.path(),
        "lab",
        format!("{LAB_HEADING}\n{base}\n{base}\n").as_bytes(),
        &identity(LAB_HEADING),
        Some("fail.csv"),
    );
    assert!(!res.status.success());
    assert_eq!(r["duplicate_rows"], 1);
    assert_eq!(r["rejected_rows"], 2);
    check_total(&r);
}
#[test]
fn imaging_compacts_quoted_multiline_json_and_never_guesses_modality() {
    let d = tempfile::tempdir().unwrap();
    let csv = format!(
        "{IMG_HEADING}\n0000001,ultrasound,KD1,\"Mẫu GIẢ, A\",\"[\n {{\"\"key\"\":\"\"conclusion\"\",\"\"label\"\":\"\"Kết luận GIẢ\"\",\"\"required\"\":true}}\n]\"\n"
    );
    let (res, r) = call(
        d.path(),
        "imaging",
        csv.as_bytes(),
        &identity(IMG_HEADING),
        Some("ra.csv"),
    );
    assert!(res.status.success(), "{r}");
    assert_eq!(
        fs::read_to_string(d.path().join("ra.csv"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    let (res, r) = call(
        d.path(),
        "imaging",
        csv.replace(",ultrasound,", ",SA,").as_bytes(),
        &identity(IMG_HEADING),
        Some("fail.csv"),
    );
    assert!(!res.status.success());
    assert_eq!(r["issues"][0]["target_field"], "modality");
    let (res, r) = call(
        d.path(),
        "imaging",
        csv.replace("true", "false").as_bytes(),
        &identity(IMG_HEADING),
        Some("fail.csv"),
    );
    assert!(!res.status.success());
    assert_eq!(r["issues"][0]["target_field"], "conclusion_required");
    assert!(!d.path().join("fail.csv").exists());
}
#[test]
fn missing_icd_parent_and_cycles_are_reported_on_source_rows() {
    let d = tempfile::tempdir().unwrap();
    for b in ["KD1,Mục GIẢ,KD9\n", "KD1,Mục GIẢ,KD2\nKD2,Mục GIẢ,KD1"] {
        let csv = format!("Mã GIẢ,Tên GIẢ,Cha GIẢ\n{b}");
        let (x, r) = call(d.path(), "icd", csv.as_bytes(), &icd_map(), None);
        assert!(!x.status.success(), "{r}");
        assert_eq!(r["issues"][0]["target_field"], "parent");
        assert_eq!(r["issues"][0]["line"], 2);
    }
}

#[test]
fn validate_finished_csv_without_mapping_never_writes_and_checks_header_order() {
    let d = tempfile::tempdir().unwrap();
    let csv = d.path().join("icd-v2-gia.csv");
    let invoke = || {
        Command::new(env!("CARGO_BIN_EXE_api"))
            .current_dir(d.path())
            .env_remove("V2_DATABASE_URL")
            .args([
                "convert-v1",
                "icd",
                "--input",
                "icd-v2-gia.csv",
                "--validate-only",
            ])
            .output()
            .unwrap()
    };
    fs::write(&csv, "code,name,parent\nKD1,Mục GIẢ,\n").unwrap();
    let good = invoke();
    assert!(good.status.success());
    let r: Value = serde_json::from_slice(&good.stdout).unwrap();
    assert_eq!(r["accepted_rows"], 1);
    assert_eq!(r["output_rows"], 0);
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    fs::write(&csv, "name,code,parent\nMục GIẢ,KD1,\n").unwrap();
    let bad = invoke();
    assert!(!bad.status.success());
    let r: Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(r["rejected_rows"], 1);
    assert_eq!(r["issues"][0]["line"], 1);
}

fn fake_record_pairs() -> [(&'static str, &'static str, &'static str, &'static str); 3] {
    [
        (
            "icd",
            "code,name,parent",
            "KD1,Mục GIẢ A,",
            "KD2,Mục GIẢ B,",
        ),
        (
            "lab",
            LAB_HEADING,
            "0000001,KD1,Mục GIẢ A,GIẢ,number,0,1,true,,,,8,9,,",
            "0000001,KD2,Mục GIẢ B,GIẢ,number,0,2,true,,,,8,9,,",
        ),
        (
            "imaging",
            IMG_HEADING,
            r#"0000001,ultrasound,KD1,Mục GIẢ A,"[{""key"":""conclusion"",""label"":""GIẢ"",""required"":true}]""#,
            r#"0000001,ultrasound,KD2,Mục GIẢ B,"[{""key"":""conclusion"",""label"":""GIẢ"",""required"":true}]""#,
        ),
    ]
}

fn validate_canonical(dir: &Path, group: &str, csv: &str) -> (Output, Value) {
    fs::write(dir.join("canonical.csv"), csv).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_api"))
        .current_dir(dir)
        .env_remove("V2_DATABASE_URL")
        .args([
            "convert-v1",
            group,
            "--input",
            "canonical.csv",
            "--validate-only",
        ])
        .output()
        .unwrap();
    let report = serde_json::from_slice(&out.stdout).unwrap();
    (out, report)
}

#[test]
fn bare_cr_between_valid_rows_cannot_drop_the_second_record() {
    let dir = tempfile::tempdir().unwrap();
    let (group, header, first, second) = fake_record_pairs()[0];
    let csv = format!("{header}\n{first}\r{second}\n");
    let (out, r) = call(
        dir.path(),
        group,
        csv.as_bytes(),
        &identity(header),
        Some("result.csv"),
    );
    assert!(
        !out.status.success(),
        "Must not succeed with a dropped record: {r}"
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("từ chối toàn bộ lô"));
    assert_eq!(r["issues"][0]["line"], 2);
    assert!(
        r["issues"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("CR đơn")
    );
    assert_eq!(r["count_complete"], false);
    assert_eq!(r["output_rows"], 0);
    assert!(!dir.path().join("result.csv").exists());
}

#[test]
fn bare_cr_in_any_context_rejects_all_three_groups_without_touching_output() {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("existing.csv");
    fs::write(&existing, b"previous synthetic output").unwrap();
    for (group, header, first, second) in fake_record_pairs() {
        let quoted = first.replace("Mục GIẢ A", "\"Mục GIẢ\rA\"");
        let unquoted = first.replace("Mục GIẢ A", "Mục GIẢ\rA");
        let bad = [
            (format!("{header}\r{first}\r{second}\r"), 1),
            (format!("{header}\r\n{first}\n{second}\r"), 3),
            (format!("{header}\n{first}\r{second}\r\n"), 2),
            (format!("{header}\n{quoted}\n{second}"), 2),
            (format!("{header}\n{unquoted}\n{second}"), 2),
            (format!("{header}\n{first}\r\n{second}\r\n\r"), 4),
        ];
        for (csv, line) in bad {
            for (out, r) in [
                call(
                    dir.path(),
                    group,
                    csv.as_bytes(),
                    &identity(header),
                    Some("existing.csv"),
                ),
                call(dir.path(), group, csv.as_bytes(), &identity(header), None),
                validate_canonical(dir.path(), group, &csv),
            ] {
                assert!(!out.status.success(), "{group}: {r}");
                assert_eq!(r["issues"][0]["line"], line);
                assert!(
                    r["issues"][0]["reason"]
                        .as_str()
                        .unwrap()
                        .contains("CR đơn"),
                    "{r}"
                );
                assert_eq!(r["count_complete"], false);
                assert_eq!(r["accepted_rows"], 0);
                assert_eq!(r["output_rows"], 0);
                assert_eq!(r["output"], "none");
            }
            assert_eq!(fs::read(&existing).unwrap(), b"previous synthetic output");
        }
    }
}

#[test]
fn lf_and_crlf_preserve_count_order_and_fields_without_reinterpreting_blank_lines() {
    let dir = tempfile::tempdir().unwrap();
    for (group, header, first, second) in fake_record_pairs() {
        let name = format!("{group}.csv");
        for (a, b, eof) in [
            ("\n", "\n", "\n"),
            ("\r\n", "\r\n", "\r\n"),
            ("\n", "\r\n", ""),
            ("\r\n", "\n", "\r\n"),
        ] {
            let csv = format!("{header}{a}{first}{b}{second}{eof}");
            let (out, r) = call(
                dir.path(),
                group,
                csv.as_bytes(),
                &identity(header),
                Some(&name),
            );
            assert!(out.status.success(), "{group}: {r}");
            check_total(&r);
            assert_eq!(r["input_rows"], 2);
            assert_eq!(r["output_rows"], 2);
            let bytes = fs::read(dir.path().join(&name)).unwrap();
            let mut reader = csv::Reader::from_reader(bytes.as_slice());
            let rows = reader.records().collect::<Result<Vec<_>, _>>().unwrap();
            assert_eq!(rows.len(), 2);
            let idx = if group == "icd" {
                1
            } else if group == "imaging" {
                3
            } else {
                2
            };
            assert_eq!(&rows[0][idx], "Mục GIẢ A");
            assert_eq!(&rows[1][idx], "Mục GIẢ B");
            let (ok, r) = validate_canonical(dir.path(), group, &csv);
            assert!(ok.status.success(), "{r}");
            assert_eq!(r["accepted_rows"], 2);
        }
        let (bad, r) = validate_canonical(
            dir.path(),
            group,
            &format!("{header}\n{first}\n{second}\n\n"),
        );
        assert!(!bad.status.success(), "{r}");
        assert_eq!(r["issues"][0]["line"], 4);
        assert_eq!(r["issues"][0]["reason"], "Dòng CSV trống.");
    }
}
