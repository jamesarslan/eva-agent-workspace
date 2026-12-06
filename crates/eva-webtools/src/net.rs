//! Injectable network traits (`HostResolver`, `HttpTransport`), `ureq` implementation,
//! and safe redirect-following helper.

use std::io::Read;
use std::net::{SocketAddr, ToSocketAddrs};
use std::time::Duration;

use crate::error::WebError;
use crate::safety::validate_url;

/// Resolves a hostname and port to socket addresses.
///
/// Tests inject a fake resolver so DNS-based SSRF checks run without touching the network.
pub trait HostResolver: Send + Sync {
    fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, WebError>;
}

/// System DNS resolver backed by `std::net::ToSocketAddrs`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemResolver;

impl HostResolver for SystemResolver {
    fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, WebError> {
        let iter = (host, port)
            .to_socket_addrs()
            .map_err(|e| WebError::ResolveFailed {
                host: host.to_string(),
                message: e.to_string(),
            })?;
        Ok(iter.collect())
    }
}

/// HTTP method used by `HttpTransport`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
}

/// Outbound HTTP request passed to `HttpTransport`.
#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
    pub max_response_bytes: usize,
    /// Optional pre-validated socket addresses to connect to, preventing DNS rebinding.
    pub resolved_addrs: Option<Vec<SocketAddr>>,
}

/// Raw HTTP response returned by `HttpTransport` (single hop, no automatic redirects).
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Look up the first header value matching `name` (ASCII case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Decode the response body as UTF-8 (lossy if non-UTF-8 bytes appear).
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Minimal single-hop HTTP transport trait so tests can inject fakes.
pub trait HttpTransport: Send + Sync {
    fn send(&self, req: HttpRequest) -> Result<HttpResponse, WebError>;
}

/// Production HTTP transport backed by `ureq` with rustls TLS and zero automatic redirects.
#[derive(Debug, Default, Clone, Copy)]
pub struct UreqTransport;

struct PinnedResolver {
    addrs: Vec<SocketAddr>,
}

impl ureq::Resolver for PinnedResolver {
    fn resolve(&self, _netloc: &str) -> std::io::Result<Vec<SocketAddr>> {
        Ok(self.addrs.clone())
    }
}

impl HttpTransport for UreqTransport {
    fn send(&self, req: HttpRequest) -> Result<HttpResponse, WebError> {
        let mut builder = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(req.timeout);

        if let Some(addrs) = req.resolved_addrs {
            builder = builder.resolver(PinnedResolver { addrs });
        }

        let agent = builder.build();
        let mut ureq_req = match req.method {
            HttpMethod::Get => agent.get(&req.url),
            HttpMethod::Post => agent.post(&req.url),
        };

        for (k, v) in &req.headers {
            ureq_req = ureq_req.set(k, v);
        }

        let result = match req.body {
            Some(bytes) => ureq_req.send_bytes(&bytes),
            None => ureq_req.call(),
        };

        let response = match result {
            Ok(resp) => resp,
            Err(ureq::Error::Status(_code, resp)) => resp,
            Err(ureq::Error::Transport(t)) => {
                // Only surface the transport kind/message, never headers or credentials.
                let msg = sanitize_transport_error(&t);
                return Err(WebError::Transport(msg));
            }
        };

        let status = response.status();
        let mut headers = Vec::new();
        for name in response.headers_names() {
            for val in response.all(&name) {
                headers.push((name.clone(), val.to_string()));
            }
        }

        // Enforce response size cap while streaming.
        let limit = req.max_response_bytes;
        let mut body = Vec::new();
        let mut reader = response.into_reader().take((limit as u64).saturating_add(1));
        reader
            .read_to_end(&mut body)
            .map_err(|e| WebError::Transport(e.to_string()))?;

        if body.len() > limit {
            return Err(WebError::ResponseTooLarge { limit_bytes: limit });
        }

        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

fn sanitize_transport_error(t: &ureq::Transport) -> String {
    match t.message() {
        Some(m) if !m.is_empty() => format!("{}: {m}", t.kind()),
        _ => format!("{}", t.kind()),
    }
}

/// Response from a safe GET request after following redirects.
#[derive(Debug, Clone)]
pub struct FetchedResponse {
    pub final_url: String,
    pub response: HttpResponse,
}

/// Perform a safe GET request, validating the initial URL and every redirect hop
/// up to `max_redirects`.
pub fn fetch_with_redirects(
    initial_url: &str,
    allowed_hosts: &[String],
    max_redirects: usize,
    timeout: Duration,
    max_response_bytes: usize,
    user_agent: &str,
    resolver: &dyn HostResolver,
    transport: &dyn HttpTransport,
) -> Result<FetchedResponse, WebError> {
    let mut current = validate_url(initial_url, allowed_hosts, resolver)?;

    for hop in 0..=max_redirects {
        let req = HttpRequest {
            method: HttpMethod::Get,
            url: current.url.as_str().to_string(),
            headers: vec![
                ("User-Agent".to_string(), user_agent.to_string()),
                (
                    "Accept".to_string(),
                    "text/html, text/markdown, text/plain;q=0.9, */*;q=0.1".to_string(),
                ),
            ],
            body: None,
            timeout,
            max_response_bytes,
            resolved_addrs: Some(current.resolved.clone()),
        };

        let resp = transport.send(req)?;
        if is_redirect_status(resp.status) {
            if hop == max_redirects {
                return Err(WebError::TooManyRedirects {
                    limit: max_redirects,
                });
            }
            let location = resp.header("location").ok_or_else(|| {
                WebError::InvalidRedirect(format!(
                    "HTTP {} response is missing a Location header",
                    resp.status
                ))
            })?;
            let next_url = current
                .url
                .join(location.trim())
                .map_err(|e| WebError::InvalidRedirect(e.to_string()))?;
            current = validate_url(next_url.as_str(), allowed_hosts, resolver)?;
            continue;
        }

        return Ok(FetchedResponse {
            final_url: current.url.into(),
            response: resp,
        });
    }

    Err(WebError::TooManyRedirects {
        limit: max_redirects,
    })
}

fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}
