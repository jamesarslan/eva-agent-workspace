//! Background work visibility (5c), terminal-close notice (5b), handoff to `eva-d` Work (5a),
//! and `eva stop [ID]`.
//!
//! One rule: leaving never loses work, and nothing works on unseen.

use super::resume_list::now_secs;
#[cfg(feature = "full")]
use crate::eva_data_dir;
use crate::Style;
#[cfg(feature = "full")]
use eva_agent::chats::display_id;
use eva_agent::chats::{self, meta_of, short_id};
use eva_tui::{clip, Line, Role, Signs};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// One-line notice shown at the top of `eva`, `eva resume`, and `eva sessions`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum Banner {
    /// `? N waits for your answer · <name> · eva resume <short>`
    Waiting { count: usize, name: String, short: String },
    /// `● N works on · <name> · <elapsed> · eva resume <short>`
    Working { count: usize, name: String, elapsed: String, short: String },
    /// `✓ finished while you were away · <name> · eva resume <short>`
    Finished { count: usize, name: String, short: String },
    /// `Stopped in the middle when the terminal closed · eva resume <short> goes on`
    CutOff { short: String },
}

impl Banner {
    /// Render as an `eva_tui::Line` (respects `Signs`, `NO_COLOR`, and `columns` width).
    pub(crate) fn line(&self, signs: Signs, columns: usize) -> Line {
        let sep = signs.write(" · ");
        let room = columns.saturating_sub(1);
        match self {
            Self::Waiting { count, name, short } => {
                let verb = if *count == 1 { "waits" } else { "wait" };
                let head = format!("{} {count} {verb} for your answer{sep}", signs.write(eva_tui::ASKS));
                Line::new()
                    .with(Role::Warn, &head)
                    .with(Role::Text, &clip(name, 28))
                    .with(Role::Dim, &sep)
                    .with(Role::Accent, &format!("eva resume {short}"))
                    .clip(room)
            }
            Self::Working { count, name, elapsed, short } => {
                let verb = if *count == 1 { "works" } else { "work" };
                let head = format!("{} {count} {verb} on{sep}", signs.write(eva_tui::DOT));
                let mut line = Line::new()
                    .with(Role::Accent, &head)
                    .with(Role::Text, &clip(name, 28));
                if !elapsed.is_empty() {
                    line = line.with(Role::Dim, &format!("{sep}{elapsed}"));
                }
                line.with(Role::Dim, &sep)
                    .with(Role::Accent, &format!("eva resume {short}"))
                    .clip(room)
            }
            Self::Finished { count, name, short } => {
                let head = if *count == 1 {
                    format!("{} finished while you were away{sep}", signs.write(eva_tui::DONE))
                } else {
                    format!("{} {count} finished while you were away{sep}", signs.write(eva_tui::DONE))
                };
                Line::new()
                    .with(Role::Ok, &head)
                    .with(Role::Text, &clip(name, 28))
                    .with(Role::Dim, &sep)
                    .with(Role::Accent, &format!("eva resume {short}"))
                    .clip(room)
            }
            Self::CutOff { short } => Line::new()
                .with(Role::Dim, &format!("Stopped in the middle when the terminal closed{sep}"))
                .with(Role::Accent, &format!("eva resume {short}"))
                .with(Role::Dim, " goes on")
                .clip(room),
        }
    }

