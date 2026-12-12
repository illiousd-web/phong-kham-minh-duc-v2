use std::{
    env,
    net::{Ipv4Addr, SocketAddrV4},
};

fn bind(value: Result<String, env::VarError>) -> Result<SocketAddrV4, &'static str> {
    let addr = match value {
        Err(env::VarError::NotPresent) => SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8082),
        Ok(s) => s.parse().map_err(|_| "Địa chỉ V2_BIND không hợp lệ")?,
        _ => return Err("Không đọc được V2_BIND"),
    };
    if !addr.ip().is_loopback() && !addr.ip().is_private() {
        return Err("Chỉ cho phép loopback hoặc IPv4 LAN riêng");
    }
    Ok(addr)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let url = env::var("V2_DATABASE_URL").map_err(|_| "Thiếu V2_DATABASE_URL")?;
    let mut client = store::connect(&url)
        .await
        .map_err(|_| "Không kết nối được CSDL V2")?;
    match env::args().nth(1).as_deref() {
        Some("bootstrap-admin") => {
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
        Some("migrate") => {
            store::migrate(&mut client).await.map_err(|e| e.message())?;
            if store::version(&client).await.map_err(|e| e.message())? != store::LATEST {
                return Err("Phiên bản CSDL không phù hợp".into());
            }
        }
        None => {
            let current = store::version(&client).await.map_err(|e| e.message())?;
            if current != store::LATEST {
                return Err(format!(
                    "CSDL đang ở phiên bản {current}, yêu cầu phiên bản {}. Hãy chạy cargo run --locked -p api -- migrate từ gốc repo rồi khởi động lại.",
                    store::LATEST
                ).into());
            }
            drop(client);
            let listener = tokio::net::TcpListener::bind(bind(env::var("V2_BIND"))?).await?;
            axum::serve(listener, api::router(url)).await?;
        }
        _ => return Err("Chỉ hỗ trợ bootstrap-admin, migrate hoặc chạy máy chủ".into()),
    }
    Ok(())
}

#[test]
fn local_default() {
    assert_eq!(
        bind(Err(env::VarError::NotPresent)).unwrap().to_string(),
        "127.0.0.1:8082"
    );
    assert!(bind(Ok("0.0.0.0:8082".into())).is_err());
    assert!(bind(Ok("192.168.1.2:8082".into())).is_ok());
}
