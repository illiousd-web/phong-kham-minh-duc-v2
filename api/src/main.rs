mod catalog_cli;
mod convert_v1;
#[cfg(any(windows, test))]
mod service;
mod tls;
use std::{
    env,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::Path,
    time::Duration,
};

fn bind(value: Result<String, env::VarError>) -> Result<SocketAddr, &'static str> {
    let addr = match value {
        Err(env::VarError::NotPresent) => SocketAddr::from((Ipv4Addr::LOCALHOST, 8082)),
        Ok(s) => s
            .parse::<SocketAddr>()
            .or_else(|_| s.parse::<IpAddr>().map(|ip| SocketAddr::new(ip, 8082)))
            .map_err(|_| "Địa chỉ V2_BIND không hợp lệ")?,
        _ => return Err("Không đọc được V2_BIND"),
    };
    Ok(addr)
}

enum Catalog {
    Icd { dry_run: bool },
    Drugs,
}

enum Command {
    Serve(SocketAddr, Option<tls::Tls>),
    Import(Catalog),
    Bootstrap,
    Migrate,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "convert-v1") {
        return convert_v1::run(&args[1..]);
    }
    if args.first().is_some_and(|a| catalog_cli::accepts(a)) {
        return catalog_cli::run(&args).await;
    }
    if args.as_slice() == ["deployment-info"] {
        println!(
            "{}",
            serde_json::json!({"version":env!("CARGO_PKG_VERSION"), "schema":store::LATEST})
        );
        return Ok(());
    }
    if args.as_slice() == ["runtime-readiness", "--challenge"] {
        let url = env::var("V2_DATABASE_URL").map_err(|_| "Thiếu V2_DATABASE_URL")?;
        let (challenge, expected) = store::integrity::deployment::challenge(&url).await?;
        println!(
            "{}",
            serde_json::json!({"schema":store::LATEST, "challenge":challenge, "expected":expected})
        );
        return Ok(());
    }
    if matches!(args.as_slice(), [command] if matches!(command.as_str(), "schema-version" | "verify-integrity" | "runtime-readiness"))
    {
        let url = env::var("V2_DATABASE_URL").map_err(|_| "Thiếu V2_DATABASE_URL")?;
        let schema = if args[0] == "runtime-readiness" {
            store::check_runtime_readiness(&url).await
        } else {
            store::check_readiness(&url).await
        }
        .map_err(|err| err.to_string())?;
        println!("{}", serde_json::json!({"schema":schema}));
        return Ok(());
    }
    #[cfg(windows)]
    if args.as_slice() == ["windows-service"] {
        service::dispatch()?;
        return Ok(());
    }
    // Backup commands are handled before listener/TLS configuration.
    if matches!(
        args.first().map(String::as_str),
        Some("backup" | "backup-init" | "backup-verify" | "restore")
    ) {
        return backup_cli(&args).await;
    }
    const USAGE: &str = "Dùng backup, backup-init, backup-verify, restore, import-icd, import-drugs, import-dvhc, import-ethnic, import-occupation, import-tt23, import-qd1227, import-lab, import-imaging, tls-ca, tls-csr, tls-sign, tls-issue, bootstrap-admin, migrate, runtime-readiness hoặc chạy máy chủ. Xem docs/HTTPS_NOI_BO.md";
    let command = match args.first().map(String::as_str) {
        Some("tls-ca") if args.len() == 2 => return Ok(tls::issue::ca(args[1].as_ref())?),
        Some("tls-csr") if args.len() >= 3 => {
            return Ok(tls::issue::csr(args[1].as_ref(), &args[2..])?);
        }
        Some("tls-sign") if args.len() >= 5 => {
            return Ok(tls::issue::sign(
                args[1].as_ref(),
                args[2].as_ref(),
                args[3].as_ref(),
                &args[4..],
            )?);
        }
        Some("tls-issue") if args.len() >= 4 => {
            return Ok(tls::issue::server(
                args[1].as_ref(),
                args[2].as_ref(),
                &args[3..],
            )?);
        }
        None => {
            let addr = bind(env::var("V2_BIND"))?;
            Command::Serve(addr, tls::load(addr.ip())?)
        }
        Some("bootstrap-admin") => Command::Bootstrap,
        Some("import-icd") if args.as_slice() == ["import-icd", "--help"] => {
            println!(
                "Cú pháp: api import-icd <tệp.csv> [--dry-run]\nChạy thử kiểm mã cha với danh mục hiện có và hoàn tác toàn bộ."
            );
            return Ok(());
        }
        Some("import-icd") if args.len() == 2 && !args[1].starts_with("--") => {
            Command::Import(Catalog::Icd { dry_run: false })
        }
        Some("import-icd") if args.len() == 3 && args[2] == "--dry-run" => {
            Command::Import(Catalog::Icd { dry_run: true })
        }
        Some("import-icd") => return Err("Cú pháp: api import-icd <tệp.csv> [--dry-run]".into()),
        Some("import-drugs") if args.len() == 2 => Command::Import(Catalog::Drugs),
        Some("migrate") => Command::Migrate,
        _ => return Err(USAGE.into()),
    };
    let dsn_name = if matches!(&command, Command::Migrate) {
        "V2_OWNER_DATABASE_URL"
    } else {
        "V2_DATABASE_URL"
    };
    let url = env::var(dsn_name).map_err(|_| format!("Thiếu {dsn_name}"))?;
    // Only offline DDL management may use the owner credentials. Serving
    // retains a non-owner session after schema and integrity verification.
    let mut client = match &command {
        Command::Migrate => store::connect(&url).await?,
        Command::Serve(..) => store::open_runtime_database(&url)
            .await
            .map_err(|e| e.to_string())?,
        _ => store::open_runtime_database(&url)
            .await
            .map_err(|e| e.to_string())?,
    };
    match command {
        Command::Import(catalog) => {
            use store::auth::{Permission, Session};
            let token = rpassword::prompt_password("Token phiên quản trị: ")?;
            let bytes = std::fs::read(&args[1]).map_err(|_| "Không đọc được tệp CSV")?;
            let dry_run = matches!(catalog, Catalog::Icd { dry_run: true });
            let permission = if dry_run {
                Permission::Session
            } else {
                Permission::Admin
            };
            let session = Session::begin(&mut client, token.trim(), permission)
                .await
                .map_err(|_| "Cần phiên quản trị hợp lệ")?;
            match catalog {
                Catalog::Icd { dry_run: true } => {
                    let report = session.stage_icd_csv(&bytes).await;
                    session
                        .rollback()
                        .await
                        .map_err(|_| "Không hoàn tác được lần chạy thử ICD")?;
                    let report =
                        report.map_err(|_| "Không chạy thử được ICD; kiểm tra quyền và CSDL")?;
                    println!("{}", serde_json::to_string(&report)?);
                    return if report.issues.is_empty() {
                        Ok(())
                    } else if report.issues.iter().any(|issue| issue.code == "bare_cr") {
                        Err(store::clinic::catalogs::BARE_CR_MESSAGE.into())
                    } else {
                        Err("Tệp CSV không hợp lệ; xem dòng/cột trong báo cáo chạy thử ICD".into())
                    };
                }
                Catalog::Icd { dry_run: false } => session
                    .import_icd(&bytes)
                    .await
                    .map_err(|_| "Không nhập được ICD. Kiểm tra CSV, mã trùng và mã cha")?,
                Catalog::Drugs => session.import_drugs(&bytes).await?,
            }
            session
                .commit()
                .await
                .map_err(|_| "Không lưu được danh mục")?;
        }
        Command::Bootstrap => {
            use std::io::{self, IsTerminal};
            let username = env::args().nth(2).ok_or("Thiếu tên đăng nhập")?;
            if env::args().len() != 3 {
                return Err("Kiểm tra cú pháp bootstrap-admin".into());
            }
            let password = if io::stdin().is_terminal() {
                rpassword::prompt_password("Mật khẩu quản trị: ")?
            } else {
                let mut line = String::new();
                io::stdin().read_line(&mut line)?;
                line.trim_end_matches(['\r', '\n']).to_owned()
            };
            store::auth::bootstrap(&mut client, &username, password)
                .await
                .map_err(|e| match e {
                    store::auth::Error::Conflict => "Đã có tài khoản, từ chối khởi tạo lại",
                    _ => "Không thể khởi tạo quản trị viên",
                })?;
        }
        Command::Migrate => {
            if let Err(error) = store::migrate_as_owner(&mut client).await {
                // Only the explicit local operator command can print these identifiers.
                if let store::MigrationError::TransferCodes(report) = &error {
                    eprintln!("{}", report.for_operator());
                }
                return Err(error.message().into());
            }
            // Never report migration success on a nominally current but
            // structurally incompatible database.
            store::check_readiness(&url)
                .await
                .map_err(|error| error.to_string())?;
        }
        Command::Serve(addr, tls) => {
            // Retain a dedicated PG session for the entire service lifetime,
            // including when the HTTP listener is idle. Never serve without it.
            let expires = tls.as_ref().map(|tls| tls.expires);
            let client = store::integrity::deployment::RuntimeLease::new(client);
            let api = match expires {
                Some(expires) => {
                    api::https_router(url.clone(), expires).layer(axum::Extension(client.clone()))
                }
                None => api::router(url.clone()),
            };
            let (api, integrity) = api::IntegrityGate::protect(api, expires);
            let monitor = integrity.monitor(&url, |healthy| {
                if healthy {
                    eprintln!("KN2: kiểm tra toàn vẹn đã đạt; mở lại thao tác.");
                } else {
                    eprintln!("KN2: không xác minh được toàn vẹn; đã khóa thao tác.");
                }
            });
            let service = async {
                if let Some(tls) = tls {
                    axum_server::bind_rustls(addr, tls.config)
                        .serve(api.into_make_service())
                        .await
                        .map_err(|_| "Không mở được máy chủ HTTPS. Kiểm tra IP và cổng V2_BIND")?;
                } else {
                    let listener = tokio::net::TcpListener::bind(addr)
                        .await
                        .map_err(|_| "Không mở được cổng HTTP cục bộ.")?;
                    axum::serve(listener, api)
                        .await
                        .map_err(|_| "Máy chủ HTTP đã dừng.")?;
                }
                Ok::<(), &'static str>(())
            };
            let lease = async {
                let mut heartbeat = tokio::time::interval(Duration::from_secs(2));
                loop {
                    heartbeat.tick().await;
                    match tokio::time::timeout(
                        Duration::from_secs(5),
                        client.query_one("SELECT 1", &[]),
                    )
                    .await
                    {
                        Ok(Ok(_)) => {}
                        _ => {
                            return Err(
                                "Mất kết nối giữ chỗ PostgreSQL; máy chủ đã dừng để tránh chạy trong bảo trì.",
                            );
                        }
                    }
                }
            };
            tokio::select! {
                result = service => result?,
                result = lease => result?,
                _ = monitor => return Err("Dừng kiểm tra toàn vẹn KN2".into()),
            }
        }
    }
    Ok(())
}

