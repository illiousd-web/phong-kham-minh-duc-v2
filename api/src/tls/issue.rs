use super::{Result, files, identity, validate_ca};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PKCS_ECDSA_P256_SHA256,
};
use sha2::{Digest, Sha256};
use std::path::Path;
use time::{Duration, OffsetDateTime};

fn fingerprint(label: &str, der: &[u8]) {
    println!(
        "{label} SHA-256: {}",
        hex::encode_upper(Sha256::digest(der))
    );
}

fn params(names: Vec<String>, cn: &str, days: i64) -> Result<CertificateParams> {
    let mut p =
        CertificateParams::new(names).map_err(|_| "SAN không hợp lệ. Kiểm tra DNS hoặc IP LAN")?;
    p.distinguished_name = rcgen::DistinguishedName::new();
    p.distinguished_name.push(DnType::CommonName, cn);
    let now = OffsetDateTime::now_utc();
    p.not_before = now - Duration::minutes(5);
    p.not_after = now + Duration::days(days);
    Ok(p)
}

fn key() -> Result<KeyPair> {
    KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .map_err(|_| "Không tạo được khóa P-256. Kiểm tra nguồn ngẫu nhiên hệ điều hành")
}

pub fn ca(dir: &Path) -> Result<()> {
    let mut p = params(vec![], "Minh Duc Internal CA", 3650)?;
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let pair = key()?;
    let ca = p
        .self_signed(&pair)
        .map_err(|_| "Không tự ký được CA. Kiểm tra đồng hồ hệ thống")?;
    let dir = files::create(dir)?;
    files::write(&dir, "ca.cer", ca.der())?;
    files::write(&dir, "ca.key", &pair.serialize_der())?;
    fingerprint("CA", ca.der());
    Ok(())
}

pub fn server(root: &Path, dir: &Path, names: &[String]) -> Result<()> {
    if !(1..=32).contains(&names.len()) {
        return Err("Cần từ 1 đến 32 SAN DNS hoặc IP LAN");
    }
    let names = names
        .iter()
        .map(|n| identity(n))
        .collect::<Result<Vec<_>>>()?;
    let mut p = params(names, "Minh Duc API", 365)?;
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    p.use_authority_key_identifier_extension = true;
    let ca = files::read(root, "ca.cer")?;
    let parsed = validate_ca(&ca)?;
    if parsed.validity().not_after.timestamp() < p.not_after.unix_timestamp() {
        return Err("CA còn dưới 365 ngày. Hãy thay CA trước khi cấp chứng chỉ máy chủ");
    }
    let ca_key = KeyPair::try_from(files::read(root, "ca.key")?.as_slice())
        .map_err(|_| "Khóa CA sai định dạng. Cần khóa PKCS#8 DER của CA")?;
    if parsed.public_key().subject_public_key.data.as_ref() != ca_key.public_key_raw() {
        return Err("Khóa CA không khớp. Chọn đúng cặp ca.cer và ca.key");
    }
    let issuer = Issuer::from_ca_cert_der(&ca.as_slice().into(), ca_key)
        .map_err(|_| "Không đọc được CA. Kiểm tra ca.cer")?;
    let pair = key()?;
    let leaf = p
        .signed_by(&pair, &issuer)
        .map_err(|_| "Không ký được chứng chỉ máy chủ. Kiểm tra CA")?;
    let dir = files::create(dir)?;
    files::write(&dir, "ca.cer", &ca)?;
    files::write(&dir, "server.cer", leaf.der())?;
    files::write(&dir, "server.key", &pair.serialize_der())?;
    fingerprint("CA", &ca);
    fingerprint("Máy chủ", leaf.der());
    Ok(())
}
