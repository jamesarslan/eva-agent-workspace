//! Error types and secret-scrubbing helpers for the Vertex AI model client.

use std::fmt;

use eva_harness::HarnessError;
use eva_router::{GOOGLE_KEY_MISSING, GOOGLE_KEY_NOT_ALLOWED, GOOGLE_KEY_REFUSED, GOOGLE_MODEL_NOT_GIVEN};

use crate::auth::TokenError;

/// Plain-language message returned when the user's Google sign-in has expired or is missing.
pub const REAUTH_MESSAGE: &str =
    "Google's sign-in on this computer is missing or has expired. Run: gcloud auth application-default login";

/// Plain-language message returned when Google's `gcloud` CLI is not installed or not on PATH.
pub const GCLOUD_MISSING_MESSAGE: &str = "Google's `gcloud` tool was not found on PATH. Install the Google Cloud CLI from https://cloud.google.com/sdk/docs/install and run: gcloud auth application-default login";

/// Plain-language message for an API key with characters that no header can carry.
pub const KEY_UNUSABLE_MESSAGE: &str = "The API key of this model holds characters that cannot be sent. Copy it again from the Google Cloud console.";

const KEY_MESSAGES: [&str; 5] = [GOOGLE_KEY_REFUSED, GOOGLE_KEY_NOT_ALLOWED, GOOGLE_MODEL_NOT_GIVEN, GOOGLE_KEY_MISSING, KEY_UNUSABLE_MESSAGE];

/// Plain-language message returned when a Vertex reply ends at the output limit with no text.
pub const THINKING_EXHAUSTED_MESSAGE: &str = "the model used its whole allowance thinking";

/// Plain-language message returned when a Vertex reply has neither text nor tool calls.
pub const EMPTY_REPLY_MESSAGE: &str =
    "The model returned nothing. Try again, or choose another lane.";

/// Plain-language message returned when Google's safety filter stopped the reply.
pub const BLOCKED_MESSAGE: &str =
    "Google's safety filter stopped the answer, and asking once more did not help. Ask in other words, or choose another lane.";

/// Errors returned by [`crate::VertexClient`].
#[derive(Debug)]
pub enum VertexError {
    /// Invalid client configuration (e.g. missing project/model or non-HTTPS remote URL).
    Config(String),
    /// Google's `gcloud` command-line tool is not installed or not on PATH.
    GcloudMissing,
    /// The user's Google sign-in has expired or is missing.
    AuthExpired,
    /// The API key is missing or Google does not take it: what is wrong and what to do.
    Key(&'static str),
    /// Failure obtaining an access token from the configured [`crate::TokenSource`].
    Token(TokenError),
    /// Non-2xx HTTP status returned by Vertex AI (with a Google sign-in, 401 maps to `AuthExpired`).
    Http { status: u16, body: String },
    /// Transient network or connection failure before any output arrived (safe to retry).
    TransportTransient(String),
    /// The server was reached, and the connection broke before any output arrived (safe to retry).
    Dropped(String),
    /// The server was reached and sent nothing for too long: what it did, after its name.
    Silent { what: String, begun: bool },
    /// Network, TLS, redirect, or non-retryable transport failure talking to Vertex AI.
    Transport(String),
    /// The reply began and broke off.
    Cut(String),
    /// Malformed SSE or JSON payload from Vertex AI.
    Stream(String),
    /// The model hit the output limit without producing any visible answer even after retrying.
    ThinkingExhausted,
    /// The model returned no text and no tool calls even after asking once more.
    EmptyReply,
    /// Google's safety filter stopped the reply, and the one after it as well.
    Blocked,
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
        matches!(self, VertexError::AuthExpired | VertexError::GcloudMissing | VertexError::Key(_))
            || matches!(self, VertexError::Token(TokenError::Failed(msg)) if msg == eva_router::GCLOUD_MISSING_FOR_SERVICE_ACCOUNT)
            || self.is_reauth_required()
    }
}

