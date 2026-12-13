//! One identity policy for issuance, offline signing and startup.
use super::Result;
use rcgen::{CidrSubnet, GeneralSubtree, NameConstraints};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use x509_parser::{extensions::GeneralName, prelude::X509Certificate};

pub const CA_DAYS: i64 = 730;
pub const SERVER_DAYS: i64 = 90;
const DNS: &str = "internal";
const CONSTRAINT_ERROR: &str =
    "CA thiếu hoặc sai Name Constraints critical. Hãy tạo CA nội bộ mới ngoại tuyến";
const SAN_ERROR: &str =
    "SAN không hợp lệ. Chỉ dùng DNS dưới .internal và địa chỉ IP LAN riêng hoặc loopback";

pub fn constraints() -> NameConstraints {
    use GeneralSubtree::{DnsName, IpAddress};
    NameConstraints {
        permitted_subtrees: vec![
            DnsName(DNS.into()),
            IpAddress(CidrSubnet::from_v4_prefix([10, 0, 0, 0], 8)),
            IpAddress(CidrSubnet::from_v4_prefix([172, 16, 0, 0], 12)),
            IpAddress(CidrSubnet::from_v4_prefix([192, 168, 0, 0], 16)),
            IpAddress(CidrSubnet::from_v4_prefix([127, 0, 0, 0], 8)),
            IpAddress(CidrSubnet::from_v6_prefix(
                0xfd00_0000_0000_0000_0000_0000_0000_0000u128.to_be_bytes(),
                8,
            )),
            IpAddress(CidrSubnet::from_v6_prefix(
                Ipv6Addr::LOCALHOST.octets(),
                128,
            )),
        ],
        excluded_subtrees: vec![],
    }
}

pub fn check_constraints(ca: &X509Certificate<'_>) -> Result<()> {
    let nc = ca
        .name_constraints()
        .map_err(|_| CONSTRAINT_ERROR)?
        .ok_or(CONSTRAINT_ERROR)?;
    let actual = nc
        .value
        .permitted_subtrees
        .as_ref()
        .ok_or(CONSTRAINT_ERROR)?;
    let expected = constraints().permitted_subtrees;
    if !nc.critical || nc.value.excluded_subtrees.is_some() || actual.len() != expected.len() {
        return Err(CONSTRAINT_ERROR);
    }
    for subtree in expected {
        let found = actual.iter().any(|entry| match (&subtree, &entry.base) {
            (GeneralSubtree::DnsName(s), GeneralName::DNSName(n)) => s == n,
            (GeneralSubtree::IpAddress(CidrSubnet::V4(ip, mask)), GeneralName::IPAddress(b)) => {
                b.len() == 8 && b[..4] == *ip && b[4..] == *mask
            }
            (GeneralSubtree::IpAddress(CidrSubnet::V6(ip, mask)), GeneralName::IPAddress(b)) => {
                b.len() == 32 && b[..16] == *ip && b[16..] == *mask
            }
            _ => false,
        });
        if !found {
            return Err(CONSTRAINT_ERROR);
        }
    }
    Ok(())
}

pub fn allowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => (v.is_private() || v.is_loopback()) && !matches!(v.octets()[3], 0 | 255),
        IpAddr::V6(v) => {
            v.is_loopback()
                || (v.octets()[0] == 0xfd && !matches!(v.to_bits() as u64, 0 | u64::MAX))
        }
    }
}