    /// Render as a plain/ANSI string for CLI commands (`eva sessions`, `eva resume`).
    pub(crate) fn text(&self, style: &Style, signs: Signs) -> String {
        let sep = signs.write(" · ");
        match self {
            Self::Waiting { count, name, short } => {
                let verb = if *count == 1 { "waits" } else { "wait" };
                format!(
                    "{} {}{sep}{}",
                    style.yellow(&format!("{} {count} {verb} for your answer{sep}", signs.write(eva_tui::ASKS))),
                    clip(name, 28),
                    style.accent(&format!("eva resume {short}")),
                )
            }
            Self::Working { count, name, elapsed, short } => {
                let verb = if *count == 1 { "works" } else { "work" };
                let mid = if elapsed.is_empty() {
                    clip(name, 28)
                } else {
                    format!("{}{sep}{elapsed}", clip(name, 28))
                };
                format!(
                    "{} {mid}{sep}{}",
                    style.accent(&format!("{} {count} {verb} on{sep}", signs.write(eva_tui::DOT))),
                    style.accent(&format!("eva resume {short}")),
                )
            }
            Self::Finished { count, name, short } => {
                let head = if *count == 1 {
                    format!("{} finished while you were away{sep}", signs.write(eva_tui::DONE))
                } else {
                    format!("{} {count} finished while you were away{sep}", signs.write(eva_tui::DONE))
                };
                format!(
                    "{}{}{sep}{}",
                    style.green(&head),
                    clip(name, 28),
                    style.accent(&format!("eva resume {short}")),
                )
            }
            Self::CutOff { short } => format!(
                "{}{}{}",
                style.dim(&format!("Stopped in the middle when the terminal closed{sep}")),
                style.accent(&format!("eva resume {short}")),
                style.dim(" goes on"),
            ),
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Tracking which finished background work the user has looked at
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct SeenBackground {
    /// Map of session_id -> last updated_ms seen by the user (0 means unseen/tracked).
    seen: BTreeMap<String, u64>,
    /// Sessions explicitly sent to background by this terminal, with their handoff time (ms).
    backgrounded: BTreeMap<String, u64>,
}

fn seen_file(data: &Path) -> PathBuf {
    data.join("terminal").join("seen-background.json")
}

fn load_seen(data: &Path) -> SeenBackground {
    std::fs::read_to_string(seen_file(data))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_seen(data: &Path, state: &SeenBackground) {
    let _ = std::fs::create_dir_all(data.join("terminal"));
    if let Ok(json) = serde_json::to_string(state) {
        let _ = crate::lanes_cmd::write_file_atomic(&seen_file(data), &json);
    }
}

/// Record that a session was sent to run in the background (so finishing shows "✓ finished while you were away").
#[allow(dead_code)]
pub(crate) fn note_backgrounded(data: &Path, id: &str) {
    let mut state = load_seen(data);
    let now_ms = now_secs().saturating_mul(1000);
    state.backgrounded.insert(id.to_string(), now_ms);
    save_seen(data, &state);
}

/// Record that the user looked at/opened a session (clears "✓ finished while you were away").
pub(crate) fn mark_looked_at(data: &Path, id: &str) {
    let mut state = load_seen(data);
    let now_ms = now_secs().saturating_mul(1000).max(1);
    state.seen.insert(id.to_string(), now_ms);
    state.backgrounded.remove(id);
    save_seen(data, &state);
    if let Some(file) = chats::file_of(data, id) {
        let _ = chats::mark_seen(&file, now_secs());
        let _ = chats::set_cut_off_on_close(&file, false);
    }
}

/// IDs of backgrounded sessions that finished and have not yet been looked at.
pub(crate) fn unseen_finished_ids(data: &Path) -> HashSet<String> {
    chats::unseen_finished_ids(data)
}

// ------------------------------------------------------------------------------------------------
// Computing banners from daemon overview + local cut-off state
// ------------------------------------------------------------------------------------------------

/// Check whether the newest chat in `folder` was cut off when the terminal closed.
pub(crate) fn cut_off_banner(data: &Path, folder: &Path) -> Option<Banner> {
    let all = chats::all(data);
    let ids: Vec<&str> = all.iter().map(|g| g.id.as_str()).collect();
    let in_here = chats::of_folder(folder);
    let newest = all.iter().filter(|g| g.title.is_some()).find(|g| in_here(g))?;
    if !meta_of(&newest.file).cut_off_on_close {
        return None;
    }
    let short = short_id(&newest.id, ids.iter().copied());
    Some(Banner::CutOff { short })
}

#[cfg(feature = "full")]
/// Compute background status banners from a loaded daemon `Overview`.
pub(crate) fn banners_from_overview(
    overview: &crate::home::data::Overview,
    data: &Path,
    all_ids: &[String],
    now: u64,
) -> Vec<Banner> {
    let short_of = |id: &str| {
        let iter = all_ids.iter().map(String::as_str).chain(overview.work.iter().map(|w| w.id.as_str()));
        short_id(id, iter)
    };
    let state = load_seen(data);
    let mut out = Vec::new();

    let waiting: Vec<&crate::home::data::Work> = overview.work.iter().filter(|w| w.waiting()).collect();
    if let Some(first) = waiting.first() {
        out.push(Banner::Waiting {
            count: waiting.len(),
            name: first.title.clone(),
            short: short_of(&first.id),
        });
    }

    let working: Vec<&crate::home::data::Work> = overview.work.iter().filter(|w| w.running()).collect();
    if let Some(first) = working.first() {
        let started = parse_rfc3339_secs(&first.created).or_else(|| parse_rfc3339_secs(&first.updated)).unwrap_or(now);
        let elapsed = format_elapsed(now.saturating_sub(started));
        out.push(Banner::Working {
            count: working.len(),
            name: first.title.clone(),
            elapsed,
            short: short_of(&first.id),
        });
    }

    // Finished while away: backgrounded sessions that are no longer live and haven't been seen yet.
    let finished: Vec<&crate::home::data::Work> = overview
        .work
        .iter()
        .filter(|w| !w.live_work() && !w.of_terminal())
        .filter(|w| {
            let Some(&bg_ms) = state.backgrounded.get(&w.id) else { return false };
            let updated_ms = parse_rfc3339_secs(&w.updated).unwrap_or(0).saturating_mul(1000);
            let seen_ms = state.seen.get(&w.id).copied().unwrap_or(0);
            seen_ms == 0 || (updated_ms > seen_ms && updated_ms >= bg_ms)
        })
        .collect();
    if let Some(first) = finished.first() {
        out.push(Banner::Finished {
            count: finished.len(),
            name: first.title.clone(),
            short: short_of(&first.id),
        });
    }

    out
}

#[cfg(feature = "full")]
/// Load background banners from the running daemon (fast, returns empty if daemon is not running).
pub(crate) fn load_banners(data: &Path, folder: &Path) -> Vec<Banner> {
    let mut out = Vec::new();
    let all_ids = super::resume_list::all_local_ids(data);
    if data.join("secrets.env").exists() {
        if let Ok(client) = crate::daemon_client::DaemonClient::connect_to(data) {
            let eva = crate::chat::api::LocalEva(client);
            if let Ok(overview) = crate::home::data::Overview::load(&eva, 50) {
                out.extend(banners_from_overview(&overview, data, &all_ids, now_secs()));
            }
        }
    }
    if let Some(cut) = cut_off_banner(data, folder) {
        out.push(cut);
    }
    out
}

#[cfg(not(feature = "full"))]
pub(crate) fn load_banners(data: &Path, folder: &Path) -> Vec<Banner> {
    cut_off_banner(data, folder).into_iter().collect()
}

#[cfg(feature = "full")]
fn parse_rfc3339_secs(s: &str) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(s.trim())
        .ok()
        .and_then(|t| u64::try_from(t.timestamp()).ok())
}

#[allow(dead_code)]
pub(crate) fn format_elapsed(secs: u64) -> String {
    if secs < 60 {
        format!("{secs} s")
    } else if secs < 3_600 {
        format!("{} min", secs / 60)
    } else {
        let h = secs / 3_600;
        let m = (secs % 3_600) / 60;
        if m == 0 { format!("{h} h") } else { format!("{h} h {m} min") }
    }
}

// ------------------------------------------------------------------------------------------------
// 5a. Handing off a terminal conversation or `eva run --background` to `eva-d` Work
// ------------------------------------------------------------------------------------------------

/// Inline prompt size threshold below which `eva run --background` sends the prompt directly in
/// `POST /handoff` (well under the daemon's 256 KiB handoff body limit). Larger prompts and
/// messages with attached files use `/handoff` (idle adopt) followed by `/files` + `/input`.
#[cfg(feature = "full")]
const INLINE_HANDOFF_PROMPT_MAX: usize = 200 * 1024;

#[cfg(feature = "full")]
/// Parameters passed when handing off a terminal conversation to `eva-d` Work.
#[derive(Default)]
pub(crate) struct HandoffOptions<'a> {
    pub(crate) prompt: Option<&'a str>,
    pub(crate) continue_turn: Option<bool>,
    pub(crate) submission_id: Option<&'a str>,
    pub(crate) preset: Option<&'a str>,
    pub(crate) model_effort: Option<&'a str>,
    pub(crate) trust_mode: Option<&'a str>,
    pub(crate) queued: &'a [String],
}

#[cfg(feature = "full")]
/// Result of a failed handoff attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HandoffError {
    pub(crate) message: String,
    /// True when the daemon may already have accepted the request (network/transport error,
    /// unreadable response, or 5xx). Callers MUST NOT delete local chats on ambiguous failures.
    pub(crate) ambiguous: bool,
    /// True when `/handoff` already adopted/reopened the session before a later upload/input step failed.
    pub(crate) adopted: bool,
}

#[cfg(feature = "full")]
/// Whether a `DaemonError` leaves it ambiguous whether `eva-d` already started work.
pub(crate) fn is_ambiguous_error(err: &crate::daemon_client::DaemonError) -> bool {
    matches!(
        err,
        crate::daemon_client::DaemonError::Transport(_)
            | crate::daemon_client::DaemonError::InvalidJson(_)
            | crate::daemon_client::DaemonError::HttpStatus { status: 500..=599, .. }
    )
}

#[cfg(feature = "full")]
/// Map an `eva_approvals::Mode` to the exact `eva-d` Work `trust_mode` string, or `None` if the
/// mode cannot be represented in Work without changing permissions.
pub(crate) fn mode_to_trust_mode(mode: eva_approvals::Mode) -> Option<&'static str> {
    match mode {
        eva_approvals::Mode::Strict => Some("strict"),
        eva_approvals::Mode::Changes => Some("ask"),
        eva_approvals::Mode::Edits => Some("edits"),
        eva_approvals::Mode::Smart => Some("experienced_engineer"),
        eva_approvals::Mode::Everything(_) | eva_approvals::Mode::Full => None,
    }
}

