//! Gemini models on Vertex AI for the harness, signed in with the vendor tool.
#![forbid(unsafe_code)]

pub mod auth;
pub mod client;
pub mod config;
pub mod error;
pub mod protocol;

pub use auth::{AccessToken, GcloudTokenSource, TokenError, TokenSource, DEFAULT_TOKEN_TTL};
pub use client::VertexClient;
pub use config::{
    ThinkingLevel, VertexConfig, DEFAULT_ANSWER_BUDGET_TOKENS, DEFAULT_LOCATION,
    DEFAULT_THINKING_ROOM_TOKENS, DEFAULT_TIMEOUT_SECS,
};
pub use error::{
    is_auth_error, is_gcloud_missing_error, is_reauth_error, VertexError, EMPTY_REPLY_MESSAGE,
    GCLOUD_MISSING_MESSAGE, REAUTH_MESSAGE, THINKING_EXHAUSTED_MESSAGE,
};
