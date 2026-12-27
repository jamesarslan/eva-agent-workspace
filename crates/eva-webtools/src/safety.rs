//! URL scheme, DNS resolution, and SSRF address safety checks.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;

use url::{Host, Position, Url};

use crate::error::WebError;
use crate::net::HostResolver;

/// A validated `http` or `https` URL together with its resolved socket addresses.
#[derive(Debug, Clone)]
pub struct ValidatedUrl {
    pub url: Url,
    pub host: String,
    pub port: u16,
    pub resolved: Vec<SocketAddr>,
}

/// Parse and validate that `raw_url` uses `http` or `https`, has a host, and resolves
/// only to public IP addresses unless its hostname is explicitly listed in `allowed_hosts`.
pub fn validate_url(
    raw_url: &str,
    allowed_hosts: &[String],
    resolver: &dyn HostResolver,
) -> Result<ValidatedUrl, WebError> {
    let url = Url::parse(raw_url.trim()).map_err(|e| WebError::InvalidUrl(e.to_string()))?;
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(WebError::UnsupportedScheme(scheme.to_string()));
    }

    let host_raw = url
        .host_str()
        .ok_or_else(|| WebError::InvalidUrl("address is missing a host".to_string()))?;
    // Strip IPv6 brackets when comparing/resolving hostnames.
    let host = strip_brackets(host_raw).to_string();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| WebError::InvalidUrl("address is missing a port".to_string()))?;

    let is_allowed = is_host_allowed(&host, allowed_hosts);

    // If the host is an IP literal, check it directly without needing DNS.
    if let Ok(ip) = host.parse::<IpAddr>() {
        if !is_allowed && !is_public_ip(ip) {
            return Err(WebError::BlockedAddress {
                host,
                reason: describe_blocked_ip(ip).to_string(),
            });
        }
        return Ok(ValidatedUrl {
            url,
            host,
            port,
            resolved: vec![SocketAddr::new(ip, port)],
        });
    }

    let addrs = resolver.resolve(&host, port)?;
    if addrs.is_empty() {
        return Err(WebError::ResolveFailed {
            host,
            message: "host resolved to no addresses".to_string(),
        });
    }

    if !is_allowed {
        for addr in &addrs {
            if !is_public_ip(addr.ip()) {
                return Err(WebError::BlockedAddress {
                    host,
                    reason: format!(
                        "resolved to {} ({})",
                        addr.ip(),
                        describe_blocked_ip(addr.ip())
                    ),
                });
            }
        }
    }

    Ok(ValidatedUrl {
        url,
        host,
        port,
        resolved: addrs,
    })
}

/// A public page candidate for a repeat-read permission. Does no DNS lookup.
/// The actual reader still checks resolved addresses on each request and redirect.
pub fn public_page_candidate(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw.trim()) else { return false };
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.host() {
        Some(Host::Domain(host)) => {
            let name = host.trim_end_matches('.');
            name.contains('.') && ![".local", ".localhost", ".internal", ".home.arpa"].iter().any(|suffix| name.ends_with(suffix))
        }
        Some(Host::Ipv4(ip)) => is_public_ipv4(ip),
        Some(Host::Ipv6(ip)) => is_public_ipv6(ip),
        None => false,
    }
}

/// The port of a web address that can only be this computer: `localhost`, or a number that never
/// leaves it. Any other name could lead elsewhere the next time somebody looks it up.
pub fn port_on_this_computer(raw_url: &str) -> Option<u16> {
    let url = Url::parse(raw_url.trim()).ok()?;
    let here = match url.host()? {
        Host::Domain(name) => name == "localhost",
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
    };
    let plain = matches!(url.scheme(), "http" | "https") && url.username().is_empty() && url.password().is_none();
    (here && plain).then(|| url.port_or_known_default()).flatten()
}

/// The file of a `file:` address, and what stands behind its name there, such as `?page=2#top`.
pub fn file_in_address(raw_url: &str) -> Option<(PathBuf, String)> {
    let url = Url::parse(raw_url.trim()).ok()?;
    let file = (url.scheme() == "file").then(|| url.to_file_path().ok()).flatten()?;
    Some((file, url[Position::AfterPath..].to_string()))
}

/// Validate that a user-configured service base URL uses `http` or `https` and has a host.
pub fn validate_service_url(raw_url: &str) -> Result<Url, WebError> {
    let url = Url::parse(raw_url.trim()).map_err(|e| WebError::InvalidUrl(e.to_string()))?;
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(WebError::UnsupportedScheme(scheme.to_string()));
    }
    if url.host_str().is_none() {
        return Err(WebError::InvalidUrl(
            "service address is missing a host".to_string(),
        ));
    }
    Ok(url)
}

/// Stands for every name. No setting can say it: a name has no such letter.
pub(crate) const ANY: &str = "\0any";