#[cfg(feature = "full")]
/// Generate a process-unique submission ID for idempotent background prompt delivery.
pub(crate) fn next_submission_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("bg-{}-{nanos}-{n}", std::process::id())
}

#[cfg(feature = "full")]
/// Ensure `eva-d` is running, starting it after printing one plain line if needed.
pub(crate) fn ensure_daemon(notify: &mut dyn FnMut(&str)) -> Result<std::sync::Arc<dyn crate::work_cmd::WorkApi>, HandoffError> {
    if let Ok(api) = crate::work_cmd::connect_work_api() {
        return Ok(api);
    }
    notify("Starting Eva in the background…");
    if let Err(msg) = crate::open_cmd::start_eva() {
        return Err(HandoffError { message: msg, ambiguous: false, adopted: false });
    }
    crate::work_cmd::connect_work_api().map_err(|e| HandoffError {
        message: e.user_message(),
        ambiguous: is_ambiguous_error(&e),
        adopted: false,
    })
}

#[cfg(feature = "full")]
fn handoff_body(opts: &HandoffOptions<'_>, include_prompt: bool, include_queued: bool) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    if include_prompt {
        if let Some(p) = opts.prompt {
            map.insert("prompt".into(), serde_json::json!(p));
        }
        if let Some(sub) = opts.submission_id {
            map.insert("submission_id".into(), serde_json::json!(sub));
        }
    }
    if let Some(cont) = opts.continue_turn {
        map.insert("continue_turn".into(), serde_json::json!(cont));
    }
    if let Some(preset) = opts.preset {
        map.insert("preset".into(), serde_json::json!(preset));
    }
    if let Some(effort) = opts.model_effort {
        map.insert("model_effort".into(), serde_json::json!(effort));
    }
    if let Some(mode) = opts.trust_mode {
        map.insert("trust_mode".into(), serde_json::json!(mode));
    }
    if include_queued && !opts.queued.is_empty() {
        map.insert("queued".into(), serde_json::json!(opts.queued));
    }
    serde_json::Value::Object(map)
}

