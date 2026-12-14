#[path = "common/roles.rs"]
mod roles;

use rcgen::{CertificateParams, Issuer, KeyPair};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned, SupportedProtocolVersion,
    pki_types::{CertificateDer, ServerName},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Output},
    sync::Arc,
    time::Duration,
};
use time::OffsetDateTime;

fn api() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_api"));
    for var in ["V2_DATABASE_URL", "V2_TLS_DIR", "V2_TLS_NAME", "V2_BIND"] {
        cmd.env_remove(var);
    }
    cmd
}

fn success(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
fn rejected(cmd: &mut Command, reason: &str) {
    let out = cmd.output().unwrap();
    assert!(!out.status.success());
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(error.contains(reason), "expected {reason}, got {error}");
}

struct Fixture {
    _temp: tempfile::TempDir,
    ca: PathBuf,
    dir: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let ca = temp.path().join("root");
        let dir = temp.path().join("server");
        let out = success(api().arg("tls-ca").arg(&ca).output().unwrap());
        let fingerprint = |file: &Path| hex::encode_upper(Sha256::digest(fs::read(file).unwrap()));
        assert!(out.contains(&fingerprint(&ca.join("ca.cer"))));
        let out = success(
            api()
                .arg("tls-issue")
                .arg(&ca)
                .arg(&dir)
                .args(["clinic.internal", "192.168.1.10", "fd00::1"])
                .output()
                .unwrap(),
        );
        assert!(out.contains(&fingerprint(&dir.join("server.cer"))));
        assert!(out.contains(&fingerprint(&dir.join("ca.cer"))));
        Self {
            _temp: temp,
            ca,
            dir,
        }
    }
    fn command(&self) -> Command {
        let mut cmd = api();
        cmd.env("V2_TLS_DIR", &self.dir)
            .env("V2_BIND", "127.0.0.1:0")
            .env("V2_TLS_NAME", "clinic.internal");
        cmd
    }
    fn dated(&self, start: i64, end: i64) {
        self.custom_leaf(start, end, vec!["clinic.internal".into()]);
    }
    fn custom_leaf(&self, start: i64, end: i64, names: Vec<String>) {
        let ca = fs::read(self.ca.join("ca.cer")).unwrap();
        let key = |path: PathBuf| KeyPair::try_from(fs::read(path).unwrap().as_slice()).unwrap();
        let issuer = Issuer::from_ca_cert_der(&ca.into(), key(self.ca.join("ca.key"))).unwrap();
        let now = OffsetDateTime::now_utc();
        let mut params = CertificateParams::new(names).unwrap();
        params.not_before = now + time::Duration::days(start);
        params.not_after = now + time::Duration::days(end);
        let leaf = params
            .signed_by(&key(self.dir.join("server.key")), &issuer)
            .unwrap();
        fs::write(self.dir.join("server.cer"), leaf.der()).unwrap();
    }
}

