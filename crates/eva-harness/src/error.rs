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
    /// Non-2xx HTTP response returned by a model server.
    ModelHttp { status: u16, body: String },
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
            HarnessError::ModelHttp { status, .. } => matches!(status, 429 | 502 | 503 | 504),
            _ => false,
        }
    }
}

impl fmt::Display for HarnessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HarnessError::Io(e) => write!(f, "I/O error: {e}"),
            HarnessError::Model(msg) => write!(f, "model error: {msg}"),
            HarnessError::ModelTransient { message } => write!(f, "model error: {message}"),
            HarnessError::ModelHttp { status, body } => {
                let snippet: String = body.chars().take(400).collect();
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
