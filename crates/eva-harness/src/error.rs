//! Error types for the Eva agent harness.

use std::fmt;

/// Errors returned by harness components.
#[derive(Debug)]
pub enum HarnessError {
    /// Underlying filesystem or I/O failure.
    Io(std::io::Error),
    /// Failure communicating with or decoding a model response.
    Model(String),
    /// A passing model transport failure before any reply arrived (safe to retry).
    ModelTransient { message: String },
    /// A reply that began and broke off. Nothing of it was used, so a turn may ask again, but a
    /// client must not: a person may have seen its first words.
    ModelCut(String),
    /// Non-2xx HTTP response returned by a model server.
    ModelHttp { status: u16, body: String },
    /// The account behind the model cannot answer now, and asking again does not help. The text is
    /// Eva's own, for the person: what is wrong, and then what to do.
    ModelAccount(String),
    /// Failure reading or writing a session record.
    Session(String),
    /// Path or workspace confinement violation.
    Workspace(String),
    /// JSON serialization or deserialization failure.
    Json(serde_json::Error),
}

impl HarnessError {
    /// Returns true if this error is a passing failure that can be retried before output arrives.
    pub fn is_retryable(&self) -> bool {
        match self {
            HarnessError::ModelTransient { .. } => true,
            // 520 to 524: a gateway in front of the service did not reach it.
            HarnessError::ModelHttp { status, .. } => matches!(status, 408 | 429 | 500 | 502 | 503 | 504 | 520..=524 | 529),
            _ => false,
        }
    }
}

/// What a server said about an error. A gateway sends a whole web page, which says nothing here.
pub fn without_page(body: &str) -> &str {
    let start: String = body.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}').chars().take(300).collect();
    let start = start.to_ascii_lowercase();
    // A comment or a line about XML can stand before the page.
    if start.starts_with('<') && ["<!doctype html", "<html"].iter().any(|page| start.contains(page)) {
        "It sent a web page in place of an answer. Such a page often comes from a gateway in between."
    } else {
        body
    }
}

impl fmt::Display for HarnessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HarnessError::Io(e) => write!(f, "I/O error: {e}"),
            HarnessError::Model(msg) | HarnessError::ModelCut(msg) | HarnessError::ModelAccount(msg) => write!(f, "model error: {msg}"),
            HarnessError::ModelTransient { message } => write!(f, "model error: {message}"),
            HarnessError::ModelHttp { status, body } => {
                let snippet: String = without_page(body).chars().take(400).collect();
                write!(f, "model error: model server returned HTTP {status}: {snippet}")
            }
            HarnessError::Session(msg) => write!(f, "session error: {msg}"),
            HarnessError::Workspace(msg) => write!(f, "workspace error: {msg}"),
            HarnessError::Json(e) => write!(f, "JSON error: {e}"),
        }
    }
}

impl std::error::Error for HarnessError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            HarnessError::Io(e) => Some(e),
            HarnessError::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for HarnessError {
    fn from(err: std::io::Error) -> Self {
        HarnessError::Io(err)
    }
}

impl From<serde_json::Error> for HarnessError {
    fn from(err: serde_json::Error) -> Self {
        HarnessError::Json(err)
    }
}