#[test]
fn issuance_is_private_and_never_overwrites() {
    let f = Fixture::new();
    let ca = f.ca.join("ca.key");
    let key = f.dir.join("server.key");
    assert!(!f.dir.join("ca.key").exists());
    for file in [&ca, &key] {
        assert!(!file.starts_with(env!("CARGO_MANIFEST_DIR")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(file).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(file.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
        #[cfg(windows)]
        {
            let status=Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command",r#"
                $ErrorActionPreference='Stop'
                $acl=Get-Acl -LiteralPath $env:TEST_KEY
                $rules=$acl.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])
                if($rules.Count -ne 1 -or $rules[0].IdentityReference.Value -ne [Security.Principal.WindowsIdentity]::GetCurrent().User.Value){ exit 1 }
            "#]).env("TEST_KEY",file).status().unwrap();
            assert!(status.success());
        }
    }
    let before = fs::read(&key).unwrap();
    rejected(api().arg("tls-ca").arg(&f.ca), "ghi đè");
    rejected(
        api()
            .arg("tls-issue")
            .arg(&f.ca)
            .arg(&f.dir)
            .arg("clinic.internal"),
        "ghi đè",
    );
    assert!(before == fs::read(&key).unwrap());
    rejected(
        api()
            .arg("tls-ca")
            .arg(std::env::current_dir().unwrap().join("must-not-create")),
        "trong repo",
    );
    let renewed = f.dir.with_file_name("new");
    success(
        api()
            .arg("tls-issue")
            .arg(&f.ca)
            .arg(&renewed)
            .arg("clinic.internal")
            .output()
            .unwrap(),
    );
    assert!(before != fs::read(renewed.join("server.key")).unwrap());
}

#[test]
fn invalid_tls_fails_before_database_and_never_downgrades() {
    let f = Fixture::new();
    rejected(
        api().env("V2_TLS_NAME", "clinic.internal"),
        "Thiếu V2_TLS_DIR",
    );
    rejected(f.command().env_remove("V2_TLS_NAME"), "Thiếu V2_TLS_NAME");
    rejected(
        f.command().env("V2_TLS_NAME", "wrong.internal"),
        "SAN không khớp",
    );
    rejected(
        f.command()
            .env_remove("V2_TLS_NAME")
            .env("V2_BIND", "192.168.1.11:0"),
        "SAN không khớp",
    );
    rejected(
        f.command()
            .env("V2_BIND", "127.0.0.1:0")
            .env("V2_TLS_NAME", "wrong.internal"),
        "SAN không khớp",
    );
    for file in ["ca.cer", "server.cer", "server.key"] {
        let path = f.dir.join(file);
        let backup = f.dir.with_file_name("backup");
        fs::rename(&path, &backup).unwrap();
        rejected(&mut f.command(), file);
        fs::rename(&backup, &path).unwrap();
        let original = fs::read(&path).unwrap();
        fs::write(&path, b"invalid").unwrap();
        rejected(&mut f.command(), "định dạng");
        fs::write(&path, original).unwrap();
    }
    let other = f.ca.with_file_name("different");
    success(api().arg("tls-ca").arg(&other).output().unwrap());
    fs::copy(other.join("ca.cer"), f.dir.join("ca.cer")).unwrap();
    rejected(&mut f.command(), "Chuỗi chứng chỉ");
    fs::copy(f.ca.join("ca.cer"), f.dir.join("ca.cer")).unwrap();
    f.dated(-10, -1);
    rejected(&mut f.command(), "đã hết hạn");
    f.dated(1, 5);
    rejected(&mut f.command(), "chưa đến hạn");
    f.dated(-1, 30);
    fs::write(
        f.dir.join("server.key"),
        fs::read(other.join("ca.key")).unwrap(),
    )
    .unwrap();
    rejected(&mut f.command(), "không khớp chứng chỉ");
}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(f: &Fixture, url: &str) -> (Server, SocketAddr) {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut server = Server(
        f.command()
            .env("V2_DATABASE_URL", url)
            .env("V2_BIND", format!("127.0.0.1:{port}"))
            .spawn()
            .unwrap(),
    );
    for _ in 0..300 {
        if TcpStream::connect(addr).is_ok() {
            return (server, addr);
        }
        assert!(server.0.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("HTTPS server did not start");
}

fn health(
    f: &Fixture,
    addr: SocketAddr,
    name: &str,
    version: &'static SupportedProtocolVersion,
) -> serde_json::Value {
    challenged_health(f, addr, name, version, "")
}

fn challenged_health(
    f: &Fixture,
    addr: SocketAddr,
    name: &str,
    version: &'static SupportedProtocolVersion,
    header: &str,
) -> serde_json::Value {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(fs::read(f.ca.join("ca.cer")).unwrap()))
        .unwrap();
    let config = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[version])
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let conn = ClientConnection::new(
        Arc::new(config),
        ServerName::try_from(name.to_owned()).unwrap(),
    )
    .unwrap();
    let tcp = TcpStream::connect(addr).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    let mut stream = StreamOwned::new(conn, tcp);
    stream
        .write_all(
            format!("GET /api/v2/health HTTP/1.1\r\nHost: clinic.internal\r\n{header}Connection: close\r\n\r\n").as_bytes(),
        )
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert_eq!(stream.conn.protocol_version(), Some(version.version));
    assert!(response.starts_with("HTTP/1.1 200 "));
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[tokio::test]
async fn verified_tls_versions_dns_ip_and_renewal_warning() {
    let url = std::env::var("V2_API_TEST_URL").unwrap();
    assert!(url.ends_with("/v2_api_test"));
    success(
        api()
            .arg("migrate")
            .env("V2_OWNER_DATABASE_URL", &url)
            .output()
            .unwrap(),
    );
    let f = Fixture::new();
    let url = roles::prepare(&url).await;
    let (server, addr) = start(&f, &url);
    for (name, version) in [
        ("clinic.internal", &rustls::version::TLS13),
        ("192.168.1.10", &rustls::version::TLS12),
        ("fd00::1", &rustls::version::TLS13),
    ] {
        let json = health(&f, addr, name, version);
        assert_eq!(json["tls"]["days_remaining"], 90);
        assert!(json["tls"]["warning"].is_null());
    }
    // Exercise the actual TLS listener and CLI, not just an in-process router.
    let challenge: serde_json::Value = serde_json::from_str(&success(
        api()
            .args(["runtime-readiness", "--challenge"])
            .env("V2_DATABASE_URL", &url)
            .output()
            .unwrap(),
    ))
    .unwrap();
    let verified = challenged_health(
        &f,
        addr,
        "clinic.internal",
        &rustls::version::TLS13,
        &format!(
            "X-MinhDuc-Runtime-Challenge: {}\r\n",
            challenge["challenge"].as_str().unwrap()
        ),
    );
    assert!(verified["runtime_proof"].is_string());
    assert_eq!(verified["runtime_proof"], challenge["expected"]);

    // The Linux test client must actually send a legacy ClientHello. Only a
    // fatal alert received FROM the server counts as rejection.
    #[cfg(target_os = "linux")]
    for version in ["-tls1", "-tls1_1"] {
        let out = Command::new("openssl")
            .args([
                "s_client",
                "-connect",
                &addr.to_string(),
                version,
                "-msg",
                "-servername",
                "clinic.internal",
                "-verify_return_error",
                "-cipher",
                "ECDHE-ECDSA-AES128-SHA:@SECLEVEL=0",
            ])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|l| l.starts_with("<<<") && l.contains("Alert") && l.contains("fatal"))
        );
    }
    drop(server);
    f.dated(-1, 30);
    let (_server, addr) = start(&f, &url);
    let json = health(&f, addr, "clinic.internal", &rustls::version::TLS13);
    assert_eq!(json["tls"]["days_remaining"], 30);
    assert!(json["tls"]["warning"].as_str().unwrap().contains("gia hạn"));
}

