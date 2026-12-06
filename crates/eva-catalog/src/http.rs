//! HTTP transport trait, `ureq` implementation, and redacted hub token type.

use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;
use std::time::Duration;

use url::{Host, Url};

/// Default connect timeout for hub HTTP requests (matches reference `timeout=(10, ...)`).
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Default maximum redirect hops followed manually by [`UreqHttpClient`].
pub const DEFAULT_MAX_REDIRECTS: usize = 10;

/// Bearer token for authenticating against a model hub.
///
/// The secret value is never printed in `Debug` output, never implements `Display` or
/// `Serialize`, and is stripped automatically when a request is redirected to another host.
#[derive(Clone, PartialEq, Eq)]
pub struct HubToken(String);

impl HubToken {
    /// Wrap a caller-supplied hub token.
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    /// Returns `true` when the token is empty or whitespace-only.
    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }

    pub(crate) fn authorization_header(&self) -> Option<(String, String)> {
        let trimmed = self.0.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(("Authorization".to_string(), format!("Bearer {trimmed}")))
        }
    }
}

impl fmt::Debug for HubToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HubToken(\"[REDACTED]\")")
    }
}

/// Streaming HTTP response returned by [`HttpClient::get`].
pub struct HttpStream {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Box<dyn Read + Send>,
}

impl HttpStream {
    /// Look up a response header by ASCII case-insensitive name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(String::as_str)
    }
}

/// Transport-layer error returned by [`HttpClient::get`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    /// A non-loopback URL used plain `http://` or an unsupported scheme.
    InsecureUrl { detail: String },
    /// Redirect chain exceeded the configured hop limit.
    TooManyRedirects { limit: usize },
    /// Redirect response had a missing or unparseable `Location` header.
    InvalidRedirect { detail: String },
    /// Network, DNS, TLS, or timeout failure.
    Transport { message: String },
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InsecureUrl { detail } => write!(f, "Refused insecure URL: {detail}."),
            Self::TooManyRedirects { limit } => {
                write!(f, "Too many HTTP redirects (limit {limit}).")
            }
            Self::InvalidRedirect { detail } => write!(f, "Invalid HTTP redirect: {detail}."),
            Self::Transport { message } => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for HttpError {}

/// Small HTTP client trait so download and hub-revision code can be tested with fakes or
/// loopback servers without touching real hosts.
pub trait HttpClient: Send + Sync {
    /// Issue a streaming HTTP `GET` request with the given headers and read timeout.
    fn get(
        &self,
        url: &str,
        headers: &[(String, String)],
        timeout: Duration,
    ) -> Result<HttpStream, HttpError>;
}

/// Production [`HttpClient`] backed by `ureq` 2.12.
///
/// Enforces HTTPS for every non-loopback host, handles redirects manually up to
/// `max_redirects`, and strips `Authorization` whenever a redirect crosses to a different
/// `(scheme, host, port)`.
#[derive(Debug, Clone)]
pub struct UreqHttpClient {
    connect_timeout: Duration,
    max_redirects: usize,
}

impl Default for UreqHttpClient {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqHttpClient {
    /// Create a client with the default 10-second connect timeout and 10-hop redirect limit.
    pub fn new() -> Self {
        Self {
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            max_redirects: DEFAULT_MAX_REDIRECTS,
        }
    }

    /// Override the TCP connect timeout.
    pub fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Override the maximum number of redirect hops to follow.
    pub fn with_max_redirects(mut self, max_redirects: usize) -> Self {
        self.max_redirects = max_redirects;
        self
    }
}

pub(crate) fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

pub(crate) fn validate_url(raw: &str) -> Result<Url, HttpError> {
    let parsed = Url::parse(raw).map_err(|err| HttpError::InsecureUrl {
        detail: format!("could not parse URL: {err}"),
    })?;
    match parsed.scheme() {
        "https" => Ok(parsed),
        "http" if is_loopback_host(&parsed) => Ok(parsed),
        "http" => Err(HttpError::InsecureUrl {
            detail: "HTTPS is required for non-loopback hosts".to_string(),
        }),
        scheme => Err(HttpError::InsecureUrl {
            detail: format!("unsupported URL scheme '{scheme}'"),
        }),
    }
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host() == b.host()
        && a.port_or_known_default() == b.port_or_known_default()
}

fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

impl HttpClient for UreqHttpClient {
    fn get(
        &self,
        url: &str,
        headers: &[(String, String)],
        timeout: Duration,
    ) -> Result<HttpStream, HttpError> {
        let origin = validate_url(url)?;
        let mut current = origin.clone();

        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(self.connect_timeout)
            .timeout_read(timeout)
            .build();

        for hop in 0..=self.max_redirects {
            let mut request = agent.get(current.as_str());
            let allow_auth = same_origin(&origin, &current);
            for (name, value) in headers {
                if !allow_auth && name.eq_ignore_ascii_case("authorization") {
                    continue;
                }
                request = request.set(name, value);
            }

            let response = match request.call() {
                Ok(resp) => resp,
                Err(ureq::Error::Status(_, resp)) => resp,
                Err(ureq::Error::Transport(err)) => {
                    return Err(HttpError::Transport {
                        message: err.to_string(),
                    });
                }
            };

            let status = response.status();
            if is_redirect_status(status) {
                if hop == self.max_redirects {
                    return Err(HttpError::TooManyRedirects {
                        limit: self.max_redirects,
                    });
                }
                let location = response
                    .header("location")
                    .ok_or_else(|| HttpError::InvalidRedirect {
                        detail: format!("HTTP {status} response missing Location header"),
                    })?;
                let next = current
                    .join(location)
                    .map_err(|err| HttpError::InvalidRedirect {
                        detail: format!("invalid redirect target: {err}"),
                    })?;
                current = validate_url(next.as_str())?;
                continue;
            }

            let mut map = BTreeMap::new();
            for name in response.headers_names() {
                if let Some(value) = response.header(&name) {
                    map.insert(name.to_ascii_lowercase(), value.to_string());
                }
            }
            return Ok(HttpStream {
                status,
                headers: map,
                body: Box::new(response.into_reader()),
            });
        }

        Err(HttpError::TooManyRedirects {
            limit: self.max_redirects,
        })
    }
}
