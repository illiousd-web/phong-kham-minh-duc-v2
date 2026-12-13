mod tls;
use std::{
    env,
    net::{IpAddr, Ipv4Addr, SocketAddr},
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
    Icd,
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
    const USAGE: &str = "Dùng import-icd, import-drugs, tls-ca, tls-csr, tls-sign, tls-issue, bootstrap-admin, migrate hoặc chạy máy chủ. Xem docs/HTTPS_NOI_BO.md";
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
        Some("import-icd") if args.len() == 2 => Command::Import(Catalog::Icd),
        Some("import-drugs") if args.len() == 2 => Command::Import(Catalog::Drugs),
        Some("migrate") => Command::Migrate,
        _ => return Err(USAGE.into()),
    };
    let url = env::var("V2_DATABASE_URL").map_err(|_| "Thiếu V2_DATABASE_URL")?;
    let mut client = store::connect(&url).await?;
    match command {
        Command::Import(catalog) => {
            use store::auth::{Permission, Session};
            if store::version(&client).await.map_err(|e| e.message())? != store::LATEST {
                return Err("Cần chạy migrate trước".into());
            }
            let token = rpassword::prompt_password("Token phiên quản trị: ")?;
            let bytes = std::fs::read(&args[1]).map_err(|_| "Không đọc được tệp CSV")?;
            let session = Session::begin(&mut client, token.trim(), Permission::Admin)
                .await
                .map_err(|_| "Cần phiên quản trị hợp lệ")?;
            match catalog {
                Catalog::Icd => session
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
            if env::args().len() != 3
                || store::version(&client).await.map_err(|e| e.message())? != store::LATEST
            {
                return Err("Kiểm tra cú pháp và chạy migrate trước".into());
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
            store::migrate(&mut client).await.map_err(|e| e.message())?;
            if store::version(&client).await.map_err(|e| e.message())? != store::LATEST {
                return Err("Phiên bản CSDL không phù hợp".into());
            }
        }
        Command::Serve(addr, tls) => {
            let current = store::version(&client).await.map_err(|e| e.message())?;
            if current != store::LATEST {
                return Err(format!(
                    "CSDL đang ở phiên bản {current}, yêu cầu phiên bản {}. Hãy chạy cargo run --locked -p api -- migrate từ gốc repo rồi khởi động lại.",
                    store::LATEST
                ).into());
            }
            drop(client);
            if let Some(tls) = tls {
                axum_server::bind_rustls(addr, tls.config)
                    .serve(api::https_router(url, tls.expires).into_make_service())
                    .await
                    .map_err(|_| "Không mở được máy chủ HTTPS. Kiểm tra IP và cổng V2_BIND")?;
            } else {
                let listener = tokio::net::TcpListener::bind(addr).await?;
                axum::serve(listener, api::router(url)).await?;
            }
        }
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