#[test]
fn remote_pg_never_connects_or_discloses_credentials() {
    let mut random = [0u8; 24];
    getrandom::fill(&mut random).unwrap();
    let pw = hex::encode(random);
    for url in [
        format!("postgres://tester:{pw}@10.0.0.1/minhduc_v2"),
        format!("postgres://tester:{pw}@localhost/minhduc_v2?hostaddr=10.0.0.1&sslmode=disable"),
        format!("host=localhost,remote password={pw} dbname=minhduc_v2"),
        format!("host=127.0.0.1 password={pw} dbname=minhduc_v2 sslmode=bad"),
    ] {
        let out = api().env("V2_DATABASE_URL", url).output().unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("PostgreSQL"));
        for data in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(data).contains(&pw));
        }
    }
}

#[test]
fn bind_is_specific_and_dns_cannot_replace_ip_san() {
    let f = Fixture::new();
    for ip in [
        "0.0.0.0",
        "::",
        "203.0.113.10",
        "255.255.255.255",
        "192.168.1.255",
        "224.0.0.1",
        "ff02::1",
        "fe80::1",
        "::ffff:127.0.0.1",
        "2001:db8::1",
    ] {
        rejected(f.command().env("V2_BIND", ip), "V2_BIND phải");
    }
    rejected(f.command().env("V2_BIND", "192.168.1.11"), "SAN không khớp");
    rejected(
        f.command()
            .env("V2_BIND", "192.168.1.10")
            .env("V2_TLS_NAME", "wrong.internal"),
        "SAN không khớp",
    );
    // Validate the actual LAN adapter where present, without starting a listener.
    if let Some(ip) = if_addrs::get_if_addrs()
        .unwrap()
        .into_iter()
        .find_map(|i| match i.ip() {
            std::net::IpAddr::V4(ip) if ip.is_private() && !matches!(ip.octets()[3], 0 | 255) => {
                Some(ip.to_string())
            }
            _ => None,
        })
    {
        let lan = f.dir.with_file_name("lan");
        success(
            api()
                .arg("tls-issue")
                .arg(&f.ca)
                .arg(&lan)
                .args(["clinic.internal", &ip])
                .output()
                .unwrap(),
        );
        rejected(
            f.command().env("V2_BIND", &ip).env("V2_TLS_DIR", &lan),
            "Thiếu V2_DATABASE_URL",
        );
    }
}