#[cfg(feature = "full")]
fn upload_session_files(
    api: &dyn crate::work_cmd::WorkApi,
    id: &str,
    files: &[eva_tui::Attached],
) -> Result<Vec<String>, HandoffError> {
    let encoded_id = crate::chat::api::encode(id);
    let place = format!("/api/local/work-sessions/{encoded_id}/files");
    let take_back = |fid: &str| {
        let _ = api.send_here("DELETE", &format!("{place}/{}", crate::chat::api::encode(fid)), &[], None);
    };
    let send = |name: &str, file: &Path| {
        let path = format!("{place}?name={}", crate::chat::api::encode(name));
        match api.upload_here(&path, file) {
            Ok((200..=299, saved)) => saved["file"]["id"]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| HandoffError {
                    message: "Eva's daemon returned an invalid file upload response.".into(),
                    ambiguous: true,
                    adopted: true,
                }),
            Ok((status, why)) => {
                let message = why["error"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Could not attach `{name}` (HTTP {status})."));
                Err(HandoffError {
                    message,
                    ambiguous: status >= 500,
                    adopted: true,
                })
            }
            Err(e) => Err(HandoffError {
                message: e.user_message(),
                ambiguous: is_ambiguous_error(&e),
                adopted: true,
            }),
        }
    };
    crate::chat::helper::upload(files, send, take_back)
}

