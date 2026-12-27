//! Error types and secret-scrubbing helpers for `eva-mcp`.

use std::fmt;
use std::time::Duration;

use crate::last_words::Ended;

/// Errors returned while configuring, connecting to, or calling an MCP plugin server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpError {
    /// Plugin configuration is missing required fields or has an invalid identifier.
    InvalidConfig(String),
    /// An HTTP plugin URL uses a disallowed scheme or non-loopback plain HTTP.
    InsecureUrl(String),
    /// Underlying subprocess or HTTP transport failure.
    Transport(String),
    /// The program of a local plugin ended before it answered.
    Ended(Ended),
    /// The server answered 401: it wants a sign-in or another key. `challenge` is its
    /// `WWW-Authenticate` header, which says where a person can sign in.
    SignInNeeded { operation: String, challenge: String },
    /// An MCP operation exceeded its configured timeout.
    Timeout {
        operation: String,
        timeout: Duration,
    },
    /// An MCP operation was cancelled before it completed.
    Cancelled { operation: String },
    /// The server returned malformed JSON-RPC or an unsupported protocol response.
    Protocol(String),
    /// The server returned a JSON-RPC error object.
    Rpc { code: i64, message: String },
    /// A tool's input schema exceeds the configured byte limit.
    SchemaTooLarge {
        tool: String,
        size_bytes: usize,
        max_bytes: usize,
    },
    /// The requested plugin identifier is not registered.
    PluginNotFound(String),
    /// The client has already been shut down.
    Closed,
}

impl fmt::Display for McpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "invalid plugin configuration: {msg}"),
            Self::InsecureUrl(msg) => write!(f, "insecure plugin URL: {msg}"),
            Self::Transport(msg) => write!(f, "plugin transport error: {msg}"),
            Self::Ended(ended) => f.write_str(&ended.text("this app")),
            Self::SignInNeeded { operation, .. } => {
                write!(f, "plugin transport error: HTTP 401 during {operation}: the server wants a sign-in or another key")
            }
            Self::Timeout { operation, timeout } => write!(
                f,
                "plugin timed out during {operation} after {}ms",
                timeout.as_millis()
            ),
            Self::Cancelled { operation } => {
                write!(f, "plugin call was cancelled during {operation}")
            }
            Self::Protocol(msg) => write!(f, "plugin protocol error: {msg}"),
            Self::Rpc { code, message } => {
                write!(f, "plugin returned error ({code}): {message}")
            }
            Self::SchemaTooLarge {
                tool,
                size_bytes,
                max_bytes,
            } => write!(
                f,
                "tool '{tool}' input schema is too large ({size_bytes} bytes, limit {max_bytes} bytes)"
            ),
            Self::PluginNotFound(id) => write!(f, "unknown plugin '{id}'"),
            Self::Closed => write!(f, "plugin connection is closed"),
        }
    }
}

impl std::error::Error for McpError {}

impl McpError {
    /// The same words, with the name of the app where they speak of its program.
    pub fn about(&self, app: &str) -> String {
        match self {
            Self::Ended(ended) => ended.text(app),
            other => other.to_string(),
        }
    }
}

/// Replace every occurrence of any configured secret value with `[redacted]`.
pub(crate) fn scrub_secrets(text: &str, secrets: &[String]) -> String {
    let mut cleaned = text.to_string();
    for secret in secrets {
        if !secret.is_empty() && cleaned.contains(secret.as_str()) {
            cleaned = cleaned.replace(secret.as_str(), "[redacted]");
        }
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_secrets_replaces_every_occurrence() {
        let secrets = vec!["demo-secret-123".to_string(), "".to_string()];
        let input = "header=demo-secret-123 failed with demo-secret-123";
        assert_eq!(
            scrub_secrets(input, &secrets),
            "header=[redacted] failed with [redacted]"
        );
    }
}
