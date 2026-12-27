//! Address normalization, loopback validation, and API key header formatting.

use std::collections::BTreeMap;
use std::fmt;

/// Match the official API base, allowing one trailing slash. Other compatible services can
/// use the same model names without using OpenRouter routing or pricing.
pub fn is_canonical_openrouter(address: &str) -> bool {
    let address = address.trim();
    let address = address.strip_suffix('/').unwrap_or(address);
    let Some((origin, path)) = address.split_once("/api/") else { return false };
    origin.eq_ignore_ascii_case("https://openrouter.ai") && path == "v1"
}

const TAILS: &[&str] = &[
    "/chat/completions",
    "/completions",
    "/responses",
    "/messages",
    "/models",
];

/// Error returned when an address, API key, or probe target is invalid or unreachable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointError(pub String);

impl EndpointError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl fmt::Display for EndpointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EndpointError {}

/// Parsed components of an HTTP/HTTPS URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedUrl {
    pub scheme: String,
    pub host: String,
    pub netloc: String,
    pub port: Option<u16>,
    pub path: String,
}

impl ParsedUrl {
    pub(crate) fn origin(&self) -> String {
        format!("{}://{}", self.scheme, self.netloc)
    }
}

/// Returns true if `host` refers to this computer (`localhost`, `127.0.0.1`, or `::1`).
pub fn is_loopback(host: &str) -> bool {
    let trimmed = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(host);
    matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "::1"
    )
}

fn is_valid_host(host: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    // IPv6/IPv4 literal or hex/colon/dot characters: [0-9A-Fa-f:.]+
    if host
        .bytes()
        .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
    {
        return true;
    }
    // Hostname: [A-Za-z0-9]([A-Za-z0-9.-]{0,251}[A-Za-z0-9])?
    let bytes = host.as_bytes();
    if bytes.len() > 253 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'.' || *b == b'-')
}

fn is_valid_path(path: &str) -> bool {
    if path.is_empty() {
        return true;
    }
    if !path.starts_with('/') {
        return false;
    }
    for segment in path[1..].split('/') {
        if segment.is_empty() {
            return false;
        }
        if !segment.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-')
        }) {
            return false;
        }
    }
    true
}

fn split_authority(authority: &str) -> Result<(String, Option<u16>), EndpointError> {
    if authority.contains('@') {
        return Err(EndpointError::new(
            "Use a plain API address such as http://127.0.0.1:1234/v1, with no user name, password, query string or special characters.",
        ));
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, after)) = rest.split_once(']') else {
            return Err(EndpointError::new(
                "Use a plain API address such as http://127.0.0.1:1234/v1, with no user name, password, query string or special characters.",
            ));
        };
        if after.is_empty() {
            return Ok((host.to_string(), None));
        }
        let Some(port_str) = after.strip_prefix(':') else {
            return Err(EndpointError::new(
                "Use a plain API address such as http://127.0.0.1:1234/v1, with no user name, password, query string or special characters.",
            ));
        };
        let port = parse_port(port_str)?;
        return Ok((host.to_string(), Some(port)));
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        // Distinguish bare IPv6 (multiple colons) from host:port
        if !host.contains(':') {
            let port = parse_port(port_str)?;
            return Ok((host.to_string(), Some(port)));
        }
    }
    Ok((authority.to_string(), None))
}

fn parse_port(port_str: &str) -> Result<u16, EndpointError> {
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(EndpointError::new(
            "The port in this address is not valid. Use a number from 1 to 65535, as in http://127.0.0.1:1234/v1.",
        ));
    }
    match port_str.parse::<u16>() {
        Ok(0) | Err(_) => Err(EndpointError::new(
            "The port in this address is not valid. Use a number from 1 to 65535, as in http://127.0.0.1:1234/v1.",
        )),
        Ok(p) => Ok(p),
    }
}