#[cfg(feature = "full")]
/// Hand off using a supplied `WorkApi` (testable without starting or talking to a real daemon).
pub(crate) fn handoff_with_api(
    api: &dyn crate::work_cmd::WorkApi,
    data: &Path,
    id: &str,
    opts: &HandoffOptions<'_>,
    files: &[eva_tui::Attached],
    queued_messages: &[eva_tui::Message],
) -> Result<(String, String), HandoffError> {
    let encoded_id = crate::chat::api::encode(id);
    let path = format!("/api/local/work-sessions/{encoded_id}/handoff");
    let use_separate_input = !files.is_empty()
        || opts.prompt.is_some_and(|p| p.len() > INLINE_HANDOFF_PROMPT_MAX);
    let has_file_queued = queued_messages.iter().any(|m| !m.files.is_empty());

    let inline_queued = !use_separate_input && !has_file_queued;
    let body = handoff_body(opts, !use_separate_input, inline_queued);
    api.post_json(&path, &body).map_err(|e| HandoffError {
        message: e.user_message(),
        ambiguous: is_ambiguous_error(&e),
        adopted: false,
    })?;

    if use_separate_input {
        let uploaded = upload_session_files(api, id, files)?;
        let take_back = |fid: &str| {
            let _ = api.send_here(
                "DELETE",
                &format!("/api/local/work-sessions/{encoded_id}/files/{}", crate::chat::api::encode(fid)),
                &[],
                None,
            );
        };
        let mut input = serde_json::json!({
            "mode": "send",
            "message": opts.prompt.unwrap_or(""),
        });
        if let Some(sub) = opts.submission_id {
            input["submission_id"] = serde_json::json!(sub);
        }
        if !uploaded.is_empty() {
            input["files"] = serde_json::json!(uploaded);
        }
        if let Err(e) = api.post_json(&format!("/api/local/work-sessions/{encoded_id}/input"), &input) {
            let ambiguous = is_ambiguous_error(&e);
            if !ambiguous {
                uploaded.iter().for_each(|fid| take_back(fid));
            }
            return Err(HandoffError {
                message: e.user_message(),
                ambiguous,
                adopted: true,
            });
        }
    }

    if !inline_queued && !queued_messages.is_empty() {
        for msg in queued_messages {
            let text = msg.text.trim();
            if text.is_empty() && msg.files.is_empty() {
                continue;
            }
            let uploaded = upload_session_files(api, id, &msg.files)?;
            let mut input = serde_json::json!({
                "mode": "queue",
                "message": text,
                "submission_id": next_submission_id(),
            });
            if !uploaded.is_empty() {
                input["files"] = serde_json::json!(uploaded);
            }
            if let Err(e) = api.post_json(&format!("/api/local/work-sessions/{encoded_id}/input"), &input) {
                return Err(HandoffError {
                    message: e.user_message(),
                    ambiguous: true, // Handoff itself already started; do not delete the session.
                    adopted: true,
                });
            }
        }
    }

    note_backgrounded(data, id);
    let ids = super::resume_list::all_local_ids(data);
    let short = short_id(id, ids.iter().map(String::as_str));
    let shown = display_id(id, &short);
    Ok((short, shown))
}

