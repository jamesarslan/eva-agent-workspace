//! Earlier agent sessions, read from each tool's own history and from user-downloaded
//! ChatGPT and Claude data exports. All source files are accessed strictly read-only.
//!
//! ## Vendor boundary
//!
//! This crate never reads Antigravity's or the Gemini command-line tool's private folders;
//! those sign-ins and histories stay with the vendor's tool.
#![forbid(unsafe_code)]

mod carry;
mod exports;
mod find;
mod io;
mod paths;
mod readers;
mod resume;
mod rows;
mod running;
mod saved;
mod stores;
mod turns;
mod types;

pub use crate::carry::{
    carry_over, carry_over_id, CarriedSession, CarryOverOptions, CarryOverSource,
};
pub use crate::exports::{
    list_chatgpt_export, list_chatgpt_json, list_claude_export, list_claude_json,
    read_chatgpt_export, read_chatgpt_json, read_claude_export, read_claude_json,
    ExportConversation, ExportFormat,
};

pub use crate::find::{list, named, one, read, Find, Found, Page, Part};
pub use crate::io::{head, parse};
pub use crate::paths::{
    clean, is_row_id, is_valid_session_id, project_dir, same_folder, stamp, strip_verbatim_path,
    strip_verbatim_prefix, under, DATE_CAP, HEAD, SCAN, TITLE_CAP,
};
pub use crate::readers::claude_folders;
pub use crate::resume::{posix_line, resume_args, still_open, typed, windows_line, UNAVAILABLE};
pub use crate::running::{running, Program};
pub use crate::stores::{account_home, harnesses, harnesses_from, stores, Env, OsEnv, READABLE_HARNESSES};
pub use crate::turns::{read_session_turns, FULL_SESSION_CAP};
pub use crate::types::{
    RawSession, SessionError, SessionSummary, StoreKind, StoreLocation, Turn, TurnSpeaker,
};

/// Lists recent sessions for `project` using the injected environment.
pub fn recent_with_env(
    env: &dyn Env,
    project: &str,
    harness: Option<&str>,
    limit: Option<usize>,
) -> Vec<SessionSummary> {
    find::recent(env, Some(project), harness, limit.unwrap_or(usize::MAX))
}

/// Lists recent sessions for `project` from the current user's environment.
pub fn recent(project: &str, harness: Option<&str>, limit: Option<usize>) -> Vec<SessionSummary> {
    recent_with_env(&OsEnv, project, harness, limit)
}

/// Finds a single session for `project` by its 64-hex row ID using the injected environment.
pub fn find_with_env(env: &dyn Env, project: &str, ident: &str) -> Option<SessionSummary> {
    find::one_in(env, project, ident)
}

/// Finds a single session for `project` by its 64-hex row ID in the current user's environment.
pub fn find(project: &str, ident: &str) -> Option<SessionSummary> {
    find_with_env(&OsEnv, project, ident)
}
