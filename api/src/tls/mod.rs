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

mod policy;
use policy::{CA_DAYS, SERVER_DAYS, identity};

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
    if ca
        .subject_alternative_name()
        .map_err(|_| "SAN CA không hợp lệ")?
        .is_some()
    {
        return Err("CA không được mang SAN. Hãy tạo CA ngoại tuyến mới");
    }
    policy::check_constraints(&ca)?;
    if ca.validity().not_after.timestamp() - ca.validity().not_before.timestamp() > CA_DAYS * 86400
    {
        return Err("Thời hạn CA quá dài. Tạo CA mới tối đa 730 ngày");
    }
    Ok(ca)
}

fn reject_ca_keys() -> Result<()> {
    if [
        "V2_CA_KEY",
        "V2_CA_DIR",
        "V2_TLS_CA_KEY",
        "V2_TLS_CA_DIR",
        "V2_TLS_CA_KEY_PATH",
    ]
    .iter()
    .any(|n| env::var_os(n).is_some())
    {
        return Err(files::CA_ERROR);
    }
    Ok(())
}

pub fn load(bind: IpAddr) -> Result<Option<Tls>> {
    reject_ca_keys()?;
    load_profile(
        bind,
        env::var_os("V2_TLS_DIR"),
        env::var_os("V2_TLS_NAME"),
        files::Profile::Operator,
    )
}

#[cfg(windows)]
pub fn service(bind: IpAddr, deployed: &crate::service::VerifiedConfig) -> Result<Tls> {
    reject_ca_keys()?;
    load_profile(
        bind,
        Some(deployed.dir().into()),
        Some(deployed.name().into()),
        files::Profile::Service,
    )?
    .ok_or("HTTPS bắt buộc cho dịch vụ")
}

fn load_profile(
    bind: IpAddr,
    dir: Option<std::ffi::OsString>,
    name: Option<std::ffi::OsString>,
    profile: files::Profile,
) -> Result<Option<Tls>> {
    if dir.is_none() && name.is_none() {
        if bind.is_loopback() && policy::allowed(bind) {
            return Ok(None);
        }
        return Err(
            "Chưa có HTTPS nên V2_BIND chỉ được phép dùng địa chỉ loopback. Hãy cấu hình V2_TLS_DIR trước khi mở LAN",
        );
    }
    if !policy::allowed(bind) {
        return Err(
            "V2_BIND phải là loopback hoặc IP LAN riêng cụ thể. Cấm địa chỉ đại diện, công cộng và broadcast",
        );
    }
    let dir = PathBuf::from(
        dir.filter(|s| !s.is_empty())
            .ok_or("Thiếu V2_TLS_DIR. Chỉ định thư mục chứng chỉ máy chủ")?,
    );
    let name = match name {
        Some(s) => identity(
            s.to_str()
                .ok_or("V2_TLS_NAME phải là tên máy hoặc IP LAN")?,
        )?,
        None if !bind.is_loopback() => bind.to_string(),
        None => {
            return Err(
                "Thiếu V2_TLS_NAME. Chỉ định tên DNS nội bộ hoặc IP loopback cho HTTPS cục bộ",
            );
        }
    };
    if let Ok(ip) = name.parse::<IpAddr>()
        && ip != bind
    {
        return Err("IP trong V2_TLS_NAME không khớp V2_BIND. Chọn đúng IP phục vụ");
    }
    files::server_dir(&dir, profile)?;
    let root = files::read_profile(&dir, "ca.cer", profile)?;
    let ca = validate_ca(&root)?;
    let leaf = files::read_profile(&dir, "server.cer", profile)?;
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
    if expires - cert.validity().not_before.timestamp() > SERVER_DAYS * 86400 || cert.is_ca() {
        return Err("Chứng chỉ máy chủ phải là chứng chỉ đầu cuối tối đa 90 ngày");
    }
    policy::check_sans(&cert, bind, &name)?;
    let key_bytes = files::read_profile(&dir, "server.key", profile)?;
    if let Ok(pair) = rcgen::KeyPair::try_from(key_bytes.as_slice())
        && pair.public_key_raw() == ca.public_key().subject_public_key.data.as_ref()
    {
        return Err(files::CA_ERROR);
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
    let key = PrivatePkcs8KeyDer::from(key_bytes);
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
    policy::local_interface(bind)?;
    Ok(Some(Tls {
        config: RustlsConfig::from_config(Arc::new(config)),
        expires,
    }))
}