/// Return `true` if `host` matches an entry in `allowed_hosts` (case-insensitive,
/// ignoring a trailing dot or IPv6 brackets).
pub fn is_host_allowed(host: &str, allowed_hosts: &[String]) -> bool {
    let norm = normalize_host(host);
    allowed_hosts
        .iter()
        .any(|entry| entry == ANY || normalize_host(entry) == norm)
}

fn normalize_host(host: &str) -> String {
    strip_brackets(host.trim())
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn strip_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
}

/// Return `true` only if `ip` is a globally routable public IP address.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => is_public_ipv6(v6),
    }
}

/// Return `true` only if `ip` is a globally routable public IPv4 address.
pub fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _d] = ip.octets();
    // 0.0.0.0/8 ("this network" / unspecified)
    if a == 0 {
        return false;
    }
    // 10.0.0.0/8 (RFC 1918 private)
    if a == 10 {
        return false;
    }
    // 100.64.0.0/10 (RFC 6598 shared address space / CGNAT)
    if a == 100 && (64..=127).contains(&b) {
        return false;
    }
    // 127.0.0.0/8 (loopback)
    if a == 127 {
        return false;
    }
    // 169.254.0.0/16 (link-local, including cloud metadata 169.254.169.254)
    if a == 169 && b == 254 {
        return false;
    }
    // 172.16.0.0/12 (RFC 1918 private)
    if a == 172 && (16..=31).contains(&b) {
        return false;
    }
    // 192.0.0.0/24 (IETF protocol assignments)
    if a == 192 && b == 0 && c == 0 {
        return false;
    }
    // 192.0.2.0/24 (TEST-NET-1 documentation)
    if a == 192 && b == 0 && c == 2 {
        return false;
    }
    // 192.168.0.0/16 (RFC 1918 private)
    if a == 192 && b == 168 {
        return false;
    }
    // 198.18.0.0/15 (benchmarking)
    if a == 198 && (b == 18 || b == 19) {
        return false;
    }
    // 198.51.100.0/24 (TEST-NET-2 documentation)
    if a == 198 && b == 51 && c == 100 {
        return false;
    }
    // 203.0.113.0/24 (TEST-NET-3 documentation)
    if a == 203 && b == 0 && c == 113 {
        return false;
    }
    // 224.0.0.0/4 (multicast) and 240.0.0.0/4 (reserved + 255.255.255.255 broadcast)
    if a >= 224 {
        return false;
    }
    true
}

/// Return `true` only if `ip` is a globally routable public IPv6 address.
pub fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    let segs = ip.segments();

    // IPv4-mapped IPv6 (::ffff:0:0/96): delegate to IPv4 check.
    if segs[0..5] == [0, 0, 0, 0, 0] && segs[5] == 0xffff {
        let v4 = Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            (segs[6] & 0xff) as u8,
            (segs[7] >> 8) as u8,
            (segs[7] & 0xff) as u8,
        );
        return is_public_ipv4(v4);
    }

    // Well-known NAT64 prefix (64:ff9b::/96): delegate to embedded IPv4 check.
    if segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2..6] == [0, 0, 0, 0] {
        let v4 = Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            (segs[6] & 0xff) as u8,
            (segs[7] >> 8) as u8,
            (segs[7] & 0xff) as u8,
        );
        return is_public_ipv4(v4);
    }

    // Only Global Unicast (2000::/3) is publicly routable; this automatically rejects
    // ::, ::1, fc00::/7 (ULA), fe80::/10 (link-local), fec0::/10, ff00::/8 (multicast),
    // 100::/64 (discard), 64:ff9b:1::/48 (local NAT64), and IPv4-compatible ::/96.
    if (segs[0] & 0xe000) != 0x2000 {
        return false;
    }

    // Documentation prefix 2001:db8::/32
    if segs[0] == 0x2001 && segs[1] == 0x0db8 {
        return false;
    }

    // Benchmarking prefix 2001:2::/48
    if segs[0] == 0x2001 && segs[1] == 0x0002 && segs[2] == 0x0000 {
        return false;
    }

    true
}

fn describe_blocked_ip(ip: IpAddr) -> &'static str {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_loopback() {
                "loopback address is not allowed"
            } else if v4.is_private() {
                "private network address is not allowed"
            } else if v4.is_link_local() {
                "link-local address is not allowed"
            } else if v4.is_unspecified() {
                "unspecified address is not allowed"
            } else if v4.is_multicast() {
                "multicast address is not allowed"
            } else if v4.is_broadcast() {
                "broadcast address is not allowed"
            } else {
                "non-public address is not allowed"
            }
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() {
                "loopback address is not allowed"
            } else if v6.is_unspecified() {
                "unspecified address is not allowed"
            } else if v6.is_multicast() {
                "multicast address is not allowed"
            } else {
                let segs = v6.segments();
                if (segs[0] & 0xfe00) == 0xfc00 {
                    "private network address is not allowed"
                } else if (segs[0] & 0xffc0) == 0xfe80 {
                    "link-local address is not allowed"
                } else {
                    "non-public address is not allowed"
                }
            }
        }
    }
}
