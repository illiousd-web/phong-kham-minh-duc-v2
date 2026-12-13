use super::{Result, files, identity, policy, validate_ca};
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
    p.not_after = p.not_before + Duration::days(days);
    Ok(p)
}

fn key() -> Result<KeyPair> {
    KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .map_err(|_| "Không tạo được khóa P-256. Kiểm tra nguồn ngẫu nhiên hệ điều hành")
}

pub fn ca(dir: &Path) -> Result<()> {
    let mut p = params(vec![], "Minh Duc Internal CA", policy::CA_DAYS)?;
    p.name_constraints = Some(policy::constraints());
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

fn server_params(names: &[String]) -> Result<CertificateParams> {
    if !(1..=32).contains(&names.len()) {
        return Err("Cần từ 1 đến 32 SAN DNS hoặc IP LAN");
    }
    let names = names
        .iter()
        .map(|n| identity(n))
        .collect::<Result<Vec<_>>>()?;
    let mut p = params(names, "Minh Duc API", policy::SERVER_DAYS)?;
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    p.use_authority_key_identifier_extension = true;
    Ok(p)
}

fn issuer(root: &Path, p: &CertificateParams) -> Result<(Vec<u8>, Issuer<'static, KeyPair>)> {
    let ca = files::read(root, "ca.cer")?;
    let parsed = validate_ca(&ca)?;
    if parsed.validity().not_after.timestamp() < p.not_after.unix_timestamp() {
        return Err("CA còn dưới 90 ngày. Hãy thay CA trước khi cấp chứng chỉ máy chủ");
    }
    let ca_key = KeyPair::try_from(files::read(root, "ca.key")?.as_slice())
        .map_err(|_| "Khóa CA sai định dạng. Cần khóa PKCS#8 DER của CA")?;
    if parsed.public_key().subject_public_key.data.as_ref() != ca_key.public_key_raw() {
        return Err("Khóa CA không khớp. Chọn đúng cặp ca.cer và ca.key");
    }
    let issuer = Issuer::from_ca_cert_der(&ca.as_slice().into(), ca_key)
        .map_err(|_| "Không đọc được CA. Kiểm tra ca.cer")?;
    Ok((ca, issuer))
}

pub fn server(root: &Path, dir: &Path, names: &[String]) -> Result<()> {
    let p = server_params(names)?;
    let (ca, issuer) = issuer(root, &p)?;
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

pub fn csr(dir: &Path, names: &[String]) -> Result<()> {
    let mut params = server_params(names)?;
    params.use_authority_key_identifier_extension = false;
    let pair = key()?;
    let csr = params
        .serialize_request(&pair)
        .map_err(|_| "Không tạo được yêu cầu ký. Kiểm tra SAN")?;
    let dir = files::create(dir)?;
    files::write(&dir, "server.csr", csr.der())?;
    files::write(&dir, "server.key", &pair.serialize_der())?;
    fingerprint("CSR", csr.der());
    Ok(())
}

// Never copy extensions or subject from a CSR into the issued certificate.
// Rebuild the leaf from the offline operator's independently approved SAN list.
pub fn sign(root: &Path, request: &Path, dir: &Path, names: &[String]) -> Result<()> {
    let p = server_params(names)?;
    let input =
        std::fs::read(request).map_err(|_| "Không đọc được CSR. Kiểm tra đường dẫn yêu cầu ký")?;
    let csr = rcgen::CertificateSigningRequestParams::from_der(&input.as_slice().into())
        .map_err(|_| "CSR sai định dạng hoặc chữ ký. Yêu cầu tạo lại trên máy chủ")?;
    if csr.public_key.algorithm() != &PKCS_ECDSA_P256_SHA256
        || csr.params.subject_alt_names != p.subject_alt_names
    {
        return Err("CSR phải dùng P-256 và khớp chính xác danh sách SAN đã duyệt");
    }
    let (ca, issuer) = issuer(root, &p)?;
    let leaf = p
        .signed_by(&csr.public_key, &issuer)
        .map_err(|_| "Không ký được yêu cầu. Kiểm tra CA và CSR")?;
    let dir = files::create(dir)?;
    files::write(&dir, "ca.cer", &ca)?;
    files::write(&dir, "server.cer", leaf.der())?;
    fingerprint("CSR", &input);
    fingerprint("CA", &ca);
    fingerprint("Máy chủ", leaf.der());
    Ok(())
}

#[test]
fn signing_requires_enough_ca_lifetime() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::create(&temp.path().join("ca")).unwrap();
    let mut p = params(vec![], "Test CA", policy::SERVER_DAYS - 1).unwrap();
    p.name_constraints = Some(policy::constraints());
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    let pair = key().unwrap();
    let ca = p.self_signed(&pair).unwrap();
    files::write(&root, "ca.cer", ca.der()).unwrap();
    files::write(&root, "ca.key", &pair.serialize_der()).unwrap();
    let output = temp.path().join("server");
    let err = server(&root, &output, &["clinic.internal".into()]).unwrap_err();
    assert!(err.contains("CA còn dưới 90 ngày"));
    assert!(!output.exists());
}