async fn backup_cli(args: &[String]) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use store::backup;
    match args {
        [command, dir] if command == "backup-init" => {
            backup::init_dir(Path::new(dir))?;
            println!("Đã tạo hoặc kiểm tra thư mục sao lưu riêng.");
        }
        [command, archive] if command == "backup-verify" => {
            backup::verify(Path::new(archive))?;
            println!("Đã kiểm SHA-256, xác thực mã hóa và định dạng CSDL tương thích.");
        }
        [command, dir] if command == "backup" => {
            let url = env::var("V2_DATABASE_URL").map_err(|_| "Thiếu V2_DATABASE_URL")?;
            let path = backup::backup(&url, Path::new(dir)).await?;
            println!("Đã sao lưu và kiểm chứng: {}", path.display());
        }
        [command, archive, rest @ ..] if command == "restore" => {
            let replace =
                match rest {
                    [] => None,
                    [flag, db, safety_flag, dir]
                        if flag == "--replace" && safety_flag == "--safety-dir" =>
                    {
                        Some(backup::Replace {
                            db_name: db,
                            safety_dir: Path::new(dir),
                        })
                    }
                    _ => return Err(
                        "Dùng restore <bản> [--replace <tên-CSDL> --safety-dir <thư-mục-riêng>]."
                            .into(),
                    ),
                };
            let url = env::var("V2_DATABASE_URL").map_err(|_| "Thiếu V2_DATABASE_URL")?;
            let restored = backup::restore(&url, Path::new(archive), replace).await?;
            println!(
                "Đã khôi phục và kiểm chứng phiên bản, bảng và số dòng; cho phép kết nối lại."
            );
            if let Some(path) = restored.safety_backup {
                println!("Bản sao trước ghi đè: {}", path.display());
            }
        }
        _ => return Err(
            "Dùng backup-init <thư-mục>, backup <thư-mục>, backup-verify <bản> hoặc restore <bản>."
                .into(),
        ),
    }
    Ok(())
}

#[test]
fn local_default() {
    assert_eq!(
        bind(Err(env::VarError::NotPresent)).unwrap().to_string(),
        "127.0.0.1:8082"
    );
}

#[test]
fn parses_loopback_interfaces() {
    for (input, expected) in [
        ("127.0.0.1", "127.0.0.1:8082"),
        ("127.42.0.9:3100", "127.42.0.9:3100"),
        ("::1", "[::1]:8082"),
        ("[::1]:3100", "[::1]:3100"),
    ] {
        assert_eq!(bind(Ok(input.into())).unwrap().to_string(), expected);
    }
}