/// Parse an already-schemed URL for internal checks (returns `None` if malformed).
pub(crate) fn parse_url(url: &str) -> Option<ParsedUrl> {
    let (scheme_raw, rest) = url.split_once("://")?;
    let scheme = scheme_raw.to_ascii_lowercase();
    if rest.contains('?') || rest.contains('#') {
        return None;
    }
    let (netloc, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    let (host, port) = split_authority(netloc).ok()?;
    if !is_valid_host(&host) {
        return None;
    }
    Some(ParsedUrl {
        scheme,
        host,
        netloc: netloc.to_string(),
        port,
        path: path.to_string(),
    })
}

/// Normalise a user-typed server address and enforce loopback-only plain HTTP.
///
/// Matches `connections.normalise` + `connections.endpoint` for `"Attached endpoint"`:
/// - Missing scheme defaults to `http://` for loopback hosts and `https://` otherwise.
/// - Rejects credentials, query strings, fragments, invalid ports, and invalid characters.
/// - Strips a trailing OpenAI/Anthropic route suffix (`/chat/completions`, `/completions`,
///   `/responses`, `/messages`, `/models`).
/// - Rejects plain `http://` to any non-loopback host.
pub fn normalise_address(address: &str) -> Result<String, EndpointError> {
    let text = address.trim();
    if text.is_empty() {
        return Err(EndpointError::new(
            "Enter the server address, for example http://127.0.0.1:11434/v1.",
        ));
    }

    let with_scheme = if text.contains("://") {
        text.to_string()
    } else {
        let authority = text.split('/').next().unwrap_or("");
        let host = split_authority(authority)
            .map(|(h, _)| h)
            .unwrap_or_default();
        let prefix = if is_loopback(&host) {
            "http://"
        } else {
            "https://"
        };
        format!("{prefix}{text}")
    };

    let Some((scheme_raw, rest)) = with_scheme.split_once("://") else {
        return Err(EndpointError::new(
            "Use a plain API address such as http://127.0.0.1:1234/v1, with no user name, password, query string or special characters.",
        ));
    };
    let scheme = scheme_raw.to_ascii_lowercase();
    if rest.contains('?') || rest.contains('#') {
        return Err(EndpointError::new(
            "Use a plain API address such as http://127.0.0.1:1234/v1, with no user name, password, query string or special characters.",
        ));
    }
    let (netloc, raw_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    let (host, port) = split_authority(netloc)?;
    let mut path = raw_path.trim_end_matches('/').to_string();

    if !matches!(scheme.as_str(), "http" | "https")
        || port == Some(0)
        || !is_valid_host(&host)
        || !is_valid_path(&path)
    {
        return Err(EndpointError::new(
            "Use a plain API address such as http://127.0.0.1:1234/v1, with no user name, password, query string or special characters.",
        ));
    }

    for tail in TAILS {
        if let Some(stripped) = path.strip_suffix(tail) {
            path = stripped.to_string();
            break;
        }
    }

    if scheme == "http" && !is_loopback(&host) {
        return Err(EndpointError::new(
            "Plain HTTP is only allowed to this computer. Use an https:// address, or reach that computer through an SSH tunnel.",
        ));
    }

    Ok(format!("{scheme}://{netloc}{path}"))
}

/// Extract the `scheme://host[:port]` origin from a base URL.
pub(crate) fn root_of(base: &str) -> String {
    let mut parts = base.splitn(4, '/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(a), Some(b), Some(c)) => format!("{a}/{b}/{c}"),
        _ => base.to_string(),
    }
}

/// Build `Authorization` and `x-api-key` headers for a key, validating characters without echoing it.
pub fn auth_headers(key: &str) -> Result<BTreeMap<String, String>, EndpointError> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(BTreeMap::new());
    }
    if key.chars().any(|c| {
        let code = c as u32;
        code < 32 || code == 127 || code > 255
    }) {
        return Err(EndpointError::new(
            "This API key contains a line break or another character that cannot be sent. Paste the key again.",
        ));
    }
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".to_string(), format!("Bearer {key}"));
    headers.insert("x-api-key".to_string(), key.to_string());
    Ok(headers)
}