impl fmt::Display for VertexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VertexError::Config(msg) => f.write_str(msg),
            VertexError::GcloudMissing => f.write_str(GCLOUD_MISSING_MESSAGE),
            VertexError::AuthExpired => f.write_str(REAUTH_MESSAGE),
            VertexError::Key(msg) => f.write_str(msg),
            VertexError::Token(err) => write!(f, "{err}"),
            VertexError::Http { status, body } => {
                let snippet: String = body.chars().take(400).collect();
                write!(f, "Vertex AI returned HTTP {status}: {snippet}")
            }
            VertexError::TransportTransient(msg) | VertexError::Transport(msg) => {
                write!(f, "failed to reach Vertex AI: {msg}")
            }
            VertexError::Dropped(msg) => write!(f, "the connection to Vertex AI broke before an answer came: {msg}"),
            VertexError::Silent { what, .. } => write!(f, "Vertex AI {what}"),
            VertexError::Cut(msg) | VertexError::Stream(msg) => {
                write!(f, "invalid Vertex AI stream response: {msg}")
            }
            VertexError::ThinkingExhausted => f.write_str(THINKING_EXHAUSTED_MESSAGE),
            VertexError::EmptyReply => f.write_str(EMPTY_REPLY_MESSAGE),
            VertexError::Blocked => f.write_str(BLOCKED_MESSAGE),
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
            // Google sends an empty reply now and then, and the next one is a good one.
            passing @ (VertexError::Dropped(_) | VertexError::Silent { begun: false, .. } | VertexError::EmptyReply) => {
                HarnessError::ModelTransient { message: passing.to_string() }
            }
            cut @ (VertexError::Cut(_) | VertexError::Silent { begun: true, .. }) => HarnessError::ModelCut(cut.to_string()),
            VertexError::AuthExpired => HarnessError::Model(REAUTH_MESSAGE.to_string()),
            VertexError::GcloudMissing => HarnessError::Model(GCLOUD_MISSING_MESSAGE.to_string()),
            VertexError::ThinkingExhausted => {
                HarnessError::Model(THINKING_EXHAUSTED_MESSAGE.to_string())
            }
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

/// What is wrong with the API key of a model, and what to do. `None` for any other error.
pub fn key_problem(err: &HarnessError) -> Option<&'static str> {
    match err {
        HarnessError::Model(msg) => KEY_MESSAGES.into_iter().find(|known| msg == known),
        _ => None,
    }
}

/// Whether `text` is one of the sentences of [`key_problem`].
pub fn is_key_message(text: &str) -> bool {
    KEY_MESSAGES.contains(&text)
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

/// Returns `true` if Google's `gcloud` CLI took too long to hand out an access token.
pub fn is_gcloud_slow_error(err: &HarnessError) -> bool {
    matches!(err, HarnessError::Model(msg) if msg.contains("(`gcloud`) timed out"))
}

/// Returns `true` if a [`HarnessError`] is any Vertex AI sign-in problem (missing `gcloud`
/// or expired login).
pub fn is_auth_error(err: &HarnessError) -> bool {
    is_reauth_error(err) || is_gcloud_missing_error(err) || key_problem(err).is_some()
}

const BROKE_OFF: &str = "the connection broke off before the reply was complete";

/// Nothing arrived for as long as the connection may stay silent. Systems name this differently.
pub(crate) fn timed_out(err: &std::io::Error) -> bool {
    matches!(err.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock)
}

/// A reply that broke off. Another try is safe only while nothing of it has arrived.
pub(crate) fn read_error(err: &std::io::Error, heard: bool) -> VertexError {
    match (timed_out(err), heard) {
        (true, begun) => silent(begun),
        (false, true) => VertexError::Cut(format!("{BROKE_OFF}: {err}")),
        (false, false) => VertexError::Dropped(format!("{BROKE_OFF}: {err}")),
    }
}

/// The time limit of the connection ran out. The clock of the request says it in better words.
pub(crate) fn silent(begun: bool) -> VertexError {
    VertexError::Silent { what: "was reached but sent nothing, so the request timed out".into(), begun }
}

/// Remove any occurrence of a secret token from text before placing it in an error message.
pub(crate) fn scrub_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() || !text.contains(secret) {
        return text.to_string();
    }
    text.replace(secret, "[REDACTED]")
}

/// The text of an error without the name of the person's cloud project.
pub(crate) fn without_project(text: &str, project: &str) -> String {
    if project.is_empty() {
        return text.to_string();
    }
    text.replace(project, "<your project>")
}