#[test]
fn constrained_ca_and_every_leaf_san_are_checked() {
    use x509_parser::{extensions::GeneralName, parse_x509_certificate};
    let f = Fixture::new();
    let ca_der = fs::read(f.ca.join("ca.cer")).unwrap();
    let ca = parse_x509_certificate(&ca_der).unwrap().1;
    let constraints = ca.name_constraints().unwrap().unwrap();
    assert!(constraints.critical);
    assert!(constraints.value.excluded_subtrees.is_none());
    let entries = constraints.value.permitted_subtrees.as_ref().unwrap();
    let names: Vec<_> = entries
        .iter()
        .map(|item| match &item.base {
            GeneralName::DNSName(s) => s.to_string(),
            GeneralName::IPAddress(bytes) => hex::encode(bytes),
            _ => panic!("unexpected subtree"),
        })
        .collect();
    assert_eq!(
        names,
        [
            "internal",
            "0a000000ff000000",
            "ac100000fff00000",
            "c0a80000ffff0000",
            "7f000000ff000000",
            "fd000000000000000000000000000000ff000000000000000000000000000000",
            "00000000000000000000000000000001ffffffffffffffffffffffffffffffff"
        ]
    );
    let server_der = fs::read(f.dir.join("server.cer")).unwrap();
    let leaf = parse_x509_certificate(&server_der).unwrap().1;
    for (crt, days) in [(&ca, 730), (&leaf, 90)] {
        assert_eq!(
            crt.validity().not_after.timestamp() - crt.validity().not_before.timestamp(),
            days * 86400
        );
    }
    assert!(leaf.validity().not_after <= ca.validity().not_after);
    for bad in ["clinic.example.com", "8.8.8.8", "2001:db8::2"] {
        rejected(
            api()
                .arg("tls-issue")
                .arg(&f.ca)
                .arg(f.dir.with_file_name("bad"))
                .arg(bad),
            "SAN không hợp lệ",
        );
        f.custom_leaf(-1, 30, vec!["clinic.internal".into(), bad.into()]);
        rejected(&mut f.command(), "SAN không hợp lệ");
    }
    f.dated(-1, 100);
    rejected(&mut f.command(), "tối đa 90 ngày");
    f.dated(-1, 731);
    rejected(&mut f.command(), "vượt hạn CA");
    let mut params = CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let unchecked = params.self_signed(&KeyPair::generate().unwrap()).unwrap();
    fs::write(f.dir.join("ca.cer"), unchecked.der()).unwrap();
    rejected(&mut f.command(), "Name Constraints critical");
}

#[test]
fn offline_csr_and_ca_key_isolation() {
    let f = Fixture::new();
    let server = f.dir.with_file_name("csr-server");
    let signed = f.dir.with_file_name("signed");
    let names = ["clinic.internal", "192.168.1.10"];
    success(
        api()
            .arg("tls-csr")
            .arg(&server)
            .args(names)
            .output()
            .unwrap(),
    );
    let request = f.dir.with_file_name("offline.csr");
    fs::rename(server.join("server.csr"), &request).unwrap();
    let sign = || {
        let mut cmd = api();
        cmd.arg("tls-sign").arg(&f.ca).arg(&request).arg(&signed);
        cmd
    };
    rejected(sign().arg("other.internal"), "SAN đã duyệt");
    success(sign().args(names).output().unwrap());
    assert_eq!(fs::read_dir(&signed).unwrap().count(), 2);
    for name in ["ca.cer", "server.cer"] {
        fs::copy(signed.join(name), server.join(name)).unwrap();
    }
    rejected(
        f.command().env("V2_TLS_DIR", &server),
        "Thiếu V2_DATABASE_URL",
    );
    for path in [
        server.join("ca.key"),
        server.join("unexpected.key"),
        server.with_file_name("ca.key"),
    ] {
        fs::copy(f.ca.join("ca.key"), &path).unwrap();
        rejected(f.command().env("V2_TLS_DIR", &server), "gỡ khóa CA");
        fs::remove_file(path).unwrap();
    }
    rejected(
        f.command().env("V2_TLS_CA_KEY", f.ca.join("ca.key")),
        "gỡ khóa CA",
    );
    fs::write(
        server.join("server.key"),
        fs::read(f.ca.join("ca.key")).unwrap(),
    )
    .unwrap();
    rejected(f.command().env("V2_TLS_DIR", &server), "gỡ khóa CA");
}

