//! SCM-only deployment. The console CLI retains the original K2 operator
//! profile and is never started as a child process by the service.
#[cfg(windows)]
mod scm;
#[cfg(windows)]
pub use scm::{VerifiedConfig, dispatch};

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    net::SocketAddr,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

// Log allowlist: no callers can pass request bodies, credentials, exception
// text, config values, SQL errors or free-form strings to the writer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
enum Event {
    Running = 1000,
    Stopped = 1001,
    IdentityOrAcl = 1201,
    Config = 1202,
    Bind = 1203,
    TlsDir = 1204,
    TlsName = 1205,
    Database = 1206,
    Schema = 1207,
    Tls = 1208,
    Listen = 1209,
    Lease = 1210,
    Control = 1211,
    Log = 1212,
    SchemaOlder = 1213,
    SchemaNewer = 1214,
    SchemaBusy = 1215,
    SchemaLayout = 1216,
    SchemaHistory = 1217,
    SchemaForm03 = 1218,
    SchemaGroupSettlement = 1219,
    SchemaKn2 = 1220,
    Integrity = 1221,
    RuntimeRole = 1222,
    IntegrityRecovered = 1002,
}

impl Event {
    #[cfg(windows)]
    fn for_schema(error: store::StartupError) -> Self {
        use store::StartupError;
        match error {
            StartupError::Connection(_) => Self::Database,
            StartupError::Older(_) => Self::SchemaOlder,
            StartupError::Newer(_) => Self::SchemaNewer,
            StartupError::Busy => Self::SchemaBusy,
            StartupError::Kn2Layout => Self::SchemaKn2,
            StartupError::Integrity => Self::Integrity,
            StartupError::RuntimeRole => Self::RuntimeRole,
            StartupError::K27Layout => Self::SchemaGroupSettlement,
            StartupError::K26Layout => Self::SchemaForm03,
            StartupError::K24Layout => Self::SchemaLayout,
            StartupError::InvalidHistory => Self::SchemaHistory,
            StartupError::Timeout | StartupError::Inspection => Self::Schema,
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Running => "HTTPS ready",
            Self::Stopped => "Stopped",
            Self::IdentityOrAcl => "Service identity or ACL rejected",
            Self::Config => "Invalid or missing service.env",
            Self::Bind => "Invalid or missing V2_BIND",
            Self::TlsDir => "Invalid or missing V2_TLS_DIR",
            Self::TlsName => "Invalid or missing V2_TLS_NAME",
            Self::Database => "Check V2_DATABASE_URL and local PostgreSQL",
            Self::Schema => {
                "Schema incompatible or unreadable; expected migration 030. Check PostgreSQL and schema access"
            }
            Self::SchemaOlder => {
                "Schema is older than required migration 030; stop service, back up, run api.exe migrate, then restart"
            }
            Self::SchemaNewer => {
                "Schema is newer than supported migration 030; use a compatible server package"
            }
            Self::SchemaBusy => {
                "Schema maintenance is in progress; wait for it to finish, then restart"
            }
            Self::SchemaKn2 => "Migration 030 is recorded but KN2 structures do not match",
            Self::Integrity => {
                "KN2 integrity check failed; writes blocked. Check key configuration and K10"
            }
            Self::RuntimeRole => "Use the dedicated non-owner PostgreSQL application role",
            Self::IntegrityRecovered => "KN2 integrity verified; operations unblocked",
            Self::SchemaGroupSettlement => {
                "Migration 029 is recorded but K27 structures do not match; stop, back up and verify the group settlement schema before restarting"
            }
            Self::SchemaForm03 => {
                "Migration 028 is recorded but K26 structures do not match; stop, back up and verify the print schema before restarting"
            }
            Self::SchemaLayout => {
                "Migration 027 is recorded but K24 structures do not match; back up, migrate the old 027 draft or recover a verified schema, then restart"
            }
            Self::SchemaHistory => {
                "Migration history is invalid; expected migration 030. Back up and verify migration history before restarting"
            }
            Self::Tls => "TLS validation failed; check V2_TLS_DIR and V2_TLS_NAME",
            Self::Listen => "HTTPS listener failed; check V2_BIND",
            Self::Lease => "Database lease lost; stopping",
            Self::Control => "Windows service control failed",
            Self::Log => "Service log unavailable",
        }
    }
}

const LOG_LIMIT: u64 = 1_048_576;

fn log(dir: &Path, event: Event) -> io::Result<()> {
    let path = dir.join("service.log");
    let previous = dir.join("service.log.1");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let line = format!("{stamp} {} {}\n", event as u32, event.message());
    if let Ok(meta) = path.symlink_metadata() {
        if !meta.is_file() || meta.is_symlink() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if meta.len().saturating_add(line.len() as u64) > LOG_LIMIT {
            fs::rename(&path, previous)?;
        }
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: never follow a redirected log file.
        options.custom_flags(0x00200000);
    }
    options.open(path)?.write_all(line.as_bytes())
}

struct Settings {
    url: String,
    bind: SocketAddr,
    name: String,
    #[cfg_attr(not(windows), allow(dead_code))]
    integrity_key: store::integrity::Key,
}