#[cfg(feature = "full")]
/// Best-effort cleanup of a newly adopted daemon row when an upload/input step failed definitively
/// before any work started. Never called for existing sessions or ambiguous transport errors.
pub(crate) fn abandon_new_session(api: &dyn crate::work_cmd::WorkApi, id: &str) {
    let encoded = crate::chat::api::encode(id);
    let _ = api.post_json(&format!("/api/local/work-sessions/{encoded}/end"), &serde_json::json!({}));
    let _ = api.post_json(&format!("/api/local/work-sessions/{encoded}/delete"), &serde_json::json!({}));
}

#[cfg(feature = "full")]
/// Hand off an existing local `work-native/<id>.jsonl` conversation to `eva-d` Work so it keeps
/// running after this terminal leaves. Caller MUST drop the local `Held` lock before calling this.
pub(crate) fn handoff_to_daemon(
    data: &Path,
    id: &str,
    opts: &HandoffOptions<'_>,
    files: &[eva_tui::Attached],
    queued_messages: &[eva_tui::Message],
    notify: &mut dyn FnMut(&str),
) -> Result<(String, String), HandoffError> {
    let api = ensure_daemon(notify)?;
    handoff_with_api(api.as_ref(), data, id, opts, files, queued_messages)
}

#[cfg(feature = "full")]
/// Format the two lines printed when a conversation moves into the background.
pub(crate) fn background_lines(short: &str, shown_id: &str, style: &Style, signs: Signs) -> [String; 2] {
    let sep = signs.write(" · ");
    [
        style.dim(&format!("Goes on in the background{sep}{shown_id}")),
        format!(
            "{}  {}{}{}  {}",
            style.accent(&format!("eva resume {short}")),
            style.dim("watch"),
            style.dim(&sep),
            style.accent(&format!("eva stop {short}")),
            style.dim("stop"),
        ),
    ]
}

// ------------------------------------------------------------------------------------------------
// 5c. `eva stop [ID]`
// ------------------------------------------------------------------------------------------------

