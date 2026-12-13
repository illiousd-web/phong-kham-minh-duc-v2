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
                .args(["clinic.lan", "192.168.1.10", "fd00::1"])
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
            .env("V2_BIND", "0.0.0.0:0")
            .env("V2_TLS_NAME", "clinic.lan");
        cmd
    }
    fn dated(&self, start: i64, end: i64) {
        let ca = fs::read(self.ca.join("ca.cer")).unwrap();
        let key = |path: PathBuf| KeyPair::try_from(fs::read(path).unwrap().as_slice()).unwrap();
        let issuer = Issuer::from_ca_cert_der(&ca.into(), key(self.ca.join("ca.key"))).unwrap();
        let now = OffsetDateTime::now_utc();
        let mut params = CertificateParams::new(vec!["clinic.lan".into()]).unwrap();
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
            .arg("clinic.lan"),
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
            .arg("clinic.lan")
            .output()
            .unwrap(),
    );
    assert!(before != fs::read(renewed.join("server.key")).unwrap());
}

#[test]
fn invalid_tls_fails_before_database_and_never_downgrades() {
    let f = Fixture::new();
    rejected(api().env("V2_TLS_NAME", "clinic.lan"), "Thiếu V2_TLS_DIR");
    rejected(f.command().env_remove("V2_TLS_NAME"), "Thiếu V2_TLS_NAME");
    rejected(
        f.command().env("V2_TLS_NAME", "wrong.lan"),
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
            .env("V2_TLS_NAME", "wrong.lan"),
        "SAN không khớp",
    );
    for file in ["ca.cer", "server.cer", "server.key"] {
        let path = f.dir.join(file);
        let backup = path.with_extension("bak");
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
    fs::copy(other.join("ca.key"), f.dir.join("server.key")).unwrap();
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
    let port = TcpListener::bind("0.0.0.0:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut server = Server(
        f.command()
            .env("V2_DATABASE_URL", url)
            .env("V2_BIND", format!("0.0.0.0:{port}"))
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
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
        .write_all(b"GET /api/v2/health HTTP/1.1\r\nHost: clinic.lan\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert_eq!(stream.conn.protocol_version(), Some(version.version));
    assert!(response.starts_with("HTTP/1.1 200 "));
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[test]
fn verified_tls_versions_dns_ip_and_renewal_warning() {
    let url = std::env::var("V2_API_TEST_URL").unwrap();
    assert!(url.ends_with("/v2_api_test"));
    success(
        api()
            .arg("migrate")
            .env("V2_DATABASE_URL", &url)
            .output()
            .unwrap(),
    );
    let f = Fixture::new();
    let (server, addr) = start(&f, &url);
    for (name, version) in [
        ("clinic.lan", &rustls::version::TLS13),
        ("192.168.1.10", &rustls::version::TLS12),
        ("fd00::1", &rustls::version::TLS13),
    ] {
        let json = health(&f, addr, name, version);
        assert_eq!(json["tls"]["days_remaining"], 365);
        assert!(json["tls"]["warning"].is_null());
    }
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
                "clinic.lan",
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
    let json = health(&f, addr, "clinic.lan", &rustls::version::TLS13);
    assert_eq!(json["tls"]["days_remaining"], 30);
    assert!(json["tls"]["warning"].as_str().unwrap().contains("gia hạn"));
}
