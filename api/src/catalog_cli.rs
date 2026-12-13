//! Local only: no HTTP entry point or secrets in command arguments.
use std::io::{self, Read};
use store::{
    auth::{Error, Permission, Session},
    clinic::catalogs::MAX_BYTES,
};

type CliResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const USAGE: &str = "Cú pháp: api import-{dvhc|ethnic|occupation|tt23|qd1227|lab|imaging} --source-doc <tên văn bản> --effective-from YYYY-MM-DD [--dry-run] < danh-muc.csv";
pub(super) fn accepts(command: &str) -> bool {
    matches!(
        command,
        "import-dvhc"
            | "import-ethnic"
            | "import-occupation"
            | "import-tt23"
            | "import-qd1227"
            | "import-lab"
            | "import-imaging"
    )
}

fn options(args: &[String]) -> Result<(&str, &str, bool), &'static str> {
    let (mut doc, mut date, mut preview) = (None, None, false);
    let mut flags = args.iter().map(String::as_str);
    while let Some(option) = flags.next() {
        match option {
            "--source-doc" if doc.is_none() => doc = Some(flags.next().ok_or(USAGE)?),
            "--effective-from" if date.is_none() => date = Some(flags.next().ok_or(USAGE)?),
            "--dry-run" if !preview => preview = true,
            _ => return Err(USAGE),
        }
    }
    Ok((doc.ok_or(USAGE)?, date.ok_or(USAGE)?, preview))
}

pub(super) async fn run(args: &[String]) -> CliResult<()> {
    let (source, day, dry_run) = options(&args[1..])?;
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Không đọc được stdin")?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_BYTES {
        return Err("CSV rỗng hoặc quá 12 MiB".into());
    }
    let url = std::env::var("V2_DATABASE_URL").map_err(|_| "Thiếu V2_DATABASE_URL")?;
    let mut db = store::connect(&url).await?;
    if store::version(&db).await.map_err(|e| e.message())? != store::LATEST {
        return Err("Cần chạy migrate trước".into());
    }
    let token = rpassword::prompt_password("Token phiên quản lý (nhập ẩn trên console): ")
        .map_err(
            |_| "Cần console cục bộ để nhập token; không truyền token trong stdin hoặc đối số",
        )?;
    db.batch_execute("SET default_transaction_isolation TO 'read committed'")
        .await
        .map_err(|_| "Không thiết lập được giao dịch")?;
    // Session authenticates before the import checks ProfileManage. No
    // denial audit or sliding expiry is committed by an unsuccessful dry run.
    let session = Session::begin(&mut db, token.trim(), Permission::Session)
        .await
        .map_err(|_| "Cần phiên quản lý hợp lệ")?;
    drop(token);
    let report = session
        .load_catalog(&args[0], source, day, &bytes, dry_run)
        .await
        .map_err(|error| match error {
            Error::Forbidden => "Chỉ quản lý được nạp danh mục".to_owned(),
            Error::Catalog { field, .. } => format!("Kiểm tra trường {field}; không ghi dữ liệu"),
            _ => "Lỗi nạp danh mục; không ghi dữ liệu".to_owned(),
        })?;
    if report["errors"] != 0 {
        println!("{report}");
        return Err("CSV lỗi. Kiểm tra cột và số dòng được báo; không ghi dữ liệu".into());
    }
    if !dry_run && report["versions"].as_array().is_some_and(|a| !a.is_empty()) {
        session
            .commit()
            .await
            .map_err(|_| "Không xác nhận được giao dịch; kiểm tra lại danh mục")?;
    } else {
        drop(session);
    }
    println!("{report}");
    Ok(())
}

#[test]
fn commands_require_source_and_date_and_reject_extra_arguments() {
    for command in [
        "import-dvhc",
        "import-ethnic",
        "import-occupation",
        "import-tt23",
        "import-qd1227",
        "import-lab",
        "import-imaging",
    ] {
        assert!(accepts(command));
    }
    assert!(!accepts("import-icd"));
    assert!(!accepts("import-drugs"));
    let opts = [
        "--dry-run",
        "--source-doc",
        "GIẢ",
        "--effective-from",
        "2026-07-01",
    ]
    .map(String::from);
    assert_eq!(options(&opts), Ok(("GIẢ", "2026-07-01", true)));
    assert!(options(&opts[..3]).is_err());
    let mut ext = opts.to_vec();
    ext.push("--token".to_owned());
    assert!(options(&ext).is_err());
}