#[cfg(feature = "full")]
pub(crate) fn run_stop(id: Option<&str>, json: bool, style: &Style) -> std::io::Result<std::process::ExitCode> {
    let api = match crate::work_cmd::connect_work_api() {
        Ok(api) => api,
        Err(_) => {
            if json {
                return crate::print_json(&serde_json::json!({ "stopped": false, "message": "Nothing is working in the background." }));
            }
            crate::out_line("Nothing is working in the background.")?;
            return Ok(std::process::ExitCode::SUCCESS);
        }
    };
    let eva = match crate::chat::daemon::connect() {
        Ok(eva) => eva,
        Err(why) => return crate::emit_error(&why.user_message(), json, 1),
    };
    let overview = match crate::home::data::Overview::load(eva.as_ref(), 100) {
        Ok(ov) => ov,
        Err(why) => return crate::emit_error(&why.message, json, 1),
    };
    let active: Vec<&crate::home::data::Work> = overview.work.iter().filter(|w| w.live_work()).collect();
    let all_ids = super::resume_list::all_local_ids(&eva_data_dir());
    let short_of = |full: &str| {
        short_id(full, all_ids.iter().map(String::as_str).chain(overview.work.iter().map(|w| w.id.as_str())))
    };

    let target: &crate::home::data::Work = match id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(query) => match chats::resolve(&active, |w| w.id.as_str(), |w| w.title.clone(), query) {
            chats::Match::One(i) => active[i],
            chats::Match::Many(hits) => {
                let names: Vec<String> = hits.iter().map(|&i| format!("{} ({})", short_of(&active[i].id), active[i].title)).collect();
                return crate::emit_error(
                    &format!("More than one working conversation matches `{query}`: {}.", names.join(", ")),
                    json,
                    1,
                );
            }
            chats::Match::None => {
                // Also try against all known Work sessions so stopping an already-idle one gives a clear message.
                match chats::resolve(&overview.work, |w| w.id.as_str(), |w| w.title.clone(), query) {
                    chats::Match::One(i) => &overview.work[i],
                    _ => return crate::emit_error(&format!("Nothing working matches `{query}`. Run `eva sessions` to see them."), json, 1),
                }
            }
        },
        None => match active.as_slice() {
            [] => {
                if json {
                    return crate::print_json(&serde_json::json!({ "stopped": false, "message": "Nothing is working in the background." }));
                }
                crate::out_line("Nothing is working in the background.")?;
                return Ok(std::process::ExitCode::SUCCESS);
            }
            [only] => *only,
            many => {
                if json {
                    let list: Vec<_> = many.iter().map(|w| serde_json::json!({ "id": w.id, "short": short_of(&w.id), "title": w.title })).collect();
                    return crate::print_json(&serde_json::json!({ "stopped": false, "working": list }));
                }
                crate::out_line("More than one works on. Say which one:")?;
                for w in many {
                    let s = short_of(&w.id);
                    crate::out_line(&format!("  {}  {}", style.accent(&format!("eva stop {s}")), w.title))?;
                }
                return Ok(std::process::ExitCode::from(1));
            }
        },
    };

    let path = format!("/api/local/work-sessions/{}/end", crate::chat::api::encode(&target.id));
    if let Err(err) = api.post_json(&path, &serde_json::json!({})) {
        return crate::emit_error(&err.user_message(), json, 1);
    }
    let short = short_of(&target.id);
    let shown = display_id(&target.id, &short);
    if json {
        return crate::print_json(&serde_json::json!({
            "stopped": true,
            "id": target.id,
            "session": short,
            "title": target.title,
        }));
    }
    let signs = eva_tui::Signs::known(|k| std::env::var(k).ok());
    let sep = signs.write(" · ");
    crate::out_line(&format!("Stopped {}{sep}{}", target.title, style.dim(&shown)))?;
    Ok(std::process::ExitCode::SUCCESS)
}

