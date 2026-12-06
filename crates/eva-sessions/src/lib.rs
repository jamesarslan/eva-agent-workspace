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
mod io;
mod paths;
mod readers;
mod resume;
mod stores;
mod turns;
mod types;

use std::collections::HashMap;
use std::path::Path;

pub use crate::carry::{
    carry_over, carry_over_id, CarriedSession, CarryOverOptions, CarryOverSource,
};
pub use crate::exports::{
    list_chatgpt_export, list_chatgpt_json, list_claude_export, list_claude_json,
    read_chatgpt_export, read_chatgpt_json, read_claude_export, read_claude_json,
    ExportConversation, ExportFormat,
};

pub use crate::io::{head, parse, records};
pub use crate::paths::{
    clean, is_row_id, is_valid_session_id, newest, project_dir, same_folder, stamp,
    strip_verbatim_path, strip_verbatim_prefix, under, DATE_CAP, HEAD, LINE_CAP, SCAN, TITLE_CAP,
};
pub use crate::readers::{
    claude_folders, claude_header, codex_header, codex_rollouts, read_claude, read_codex,
    read_opencode, read_pi,
};
pub use crate::resume::{posix_line, resume_args, typed, windows_line, UNAVAILABLE};
pub use crate::stores::{account_home, harnesses, harnesses_from, stores, Env, OsEnv, READABLE_HARNESSES};
pub use crate::turns::{
    read_claude_turns, read_codex_turns, read_opencode_turns, read_pi_turns, read_session_turns,
    FULL_SESSION_CAP,
};
pub use crate::types::{
    RawSession, SessionError, SessionSummary, StoreKind, StoreLocation, Turn, TurnSpeaker,
};

use crate::io::sha256_hex;
use crate::resume::{resume_spec, ResumeField};

fn read_harness(name: &str, root: &Path, project: &str) -> Vec<RawSession> {
    match name {
        "OMP" | "Pi" => read_pi(root, project, name),
        "Claude Code" => read_claude(root, project, name),
        "Codex" => read_codex(root, project, name),
        "opencode" => read_opencode(root, project, name),
        _ => Vec::new(),
    }
}

/// Lists recent sessions for `project` using the injected environment.
pub fn recent_with_env(
    env: &dyn Env,
    project: &str,
    harness: Option<&str>,
    limit: Option<usize>,
) -> Vec<SessionSummary> {
    let names: Vec<&str> = match harness {
        Some(h) => vec![h],
        None => harnesses(),
    };
    let windows = env.is_windows();
    let mut rows: HashMap<String, SessionSummary> = HashMap::new();

    for name in names {
        let Some(spec) = resume_spec(name) else {
            continue;
        };
        if !READABLE_HARNESSES.contains(&name) {
            continue;
        }
        for loc in stores(env, name) {
            for mut raw in read_harness(name, &loc.root, project) {
                if !is_valid_session_id(&raw.session) {
                    if spec.field == ResumeField::Session {
                        continue;
                    }
                    raw.session.clear();
                }
                let key = if !raw.path.is_empty() {
                    raw.path.clone()
                } else {
                    format!("{name}:{}", raw.session)
                };
                let ident = sha256_hex(key.as_bytes());
                let mut summary = SessionSummary {
                    id: ident.clone(),
                    harness: name.to_string(),
                    store: loc.store,
                    home: strip_verbatim_prefix(&loc.home.to_string_lossy()),
                    session: raw.session,
                    title: raw.title,
                    date: raw.date,
                    updated: raw.updated,
                    path: raw.path,
                    command: String::new(),
                };
                if loc.store == StoreKind::Account {
                    summary.command = typed(name, &summary, windows).unwrap_or_default();
                }
                rows.entry(ident).or_insert(summary);
            }
        }
    }

    let mut found: Vec<SessionSummary> = rows.into_values().collect();
    found.sort_by(|a, b| b.updated.cmp(&a.updated));
    if let Some(cap) = limit {
        found.truncate(cap);
    }
    found
}

/// Lists recent sessions for `project` from the current user's environment.
pub fn recent(project: &str, harness: Option<&str>, limit: Option<usize>) -> Vec<SessionSummary> {
    recent_with_env(&OsEnv, project, harness, limit)
}

/// Finds a single session for `project` by its 64-hex row ID using the injected environment.
pub fn find_with_env(env: &dyn Env, project: &str, ident: &str) -> Option<SessionSummary> {
    if !is_row_id(ident) {
        return None;
    }
    recent_with_env(env, project, None, None)
        .into_iter()
        .find(|row| row.id == ident)
}

/// Finds a single session for `project` by its 64-hex row ID in the current user's environment.
pub fn find(project: &str, ident: &str) -> Option<SessionSummary> {
    find_with_env(&OsEnv, project, ident)
}