// A private prefix alone cannot identify directed broadcasts on subnets
// smaller than /24. Require an actual unicast address on this host.
pub fn local_interface(ip: IpAddr) -> Result<()> {
    if ip.is_loopback() {
        return Ok(());
    }
    let interfaces = if_addrs::get_if_addrs()
        .map_err(|_| "Không kiểm tra được giao diện LAN. Kiểm tra V2_BIND")?;
    if !interfaces.iter().any(|iface| iface.ip() == ip) {
        return Err("V2_BIND phải là IP LAN riêng cụ thể đã gán cho máy chủ");
    }
    for iface in interfaces {
        if let (IpAddr::V4(v), if_addrs::IfAddr::V4(net)) = (ip, iface.addr) {
            // Use the interface prefix, not a Windows host route (/32).
            // Point-to-point /31 and single-host /32 have no broadcast.
            if net.prefixlen == 0 || net.prefixlen > 32 {
                if net.ip == v {
                    return Err("Không xác định được mặt nạ mạng cho V2_BIND");
                }
                continue;
            }
            if net.prefixlen >= 31 {
                continue;
            }
            let mask = u32::MAX << (32 - net.prefixlen);
            let network = net.ip.to_bits() & mask;
            if v.to_bits() == network || v.to_bits() == (network | !mask) {
                return Err("V2_BIND là địa chỉ mạng hoặc broadcast. Chọn địa chỉ máy chủ");
            }
        }
    }
    Ok(())
}

fn dns(s: &str) -> bool {
    s.len() <= 253
        && s.rsplit_once('.')
            .is_some_and(|(_, t)| t.eq_ignore_ascii_case(DNS))
        && s.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

pub fn identity(s: &str) -> Result<String> {
    if let Ok(ip) = s.parse::<IpAddr>() {
        if allowed(ip) {
            return Ok(ip.to_string());
        }
    } else if dns(s) {
        return Ok(s.to_ascii_lowercase());
    }
    Err(SAN_ERROR)
}

pub fn check_sans(cert: &X509Certificate<'_>, bind: IpAddr, name: &str) -> Result<()> {
    let san = cert
        .subject_alternative_name()
        .map_err(|_| SAN_ERROR)?
        .ok_or(SAN_ERROR)?;
    let mut ip_match = false;
    let mut name_match = false;
    for item in &san.value.general_names {
        let ip = match item {
            GeneralName::DNSName(n) if dns(n) => {
                name_match |= n.eq_ignore_ascii_case(name);
                continue;
            }
            GeneralName::IPAddress(b) if b.len() == 4 => IpAddr::V4(Ipv4Addr::from(
                <[u8; 4]>::try_from(*b).map_err(|_| SAN_ERROR)?,
            )),
            GeneralName::IPAddress(b) if b.len() == 16 => IpAddr::V6(Ipv6Addr::from(
                <[u8; 16]>::try_from(*b).map_err(|_| SAN_ERROR)?,
            )),
            _ => return Err(SAN_ERROR),
        };
        if !allowed(ip) {
            return Err(SAN_ERROR);
        }
        ip_match |= ip == bind;
        name_match |= ip.to_string() == name;
    }
    if !name_match || (!bind.is_loopback() && !ip_match) {
        return Err(
            "SAN không khớp. Cấp lại chứng chỉ có SAN IP đúng V2_BIND trên LAN và SAN DNS đúng V2_TLS_NAME",
        );
    }
    Ok(())
}

#[test]
fn validate_names() {
    for bad in [
        "",
        "a..internal",
        "https://abc.internal",
        "*.internal",
        "x:42",
        " a.internal",
        "a.",
        "-a.internal",
        "a-.internal",
        "a_b.internal",
        "internal",
        "x.internal.example",
        "example.org",
        "::",
        "0.0.0.0",
        "192.168.002.1",
        "10.0.0.256",
        "8.8.8.8",
        "0x7f000001",
        "::ffff:192.168.1.2",
        "224.0.0.1",
        "192.168.1.255",
        "fd00::",
        &format!("{}.internal", "x".repeat(64)),
    ] {
        assert!(identity(bad).is_err(), "{bad}");
    }
    for ok in [
        "Clinic-1.internal",
        "clinic.internal",
        "10.0.1.2",
        "fd00::1",
        "127.0.0.1",
        "::1",
    ] {
        assert!(identity(ok).is_ok());
    }
}