#[cfg(not(feature = "full"))]
pub(crate) fn run_stop(_id: Option<&str>, json: bool, _style: &Style) -> std::io::Result<std::process::ExitCode> {
    crate::emit_error("Background work needs the full Eva daemon.", json, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banners_render_in_plain_and_ascii_and_fit_80_columns() {
        let cases = [
            Banner::Working { count: 1, name: "Refactor parser".into(), elapsed: "12 min".into(), short: "b1eb".into() },
            Banner::Waiting { count: 1, name: "Deploy check".into(), short: "a3be".into() },
            Banner::Finished { count: 1, name: "Build report".into(), short: "c9d0".into() },
            Banner::CutOff { short: "b1eb".into() },
        ];
        for banner in &cases {
            let full = banner.line(Signs::Full, 80);
            assert!(full.width() <= 80, "overflowed 80 cols: {}", full.plain());
            let ascii = banner.line(Signs::Ascii, 80);
            assert!(ascii.width() <= 80);
            assert!(!ascii.plain().contains('●') && !ascii.plain().contains('✓'));
        }
        assert_eq!(
            cases[0].line(Signs::Full, 80).plain(),
            "● 1 works on · Refactor parser · 12 min · eva resume b1eb"
        );
        assert_eq!(
            cases[1].line(Signs::Full, 80).plain(),
            "? 1 waits for your answer · Deploy check · eva resume a3be"
        );
        assert_eq!(
            cases[2].line(Signs::Full, 80).plain(),
            "✓ finished while you were away · Build report · eva resume c9d0"
        );
        assert_eq!(
            cases[3].line(Signs::Full, 80).plain(),
            "Stopped in the middle when the terminal closed · eva resume b1eb goes on"
        );
    }

    #[test]
    fn cut_off_banner_shows_until_marked_looked_at() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let folder = Path::new("/srv/demo-repo");
        let dir = data.join("work-native");
        let mut s = eva_harness::Session::create_in(&dir, "ws_b1eb123456", "/srv/demo-repo").unwrap();
        s.use_model("local:demo", Default::default()).unwrap();
        s.append_message(eva_harness::Message::user("hello")).unwrap();
        let file = dir.join("ws_b1eb123456.jsonl");
        assert!(cut_off_banner(data, folder).is_none());

        chats::set_cut_off_on_close(&file, true).unwrap();
        assert_eq!(cut_off_banner(data, folder), Some(Banner::CutOff { short: "b1eb".into() }));

        mark_looked_at(data, "ws_b1eb123456");
        assert!(cut_off_banner(data, folder).is_none());
    }

    #[cfg(feature = "full")]
    #[test]
    fn overview_banners_show_working_waiting_and_finished_once() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        note_backgrounded(data, "ws_done123456");
        let mut ov = crate::home::data::Overview::default();
        let make_work = |id: &str, title: &str, state: &str, created: &str, updated: &str| {
            let mut w = crate::home::data::Work::default();
            w.id = id.into();
            w.title = title.into();
            w.state = state.into();
            w.created = created.into();
            w.updated = updated.into();
            w
        };
        ov.work.push(make_work("ws_work123456", "Run tests", "working", "2026-12-26T00:00:00Z", "2026-12-26T00:00:00Z"));
        ov.work.push(make_work("ws_wait123456", "Need OK", "needs you", "2026-12-26T00:00:00Z", "2026-12-26T00:00:00Z"));
        ov.work.push(make_work("ws_done123456", "Nightly check", "done", "2026-12-26T00:00:00Z", "2026-12-26T00:05:00Z"));
        let now = parse_rfc3339_secs("2026-12-26T00:12:00Z").unwrap();
        let banners = banners_from_overview(&ov, data, &[], now);
        assert_eq!(banners.len(), 3, "{banners:#?}");
        assert!(matches!(&banners[0], Banner::Waiting { count: 1, short, .. } if short == "wait"));
        assert!(matches!(&banners[1], Banner::Working { count: 1, elapsed, short, .. } if elapsed == "12 min" && short == "work"));
        assert!(matches!(&banners[2], Banner::Finished { count: 1, short, .. } if short == "done"));

        // Once looked at, the finished banner disappears!
        mark_looked_at(data, "ws_done123456");
        let after = banners_from_overview(&ov, data, &[], now);
        assert_eq!(after.len(), 2, "{after:#?}");
    }
}
