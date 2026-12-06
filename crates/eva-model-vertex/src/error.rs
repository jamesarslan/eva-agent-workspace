//! Error types and secret-scrubbing helpers for the Vertex AI model client.

use std::fmt;

use eva_harness::HarnessError;

use crate::auth::TokenError;

/// Plain-language message returned when the user's Google sign-in has expired or is missing.
pub const REAUTH_MESSAGE: &str =
    "Google's sign-in on this computer has expired. Run: gcloud auth application-default login";

/// Plain-language message returned when Google's `gcloud` CLI is not installed or not on PATH.
pub const GCLOUD_MISSING_MESSAGE: &str = "Google's `gcloud` tool was not found on PATH. Install the Google Cloud CLI from https://cloud.google.com/sdk/docs/install and run: gcloud auth application-default login";

/// Plain-language message returned when a Vertex reply ends at the output limit with no text.
pub const THINKING_EXHAUSTED_MESSAGE: &str = "the model used its whole allowance thinking";

/// Plain-language message returned when a Vertex reply has neither text nor tool calls.
pub const EMPTY_REPLY_MESSAGE: &str =
    "The model returned nothing. Try again, or choose another lane.";

/// Errors returned by [`crate::VertexClient`].
#[derive(Debug)]
pub enum VertexError {
    /// Invalid client configuration (e.g. missing project/model or non-HTTPS remote URL).
    Config(String),
    /// Google's `gcloud` command-line tool is not installed or not on PATH.
    GcloudMissing,
    /// The user's Google sign-in has expired or is missing.
    AuthExpired,
    /// Failure obtaining an access token from the configured [`crate::TokenSource`].
    Token(TokenError),
    /// Non-2xx HTTP status returned by Vertex AI (excluding 401, which maps to `AuthExpired`).
    Http { status: u16, body: String },
    /// Transient network or connection failure before any output arrived (safe to retry).
    TransportTransient(String),
    /// Network, TLS, redirect, or non-retryable transport failure talking to Vertex AI.
    Transport(String),
    /// Malformed SSE or JSON payload from Vertex AI.
    Stream(String),
    /// The model hit the output limit without producing any visible answer even after retrying.
    ThinkingExhausted,
    /// The model returned no text and no tool calls even after asking once more.
    EmptyReply,
    /// A stop request was received while the reply was streaming.
    Cancelled,
}

impl VertexError {
    /// Returns `true` when the failure means the user must sign in again with Google's tool.
    pub fn is_reauth_required(&self) -> bool {
        match self {
            VertexError::AuthExpired => true,
            VertexError::Token(err) => err.is_reauth_required(),
            _ => false,
        }
    }

    /// Returns `true` for any sign-in / `gcloud` setup problem (expired login or missing `gcloud`).
    pub fn is_auth_error(&self) -> bool {
        matches!(self, VertexError::AuthExpired | VertexError::GcloudMissing)
            || self.is_reauth_required()
    }
}

impl fmt::Display for VertexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VertexError::Config(msg) => f.write_str(msg),
            VertexError::GcloudMissing => f.write_str(GCLOUD_MISSING_MESSAGE),
            VertexError::AuthExpired => f.write_str(REAUTH_MESSAGE),
            VertexError::Token(err) => write!(f, "{err}"),
            VertexError::Http { status, body } => {
                let snippet: String = body.chars().take(400).collect();
                write!(f, "Vertex AI returned HTTP {status}: {snippet}")
            }
            VertexError::TransportTransient(msg) | VertexError::Transport(msg) => {
                write!(f, "failed to reach Vertex AI: {msg}")
            }
            VertexError::Stream(msg) => write!(f, "invalid Vertex AI stream response: {msg}"),
            VertexError::ThinkingExhausted => f.write_str(THINKING_EXHAUSTED_MESSAGE),
            VertexError::EmptyReply => f.write_str(EMPTY_REPLY_MESSAGE),
            VertexError::Cancelled => f.write_str("request cancelled while streaming response"),
        }
    }
}

impl std::error::Error for VertexError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            VertexError::Token(err) => Some(err),
            _ => None,
        }
    }
}

impl From<TokenError> for VertexError {
    fn from(err: TokenError) -> Self {
        match err {
            TokenError::AuthExpired => VertexError::AuthExpired,
            TokenError::CommandNotFound(_) => VertexError::GcloudMissing,
            other => VertexError::Token(other),
        }
    }
}

impl From<VertexError> for HarnessError {
    fn from(err: VertexError) -> Self {
        match err {
            VertexError::Http { status, body } => HarnessError::ModelHttp { status, body },
            VertexError::TransportTransient(msg) => HarnessError::ModelTransient {
                message: format!("failed to reach Vertex AI: {msg}"),
            },
            VertexError::AuthExpired => HarnessError::Model(REAUTH_MESSAGE.to_string()),
            VertexError::GcloudMissing => HarnessError::Model(GCLOUD_MISSING_MESSAGE.to_string()),
            VertexError::ThinkingExhausted => {
                HarnessError::Model(THINKING_EXHAUSTED_MESSAGE.to_string())
            }
            VertexError::EmptyReply => HarnessError::Model(EMPTY_REPLY_MESSAGE.to_string()),
            other => HarnessError::Model(other.to_string()),
        }
    }
}

/// Returns `true` if a [`HarnessError`] produced by [`crate::VertexClient`] indicates that
/// the user's Google sign-in has expired and needs re-authentication.
pub fn is_reauth_error(err: &HarnessError) -> bool {
    match err {
        HarnessError::Model(msg) => msg == REAUTH_MESSAGE || msg.contains(REAUTH_MESSAGE),
        _ => false,
    }
}

/// Returns `true` if a [`HarnessError`] produced by [`crate::VertexClient`] indicates that
/// Google's `gcloud` CLI is not installed or not on `PATH`.
pub fn is_gcloud_missing_error(err: &HarnessError) -> bool {
    match err {
        HarnessError::Model(msg) => {
            msg == GCLOUD_MISSING_MESSAGE || msg.contains(GCLOUD_MISSING_MESSAGE)
        }
        _ => false,
    }
}

/// Returns `true` if a [`HarnessError`] is any Vertex AI sign-in problem (missing `gcloud`
/// or expired login).
pub fn is_auth_error(err: &HarnessError) -> bool {
    is_reauth_error(err) || is_gcloud_missing_error(err)
}

/// Remove any occurrence of a secret token from text before placing it in an error message.
pub(crate) fn scrub_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() || !text.contains(secret) {
        return text.to_string();
    }
    text.replace(secret, "[REDACTED]")
}
