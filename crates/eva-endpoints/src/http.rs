//! Bounded HTTP transport using `ureq` 2.12 with injectable trait for tests.

use std::collections::BTreeMap;
use std::io::Read;
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use crate::address::{is_loopback, parse_url};
use crate::proxy::Proxy;

/// Maximum response body size read from any endpoint (2 MiB).
pub const MAX_BODY_BYTES: usize = 2_097_152;

/// HTTP response returned by a [`Transport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// HTTP status code, or `0` if the request failed, timed out, or was refused.
    pub status: u16,
    /// Response headers with lowercased names.
    pub headers: BTreeMap<String, String>,
    /// Response body bytes (capped at [`MAX_BODY_BYTES`]).
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn empty() -> Self {
        Self {
            status: 0,
            headers: BTreeMap::new(),
            body: Vec::new(),
        }
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
            .unwrap_or("")
    }
}

/// Injectable network boundary for HTTP requests and loopback TCP port checks.
pub trait Transport: Send + Sync {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &BTreeMap<String, String>,
        body: Option<&[u8]>,
        timeout: Duration,
    ) -> HttpResponse;

    fn is_listening(&self, port: u16, timeout: Duration) -> bool;
}

/// Default `ureq` 2.12 transport enforcing loopback-only plain HTTP, zero redirects,
/// short timeouts, and a 2 MiB + wall-clock deadline cap on response bodies.
#[derive(Debug, Default, Clone, Copy)]
pub struct UreqTransport;

fn read_bounded(resp: ureq::Response, deadline: Instant) -> HttpResponse {
    let status = resp.status();
    let mut headers = BTreeMap::new();
    for name in resp.headers_names() {
        if let Some(val) = resp.header(&name) {
            headers.insert(name.to_ascii_lowercase(), val.to_string());
        }
    }

    let mut reader = resp.into_reader();
    let mut out = Vec::new();
    let mut chunk = [0u8; 65536];

    while out.len() < MAX_BODY_BYTES {
        if Instant::now() > deadline {
            return HttpResponse::empty();
        }
        let remaining = MAX_BODY_BYTES - out.len();
        let to_read = remaining.min(chunk.len());
        match reader.read(&mut chunk[..to_read]) {
            Ok(0) => break,
            Ok(n) => {
                if Instant::now() > deadline {
                    return HttpResponse::empty();
                }
                out.extend_from_slice(&chunk[..n]);
            }
            Err(_) => return HttpResponse::empty(),
        }
    }

    out.truncate(MAX_BODY_BYTES);
    HttpResponse {
        status,
        headers,
        body: out,
    }
}

// A peer may close without reading a protocol probe. On macOS ureq 2
// can panic while resetting the socket timeout on an already buffered
// response, before returning it to us. Only contain the library call.
fn probe_response(
    send: impl FnOnce() -> Result<ureq::Response, ureq::Error>,
    deadline: Instant,
) -> HttpResponse {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(send)) {
        Ok(Ok(resp) | Err(ureq::Error::Status(_, resp))) => read_bounded(resp, deadline),
        Ok(Err(ureq::Error::Transport(_))) | Err(_) => HttpResponse::empty(),
    }
}

impl Transport for UreqTransport {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &BTreeMap<String, String>,
        body: Option<&[u8]>,
        timeout: Duration,
    ) -> HttpResponse {
        // Eva asks a list of models for more rows in this way. No other address has a query.
        let plain = url.split_once('?').map_or(url, |(list, _)| if list.ends_with("/models") { list } else { url });
        let Some(parsed) = parse_url(plain) else {
            return HttpResponse::empty();
        };
        let allowed = match parsed.scheme.as_str() {
            "http" => is_loopback(&parsed.host),
            "https" => true,
            _ => false,
        };
        if !allowed {
            return HttpResponse::empty();
        }

        let deadline = Instant::now() + timeout;
        let mut agent = ureq::AgentBuilder::new()
            .user_agent(concat!("Eva/", env!("CARGO_PKG_VERSION")))
            .redirects(0)
            .timeout_connect(timeout)
            .timeout_read(timeout)
            .timeout_write(timeout);
        if let Some(proxy) = Proxy::from_env().filter(|proxy| proxy.is_for(url)) {
            agent = agent.proxy(proxy.server);
        }
        let agent = agent.build();

        let mut req = agent.request(method, url);
        for (name, value) in headers {
            req = req.set(name, value);
        }

        probe_response(
            || match body {
                Some(bytes) => req.send_bytes(bytes),
                None => req.call(),
            },
            deadline,
        )
    }

    fn is_listening(&self, port: u16, timeout: Duration) -> bool {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        TcpStream::connect_timeout(&addr, timeout).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_while_buffering_a_probe_counts_as_no_response() {
        let reply = probe_response(|| panic!("socket closed during response setup"), Instant::now());
        assert_eq!(reply, HttpResponse::empty());
    }
}
