//! The proxy of a network that lets nobody out any other way, as `HTTPS_PROXY` names it.

use std::net::IpAddr;

#[derive(Clone, Debug)]
pub struct Proxy {
    pub server: ureq::Proxy,
    /// Names from `NO_PROXY`, which are reached without it.
    not_for: String,
}

impl Proxy {
    pub fn from_env() -> Option<Self> {
        let set = |name: &&str| std::env::var(name).ok().map(|value| value.trim().to_string()).filter(|value| !value.is_empty());
        let server = ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"].iter().filter_map(set).find_map(|proxy| ureq::Proxy::new(proxy).ok())?;
        Some(Self { server, not_for: ["no_proxy", "NO_PROXY"].iter().find_map(set).unwrap_or_default() })
    }

    /// Whether this server is reached through the proxy. One without TLS never is.
    pub fn is_for(&self, url: &str) -> bool {
        url.get(..8).is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://")) && needs_proxy(url, &self.not_for)
    }
}

/// Whether a server with TLS is reached through the proxy. One on this computer never is. `not_for`
/// lists names, also of whole domains, and ranges of addresses such as `10.0.0.0/8`.
fn needs_proxy(url: &str, not_for: &str) -> bool {
    let host = url.split("://").nth(1).unwrap_or(url).split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit('@').next().unwrap_or_default().to_ascii_lowercase();
    let (name, port) = name_and_port(&host);
    let name = name.trim_end_matches('.');
    let ip = name.parse::<IpAddr>().ok();
    let is_here = name == "localhost" || name.ends_with(".localhost") || ip.is_some_and(|ip| ip.is_loopback());
    let is_left_out = |entry: &str| {
        let entry = entry.trim().to_ascii_lowercase();
        if let (Some(ip), Some((first, bits))) = (ip, entry.split_once('/')) {
            return is_in_range(ip, first, bits);
        }
        let (entry, its_port) = name_and_port(entry.trim_start_matches("*.").trim_start_matches('.'));
        its_port.is_none_or(|its| its == port.unwrap_or("443"))
            && (entry == "*" || entry == name || !entry.is_empty() && name.ends_with(&format!(".{entry}")))
    };
    !is_here && !not_for.split(',').any(is_left_out)
}

fn name_and_port(host: &str) -> (&str, Option<&str>) {
    if let Some(six) = host.strip_prefix('[') {
        let (name, rest) = six.split_once(']').unwrap_or((six, ""));
        return (name, rest.strip_prefix(':'));
    }
    match host.split_once(':') {
        Some((name, port)) if !port.contains(':') => (name, Some(port)),
        _ => (host, None),
    }
}

fn is_in_range(ip: IpAddr, first: &str, bits: &str) -> bool {
    let number = |ip| match ip {
        IpAddr::V4(ip) => (u128::from(u32::from(ip)), 32),
        IpAddr::V6(ip) => (u128::from(ip), 128u32),
    };
    let (Ok(first), Ok(bits)) = (first.parse().map(number), bits.parse::<u32>()) else { return false };
    let (ip, len) = number(ip);
    len == first.1 && bits <= len && (ip ^ first.0).checked_shr(len - bits).unwrap_or(0) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proxy_is_for_other_computers_only() {
        for (url, not_for, expected) in [
            ("https://example.com/v1", "", true),
            ("https://key@example.com:8443/v1", "example.org, other.com", true),
            ("https://notexample.com", "example.com", true),
            ("https://api.example.com/v1", "localhost,.Example.com", false),
            ("https://api.example.com/v1", "*.example.com", false),
            ("https://example.com:8443/v1", "example.com:8443", false),
            ("https://example.com", "*", false),
            ("https://localhost:8443/v1", "", false),
            ("https://127.0.0.2/v1", "", false),
            ("https://[::1]:8443/v1", "", false),
            ("https://localhost./v1", "", false),
            ("https://10.0.1.20:8443/v1", "localhost,10.0.0.0/8", false),
            ("https://10.0.1.20/v1", "10.0.1.0/28", true),
            ("https://10.0.1.20/v1", "0.0.0.0/0", false),
            ("https://10.0.1.20/v1", "fd00::/8", true),
            ("https://[fd00::1]:8443/v1", "fd00::/8", false),
            ("https://[fd00::1]:8443/v1", "[fd00::1]", false),
            ("https://[fd00::1]/v1", "fd00::1", false),
            ("https://api.example.com:8443/v1", ".example.com:8443", false),
            ("https://example.com/v1", "example.com:443", false),
            ("https://example.com/v1", "example.com:8443", true),
        ] {
            assert_eq!(needs_proxy(url, not_for), expected, "{url} {not_for}");
        }
    }

    #[test]
    fn a_server_without_tls_is_reached_directly() {
        let proxy = Proxy { server: ureq::Proxy::new("http://127.0.0.1:9").unwrap(), not_for: String::new() };
        assert!(proxy.is_for("HTTPS://example.com/v1"));
        assert!(!proxy.is_for("http://127.0.0.1:8080/v1") && !proxy.is_for("http://example.com/v1"));
    }
}
