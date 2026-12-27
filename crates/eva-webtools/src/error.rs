//! Error types for web reading and search operations.

use std::fmt;

/// Plain-language errors returned by web backends and safety checks.
///
/// Errors never include configured API keys or authorization headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebError {
    /// The supplied URL could not be parsed.
    InvalidUrl(String),
    /// The URL scheme is not `http` or `https`.
    UnsupportedScheme(String),
    /// The host resolved to a non-public address and is not on the allowlist.
    BlockedAddress { host: String, reason: String },
    /// DNS resolution failed or returned no addresses.
    ResolveFailed { host: String, message: String },
    /// Too many HTTP redirects were encountered.
    TooManyRedirects { limit: usize },
    /// A redirect response was missing or had an invalid `Location` header.
    InvalidRedirect(String),
    /// The remote server returned an HTTP error status.
    HttpStatus { status: u16, message: String },
    /// The response body exceeded the configured size limit.
    ResponseTooLarge { limit_bytes: usize },
    /// A network or transport failure occurred.
    Transport(String),
    /// The remote service returned a response that could not be parsed.
    InvalidResponse(String),
    /// The backend reported a service-level error.
    ServiceError(String),
    /// A search source refuses for now: a limit or a robot check.
    Limited(String),
    /// No search source answered; what each of them said.
    NoSearchAnswer(String),
}

impl fmt::Display for WebError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(msg) => write!(f, "invalid web address: {msg}"),
            Self::UnsupportedScheme(scheme) => {
                write!(
                    f,
                    "unsupported address scheme '{scheme}'; only http and https are allowed"
                )
            }
            Self::BlockedAddress { host, reason } => {
                write!(f, "refused to connect to '{host}': {reason}")
            }
            Self::ResolveFailed { host, message } => {
                write!(f, "could not resolve host '{host}': {message}")
            }
            Self::TooManyRedirects { limit } => {
                write!(f, "too many redirects (limit is {limit})")
            }
            Self::InvalidRedirect(msg) => write!(f, "invalid redirect: {msg}"),
            Self::HttpStatus { status, message } => {
                if message.is_empty() {
                    write!(f, "remote server returned HTTP {status}")
                } else {
                    write!(f, "remote server returned HTTP {status}: {message}")
                }
            }
            Self::ResponseTooLarge { limit_bytes } => {
                write!(
                    f,
                    "response exceeded the maximum allowed size of {limit_bytes} bytes"
                )
            }
            Self::Transport(msg) => write!(f, "network request failed: {msg}"),
            Self::InvalidResponse(msg) => write!(f, "could not read service response: {msg}"),
            Self::ServiceError(msg) => write!(f, "web service returned an error: {msg}"),
            Self::Limited(why) => write!(f, "the search service {why}"),
            Self::NoSearchAnswer(tried) => write!(
                f,
                "No search service answered just now ({tried}). Read a page you know with read_page, or try again in a few minutes."
            ),
        }
    }
}

impl std::error::Error for WebError {}