#[cfg(unix)]
#[test]
fn unix_unsafe_paths_and_modes_are_rejected() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = Fixture::new();
    let key = f.dir.join("server.key");
    for (path, mode, restore) in [(&key, 0o640, 0o600), (&f.dir, 0o755, 0o700)] {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        rejected(&mut f.command(), "quyền TLS");
        fs::set_permissions(path, fs::Permissions::from_mode(restore)).unwrap();
    }
    let link = f.dir.with_file_name("link");
    symlink(&f.dir, &link).unwrap();
    rejected(f.command().env("V2_TLS_DIR", link), "đường dẫn TLS");
    let saved = f.dir.with_file_name("saved");
    fs::rename(&key, &saved).unwrap();
    symlink(saved, key).unwrap();
    rejected(&mut f.command(), "server.key");
    fs::set_permissions(f.ca.join("ca.key"), fs::Permissions::from_mode(0o644)).unwrap();
    rejected(
        api()
            .arg("tls-issue")
            .arg(&f.ca)
            .arg(f.dir.with_file_name("unsafe"))
            .arg("clinic.internal"),
        "quyền TLS",
    );
}

#[cfg(windows)]
#[test]
fn windows_rejects_inheritance_broad_aces_wrong_owner_and_junction() {
    let f = Fixture::new();
    let key = f.dir.join("server.key");
    let script = r#"
$ErrorActionPreference='Stop'
$path=$env:TEST_ITEM
if($env:TEST_CASE -eq 'junction') {
    New-Item -ItemType Junction -Path $env:TEST_LINK -Target $path | Out-Null
    exit 0
}
$item=Get-Item -LiteralPath $path
$acl=$item.GetAccessControl()
switch ($env:TEST_CASE) {
    'save' { [IO.File]::WriteAllBytes($env:TEST_SAVE,$acl.GetSecurityDescriptorBinaryForm()); exit 0 }
    'restore' { $acl.SetSecurityDescriptorBinaryForm([IO.File]::ReadAllBytes($env:TEST_SAVE),'Owner, Access') }
    'inherit' { $acl.SetAccessRuleProtection($false,$true) }
    'owner' {
        $principal=[Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
        if (!$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {exit 77}
        $acl.SetOwner([Security.Principal.SecurityIdentifier]::new('S-1-5-32-544'))
    }
    default {
        $sid=[Security.Principal.SecurityIdentifier]::new($env:TEST_CASE)
        $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new($sid,'Read','Allow'))
    }
}
$item.SetAccessControl($acl)
"#;
    let link = f.dir.with_file_name("junction");
    let apply = |path: &Path, case: &str| {
        let status = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("TEST_ITEM", path)
            .env("TEST_CASE", case)
            .env("TEST_LINK", &link)
            .env("TEST_SAVE", f.dir.with_file_name("acl.bin"))
            .status()
            .unwrap();
        if case == "owner" && status.code() == Some(77) {
            assert!(
                std::env::var_os("GITHUB_ACTIONS").is_none(),
                "Windows CI must exercise the owner check"
            );
            return false;
        }
        assert!(status.success(), "ACL setup failed: {case}");
        true
    };
    apply(&f.dir, "junction");
    rejected(f.command().env("V2_TLS_DIR", &link), "đường dẫn TLS");
    fs::remove_dir(&link).unwrap();
    for (path, cases) in [
        (&key, vec!["inherit", "S-1-5-32-545", "S-1-5-11", "owner"]),
        (&f.dir, vec!["S-1-1-0", "owner"]),
    ] {
        apply(path, "save");
        for case in cases {
            if apply(path, case) {
                rejected(&mut f.command(), "quyền TLS");
                apply(path, "restore");
            }
        }
    }
    rejected(&mut f.command(), "Thiếu V2_DATABASE_URL");
}