fn parse(text: &str, tls: &Path) -> Result<Settings, Event> {
    let mut fields = std::collections::HashMap::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once('=').ok_or(Event::Config)?;
        if !matches!(
            key,
            "V2_DATABASE_URL" | "V2_BIND" | "V2_TLS_DIR" | "V2_TLS_NAME" | "V2_INTEGRITY_KEY"
        ) || fields.insert(key, value).is_some()
            || value.contains('\0')
        {
            return Err(Event::Config);
        }
    }
    let get = |k: &str, error| {
        fields
            .get(k)
            .copied()
            .filter(|v| !v.is_empty())
            .ok_or(error)
    };
    let url = get("V2_DATABASE_URL", Event::Database)?.to_owned();
    let bind: SocketAddr = get("V2_BIND", Event::Bind)?
        .parse()
        .map_err(|_| Event::Bind)?;
    if bind.port() == 0 {
        return Err(Event::Bind);
    }
    let dir = get("V2_TLS_DIR", Event::TlsDir)?;
    if tls.to_str() != Some(dir) {
        return Err(Event::TlsDir);
    }
    let name = get("V2_TLS_NAME", Event::TlsName)?.to_owned();
    let integrity_key = store::integrity::Key::parse(get("V2_INTEGRITY_KEY", Event::Integrity)?)
        .map_err(|_| Event::Integrity)?;
    Ok(Settings {
        url,
        bind,
        name,
        integrity_key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = "V2_DATABASE_URL=host=127.0.0.1 password=synthetic-value dbname=minhduc_v2\nV2_BIND=127.0.0.1:8443\nV2_TLS_DIR=C:\\demo\\tls\nV2_TLS_NAME=clinic.internal\nV2_INTEGRITY_KEY=0101010101010101010101010101010101010101010101010101010101010101";

    #[test]
    fn only_fixed_config_fields_and_explicit_https() {
        let tls = Path::new(r"C:\demo\tls");
        let settings = parse(SAMPLE, tls).unwrap();
        assert_eq!(settings.bind.port(), 8443);
        assert_eq!(settings.name, "clinic.internal");
        assert!(settings.url.contains("password=synthetic-value"));
        assert_eq!(parse(SAMPLE, Path::new("other")).err(), Some(Event::TlsDir));
        for bad in [
            SAMPLE.replace("V2_TLS_DIR", "V2_BACKUP_KEY"),
            SAMPLE.replace("V2_TLS_NAME=clinic.internal", ""),
            SAMPLE.replace("V2_BIND=127.0.0.1:8443", "V2_BIND=127.0.0.1:0"),
            format!("{SAMPLE}\nV2_DATABASE_URL=second"),
            format!("{SAMPLE}\nV2_CA_KEY=secret"),
        ] {
            assert!(parse(&bad, tls).is_err());
        }
    }

    #[test]
    fn service_logs_are_bounded_and_never_include_untrusted_values() {
        let dir = tempfile::tempdir().unwrap();
        let tls = Path::new(r"C:\demo\tls");
        for value in [
            "Bearer fake-session",
            "synthetic-value",
            "patient-example",
            "V2_BACKUP_KEY=secret",
            "-----BEGIN PRIVATE KEY-----",
        ] {
            let err = parse(&format!("{SAMPLE}\n{value}"), tls).err().unwrap();
            log(dir.path(), err).unwrap();
        }
        for event in [
            Event::Running,
            Event::Stopped,
            Event::IdentityOrAcl,
            Event::Config,
            Event::Bind,
            Event::TlsDir,
            Event::TlsName,
            Event::Database,
            Event::Schema,
            Event::SchemaOlder,
            Event::SchemaNewer,
            Event::SchemaBusy,
            Event::SchemaLayout,
            Event::SchemaHistory,
            Event::SchemaForm03,
            Event::SchemaGroupSettlement,
            Event::SchemaKn2,
            Event::Integrity,
            Event::RuntimeRole,
            Event::IntegrityRecovered,
            Event::Tls,
            Event::Listen,
            Event::Lease,
            Event::Control,
            Event::Log,
        ] {
            log(dir.path(), event).unwrap();
        }
        let path = dir.path().join("service.log");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("1207 Schema incompatible"));
        assert!(text.contains("1216 Migration 027 is recorded"));
        assert!(text.contains("1218 Migration 028 is recorded"));
        assert!(text.contains("1219 Migration 029 is recorded"));
        assert!(text.contains("1215 Schema maintenance is in progress"));
        for secret in [
            "fake-session",
            "synthetic-value",
            "patient-example",
            "secret",
            "PRIVATE KEY",
        ] {
            assert!(!text.contains(secret));
        }
        for _ in 0..2 {
            OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(LOG_LIMIT)
                .unwrap();
            log(dir.path(), Event::Stopped).unwrap();
            assert!(path.metadata().unwrap().len() < LOG_LIMIT);
            assert_eq!(
                dir.path().join("service.log.1").metadata().unwrap().len(),
                LOG_LIMIT
            );
            assert_eq!(dir.path().read_dir().unwrap().count(), 2);
        }
    }
}
