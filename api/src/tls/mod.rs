mod files;
pub mod issue;

use axum_server::tls_rustls::RustlsConfig;
use rustls::{
    RootCertStore, ServerConfig,
    client::{WebPkiServerVerifier, danger::ServerCertVerifier},
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
};
use std::{env, net::IpAddr, path::PathBuf, sync::Arc};
use x509_parser::prelude::{X509Certificate, parse_x509_certificate};

type Result<T> = std::result::Result<T, &'static str>;

pub struct Tls {
    pub config: RustlsConfig,
    pub expires: i64,
}

fn lan(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private(),
        IpAddr::V6(ip) => ip.is_unique_local(),
    }
}

fn identity(name: &str) -> Result<String> {
    if let Ok(ip) = name.parse::<IpAddr>() {
        return if lan(ip) {
            Ok(ip.to_string())
        } else {
            Err("SAN IP phải là IPv4 riêng hoặc IPv6 ULA của máy chủ LAN")
        };
    }
    let label_ok = |s: &str| {
        (1..=63).contains(&s.len())
            && !s.starts_with('-')
            && !s.ends_with('-')
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    let last = name.rsplit('.').next().unwrap_or_default();
    if name.len() > 253
        || !name.split('.').all(label_ok)
        || last.bytes().all(|b| b.is_ascii_digit())
        || last
            .to_ascii_lowercase()
            .strip_prefix("0x")
            .is_some_and(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
        || name.eq_ignore_ascii_case("localhost")
    {
        return Err(
            "Tên DNS không hợp lệ. Dùng tên máy ASCII hoặc IP LAN, không kèm URL, cổng hay ký tự đại diện",
        );
    }
    Ok(name.to_ascii_lowercase())
}

fn parse<'a>(der: &'a [u8], error: &'static str) -> Result<X509Certificate<'a>> {
    let (rest, cert) = parse_x509_certificate(der).map_err(|_| error)?;
    if !rest.is_empty() {
        return Err(error);
    }
    Ok(cert)
}

fn validate_ca(der: &[u8]) -> Result<X509Certificate<'_>> {
    let ca = parse(der, "Không đọc được định dạng ca.cer. Cần chứng chỉ DER")?;
    if !ca.is_ca()
        || ca.issuer() != ca.subject()
        || ca.verify_signature(None).is_err()
        || !ca.validity().is_valid()
    {
        return Err("CA sai chữ ký, chưa đến hạn hoặc hết hạn. Kiểm tra đồng hồ và CA gốc");
    }
    Ok(ca)
}

pub fn load(bind: IpAddr) -> Result<Option<Tls>> {
    let dir = env::var_os("V2_TLS_DIR");
    let name = env::var_os("V2_TLS_NAME");
    if dir.is_none() && name.is_none() {
        if bind.is_loopback() {
            return Ok(None);
        }
        return Err(
            "Chưa có HTTPS nên V2_BIND chỉ được phép dùng địa chỉ loopback. Hãy cấu hình V2_TLS_DIR trước khi mở LAN",
        );
    }
    let dir = PathBuf::from(
        dir.filter(|s| !s.is_empty())
            .ok_or("Thiếu V2_TLS_DIR. Chỉ định thư mục chứng chỉ máy chủ")?,
    );
    if !bind.is_loopback() && !bind.is_unspecified() && !lan(bind) {
        return Err(
            "Chỉ dùng V2_BIND trong LAN, loopback hoặc địa chỉ lắng nghe mọi giao diện có HTTPS",
        );
    }
    let name = match name {
        Some(s) => identity(
            s.to_str()
                .ok_or("V2_TLS_NAME phải là tên máy hoặc IP LAN")?,
        )?,
        None if lan(bind) => bind.to_string(),
        None => {
            return Err(
                "Thiếu V2_TLS_NAME. Chỉ định tên DNS hoặc IP LAN thực tế khi dùng địa chỉ đại diện hoặc loopback",
            );
        }
    };
    if let Ok(ip) = name.parse::<IpAddr>()
        && !bind.is_unspecified()
        && ip != bind
    {
        return Err("IP trong V2_TLS_NAME không khớp V2_BIND. Chọn đúng IP phục vụ");
    }
    let root = files::read(&dir, "ca.cer")?;
    let ca = validate_ca(&root)?;
    let leaf = files::read(&dir, "server.cer")?;
    let cert = parse(
        &leaf,
        "Không đọc được định dạng server.cer. Cần chứng chỉ máy chủ DER",
    )?;
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let expires = cert.validity().not_after.timestamp();
    if expires <= now {
        return Err("Chứng chỉ máy chủ đã hết hạn. Cấp chứng chỉ mới trước khi khởi động");
    }
    if cert.validity().not_before.timestamp() > now {
        return Err("Chứng chỉ máy chủ chưa đến hạn. Kiểm tra đồng hồ hoặc cấp lại chứng chỉ");
    }
    if expires > ca.validity().not_after.timestamp() {
        return Err("Chứng chỉ máy chủ vượt hạn CA. Cấp lại bằng CA có đủ thời hạn");
    }
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(root))
        .map_err(|_| "CA không hợp lệ. Kiểm tra ca.cer")?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()
        .map_err(|_| "Không khởi tạo được kiểm tra chuỗi CA")?;
    let name = ServerName::try_from(name).map_err(|_| "Kiểm tra lại định dạng V2_TLS_NAME")?;
    let leaf = CertificateDer::from(leaf);
    use rustls::CertificateError::{NotValidForName, NotValidForNameContext};
    verifier
        .verify_server_cert(&leaf, &[], &name, &[], UnixTime::now())
        .map_err(|e| match e {
            rustls::Error::InvalidCertificate(NotValidForName | NotValidForNameContext { .. }) => {
                "SAN không khớp tên máy hoặc IP phục vụ. Kiểm tra V2_TLS_NAME hoặc cấp lại chứng chỉ"
            }
            _ => "Chuỗi chứng chỉ máy chủ không hợp lệ. Kiểm tra CA ký và mục đích sử dụng",
        })?;
    let key = PrivatePkcs8KeyDer::from(files::read(&dir, "server.key")?);
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|_| "Không khởi tạo được TLS 1.2 và 1.3. Kiểm tra bản dựng")?
        .with_no_client_auth()
        .with_single_cert(vec![leaf], key.into())
        .map_err(|e| match e {
            rustls::Error::InconsistentKeys(_) => {
                "Khóa riêng không khớp chứng chỉ máy chủ. Chọn đúng cặp server.key và server.cer"
            }
            _ => "Không đọc được định dạng khóa server.key. Cần khóa PKCS#8 DER hợp lệ",
        })?;
    Ok(Some(Tls {
        config: RustlsConfig::from_config(Arc::new(config)),
        expires,
    }))
}

#[test]
fn validate_names() {
    for bad in [
        "",
        "a..b",
        "https://abc",
        "*.lan",
        "x:42",
        " a",
        "a.",
        "-a",
        "a-",
        "a_b",
        "127.0.0.1",
        "::",
        "0.0.0.0",
        "192.168.002.1",
        "10.0.0.256",
        "8.8.8.8",
        "0x7f000001",
        "::ffff:192.168.1.2",
        &"x".repeat(64),
    ] {
        assert!(identity(bad).is_err(), "{bad}");
    }
    for ok in ["Clinic-1", "clinic.lan", "10.0.1.2", "fd00::1"] {
        assert!(identity(ok).is_ok());
    }
}
