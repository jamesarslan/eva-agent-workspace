//! Gemini models on Vertex AI for the harness, signed in with the vendor tool.
#![forbid(unsafe_code)]

pub mod auth;
pub mod client;
pub mod config;
pub mod error;
mod pieces;
pub mod protocol;

pub use auth::{
    gcloud_on_path, shared_gcloud, shared_gcloud_for_file, AccessToken, ApiKeyTokenSource, GcloudTokenSource, RelayKeyTokenSource, SignInKind, TokenError,
    TokenSource, DEFAULT_TOKEN_TTL, RELAY_KEY_ENV,
};
pub use client::{check_key, VertexClient};
pub use config::{
    costs_more_when_long, is_listed, ThinkingLevel, VertexConfig, VideoLook, DEFAULT_ANSWER_BUDGET_TOKENS, DEFAULT_LOCATION, GEMINI_CHOICES,
    DEFAULT_THINKING_ROOM_TOKENS, DEFAULT_TIMEOUT_SECS, OUTPUT_LIMIT,
};
pub use error::{
    is_auth_error, is_gcloud_missing_error, is_gcloud_slow_error, is_key_message, is_reauth_error, key_problem, VertexError,
    EMPTY_REPLY_MESSAGE, BLOCKED_MESSAGE, GCLOUD_MISSING_MESSAGE, KEY_UNUSABLE_MESSAGE, REAUTH_MESSAGE, THINKING_EXHAUSTED_MESSAGE,
};
