//! Validate the driver's final host lists, including all URI query parameters.
use std::net::{IpAddr, Ipv4Addr};
use tokio_postgres::{
    Config,
    config::{Host, SslMode},
};

const LOCAL: &str = "PostgreSQL chưa có TLS. Chỉ dùng localhost, IP loopback hoặc Unix socket cục bộ. Kiểm tra host và hostaddr";

// The driver represents both an omitted sslmode and explicit "prefer" as
// Prefer. Parse again with a distinct initial value to detect overrides,
// including encoded URL keys, without matching text inside passwords.
fn explicit_sslmode(input: &str) -> bool {
    let probe = if input.starts_with("postgres://") || input.starts_with("postgresql://") {
        let Some((base, query)) = input.split_once('?') else {
            return false;
        };
        format!("{base}?sslmode=require&{query}")
    } else {
        format!("sslmode=require {input}")
    };
    !probe
        .parse::<Config>()
        .is_ok_and(|cfg| cfg.get_ssl_mode() == SslMode::Require)
}

pub(super) fn config(input: &str) -> Result<Config, &'static str> {
    let mut cfg: Config = input
        .parse()
        .map_err(|_| "Cấu hình PostgreSQL không hợp lệ. Kiểm tra URL, host, hostaddr và sslmode")?;
    if !matches!(
        cfg.get_dbname(),
        Some("minhduc_v2" | "v2_store_test" | "v2_api_test" | "minhduc_uat")
    ) {
        return Err("Cần CSDL riêng cho V2");
    }
    let hosts = cfg.get_hosts();
    let addresses = cfg.get_hostaddrs();
    if cfg.get_dbname() == Some("minhduc_uat")
        && (!matches!(hosts, [Host::Tcp(host)] if host == "127.0.0.1")
            || cfg.get_ports() != [55445]
            || !(addresses.is_empty() || addresses == [IpAddr::V4(Ipv4Addr::LOCALHOST)])
            || !matches!(
                cfg.get_user(),
                Some("minhduc_uat_app" | "minhduc_uat_owner")
            ))
    {
        return Err("CSDL UAT cần cổng loopback 55445 và vai owner/app riêng");
    }
    if (hosts.is_empty() && addresses.is_empty())
        || addresses.iter().any(|ip| !ip.is_loopback())
        || (!hosts.is_empty() && !addresses.is_empty() && hosts.len() != addresses.len())
    {
        return Err(LOCAL);
    }
    let mut pins = Vec::new();
    for host in hosts {
        match host {
            Host::Tcp(name) => {
                let ip = if name.eq_ignore_ascii_case("localhost") {
                    IpAddr::V4(Ipv4Addr::LOCALHOST)
                } else {
                    name.parse::<IpAddr>().map_err(|_| LOCAL)?
                };
                if !ip.is_loopback() {
                    return Err(LOCAL);
                }
                pins.push(ip);
            }
            #[cfg(unix)]
            Host::Unix(path) if path.is_absolute() && addresses.is_empty() && hosts.len() == 1 => {}
            #[cfg(unix)]
            Host::Unix(_) => return Err(LOCAL),
        }
    }
    // Never resolve even "localhost" via DNS. tokio-postgres uses hostaddr
    // for the actual socket when both host and hostaddr are present.
    if addresses.is_empty() {
        for ip in pins {
            cfg.hostaddr(ip);
        }
    }
    if cfg.get_ssl_mode() != SslMode::Prefer || explicit_sslmode(input) {
        return Err(
            "Không đặt sslmode cho PostgreSQL cục bộ. Máy chủ chỉ hỗ trợ loopback hoặc Unix socket",
        );
    }
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_only() {
        for url in [
            "postgresql://localhost/minhduc_v2",
            "postgres://[::1]/minhduc_v2",
            "host=127.23.4.5 dbname=minhduc_v2",
            "hostaddr=::1 dbname=minhduc_v2",
            "host=localhost,127.0.0.1 dbname=minhduc_v2",
        ] {
            let cfg = config(url).unwrap();
            assert!(!cfg.get_hostaddrs().is_empty());
            assert!(cfg.get_hostaddrs().iter().all(IpAddr::is_loopback));
        }
        #[cfg(unix)]
        for url in [
            "host=/tmp dbname=minhduc_v2",
            "postgresql:///minhduc_v2?host=%2Ftmp",
        ] {
            assert!(matches!(config(url).unwrap().get_hosts(), [Host::Unix(_)]));
        }
    }

    #[test]
    fn uat_has_an_explicit_database_boundary() {
        for user in ["minhduc_uat_app", "minhduc_uat_owner"] {
            assert!(config(&format!("postgresql://{user}@127.0.0.1:55445/minhduc_uat")).is_ok());
        }
        for url in [
            "postgresql://postgres@127.0.0.1:55445/minhduc_uat",
            "postgresql://minhduc_uat_app@127.0.0.1/minhduc_uat",
            "postgresql://minhduc_uat_app@localhost:55445/minhduc_uat",
            "postgresql://minhduc_uat_app@127.0.0.1:55445/minhduc_uat?hostaddr=127.0.0.2",
            "host=127.0.0.1,127.0.0.1 port=55445,5432 user=minhduc_uat_app dbname=minhduc_uat",
        ] {
            assert!(config(url).is_err());
        }
    }

    #[test]
    fn rejects_remote_and_overrides_before_io() {
        for url in [
            "postgresql://remote/minhduc_v2",
            "postgresql://192.168.1.10/minhduc_v2?sslmode=disable",
            "postgresql://localhost/minhduc_v2?host=remote&sslmode=prefer",
            "postgresql://remote/minhduc_v2?host=localhost",
            "postgresql://localhost/minhduc_v2?%68ostaddr=10.1.2.3",
            "postgresql://localhost,remote/minhduc_v2",
            "host=localhost,remote dbname=minhduc_v2",
            "host=remote hostaddr=127.0.0.1 dbname=minhduc_v2",
            "host=localhost hostaddr=192.168.1.10 dbname=minhduc_v2",
            "hostaddr=::1,fd00::1 dbname=minhduc_v2",
            "host=/tmp hostaddr=10.0.0.1 dbname=minhduc_v2",
            "host=127.0.0.1 sslmode=disable dbname=minhduc_v2",
            "host=localhost sslmode=prefer dbname=minhduc_v2",
            "postgresql://localhost/minhduc_v2?%73slmode=prefer",
            "postgresql://localhost/minhduc_v2?sslmode=disable&sslmode=prefer",
            "host=remote sslmode=require dbname=minhduc_v2",
            "host=::ffff:192.168.1.10 dbname=minhduc_v2",
            "dbname=minhduc_v2",
        ] {
            assert!(config(url).is_err(), "unexpected acceptance: {url}");
        }
    }
}
