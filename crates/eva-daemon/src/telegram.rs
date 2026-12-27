//! Native Pure-Rust Telegram Long-Polling Bot.
//!
//! Strictly owner-locked to `allowed_user_ids` in `eva.toml` (messages AND button presses).
//! Token is loaded ONLY from `EVA_TELEGRAM_BOT_TOKEN` env or owner-only `~/.eva-runtime/secrets.env` (0600).
//!
//! v0.9.0:
//! - Replies are rendered from Markdown to Telegram HTML ([`crate::tg_format`]), split on paragraph
//!   boundaries under the 4,096-character limit, with a plain-text fallback per message.
//! - While a turn runs: a typing indicator, and ONE progress message edited in place (at most every
//!   [`EDIT_INTERVAL`]) from the turn's activity snapshot; it is deleted once the answer is sent.
//! - The poll loop never blocks on a turn, so `/stop` and approval buttons work while Eva is busy.
//! - Approval cards carry two inline buttons named after their real effect. A card whose decision
//!   runs a command on the server (Workbench approve AND reject) needs a second, explicit confirm
//!   button naming the exact command. Stale or already-decided cards say so and never act twice.
//! - The Bot API base URL is configurable (`[telegram] api_base`) so tests can use a local fake.

#[cfg(test)]
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Timelike, Utc};
use serde_json::{json, Value};

use crate::activity::{self, ActivitySnapshot, TurnRecorder};
use crate::agent::{build_morning_brief, build_quick_brief, STOPPED_ERR};
use crate::config::{default_telegram_api_base, load_secret, EvaConfig};
use crate::db::{ApprovalCard, EvaDb};
use crate::router::{no_progress, probe_vertex_for_config, LaneKind};
use crate::tg_format::{self, render_chunks};
use crate::wb_plugin;

pub fn telegram_token() -> Option<String> {
    load_secret("EVA_TELEGRAM_BOT_TOKEN")
}

/// No progress message for turns that finish faster than this.
const PROGRESS_DELAY: Duration = Duration::from_secs(2);
/// Minimum time between two edits of the progress message.
pub const EDIT_INTERVAL: Duration = Duration::from_secs(3);
/// Telegram shows "typing…" for ~5 s per `sendChatAction`.
const TYPING_EVERY: Duration = Duration::from_millis(4500);
/// A confirm button older than this is refused (the owner taps Approve again).
const CONFIRM_TTL_MINUTES: i64 = 10;
/// Pending cards listed by `/inbox`.
const INBOX_MAX: usize = 8;

static API_BASE: OnceLock<String> = OnceLock::new();

pub(crate) fn api_base() -> String {
    API_BASE.get().cloned().unwrap_or_else(default_telegram_api_base)
}

/// How long one file upload may take (a 45 MB file on a slow uplink).
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(300);

/// One file for [`Tg::upload_file`]: the Bot API method (`sendPhoto` or `sendDocument`), its file
/// field (`photo` or `document`), the file name Telegram shows, and the bytes.
pub struct Upload<'a> {
    pub method: &'a str,
    pub field: &'a str,
    pub file_name: &'a str,
    pub content_type: &'a str,
    pub bytes: &'a [u8],
}

/// A file name safe inside a `Content-Disposition` header: ASCII letters, digits, `.`, `-` and
/// `_` kept, anything else becomes `_`; at most 100 characters; never empty or only dots.
pub fn safe_upload_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    if out.chars().count() > 100 {
        // Keep the extension when the name is cut.
        let ext = out.rsplit_once('.').map(|(_, e)| e.to_string()).filter(|e| !e.is_empty() && e.len() <= 10);
        let keep = 100 - ext.as_ref().map_or(0, |e| e.len() + 1);
        let mut cut: String = out.chars().take(keep).collect();
        if let Some(e) = ext {
            cut.push('.');
            cut.push_str(&e);
        }
        out = cut;
    }
    if out.trim_matches('.').is_empty() {
        "file".to_string()
    } else {
        out
    }
}

/// The `multipart/form-data` body of one upload: `chat_id`, an optional `caption`, then the file.
pub fn multipart_body(boundary: &str, chat_id: i64, caption: Option<&str>, up: &Upload<'_>) -> Vec<u8> {
    let mut body: Vec<u8> = Vec::with_capacity(up.bytes.len() + 512);
    let mut text_part = |name: &str, value: &str| {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    };
    text_part("chat_id", &chat_id.to_string());
    if let Some(c) = caption.filter(|c| !c.is_empty()) {
        text_part("caption", c);
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
            up.field,
            safe_upload_name(up.file_name),
            up.content_type
        )
        .as_bytes(),
    );
    body.extend_from_slice(up.bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

/// A random boundary that occurs nowhere in `data` (or in the caption).
fn fresh_boundary(data: &[u8], caption: Option<&str>) -> String {
    loop {
        let b = format!("eva-upload-{}", uuid::Uuid::new_v4().simple());
        let in_data = data.windows(b.len()).any(|w| w == b.as_bytes());
        let in_caption = caption.is_some_and(|c| c.contains(&b));
        if !in_data && !in_caption {
            return b;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Bot API client
// ---------------------------------------------------------------------------------------------

/// Minimal blocking Bot API client. Errors never contain the token.
pub struct Tg {
    base: String,
    token: String,
}

impl Tg {
    pub fn new(base: &str, token: &str) -> Self {
        Self { base: base.trim_end_matches('/').to_string(), token: token.to_string() }
    }

    /// Numeric identity only. Existing bot chat links never store a second token.
    pub(crate) fn bot_number(&self) -> Option<&str> {
        let (id, suffix) = self.token.split_once(':')?;
        ((1..=20).contains(&id.len()) && !id.starts_with('0')
            && id.bytes().all(|c| c.is_ascii_digit()) && !suffix.is_empty()).then_some(id)
    }

    pub fn from_env() -> Option<Self> {
        telegram_token().map(|t| Self::new(&api_base(), &t))
    }

    /// Builds a client using `[telegram] api_base` from `cfg` (falling back to the process default)
    /// and the configured bot token secret.
    pub fn from_config(cfg: &EvaConfig) -> Option<Self> {
        telegram_token().map(|t| Self::from_config_with_token(cfg, &t))
    }

    /// Builds a client using `[telegram] api_base` from `cfg` and an explicit token.
    pub fn from_config_with_token(cfg: &EvaConfig, token: &str) -> Self {
        let base = if cfg.telegram.api_base.trim().is_empty() {
            api_base()
        } else {
            cfg.telegram.api_base.clone()
        };
        Self::new(&base, token)
    }

    fn redact(&self, s: &str) -> String {
        if self.token.is_empty() {
            s.to_string()
        } else {
            s.replace(&self.token, "<token>")
        }
    }

    pub fn call_with_timeout(&self, method: &str, body: &Value, timeout: Duration) -> Result<Value, String> {
        let url = format!("{}/bot{}/{method}", self.base, self.token);
        let agent = ureq::AgentBuilder::new().redirects(0).timeout(timeout).build();
        match agent.post(&url).send_json(body.clone()) {
            Ok(resp) => {
                let v: Value = resp.into_json().map_err(|e| format!("{method}: invalid JSON: {e}"))?;
                if v["ok"].as_bool() == Some(true) {
                    Ok(v["result"].clone())
                } else {
                    Err(format!("{method}: {}", v["description"].as_str().unwrap_or("not ok")))
                }
            }
            Err(ureq::Error::Status(code, resp)) => {
                let desc = resp.into_json::<Value>().ok().and_then(|v| v["description"].as_str().map(str::to_string)).unwrap_or_default();
                Err(self.redact(&format!("{method}: HTTP {code} {desc}")))
            }
            Err(e) => Err(self.redact(&format!("{method}: {e}"))),
        }
    }

    pub fn call(&self, method: &str, body: &Value) -> Result<Value, String> {
        self.call_with_timeout(method, body, Duration::from_secs(15))
    }

    /// Uploads one file to `chat_id` as `multipart/form-data` (the body is built by hand: ureq 2
    /// has no multipart helper). An error is one plain line: Telegram's own `description`, the
    /// HTTP status, or the kind of network failure. It never holds the token or the request URL.
    pub fn upload_file(&self, chat_id: i64, caption: Option<&str>, up: &Upload<'_>) -> Result<Value, String> {
        let boundary = fresh_boundary(up.bytes, caption);
        let body = multipart_body(&boundary, chat_id, caption, up);
        let url = format!("{}/bot{}/{}", self.base, self.token, up.method);
        let agent = ureq::AgentBuilder::new().timeout(UPLOAD_TIMEOUT).build();
        let res = agent
            .post(&url)
            .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
            .send_bytes(&body);
        let described = |v: Option<Value>, fallback: String| {
            let desc = v.and_then(|v| v["description"].as_str().map(str::to_string)).filter(|d| !d.trim().is_empty());
            self.redact(&desc.unwrap_or(fallback)).replace(&self.base, "Telegram")
        };
        match res {
            Ok(resp) => {
                let v: Value = resp.into_json().map_err(|_| "Telegram sent an answer Eva could not read".to_string())?;
                if v["ok"].as_bool() == Some(true) {
                    Ok(v["result"].clone())
                } else {
                    Err(described(Some(v), "Telegram did not accept the file".to_string()))
                }
            }
            Err(ureq::Error::Status(code, resp)) => Err(described(resp.into_json::<Value>().ok(), format!("Telegram answered HTTP {code}"))),
            Err(ureq::Error::Transport(t)) => Err(format!("Eva could not reach Telegram ({})", t.kind())),
        }
    }

    fn send(&self, chat_id: i64, text: &str, html: bool, markup: Option<&Value>) -> Result<i64, String> {
        let mut body = json!({ "chat_id": chat_id, "text": text, "disable_web_page_preview": true });
        if html {
            body["parse_mode"] = json!("HTML");
        }
        if let Some(m) = markup {
            body["reply_markup"] = m.clone();
        }
        self.call("sendMessage", &body).map(|r| r["message_id"].as_i64().unwrap_or(0))
    }

    pub fn send_html(&self, chat_id: i64, html: &str, markup: Option<&Value>) -> Result<i64, String> {
        self.send(chat_id, html, true, markup)
    }

    pub fn edit_html(&self, chat_id: i64, message_id: i64, html: &str, markup: Option<&Value>) -> Result<(), String> {
        let mut body = json!({ "chat_id": chat_id, "message_id": message_id, "text": html, "parse_mode": "HTML", "disable_web_page_preview": true });
        if let Some(m) = markup {
            body["reply_markup"] = m.clone();
        }
        match self.call("editMessageText", &body) {
            Ok(_) => Ok(()),
            Err(e) if e.contains("message is not modified") => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub fn typing(&self, chat_id: i64) {
        let _ = self.call("sendChatAction", &json!({ "chat_id": chat_id, "action": "typing" }));
    }

    pub fn delete(&self, chat_id: i64, message_id: i64) -> Result<(), String> {
        self.call("deleteMessage", &json!({ "chat_id": chat_id, "message_id": message_id })).map(|_| ())
    }

    pub fn answer_callback(&self, callback_id: &str, text: &str, alert: bool) {
        let _ = self.call("answerCallbackQuery", &json!({ "callback_query_id": callback_id, "text": text, "show_alert": alert }));
    }

    /// Sends a Markdown reply as one or more HTML messages; a message Telegram rejects is resent as
    /// plain text. Returns the message ids.
    pub fn send_markdown(&self, chat_id: i64, md: &str) -> Result<Vec<i64>, String> {
        let mut ids = Vec::new();
        self.send_parts(chat_id, md, &mut ids)?;
        Ok(ids)
    }

    /// The same, but `ids` also has the parts that arrived when a later one did not. A part without
    /// any answer may have arrived, so only one that Telegram refused goes out again as plain text.
    pub(crate) fn send_parts(&self, chat_id: i64, md: &str, ids: &mut Vec<i64>) -> Result<(), String> {
        for chunk in render_chunks(md) {
            match self.send_html(chat_id, &chunk.html, None) {
                Ok(id) => ids.push(id),
                Err(e) if !was_refused(&e) => return Err(e),
                Err(e) => {
                    eprintln!("telegram: HTML message rejected ({e}); resending as plain text");
                    let plain: String = chunk.plain.chars().take(tg_format::CHUNK_TARGET).collect();
                    ids.push(self.send(chat_id, &plain, false, None)?);
                }
            }
        }
        Ok(())
    }
}

/// Whether an error of [`Tg::call`] says that Telegram answered and did not take the message.
pub(crate) fn was_refused(error: &str) -> bool {
    error.contains(": HTTP 4")
}

/// Sends a Markdown message to `chat_id` (formatted, split, plain-text fallback).
pub fn send_telegram_message(chat_id: i64, text: &str) -> Result<(), String> {
    let Some(tg) = Tg::from_env() else {
        return Err("EVA_TELEGRAM_BOT_TOKEN not configured".into());
    };
    if chat_id == 0 {
        return Err("Telegram owner_chat_id is 0".into());
    }
    tg.send_markdown(chat_id, text).map(|_| ())
}

/// Kept for callers of the v0.4 converter (whole text, no splitting).
#[allow(dead_code)]
pub fn markdown_to_telegram_html(md: &str) -> String {
    tg_format::md_to_html(md)
}

// ---------------------------------------------------------------------------------------------
// Approval cards (pure views)
// ---------------------------------------------------------------------------------------------

/// What deciding a card does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardEffect {
    pub approve_label: String,
    pub decline_label: String,
    /// One yes/no question naming the real effect.
    pub question: String,
    /// `(approve command, reject command)` when the decision runs a command on the server.
    pub commands: Option<(String, String)>,
}

fn wb_run_id(card: &ApprovalCard) -> Option<String> {
    serde_json::from_str::<Value>(&card.action_payload_json).ok().and_then(|p| p["wb_run_id"].as_str().map(str::to_string)).filter(|r| !r.is_empty())
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

pub fn card_effect(card: &ApprovalCard) -> CardEffect {
    match (card.kind.as_str(), wb_run_id(card)) {
        ("wb_approval", Some(run)) => CardEffect {
            approve_label: format!("Approve run {}", short(&run, 18)),
            decline_label: format!("Reject run {}", short(&run, 18)),
            question: format!(
                "Approve Workbench run <code>{}</code>? Approving runs <code>wb approve {0}</code> on the server; rejecting runs <code>wb reject {0}</code>. Either asks you to confirm first.",
                tg_format::esc(&run)
            ),
            commands: Some((format!("wb approve {run}"), format!("wb reject {run}"))),
        },
        ("email_draft" | "slack_draft", _) => CardEffect {
            approve_label: "Approve draft".into(),
            decline_label: "Decline draft".into(),
            question: "Approve this draft? Approving only marks it approved — Eva sends nothing.".into(),
            commands: None,
        },
        ("wb_failure", Some(run)) if crate::approvals_exec::is_recheck_card(card) => CardEffect {
            approve_label: "Check again and deliver".into(),
            decline_label: "Dismiss".into(),
            question: format!(
                "Check again and deliver? This runs <code>wb resume {} --approve --recheck --bg</code> on the server: the checks run again on the finished work, without building again. If the finding is still there, the run is held back again and nothing is delivered. Dismiss only files the card.",
                tg_format::esc(&run)
            ),
            commands: Some((format!("wb resume {run} --approve --recheck --bg"), String::new())),
        },
        ("wb_failure" | "wb_stall", _) => CardEffect {
            approve_label: "Mark handled".into(),
            decline_label: "Dismiss".into(),
            question: "Mark this as handled? Either button only files the card; nothing runs.".into(),
            commands: None,
        },
        (crate::job_files::JOB_PICTURES_KIND, _) => CardEffect {
            approve_label: "Send them here".into(),
            decline_label: "No thanks".into(),
            question: "Send these pictures to you here? Nothing is sent if you say no.".into(),
            commands: None,
        },
        ("harness_tool", _) => CardEffect {
            approve_label: "Approve".into(),
            decline_label: "Decline".into(),
            question: "Allow this step? Approving lets Eva run it now; declining skips it.".into(),
            commands: None,
        },
        _ => CardEffect {
            approve_label: "Approve".into(),
            decline_label: "Decline".into(),
            question: "Approve this? Approving only marks the card approved; nothing runs.".into(),
            commands: None,
        },
    }
}

/// Callback data: `ap:<card id>:<action>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardAction {
    Approve,
    /// Approve and allow this tool type for the rest of this chat.
    ApproveSession,
    Decline,
    /// Second step; carries the minute (unix / 60) the confirm view was shown.
    ConfirmApprove(i64),
    ConfirmReject(i64),
    Back,
    /// v0.9.1, for a decision that may have run: read-only `wb status` of the run.
    CheckRun,
    /// v0.9.1: the owner checked; it went through.
    MarkDone,
    /// v0.9.1: run the same decision again (opens a confirm step).
    RunAgain,
    ConfirmRunAgain(i64),
}

pub fn callback_data(card_id: &str, action: &CardAction) -> String {
    let a = match action {
        CardAction::Approve => "y".to_string(),
        CardAction::ApproveSession => "ys".to_string(),
        CardAction::Decline => "n".to_string(),
        CardAction::ConfirmApprove(m) => format!("cy{m}"),
        CardAction::ConfirmReject(m) => format!("cn{m}"),
        CardAction::Back => "b".to_string(),
        CardAction::CheckRun => "k".to_string(),
        CardAction::MarkDone => "d".to_string(),
        CardAction::RunAgain => "r".to_string(),
        CardAction::ConfirmRunAgain(m) => format!("cr{m}"),
    };
    format!("ap:{card_id}:{a}")
}

pub fn parse_callback(data: &str) -> Option<(String, CardAction)> {
    let rest = data.strip_prefix("ap:")?;
    let (id, a) = rest.rsplit_once(':')?;
    if id.is_empty() {
        return None;
    }
    let action = match a {
        "y" => CardAction::Approve,
        "ys" => CardAction::ApproveSession,
        "n" => CardAction::Decline,
        "b" => CardAction::Back,
        "k" => CardAction::CheckRun,
        "d" => CardAction::MarkDone,
        "r" => CardAction::RunAgain,
        _ if a.starts_with("cr") => CardAction::ConfirmRunAgain(a[2..].parse().ok()?),
        _ if a.starts_with("cy") => CardAction::ConfirmApprove(a[2..].parse().ok()?),
        _ if a.starts_with("cn") => CardAction::ConfirmReject(a[2..].parse().ok()?),
        _ => return None,
    };
    Some((id.to_string(), action))
}

fn keyboard(rows: Vec<Vec<(String, String)>>) -> Value {
    json!({ "inline_keyboard": rows.into_iter().map(|r| r.into_iter().map(|(text, data)| json!({ "text": text, "callback_data": data })).collect::<Vec<_>>()).collect::<Vec<_>>() })
}

fn no_keyboard() -> Value {
    json!({ "inline_keyboard": [] })
}

/// How much of a card one message holds.
const CARD_TITLE: usize = 200;
const CARD_TEXT: usize = 3000;
/// How much of it stays after the answer.
const DECIDED_TEXT: usize = 600;
/// Said where a card does not fit. Nobody approves here what they cannot read here.
const TOO_LONG: &str = "Only the start of this step fits here. Open Eva to read all of it and approve it there.";

/// Everything a card says: its text, and for a file the lines that change.
fn card_text(card: &ApprovalCard) -> String {
    let payload = serde_json::from_str::<Value>(&card.action_payload_json).unwrap_or_default();
    let change = payload["change"].as_str().filter(|_| card.kind == "harness_tool").unwrap_or_default();
    eva_approvals::visible(&[card.body.trim(), change].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n"))
}

fn card_title(card: &ApprovalCard) -> String {
    eva_approvals::visible(card.title.trim())
}

/// Whether one message holds all of it.
fn fits(card: &ApprovalCard) -> bool {
    tg_format::tg_len(&card_title(card)) <= CARD_TITLE && tg_format::tg_len(card_text(card).trim()) <= CARD_TEXT
}

fn card_head(card: &ApprovalCard) -> String {
    let title = tg_format::shorten_text(&card_title(card), CARD_TITLE);
    let room = if card.status == "pending" { CARD_TEXT } else { DECIDED_TEXT };
    let text = tg_format::shorten_text(&card_text(card), room);
    let text = if text.is_empty() { text } else { format!("\n{}", tg_format::esc(&text)) };
    format!("<b>{}</b>{text}", tg_format::esc(&title))
}

/// A pending card: the question and its outcome-named buttons (plus an optional
/// "Allow in this chat" button when the card carries a `session_allow_key`).
pub fn card_view(card: &ApprovalCard) -> (String, Value) {
    let fx = card_effect(card);
    if !fits(card) {
        let html = format!("{}\n\n{TOO_LONG}", card_head(card));
        return (html, keyboard(vec![vec![(fx.decline_label, callback_data(&card.id, &CardAction::Decline))]]));
    }
    let html = format!("{}\n\n{}", card_head(card), fx.question);
    let mut rows = vec![vec![
        (fx.approve_label, callback_data(&card.id, &CardAction::Approve)),
        (fx.decline_label, callback_data(&card.id, &CardAction::Decline)),
    ]];
    if !crate::approvals_exec::offers_connected_reads(card) && crate::approvals_exec::session_allow_target(card).is_some() {
        rows.push(vec![(
            "Allow in this chat".to_string(),
            callback_data(&card.id, &CardAction::ApproveSession),
        )]);
    }
    let kb = keyboard(rows);
    (html, kb)
}

/// Pending card view that includes the configured interface address on Workbench notices when set.
pub fn card_view_with_url(card: &ApprovalCard, public_url: Option<&str>) -> (String, Value) {
    let (mut html, kb) = card_view(card);
    if card.kind.starts_with("wb_") {
        if let Some(url) = public_url.map(str::trim).filter(|u| !u.is_empty()) {
            let safe_href = tg_format::esc(url).replace('"', "&quot;");
            let safe_label = tg_format::esc(url);
            html.push_str(&format!("\n\nOpen <a href=\"{safe_href}\">{safe_label}</a>"));
        }
    }
    (html, kb)
}

/// Formats a plain-text Workbench notice with the configured interface address when set,
/// leaving the address out when it is not configured.
/// A "job finished" note goes out exactly as it was posted in the chat (it already says where to look).
pub fn format_workbench_notice(note: &str, public_url: Option<&str>) -> String {
    let Some(url) = public_url.map(str::trim).filter(|u| !u.is_empty()) else {
        return note.to_string();
    };
    if note.contains(crate::wb_plugin::FINISHED_LOOK_HINT) {
        return note.to_string();
    }
    let placeholder = "Open the Eva dashboard or send /inbox";
    if note.contains(placeholder) {
        note.replace(placeholder, &format!("Open {url} or send /inbox"))
    } else {
        format!("{note}\nOpen {url} or send /inbox")
    }
}

/// The deliberate second step for a decision that runs a command (`None` when this decision runs
/// nothing).
pub fn confirm_view(card: &ApprovalCard, approve: bool, now_minute: i64) -> Option<(String, Value)> {
    let (yes_cmd, no_cmd) = card_effect(card).commands?;
    let cmd = if approve { yes_cmd } else { no_cmd };
    if cmd.is_empty() {
        return None;
    }
    let action = if approve { CardAction::ConfirmApprove(now_minute) } else { CardAction::ConfirmReject(now_minute) };
    let html = format!(
        "{}\n\nConfirm: this runs <code>{}</code> on the server now. The button expires in {CONFIRM_TTL_MINUTES} minutes.",
        card_head(card),
        tg_format::esc(&cmd)
    );
    let kb = keyboard(vec![vec![(format!("Run: {cmd}"), callback_data(&card.id, &action)), ("Back".into(), callback_data(&card.id, &CardAction::Back))]]);
    Some((html, kb))
}

/// A decided card: the result state, no buttons.
pub fn decided_view(card: &ApprovalCard, line: &str) -> String {
    format!("{}\n\n<i>{}</i>", card_head(card), tg_format::esc(line))
}

fn status_word(status: &str) -> &str {
    match status {
        "approved" => "Approved",
        "executed" => "Approved and executed",
        "declined" => "Declined",
        "expired" => "Timed out",
        "deciding" | "executing" => "Being run now",
        "uncertain" => "Decided, but it may have run",
        other => other,
    }
}

/// v0.9.1: the view of a decision that may have run: the plain warning and three buttons.
pub fn uncertain_view(card: &ApprovalCard, row: Option<&crate::approvals_exec::ExecRow>) -> (String, Value) {
    let cmd = row.map(|r| crate::approvals_exec::display_command(&r.argv)).unwrap_or_default();
    let reason = row.and_then(|r| r.reason.clone()).unwrap_or_default();
    let html = format!(
        "{}\n\n<b>May have run — check the run before trying again.</b>\n<code>{}</code>{}",
        card_head(card),
        tg_format::esc(&cmd),
        if reason.is_empty() { String::new() } else { format!("\n<i>{}</i>", tg_format::esc(&short(&reason, 300))) }
    );
    let kb = keyboard(vec![
        vec![("Check run".into(), callback_data(&card.id, &CardAction::CheckRun)), ("Mark as done".into(), callback_data(&card.id, &CardAction::MarkDone))],
        vec![("Run again…".into(), callback_data(&card.id, &CardAction::RunAgain))],
    ]);
    (html, kb)
}

/// v0.9.1: the line and buttons for the end of a decision (pure).
pub fn outcome_view(card: &ApprovalCard, d: &crate::approvals_exec::Decided) -> (String, Value) {
    use crate::approvals_exec::Decided;
    match d {
        Decided::Recorded(c) if c.kind == crate::job_files::JOB_PICTURES_KIND && c.status == "approved" => {
            let line = c.decision_note.as_deref().filter(|n| !n.trim().is_empty()).unwrap_or("Approved via Telegram.");
            (decided_view(c, line), no_keyboard())
        }
        Decided::Recorded(c) if c.kind == "harness_tool" && c.status == "approved" && c.decision_note.as_deref() == Some("Allowed for this chat") => {
            (decided_view(c, "Allowed for this chat via Telegram."), no_keyboard())
        }
        Decided::Recorded(c) => (decided_view(c, &format!("{} via Telegram.", status_word(&c.status))), no_keyboard()),
        Decided::Expired(c, msg) => (decided_view(c, msg), no_keyboard()),
        Decided::NotFound => ("<i>This approval card no longer exists. Nothing was done.</i>".into(), no_keyboard()),
        Decided::Lost(c, row) => (decided_view(c, &crate::approvals_exec::lost_sentence(c, row.as_ref())), no_keyboard()),
        Decided::Ran(c, row) => match row.state.as_str() {
            "done" => {
                let mut line = if row.decision.as_deref() == Some("decline") {
                    format!("Rejected via Telegram — {} ran.", crate::approvals_exec::display_command(&row.argv))
                } else {
                    "Approved and executed via Telegram.".to_string()
                };
                if let Some(out) = row.output_excerpt.as_deref().filter(|o| !o.trim().is_empty()) {
                    line.push_str(&format!(" {}", short(out.trim(), 300)));
                }
                (decided_view(c, &line), no_keyboard())
            }
            "failed" => {
                let (html, kb) = card_view(c);
                (
                    format!("{html}\n\n<i>Not run: {} The card is still pending — choose again to retry.</i>", tg_format::esc(&short(row.reason.as_deref().unwrap_or(""), 300))),
                    kb,
                )
            }
            "uncertain" => uncertain_view(c, Some(row)),
            _ => (decided_view(card, "Being run now — nothing more was done here."), no_keyboard()),
        },
    }
}

fn tg_decider(chat_id: i64) -> crate::approvals_exec::Decider {
    crate::approvals_exec::Decider { actor: format!("tg:{chat_id}"), via: "telegram".into() }
}

/// Applies a decision exactly like `POST /api/approvals/{id}/decide` (same claim, same single
/// execution). Blocking.
fn decide_card(cfg: &EvaConfig, db: &EvaDb, card: &ApprovalCard, approve: bool, chat_id: i64) -> crate::approvals_exec::Decided {
    decide_card_with_session(cfg, db, card, approve, false, chat_id)
}

fn decide_card_with_session(
    cfg: &EvaConfig,
    db: &EvaDb,
    card: &ApprovalCard,
    approve: bool,
    allow_session: bool,
    chat_id: i64,
) -> crate::approvals_exec::Decided {
    let note = if approve && allow_session && crate::approvals_exec::session_allow_target(card).is_some() {
        None
    } else {
        Some(crate::approvals_exec::VIA_TELEGRAM)
    };
    match crate::approvals_exec::decide_with_session(
        cfg,
        db,
        &card.id,
        approve,
        note,
        &tg_decider(chat_id),
        None,
        None,
        allow_session,
    ) {
        Ok((d, _)) => {
            db.append_audit(&format!("tg:{chat_id}"), "tg_decide", &format!("card={} status={}", card.id, decided_status(&d)));
            d
        }
        Err(e) => {
            eprintln!("telegram: decision failed: {e}");
            crate::approvals_exec::Decided::Lost(card.clone(), None)
        }
    }
}

fn decided_status(d: &crate::approvals_exec::Decided) -> String {
    use crate::approvals_exec::Decided;
    match d {
        Decided::Recorded(c) | Decided::Expired(c, _) | Decided::Ran(c, _) | Decided::Lost(c, _) => c.status.clone(),
        Decided::NotFound => "not_found".into(),
    }
}

fn id8(id: &str) -> &str {
    &id[..id.len().min(8)]
}

fn now_minute() -> i64 {
    Utc::now().timestamp() / 60
}

/// The line a card shows while its decision runs a command.
fn running_line(cmd: &str) -> String {
    format!("<i>Running <code>{}</code>…</i>", tg_format::esc(cmd))
}

/// Shows `working` (HTML) on the card, runs the decision on its own thread (the poll loop stays
/// free) and edits the card to the outcome.
fn run_decision_async(cfg: &Arc<EvaConfig>, db: &EvaDb, tg: &Arc<Tg>, chat_id: i64, msg_id: i64, card: ApprovalCard, run: impl FnOnce(&EvaConfig, &EvaDb) -> crate::approvals_exec::Decided + Send + 'static, working: String) {
    let _ = tg.edit_html(chat_id, msg_id, &format!("{}\n\n{working}", card_head(&card)), Some(&no_keyboard()));
    let (cfg, db, tg) = (Arc::clone(cfg), db.clone(), Arc::clone(tg));
    std::thread::spawn(move || {
        let d = run(&cfg, &db);
        let (html, kb) = outcome_view(&card, &d);
        if let Err(e) = tg.edit_html(chat_id, msg_id, &html, Some(&kb)) {
            eprintln!("telegram: decision result edit failed: {e}");
        }
    });
}

pub(crate) fn handle_callback(cfg: &Arc<EvaConfig>, db: &EvaDb, tg: &Arc<Tg>, cq: &Value) {
    let cb_id = cq["id"].as_str().unwrap_or("");
    let from_id = cq["from"]["id"].as_i64().unwrap_or(0);
    let chat_id = cq["message"]["chat"]["id"].as_i64().unwrap_or(0);
    let msg_id = cq["message"]["message_id"].as_i64().unwrap_or(0);
    if !cfg.telegram.allowed_user_ids.contains(&from_id) {
        db.append_audit("telegram-guard", "unauthorized_callback_blocked", &format!("from_id={from_id} chat_id={chat_id}"));
        tg.answer_callback(cb_id, "Not allowed.", false);
        return;
    }
    let actor = format!("tg:{chat_id}");
    let data = cq["data"].as_str().unwrap_or("");
    // v0.9.1: "Run now" under a routine notice.
    if let Some((code, run_id)) = data.strip_prefix("rt:").and_then(|r| r.split_once(':')) {
        let Some(routine) = crate::routines::from_code(code) else {
            tg.answer_callback(cb_id, "This button is no longer valid.", false);
            return;
        };
        let (cfg2, db2) = (Arc::clone(cfg), db.clone());
        let line = crate::routines::run_now_from_notice(&cfg2, &db2, routine, run_id);
        tg.answer_callback(cb_id, &short(&line, 190), false);
        if let Some(text) = cq["message"]["text"].as_str() {
            let _ = tg.edit_html(chat_id, msg_id, &format!("{}\n\n<i>{}</i>", tg_format::esc(text), tg_format::esc(&line)), Some(&no_keyboard()));
        }
        return;
    }
    let Some((card_id, action)) = parse_callback(data) else {
        tg.answer_callback(cb_id, "This button is no longer valid.", false);
        return;
    };
    let Some(card) = db.get_approval(&card_id).ok().flatten() else {
        tg.answer_callback(cb_id, "This card no longer exists — nothing was done.", true);
        let _ = tg.edit_html(chat_id, msg_id, "<i>This approval card no longer exists. Nothing was done.</i>", Some(&no_keyboard()));
        return;
    };
    let row = crate::approvals_exec::load_row(db, &card.id).ok().flatten();
    // v0.9.1: follow-ups of a decision that may have run.
    match action {
        CardAction::CheckRun => {
            let check = crate::approvals_exec::check_run(cfg, &card);
            let detail = check["detail"].as_str().unwrap_or("").to_string();
            db.append_audit(&actor, "tg_check_run", &format!("card={} found={}", card.id, check["found"]));
            tg.answer_callback(cb_id, &short(&detail, 190), true);
            if row.as_ref().is_some_and(|r| r.state == "uncertain") {
                let (html, kb) = uncertain_view(&card, row.as_ref());
                let _ = tg.edit_html(chat_id, msg_id, &format!("{html}\n\n<i>Checked: {}</i>", tg_format::esc(&detail)), Some(&kb));
            }
            return;
        }
        CardAction::MarkDone => {
            match crate::approvals_exec::mark_done(db, &card.id, &tg_decider(chat_id)) {
                Ok(crate::approvals_exec::Claim::Won { card: c, .. }) => {
                    db.append_audit(&actor, "approval_mark_done", &format!("card={} via=telegram", card.id));
                    let _ = tg.edit_html(chat_id, msg_id, &decided_view(&c, "Marked as done after checking the run."), Some(&no_keyboard()));
                    tg.answer_callback(cb_id, "Marked as done.", false);
                }
                _ => tg.answer_callback(cb_id, "Only a decision that may have run can be marked as done — nothing changed.", true),
            }
            return;
        }
        CardAction::RunAgain => {
            let Some(r) = row.as_ref().filter(|r| r.state == "uncertain" || r.state == "failed") else {
                tg.answer_callback(cb_id, "Nothing to run again — nothing was done.", true);
                return;
            };
            let cmd = crate::approvals_exec::display_command(&r.argv);
            let html = format!(
                "{}\n\nConfirm: this runs <code>{}</code> on the server again. Check the run first if you haven't. The button expires in {CONFIRM_TTL_MINUTES} minutes.",
                card_head(&card),
                tg_format::esc(&cmd)
            );
            let kb = keyboard(vec![vec![(format!("Run again: {cmd}"), callback_data(&card.id, &CardAction::ConfirmRunAgain(now_minute()))), ("Back".into(), callback_data(&card.id, &CardAction::Back))]]);
            let _ = tg.edit_html(chat_id, msg_id, &html, Some(&kb));
            tg.answer_callback(cb_id, "Confirm on the next button.", false);
            return;
        }
        CardAction::ConfirmRunAgain(m) => {
            if now_minute() - m > CONFIRM_TTL_MINUTES {
                let (html, kb) = uncertain_view(&card, row.as_ref());
                let _ = tg.edit_html(chat_id, msg_id, &format!("{html}\n\n<i>That confirmation expired — nothing was done.</i>"), Some(&kb));
                tg.answer_callback(cb_id, "That confirmation expired — nothing was done.", true);
                return;
            }
            let Some(r) = row.as_ref().filter(|r| r.state == "uncertain" || r.state == "failed") else {
                tg.answer_callback(cb_id, "Nothing to run again — nothing was done.", true);
                return;
            };
            let cmd = crate::approvals_exec::display_command(&r.argv);
            tg.answer_callback(cb_id, "Running again…", false);
            let id = card.id.clone();
            run_decision_async(cfg, db, tg, chat_id, msg_id, card, move |c, d| {
                crate::approvals_exec::retry(c, d, &id, &tg_decider(chat_id), None).unwrap_or(crate::approvals_exec::Decided::NotFound)
            }, running_line(&cmd));
            return;
        }
        CardAction::Back if row.as_ref().is_some_and(|r| r.state == "uncertain") => {
            let (html, kb) = uncertain_view(&card, row.as_ref());
            let _ = tg.edit_html(chat_id, msg_id, &html, Some(&kb));
            tg.answer_callback(cb_id, "", false);
            return;
        }
        _ => {}
    }
    if card.status == "uncertain" {
        let (html, kb) = uncertain_view(&card, row.as_ref());
        let _ = tg.edit_html(chat_id, msg_id, &html, Some(&kb));
        tg.answer_callback(cb_id, "This decision may already have run — check the run first. Nothing was done.", true);
        db.append_audit(&actor, "tg_stale_card_press", &format!("card={} status={}", card.id, card.status));
        return;
    }
    if card.status != "pending" {
        let line = match card.status.as_str() {
            "deciding" | "executing" => crate::approvals_exec::lost_sentence(&card, row.as_ref()),
            "expired" => "This approval timed out before your answer arrived — nothing was run.".to_string(),
            _ => {
                let when = card.decided_at.as_deref().map(|d| format!(" ({d})")).unwrap_or_default();
                format!("Already {}{when} — nothing was done.", status_word(&card.status).to_lowercase())
            }
        };
        tg.answer_callback(cb_id, &short(&line, 190), true);
        let _ = tg.edit_html(chat_id, msg_id, &decided_view(&card, &line), Some(&no_keyboard()));
        db.append_audit(&actor, "tg_stale_card_press", &format!("card={} status={}", card.id, card.status));
        return;
    }
    let approve = matches!(action, CardAction::Approve | CardAction::ApproveSession | CardAction::ConfirmApprove(_));
    let allow_session = matches!(action, CardAction::ApproveSession);
    // A message from an older Eva can still have the button.
    if approve && !fits(&card) {
        let (html, kb) = card_view(&card);
        let _ = tg.edit_html(chat_id, msg_id, &html, Some(&kb));
        tg.answer_callback(cb_id, TOO_LONG, true);
        return;
    }
    match action {
        CardAction::Back => {
            let (html, kb) = card_view(&card);
            let _ = tg.edit_html(chat_id, msg_id, &html, Some(&kb));
            tg.answer_callback(cb_id, "", false);
        }
        CardAction::Approve | CardAction::Decline if confirm_view(&card, approve, now_minute()).is_some() => {
            if let Some((html, kb)) = confirm_view(&card, approve, now_minute()) {
                let _ = tg.edit_html(chat_id, msg_id, &html, Some(&kb));
            }
            tg.answer_callback(cb_id, "Confirm on the next button.", false);
        }
        CardAction::ConfirmApprove(m) | CardAction::ConfirmReject(m) if now_minute() - m > CONFIRM_TTL_MINUTES || confirm_view(&card, approve, now_minute()).is_none() => {
            let (html, kb) = card_view(&card);
            let _ = tg.edit_html(chat_id, msg_id, &format!("{html}\n\n<i>That confirmation expired — nothing was done. Choose again.</i>"), Some(&kb));
            tg.answer_callback(cb_id, "That confirmation expired — nothing was done.", true);
        }
        CardAction::ConfirmApprove(_) | CardAction::ConfirmReject(_) => {
            let cmd = card_effect(&card).commands.map(|(y, n)| if approve { y } else { n }).unwrap_or_default();
            tg.answer_callback(cb_id, "Running…", false);
            let c2 = card.clone();
            run_decision_async(cfg, db, tg, chat_id, msg_id, card, move |c, d| decide_card(c, d, &c2, approve, chat_id), running_line(&cmd));
        }
        CardAction::Approve if card.kind == crate::job_files::JOB_PICTURES_KIND => {
            // Uploading can take a while: the poll loop stays free.
            tg.answer_callback(cb_id, "Sending…", false);
            let c2 = card.clone();
            run_decision_async(cfg, db, tg, chat_id, msg_id, card, move |c, d| decide_card(c, d, &c2, true, chat_id), "<i>Sending the pictures…</i>".to_string());
        }
        _ => {
            let d = decide_card_with_session(cfg, db, &card, approve, allow_session, chat_id);
            let (html, kb) = outcome_view(&card, &d);
            let _ = tg.edit_html(chat_id, msg_id, &html, Some(&kb));
            match &d {
                crate::approvals_exec::Decided::Expired(_, msg) => {
                    tg.answer_callback(cb_id, &short(msg, 190), true);
                }
                crate::approvals_exec::Decided::Recorded(c)
                    if allow_session
                        && c.status == "approved"
                        && c.decision_note.as_deref() == Some("Allowed for this chat") =>
                {
                    tg.answer_callback(cb_id, "Allowed for this chat", false);
                }
                _ => {
                    tg.answer_callback(cb_id, status_word(&decided_status(&d)), false);
                }
            }
        }
    }
}

/// v0.9.1: a routine's "didn't run" notice with a Run now button.
pub fn send_routine_notice(cfg: &EvaConfig, run: &crate::routines::RunRecord, text: &str) -> Result<(), String> {
    if !cfg.telegram.enabled || cfg.telegram.owner_chat_id == 0 {
        return Err("Telegram is not set up".into());
    }
    let Some(tg) = Tg::from_env() else { return Err("EVA_TELEGRAM_BOT_TOKEN not configured".into()) };
    let kb = keyboard(vec![vec![("Run now".into(), format!("rt:{}:{}", crate::routines::code(&run.routine), run.id))]]);
    tg.send_html(cfg.telegram.owner_chat_id, &format!("{} Run now?", tg_format::esc(text)), Some(&kb)).map(|_| ())
}

/// v0.9.1: one plain line to the owner (connector notices).
pub fn send_owner_text(cfg: &EvaConfig, text: &str) -> Result<(), String> {
    if !cfg.telegram.enabled || cfg.telegram.owner_chat_id == 0 {
        return Err("Telegram is not set up".into());
    }
    let Some(tg) = Tg::from_env() else { return Err("EVA_TELEGRAM_BOT_TOKEN not configured".into()) };
    tg.send_html(cfg.telegram.owner_chat_id, &tg_format::esc(text), None).map(|_| ())
}

/// Returns true when `now_utc` falls inside the configured Telegram quiet hours.
pub fn is_quiet_hours_at(cfg: &EvaConfig, now_utc: DateTime<Utc>) -> bool {
    cfg.telegram.is_quiet_hour(now_utc.hour())
}

/// Picks the chat ID for an approval push: when the turn started in Telegram (`tg:<chat_id>`),
/// sends to that same chat; otherwise uses `cfg.telegram.owner_chat_id`.
pub fn chat_id_for_actor(cfg: &EvaConfig, actor: &str) -> Option<i64> {
    if let Some(rest) = actor.strip_prefix("tg:") {
        if let Ok(id) = rest.trim().parse::<i64>() {
            if id != 0 {
                return Some(id);
            }
        }
    }
    if cfg.telegram.owner_chat_id != 0 {
        Some(cfg.telegram.owner_chat_id)
    } else {
        None
    }
}

/// Sends one card (with buttons) as a new message.
fn send_card(tg: &Tg, chat_id: i64, card: &ApprovalCard) -> Result<i64, String> {
    let (html, kb) = card_view(card);
    tg.send_html(chat_id, &html, Some(&kb))
}

/// Sends one pending `harness_tool` approval card to Telegram when the bot is enabled, outside
/// quiet hours, and a target chat + token are available. Returns `Ok(Some((chat_id, msg_id)))` when
/// sent, or `Ok(None)` when skipped (bot off, quiet hours, no chat, or no token).
pub fn send_harness_approval(
    cfg: &EvaConfig,
    card: &ApprovalCard,
    actor: &str,
) -> Result<Option<(i64, i64)>, String> {
    send_harness_approval_with_client(cfg, card, actor, Utc::now(), None)
}

/// Injectable-clock and injectable-client variant of [`send_harness_approval`] for tests.
pub fn send_harness_approval_with_client(
    cfg: &EvaConfig,
    card: &ApprovalCard,
    actor: &str,
    now_utc: DateTime<Utc>,
    tg_override: Option<&Tg>,
) -> Result<Option<(i64, i64)>, String> {
    if !cfg.telegram.enabled || is_quiet_hours_at(cfg, now_utc) {
        return Ok(None);
    }
    let Some(chat_id) = chat_id_for_actor(cfg, actor) else {
        return Ok(None);
    };
    let owned;
    let tg = match tg_override {
        Some(c) => c,
        None => {
            let Some(c) = Tg::from_config(cfg) else {
                return Ok(None);
            };
            owned = c;
            &owned
        }
    };
    let msg_id = send_card(tg, chat_id, card)?;
    Ok(Some((chat_id, msg_id)))
}

/// Spawns a non-blocking background thread to forward a pending approval card to Telegram when
/// Telegram is enabled and a target chat is configured. When `sent_slot` is provided, the sent
/// `(chat_id, msg_id)` pair is stored there once delivery completes so timeout/cancel handlers
/// can update the card later.
pub fn spawn_approval_notification(
    cfg: EvaConfig,
    card: ApprovalCard,
    actor: String,
    sent_slot: Option<Arc<Mutex<Option<(i64, i64)>>>>,
    tg_override: Option<Arc<Tg>>,
) {
    if !cfg.telegram.enabled || chat_id_for_actor(&cfg, &actor).is_none() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("eva-tg-approval".into())
        .spawn(move || {
            let res = match tg_override.as_deref() {
                Some(tg) => {
                    send_harness_approval_with_client(&cfg, &card, &actor, Utc::now(), Some(tg))
                }
                None => send_harness_approval(&cfg, &card, &actor),
            };
            match res {
                Ok(Some(sent)) => {
                    if let Some(slot) = sent_slot {
                        if let Ok(mut guard) = slot.lock() {
                            *guard = Some(sent);
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    eprintln!("telegram: harness approval push failed: {e}");
                }
            }
        });
}

/// Best-effort update of a sent Telegram approval card after its wait window expires.
pub fn mark_harness_approval_expired(
    cfg: &EvaConfig,
    card: &ApprovalCard,
    chat_id: i64,
    msg_id: i64,
    tg_override: Option<&Tg>,
) {
    mark_harness_approval_closed(
        cfg,
        card,
        chat_id,
        msg_id,
        "Timed out waiting for your approval — nothing was run.",
        tg_override,
    );
}

/// Best-effort update of a sent Telegram approval card with a custom terminal status line.
pub fn mark_harness_approval_closed(
    cfg: &EvaConfig,
    card: &ApprovalCard,
    chat_id: i64,
    msg_id: i64,
    note: &str,
    tg_override: Option<&Tg>,
) {
    let owned;
    let tg = match tg_override {
        Some(c) => c,
        None => {
            let Some(c) = Tg::from_config(cfg) else {
                return;
            };
            owned = c;
            &owned
        }
    };
    let html = decided_view(card, note);
    let _ = tg.edit_html(chat_id, msg_id, &html, Some(&no_keyboard()));
}

/// Sentinel pushes (v0.9.0): each new Workbench note goes out as its approval card with buttons;
/// a note without a matching pending card is sent as text, as before.
pub fn push_sentinel_notes(cfg: &EvaConfig, db: &EvaDb, notes: &[String]) {
    push_sentinel_notes_with_client(cfg, db, notes, Utc::now(), None);
}

/// Injectable-clock and injectable-client variant of [`push_sentinel_notes`] for tests.
pub fn push_sentinel_notes_with_client(
    cfg: &EvaConfig,
    db: &EvaDb,
    notes: &[String],
    now_utc: DateTime<Utc>,
    tg_override: Option<&Tg>,
) {
    if !cfg.telegram.enabled || cfg.telegram.owner_chat_id == 0 || notes.is_empty() {
        return;
    }
    if is_quiet_hours_at(cfg, now_utc) {
        return;
    }
    let owned;
    let tg = match tg_override {
        Some(c) => c,
        None => {
            let Some(c) = Tg::from_config(cfg) else {
                return;
            };
            owned = c;
            &owned
        }
    };
    let public_url = cfg.server.effective_public_url();
    let pending: Vec<ApprovalCard> = db.list_approvals(100).unwrap_or_default().into_iter().filter(|c| c.status == "pending").collect();
    for note in notes {
        let sent = match pending.iter().find(|c| note.starts_with(&c.title)) {
            Some(card) => {
                let (html, kb) = card_view_with_url(card, public_url);
                tg.send_html(cfg.telegram.owner_chat_id, &html, Some(&kb)).map(|_| ())
            }
            None => {
                let formatted = format_workbench_notice(note, public_url);
                tg.send_markdown(cfg.telegram.owner_chat_id, &formatted).map(|_| ())
            }
        };
        if let Err(e) = sent {
            eprintln!("telegram: sentinel push failed: {e}");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Progress message
// ---------------------------------------------------------------------------------------------

fn elapsed_text(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The progress message for a snapshot (pure): the live line with elapsed time, then up to three
/// finished steps.
pub fn render_progress(snap: Option<&ActivitySnapshot>, fallback_label: &str, elapsed_secs: u64, now_ms: i64) -> String {
    let label = match snap {
        Some(s) => activity::live_label(s, now_ms),
        None => fallback_label.to_string(),
    };
    let mut lines = vec![format!("<i>{}</i> · {}", tg_format::esc(&label), elapsed_text(elapsed_secs))];
    if let Some(s) = snap {
        for r in s.recent.iter().take(3) {
            let mark = match r.kind.as_str() {
                "source_failed" | "tool_failed" | "failover" => "✗",
                "source_skipped" => "–",
                _ => "✓",
            };
            let secs = r.secs.filter(|s| *s > 0).map(|s| format!(" · {s}s")).unwrap_or_default();
            lines.push(format!("{mark} {}{secs}", tg_format::esc(&r.label)));
        }
    }
    lines.join("\n")
}

struct Board {
    snap: Option<ActivitySnapshot>,
    label: String,
    started: Instant,
    msg_id: Option<i64>,
    shown: String,
    last_edit: Option<Instant>,
    done: bool,
}

/// Typing indicator + the one progress message, until `board.done`.
fn presence_loop(tg: &Tg, chat_id: i64, board: &Mutex<Board>) {
    let mut last_typing: Option<Instant> = None;
    loop {
        let (done, text, msg_id, can_show) = {
            let b = board.lock().unwrap_or_else(|p| p.into_inner());
            let text = render_progress(b.snap.as_ref(), &b.label, b.started.elapsed().as_secs(), activity::now_ms());
            let due = match (b.msg_id, b.last_edit) {
                (Some(0), _) => false, // gave up on a progress message for this job
                (None, _) => b.started.elapsed() >= PROGRESS_DELAY,
                (Some(_), Some(t)) => t.elapsed() >= EDIT_INTERVAL && text != b.shown,
                (Some(_), None) => true,
            };
            (b.done, text, b.msg_id, due)
        };
        if done {
            return;
        }
        if last_typing.is_none_or(|t| t.elapsed() >= TYPING_EVERY) {
            tg.typing(chat_id);
            last_typing = Some(Instant::now());
        }
        if can_show {
            let res = match msg_id {
                None => tg.send_html(chat_id, &text, None).map(Some),
                Some(id) => tg.edit_html(chat_id, id, &text, None).map(|_| Some(id)),
            };
            let mut b = board.lock().unwrap_or_else(|p| p.into_inner());
            match res {
                Ok(id) => {
                    b.msg_id = id;
                    b.shown = text;
                }
                Err(e) => eprintln!("telegram: progress update failed: {e}"),
            }
            // Count failures too, so a refusing API is not hammered.
            b.last_edit = Some(Instant::now());
            if b.msg_id.is_none() && b.started.elapsed() >= PROGRESS_DELAY {
                b.msg_id = Some(0); // give up on a progress message for this job
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

// ---------------------------------------------------------------------------------------------
// Jobs (one at a time)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Job {
    Turn(String),
    Brief,
    Compact,
    Verify(String),
    Wb(String, String),
}

impl Job {
    fn label(&self) -> String {
        match self {
            Job::Turn(_) => "Working".into(),
            Job::Brief => "Running the brief: Slack, Gmail and Gleap in parallel".into(),
            Job::Compact => "Compacting memory".into(),
            Job::Verify(_) => "Checking the text".into(),
            Job::Wb(..) => "Starting the coding task".into(),
        }
    }
}

struct Active {
    chat_id: i64,
    /// Only chat turns can be cancelled; briefs, compaction, checks and hand-offs run to the end.
    stoppable: bool,
    cancel: eva_harness::Cancel,
    board: Arc<Mutex<Board>>,
}

fn active() -> &'static Mutex<Option<Active>> {
    static A: OnceLock<Mutex<Option<Active>>> = OnceLock::new();
    A.get_or_init(|| Mutex::new(None))
}

/// Live line of the running job, if any.
fn active_line() -> Option<String> {
    let guard = active().lock().ok()?;
    let a = guard.as_ref()?;
    let b = a.board.lock().ok()?;
    Some(match &b.snap {
        Some(s) => activity::live_label(s, activity::now_ms()),
        None => b.label.clone(),
    } + &format!(" · {}", elapsed_text(b.started.elapsed().as_secs())))
}

fn start_job(cfg: &Arc<EvaConfig>, db: &EvaDb, tg: Arc<Tg>, chat_id: i64, job: Job) {
    let mut guard = active().lock().unwrap_or_else(|p| p.into_inner());
    if guard.is_some() {
        drop(guard);
        let line = active_line().unwrap_or_else(|| "working".into());
        let _ = tg.send_html(
            chat_id,
            &format!("Still on your last message — <i>{}</i>.\nSend /stop to cancel it, or wait for the answer.", tg_format::esc(&line)),
            None,
        );
        return;
    }
    let cancel = eva_harness::Cancel::new();
    let board = Arc::new(Mutex::new(Board {
        snap: None,
        label: job.label(),
        started: Instant::now(),
        msg_id: None,
        shown: String::new(),
        last_edit: None,
        done: false,
    }));
    *guard = Some(Active { chat_id, stoppable: matches!(job, Job::Turn(_)), cancel: cancel.clone(), board: board.clone() });
    drop(guard);
    let (cfg, db) = (Arc::clone(cfg), db.clone());
    std::thread::spawn(move || {
        // Whatever happens below, the bot is free for the next message afterwards.
        let _free = ActiveSlot;
        let presence = {
            let (tg, board) = (tg.clone(), board.clone());
            std::thread::spawn(move || presence_loop(&tg, chat_id, &board))
        };
        let reply = run_job_guarded(&cfg, &db, chat_id, &job, &board, &cancel);
        board.lock().unwrap_or_else(|p| p.into_inner()).done = true;
        let _ = presence.join();
        if let Err(e) = tg.send_markdown(chat_id, &reply) {
            eprintln!("telegram: reply failed: {e}");
        }
        let progress_id = board.lock().unwrap_or_else(|p| p.into_inner()).msg_id.filter(|id| *id > 0);
        if let Some(id) = progress_id {
            if tg.delete(chat_id, id).is_err() {
                let _ = tg.edit_html(chat_id, id, "<i>Done.</i>", None);
            }
        }
    });
}

/// Clears the running job when dropped, also when the job's thread panics.
struct ActiveSlot;

impl Drop for ActiveSlot {
    fn drop(&mut self) {
        *active().lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

/// [`run_job`] that answers in plain words when the job panics (a chat turn already answers for
/// itself; this covers the other jobs and anything around them).
fn run_job_guarded(cfg: &EvaConfig, db: &EvaDb, chat_id: i64, job: &Job, board: &Arc<Mutex<Board>>, cancel: &eva_harness::Cancel) -> String {
    // Unwind safety: the job shares the read-only config, the database and two poison-tolerant locks.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_job(cfg, db, chat_id, job, board, cancel))) {
        Ok(reply) => reply,
        Err(payload) => {
            eprintln!("telegram: job \"{}\" crashed: {}", job.label(), activity::panic_reason(payload.as_ref()));
            activity::TURN_CRASHED_TEXT.to_string()
        }
    }
}

/// The answer to `/auth` about Google, or `None` when the sign-in needs work and the brief says so.
fn google_auth_text(cfg: &EvaConfig, signed_in: bool) -> Option<String> {
    let signs_in = match cfg.google_sign_in_lane().map(|l| l.kind) {
        Some(LaneKind::Vertex { project_id, model, .. }) if signed_in => Some(format!(
            "Google Vertex sign-in is active (project: {project_id}, model: {model}).\nWhen it expires, refresh it on this server with:\n`gcloud auth application-default login --no-launch-browser`"
        )),
        Some(_) => return None,
        None => None,
    };
    let keyed = cfg.effective_lanes().into_iter().filter(|l| l.enabled).filter_map(|lane| match lane.kind {
        LaneKind::Vertex { api_key: Some(key), model, .. } if key.is_empty() => Some(format!("{model}: {}", eva_router::GOOGLE_KEY_MISSING)),
        LaneKind::Vertex { api_key: Some(_), model, .. } => Some(format!("Google Vertex signs in with an API key (model: {model}). It does not expire by itself.")),
        _ => None,
    });
    let lines: Vec<String> = signs_in.into_iter().chain(keyed).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Footer added to a Telegram reply when Google needs a sign-in for the Vertex model.
pub const ADC_EXPIRED_FOOTER: &str =
    "_Google needs a sign-in for your Vertex model, so a backup model answered this. Sign in on the computer that runs Eva with `gcloud auth application-default login --no-launch-browser`._";

/// Plain Telegram reply for `/verify`.
pub fn format_verify_reply(v: &crate::evidence_gate::EvidenceVerdict) -> String {
    let status = match v.verdict.as_str() {
        "SAFE" if v.send_allowed => "Ready to send",
        "WARN" => "Needs review",
        _ => "Held for manual review",
    };
    let hz = if v.hazards.is_empty() {
        "- None".into()
    } else {
        v.hazards.iter().map(|h| format!("- {h}")).collect::<Vec<_>>().join("\n")
    };
    let judge_line = if v.judge_model.trim().is_empty() {
        String::new()
    } else {
        format!("\n**Judge:** `{}`", v.judge_model.trim())
    };
    format!(
        "**Check result: {status}** ({}% evidence · {}ms){judge_line}\n**Summary:** {}\n**Issues found:**\n{}",
        v.evidence_sufficiency_pct, v.duration_ms, v.summary, hz
    )
}

fn run_job(cfg: &EvaConfig, db: &EvaDb, chat_id: i64, job: &Job, board: &Arc<Mutex<Board>>, cancel: &eva_harness::Cancel) -> String {
    let actor = format!("tg:{chat_id}");
    match job {
        Job::Turn(text) => {
            let sink_board = board.clone();
            let rec = TurnRecorder::start_with_stop(
                db,
                "eva",
                "",
                Box::new(move |s| sink_board.lock().unwrap_or_else(|p| p.into_inner()).snap = Some(s.clone())),
                cancel.clone(),
            );
            match activity::run_turn_recorded(cfg, db, "eva", "", &actor, text, &no_progress, &rec) {
                Ok((msg, adc_expired)) if adc_expired => {
                    format!("{}\n\n{ADC_EXPIRED_FOOTER}", msg.for_notices_mode(false).content)
                }
                Ok((msg, _)) => msg.for_notices_mode(false).content,
                Err(e) if e == STOPPED_ERR => "Stopped — nothing was saved.".into(),
                Err(e) => format!("Eva error: {e}"),
            }
        }
        Job::Brief => build_morning_brief(cfg, db),
        Job::Compact => match crate::agent_spaces::routes::of(cfg, db, "eva").and_then(|lanes| crate::memory::compact_dot_history_lanes(&lanes, db, "eva")) {
            Ok(s) => format!("Compaction done:\n{s}"),
            Err(e) => format!("Compaction failed: {e}"),
        },
        Job::Verify(payload) => {
            let v = crate::evidence_gate::run_evidence_gate_lanes(
                &cfg.answering_lanes(),
                &crate::evidence_gate::EvidenceCheckInput {
                    title: "Telegram /verify Check".into(),
                    diff_or_artifact: payload.clone(),
                    execution_log: payload.clone(),
                    proposed_message: payload.clone(),
                    run_id: None,
                },
            );
            db.append_audit(&actor, "tg_evidence_verify", &format!("verdict={} evidence={}%", v.verdict, v.evidence_sufficiency_pct));
            crate::runs::store_evidence_check(db, &v, "Telegram /verify Check", "telegram", &actor, None, None);
            format_verify_reply(&v)
        }
        Job::Wb(repo, task) => {
            // v0.9.4: the run route applies; the task text is the owner's own words, so its cue counts.
            let policy = crate::route::launch_policy(cfg, db, Some(task.as_str()));
            let profile = if policy == crate::route::POLICY_AGY_ONLY { crate::route::AGY_PROFILE.to_string() } else { crate::route::first_pick(cfg, db).0 };
            let wb = crate::route::effective_workbench(cfg, db);
            match wb_plugin::launch_wb_task(&wb, repo, &profile, "explain-loop", task, policy, eva_worklevel::current_level(&db.data_dir())) {
                Ok(out) => {
                    crate::route::record_launch(db, "telegram", &actor, repo, &profile, "explain-loop", policy, task, &out, None);
                    db.append_audit(&actor, "tg_launch_wb", &format!("repo={repo} profile={profile} policy={policy} task={task}"));
                    format!("Started the coding task:\n{out}")
                }
                Err(e) => format!("Could not start the coding task: {e}"),
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Messages and commands
// ---------------------------------------------------------------------------------------------

pub const HELP: &str = "**Eva** — your 24/7 assistant.\n\n**Commands**\n- `/status` — what I'm doing now, Workbench runs, and model status\n- `/stop` — cancel the running request\n- `/inbox` — pending approvals, each with its buttons\n- `/runs` — Workbench runs: what is running, its stage, recent results\n- `/brief` — full brief across Slack, Gmail, Gleap, Workbench, and models\n- `/omp <question>` — ask the read-only live tool helper\n- `/wb <repo> <task>` — start a coding task in Workbench\n- `/compact` · `/recall <query>` — memory\n- `/verify <text>` — check a draft or change for risks before sending\n- `/auth` — Google Vertex sign-in status\n\nOr just write to me (e.g. `check slack`). Approval buttons name what they do; anything that runs a command on the server asks you to confirm first.";

fn handle_message(cfg: &Arc<EvaConfig>, db: &EvaDb, tg: &Arc<Tg>, msg: &Value) {
    let from_id = msg["from"]["id"].as_i64().unwrap_or(0);
    let chat_id = msg["chat"]["id"].as_i64().unwrap_or(0);
    let text = msg["text"].as_str().unwrap_or("").trim().to_string();
    if text.is_empty() || chat_id == 0 {
        return;
    }
    // HARD OWNER ALLOWLIST: reject any unauthorized Telegram user silently!
    if !cfg.telegram.allowed_user_ids.contains(&from_id) {
        db.append_audit("telegram-guard", "unauthorized_blocked", &format!("from_id={from_id} chat_id={chat_id}"));
        return;
    }
    // "/cmd@YourEvaBot args" -> "/cmd args"
    let text = match text.split_once(' ') {
        Some((head, rest)) if head.starts_with('/') => format!("{} {rest}", head.split('@').next().unwrap_or(head)),
        None if text.starts_with('/') => text.split('@').next().unwrap_or(&text).to_string(),
        _ => text,
    };
    let reply = |md: &str| {
        if let Err(e) = tg.send_markdown(chat_id, md) {
            eprintln!("telegram: reply failed: {e}");
        }
    };
    let t = text.as_str();
    match t {
        "/start" | "/help" => return reply(HELP),
        "/stop" => {
            let guard = active().lock().unwrap_or_else(|p| p.into_inner());
            match guard.as_ref() {
                Some(a) if a.chat_id == chat_id && !a.stoppable => {
                    return reply("This one can't be stopped mid-way (it may already have changed something); it will finish on its own.");
                }
                Some(a) if a.chat_id == chat_id => {
                    a.cancel.stop_by_person();
                    let label = a.board.lock().map(|b| b.label.clone()).unwrap_or_default();
                    drop(guard);
                    db.append_audit(&format!("tg:{chat_id}"), "tg_stop", &label);
                    return reply("Stopping… A live tool check stops right away; a model call already in flight finishes first and its answer is discarded.");
                }
                _ => return reply("Nothing is running."),
            }
        }
        "/inbox" => {
            let pending: Vec<ApprovalCard> = db.list_approvals(200).unwrap_or_default().into_iter().filter(|c| c.status == "pending").collect();
            if pending.is_empty() {
                return reply("Inbox zero — no pending approvals.");
            }
            reply(&if pending.len() > INBOX_MAX {
                format!("**{} pending approvals** — showing the newest {INBOX_MAX}.", pending.len())
            } else {
                format!("**{} pending approval{}**", pending.len(), if pending.len() == 1 { "" } else { "s" })
            });
            for c in pending.iter().take(INBOX_MAX) {
                if let Err(e) = send_card(tg, chat_id, c) {
                    eprintln!("telegram: card send failed: {e}");
                }
            }
            return;
        }
        "/status" | "/auth" => {
            let (cfg, db, tg) = (Arc::clone(cfg), db.clone(), Arc::clone(tg));
            let auth = t == "/auth";
            std::thread::spawn(move || {
                tg.typing(chat_id);
                let now = match active_line() {
                    Some(l) => format!("**Now:** {l} — /stop cancels it.\n\n"),
                    None => "**Now:** idle.\n\n".into(),
                };
                let adc = probe_vertex_for_config(&cfg);
                let body = if let Some(text) = auth.then(|| google_auth_text(&cfg, adc.reachable)).flatten() {
                    text
                } else {
                    build_quick_brief(&cfg, &db)
                };
                let _ = tg.send_markdown(chat_id, &format!("{now}{body}"));
            });
            return;
        }
        "/runs" => {
            // v0.9.2: Workbench runs (read-only `wb status`), plain words.
            let (cfg, db, tg) = (Arc::clone(cfg), db.clone(), Arc::clone(tg));
            std::thread::spawn(move || {
                tg.typing(chat_id);
                let mut list = crate::runs::list_runs(&cfg, &db, "all", 100);
                list["route"] = crate::route::overview_route(&cfg, &db);
                if let Err(e) = tg.send_markdown(chat_id, &crate::runs::telegram_runs_text(&list)) {
                    eprintln!("telegram: /runs reply failed: {e}");
                }
            });
            return;
        }
        "/brief" => return start_job(cfg, db, Arc::clone(tg), chat_id, Job::Brief),
        "/compact" => return start_job(cfg, db, Arc::clone(tg), chat_id, Job::Compact),
        _ => {}
    }
    if let Some(q) = t.strip_prefix("/recall ") {
        let hits = db.search_archive(q.trim(), 5).unwrap_or_default();
        return reply(&if hits.is_empty() {
            format!("No archived memory matching `{}`.", q.trim())
        } else {
            hits.iter().map(|h| format!("**{} — {}**\n{}", h.source, h.topic, h.summary)).collect::<Vec<_>>().join("\n\n")
        });
    }
    if let Some(arg) = t.strip_prefix("/approve ").or_else(|| t.strip_prefix("/decline ")) {
        let approve = t.starts_with("/approve ");
        let prefix = arg.trim();
        let cards = db.list_approvals(200).unwrap_or_default();
        let Some(card) = cards.into_iter().find(|c| !prefix.is_empty() && (c.id.starts_with(prefix) || c.id == prefix)) else {
            return reply(&format!("No approval card matching `{prefix}`."));
        };
        if card.status != "pending" {
            return reply(&format!("Card `{}` is already {} — nothing was done.", id8(&card.id), status_word(&card.status).to_lowercase()));
        }
        if approve && !fits(&card) {
            let (html, kb) = card_view(&card);
            let _ = tg.send_html(chat_id, &html, Some(&kb));
            return;
        }
        // A decision that runs a command gets the same confirm step as the buttons.
        if let Some((html, kb)) = confirm_view(&card, approve, now_minute()) {
            let _ = tg.send_html(chat_id, &html, Some(&kb));
            return;
        }
        let d = decide_card(cfg, db, &card, approve, chat_id);
        return reply(&match &d {
            crate::approvals_exec::Decided::Recorded(c) if c.kind == crate::job_files::JOB_PICTURES_KIND && c.status == "approved" => {
                c.decision_note.clone().unwrap_or_else(|| format!("Card `{}` marked approved.", id8(&card.id)))
            }
            crate::approvals_exec::Decided::Recorded(c) => format!("Card `{}` marked {}.", id8(&card.id), c.status),
            crate::approvals_exec::Decided::Expired(_, msg) => msg.clone(),
            crate::approvals_exec::Decided::Lost(c, row) => crate::approvals_exec::lost_sentence(c, row.as_ref()),
            other => format!("Card `{}`: {}.", id8(&card.id), decided_status(other)),
        });
    }
    if let Some(rest) = t.strip_prefix("/verify ") {
        let payload = rest.trim();
        if payload.is_empty() {
            return reply("Usage: /verify <paste diff, log, or proposed email/Slack message>");
        }
        return start_job(cfg, db, Arc::clone(tg), chat_id, Job::Verify(payload.to_string()));
    }
    if let Some(rest) = t.strip_prefix("/wb ") {
        let mut parts = rest.trim().splitn(2, ' ');
        let repo = parts.next().unwrap_or(&cfg.workbench.default_repo).to_string();
        let task = parts.next().unwrap_or("").trim().to_string();
        if task.is_empty() {
            return reply("Usage: /wb <repo_path> <task description>");
        }
        return start_job(cfg, db, Arc::clone(tg), chat_id, Job::Wb(repo, task));
    }
    // Default: natural conversation with Eva Orchestrator (also `/omp ...`).
    start_job(cfg, db, Arc::clone(tg), chat_id, Job::Turn(text));
}

pub(crate) fn spawn_telegram_and_routines(cfg: Arc<EvaConfig>, db: EvaDb, hub: crate::channels::Hub) {
    let _ = API_BASE.set(cfg.telegram.api_base.clone());
    // 1. Telegram Long-Polling Listener
    if cfg.telegram.enabled && telegram_token().is_some() {
        let poll_cfg = Arc::clone(&cfg);
        let poll_db = db.clone();
        tokio::spawn(async move {
            let mut offset: i64 = 0;
            loop {
                let c = Arc::clone(&poll_cfg);
                let d = poll_db.clone();
                let cur_offset = offset;
                let chats = hub.clone();
                let res = tokio::task::spawn_blocking(move || poll_updates_once(&c, &d, cur_offset, &chats)).await;
                if let Ok(Ok(next_off)) = res {
                    offset = next_off;
                } else {
                    if let Ok(Err(e)) = res {
                        eprintln!("telegram: poll failed: {e}");
                    }
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        });
    }

    // 2. Routines (morning brief, Vertex watchdog, Workbench watcher) moved to `routines::spawn` (v0.9.1).
}

fn poll_updates_once(cfg: &Arc<EvaConfig>, db: &EvaDb, offset: i64, hub: &crate::channels::Hub) -> Result<i64, String> {
    let Some(tg) = Tg::from_env() else {
        return Err("missing token".into());
    };
    let tg = Arc::new(tg);
    let body = json!({ "timeout": 25, "offset": offset, "allowed_updates": ["message", "callback_query"] });
    let val = tg.call_with_timeout("getUpdates", &body, Duration::from_secs(35))?;
    let mut next_offset = offset;
    if let Some(arr) = val.as_array() {
        for upd in arr {
            let uid = upd["update_id"].as_i64().unwrap_or(0);
            if uid >= next_offset {
                next_offset = uid + 1;
            }
            if let Some(msg) = upd.get("message") {
                if !tokio::runtime::Handle::current().block_on(hub.existing_message(upd, tg.bot_number())) {
                    handle_message(cfg, db, &tg, msg);
                }
            } else if let Some(cq) = upd.get("callback_query") {
                handle_callback(cfg, db, &tg, cq);
            }
        }
    }
    Ok(next_offset)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_model_with_an_api_key_is_never_sent_to_gcloud() {
        let keyed = |key: &str| format!("[[lanes]]\nid = \"keyed\"\nkind = \"vertex\"\nmodel = \"gemini-demo\"\n{key}\n");
        let cloud = "[[lanes]]\nid = \"cloud\"\nkind = \"vertex\"\nmodel = \"gemini-cloud\"\nproject_id = \"demo-project\"\n";
        let cfg = |text: &str| {
            let mut cfg = crate::config::load_config_str(text).unwrap();
            cfg.resolve_lane_keys_with(|_| None, &eva_plugins::MemoryVault::new());
            cfg
        };
        let only_key = cfg(&keyed("api_key = \"demo-google-key-1\""));
        // Nothing to ask gcloud about, so neither the brief nor the watchdog tells of a sign-in.
        assert!(!probe_vertex_for_config(&only_key).enabled);
        let text = google_auth_text(&only_key, false).unwrap();
        assert!(text.contains("API key") && text.contains("gemini-demo") && !text.contains("gcloud"), "{text}");
        let missing = google_auth_text(&cfg(&keyed("api_key_env = \"DEMO_NOT_SET\"")), false).unwrap();
        assert!(missing.contains(eva_router::GOOGLE_KEY_MISSING) && !missing.contains("gcloud"), "{missing}");
        // The sign-in of the second model counts, although a model with a key stands first.
        let both = cfg(&format!("{}{cloud}", keyed("api_key = \"demo-google-key-1\"")));
        assert_eq!(both.google_sign_in_lane().unwrap().id, "cloud");
        assert!(google_auth_text(&both, false).is_none(), "the brief says what to do");
        let fine = google_auth_text(&both, true).unwrap();
        assert!(fine.contains("demo-project") && fine.contains("API key"), "{fine}");
    }

    #[test]
    fn a_telegram_turn_that_panics_answers_and_frees_the_bot() {
        let dir = std::env::temp_dir().join(format!("eva-tg-panic-{}", uuid::Uuid::new_v4().simple()));
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::init_schema(&db).unwrap();
        let cfg = EvaConfig::default();
        let board = Arc::new(Mutex::new(Board {
            snap: None,
            label: "Working".into(),
            started: Instant::now(),
            msg_id: None,
            shown: String::new(),
            last_edit: None,
            done: false,
        }));
        let crash = format!("crash this telegram turn {}", uuid::Uuid::new_v4().simple());
        activity::test_hooks::panic_on_message(&crash);
        let reply = run_job_guarded(&cfg, &db, 777, &Job::Turn(crash.clone()), &board, &eva_harness::Cancel::new());
        assert_eq!(reply, activity::TURN_CRASHED_TEXT);
        let msgs = db.list_messages_for_thread("eva", "", 20).unwrap();
        assert!(msgs.iter().any(|m| m.sender == "assistant" && m.content == activity::TURN_CRASHED_TEXT), "{msgs:?}");

        // A job thread that dies still frees the bot for the next message.
        *active().lock().unwrap_or_else(|p| p.into_inner()) =
            Some(Active { chat_id: 777, stoppable: true, cancel: eva_harness::Cancel::new(), board: board.clone() });
        let died = std::thread::spawn(|| {
            let _free = ActiveSlot;
            panic!("job thread died (test)");
        })
        .join();
        assert!(died.is_err());
        assert!(active().lock().unwrap_or_else(|p| p.into_inner()).is_none(), "the bot stayed busy");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pictures_card_names_its_buttons_and_shows_what_was_sent() {
        let mut c = card(crate::job_files::JOB_PICTURES_KIND, "{}", "pending");
        let (html, kb) = card_view(&c);
        assert!(html.contains("Send these pictures to you here? Nothing is sent if you say no."), "{html}");
        assert_eq!(kb["inline_keyboard"][0][0]["text"], "Send them here");
        assert_eq!(kb["inline_keyboard"][0][1]["text"], "No thanks");
        c.status = "approved".into();
        c.decision_note = Some("Sent lamp.png to you on Telegram.".into());
        let (html, _) = outcome_view(&c, &crate::approvals_exec::Decided::Recorded(c.clone()));
        assert!(html.ends_with("<i>Sent lamp.png to you on Telegram.</i>"), "{html}");
    }

    fn card(kind: &str, payload: &str, status: &str) -> ApprovalCard {
        ApprovalCard {
            id: "0f8fad5b-d9cb-469f-a165-70867728950e".into(),
            dedupe_key: "k".into(),
            source_dot: "sentinel".into(),
            kind: kind.into(),
            title: "[PENDING_APPROVAL] run-abc123 (demo-repo)".into(),
            body: "Ready to merge PR #12 <staging> & deploy".into(),
            action_payload_json: payload.into(),
            status: status.into(),
            created_at: "2026-12-03T00:00:00Z".into(),
            decided_at: None,
            decision_note: None,
        }
    }

    #[test]
    fn a_step_can_only_be_approved_here_when_all_of_it_is_shown() {
        let view = |card: &ApprovalCard| {
            let (html, keys) = card_view(card);
            (html.contains("the end"), keys["inline_keyboard"][0].as_array().unwrap().len(), html.contains(TOO_LONG))
        };
        for tool in ["my-chrome__type_text", "run_command", "start_workbench_run"] {
            let mut step = card("harness_tool", &json!({"tool": tool}).to_string(), "pending");
            step.body = format!("{} the end", "a".repeat(2_000));
            assert_eq!(view(&step), (true, 2, false), "{tool}");
            step.body = format!("{} the end", "a".repeat(4_000));
            assert_eq!(view(&step), (false, 1, true), "{tool}: only Decline is left");
        }
        // The card of a file has its lines, and the title can hold a long folder.
        let write = |lines: usize| card("harness_tool", &json!({"tool": "write_file", "change": format!("{}+ the end", "+ KEY=1\n".repeat(lines))}).to_string(), "pending");
        assert_eq!(view(&write(10)), (true, 2, false));
        assert_eq!(view(&write(600)), (false, 1, true));
        let mut folder = write(1);
        folder.title = format!("Run a command in demo-repo/{}", "sub/".repeat(60));
        assert_eq!(view(&folder), (true, 1, true));
        // After the answer a short text is enough.
        folder.status = "approved".into();
        folder.body = "a".repeat(2_000);
        assert!(tg_format::tg_len(&card_head(&folder)) < 900);
    }

    #[test]
    fn a_card_writes_out_what_the_phone_would_hide() {
        for kind in ["wb_approval", "harness_tool"] {
            let mut step = card(kind, &json!({"tool": "write_file", "change": "+ a\u{202e}b"}).to_string(), "pending");
            (step.title, step.body) = ("Run\u{2060} it".into(), "echo safe\u{200b}\rrm x".into());
            let html = card_view(&step).0;
            assert!(html.starts_with("<b>Run&lt;U+2060&gt; it</b>\necho safe&lt;U+200B&gt;\\x0drm x"), "{html}");
            assert_eq!(html.contains("+ a&lt;U+202E&gt;b"), kind == "harness_tool", "{html}");
        }
    }

    #[test]
    fn an_edit_can_only_be_approved_here_when_every_change_is_shown() {
        let edit = |changes: usize| {
            let mut card = card("harness_tool", r#"{"tool":"edit_file","session_allow_key":"edit"}"#, "pending");
            card.body = format!("File: a.txt{}\nReplace 7 B with 9 B.", "\nReplace 12 B with 14 B.".repeat(changes - 1));
            let (html, keys) = card_view(&card);
            (html.contains("Replace 7 B with 9 B."), keys["inline_keyboard"].to_string().contains(&callback_data(&card.id, &CardAction::Approve)))
        };
        assert_eq!(edit(1), (true, true));
        assert_eq!(edit(60), (true, true));
        assert_eq!(edit(200), (false, false), "only Decline is left");
    }

    #[test]
    fn callback_data_round_trips_and_fits_telegrams_64_bytes() {
        let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
        for a in [CardAction::Approve, CardAction::Decline, CardAction::ConfirmApprove(29_412_345), CardAction::ConfirmReject(29_412_345), CardAction::Back] {
            let d = callback_data(id, &a);
            assert!(d.len() <= 64, "{d}");
            assert_eq!(parse_callback(&d), Some((id.to_string(), a)));
        }
        for bad in ["", "ap:", "ap::y", "ap:x:zz", "ap:x:cy", "xx:abc:y"] {
            assert_eq!(parse_callback(bad), None, "{bad}");
        }
    }

    #[test]
    fn workbench_cards_need_a_confirm_naming_the_command_other_cards_do_not() {
        let wb = card("wb_approval", r#"{"wb_run_id":"run-abc123","category":"pending_approval"}"#, "pending");
        let fx = card_effect(&wb);
        assert_eq!((fx.approve_label.as_str(), fx.decline_label.as_str()), ("Approve run run-abc123", "Reject run run-abc123"));
        assert_eq!(fx.commands, Some(("wb approve run-abc123".into(), "wb reject run-abc123".into())));
        let (html, kb) = card_view(&wb);
        assert!(html.contains("&lt;staging&gt; &amp; deploy") && html.contains("<code>wb approve run-abc123</code>"), "{html}");
        assert_eq!(kb["inline_keyboard"][0][0]["callback_data"], format!("ap:{}:y", wb.id));
        assert_eq!(kb["inline_keyboard"][0][1]["text"], "Reject run run-abc123");
        let (c_html, c_kb) = confirm_view(&wb, false, 100).unwrap();
        assert!(c_html.contains("this runs <code>wb reject run-abc123</code> on the server now"));
        assert_eq!(c_kb["inline_keyboard"][0][0]["text"], "Run: wb reject run-abc123");
        assert_eq!(c_kb["inline_keyboard"][0][0]["callback_data"], format!("ap:{}:cn100", wb.id));
        assert_eq!(c_kb["inline_keyboard"][0][1]["text"], "Back");

        let draft = card("email_draft", "{}", "pending");
        assert!(confirm_view(&draft, true, 1).is_none());
        assert_eq!(card_effect(&draft).approve_label, "Approve draft");
        assert!(card_effect(&draft).question.contains("Eva sends nothing"));
        // A wb_approval card without a run id runs nothing, so it has no confirm step either.
        assert!(card_effect(&card("wb_approval", "{}", "pending")).commands.is_none());
        assert_eq!(card_effect(&card("wb_stall", "{}", "pending")).approve_label, "Mark handled");
        let done = decided_view(&wb, "Already approved and executed — nothing was done.");
        assert!(done.ends_with("<i>Already approved and executed — nothing was done.</i>"));
    }

    #[test]
    fn progress_message_renders_live_line_and_recent_steps() {
        let snap = ActivitySnapshot {
            turn_id: "t".into(),
            dot_id: "eva".into(),
            thread_id: String::new(),
            seq: 5,
            state: "tool".into(),
            running: true,
            outcome: None,
            step: "Checking Slack and Gmail".into(),
            tool: Some("Slack and Gmail".into()),
            model: None,
            source: Some("Workbench".into()),
            started_at: "2026-12-03T10:00:00.000Z".into(),
            quiet_since: "2026-12-03T10:00:01.000Z".into(),
            recent: vec![
                activity::RecentStep { label: "Checked Workbench".into(), kind: "source_done".into(), secs: Some(0) },
                activity::RecentStep { label: "Gleap not connected — skipped".into(), kind: "source_skipped".into(), secs: None },
                activity::RecentStep { label: "Gmail <a> unavailable".into(), kind: "source_failed".into(), secs: Some(90) },
            ],
            approval_id: None,
            pending_questions: Vec::new(),
            tokens: None,
            todos: Vec::new(),
        };
        let now = activity::parse_ms(&snap.quiet_since).unwrap() + 5_000;
        assert_eq!(
            render_progress(Some(&snap), "x", 42, now),
            "<i>Checking Slack and Gmail</i> · 0:42\n✓ Checked Workbench\n– Gleap not connected — skipped\n✗ Gmail &lt;a&gt; unavailable · 90s"
        );
        assert_eq!(render_progress(None, "Compacting memory", 125, now), "<i>Compacting memory</i> · 2:05");
    }

    pub(crate) struct FakeTelegramGuard {
        child: std::process::Child,
        pub(crate) base_url: String,
    }

    impl FakeTelegramGuard {
        /// Starts the stand-in on two free ports. The ports are found by binding port 0 and
        /// letting go again, so another test (or program) can take one before the stand-in binds
        /// it; then the stand-in exits or never answers. Each try uses fresh ports, and a try ends
        /// as soon as the stand-in has exited.
        pub(crate) fn spawn() -> Self {
            let mut last = String::new();
            for _ in 0..3 {
                match Self::try_spawn() {
                    Ok(guard) => return guard,
                    Err(why) => last = why,
                }
            }
            panic!("fake_telegram.py did not become ready in three tries: {last}");
        }

        fn try_spawn() -> Result<Self, String> {
            let tg_port = {
                let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                l.local_addr().unwrap().port()
            };
            let llm_port = {
                let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                l.local_addr().unwrap().port()
            };
            let script = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tools")
                .join("fake_telegram.py");
            let py = if cfg!(windows) { "python" } else { "python3" };
            let mut child = std::process::Command::new(py)
                .arg(&script)
                .arg("--tg-port")
                .arg(tg_port.to_string())
                .arg("--llm-port")
                .arg(llm_port.to_string())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("spawn fake_telegram.py");
            let base_url = format!("http://127.0.0.1:{tg_port}");
            let probe = ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_millis(500))
                .timeout_read(Duration::from_secs(2))
                .build();
            let deadline = Instant::now() + Duration::from_secs(30);
            while Instant::now() < deadline {
                if probe.get(&format!("{base_url}/_calls")).call().is_ok() {
                    return Ok(Self { child, base_url });
                }
                if let Ok(Some(status)) = child.try_wait() {
                    return Err(format!("it exited early on {base_url} ({status})"));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
            Err(format!("no answer on {base_url} within 30s"))
        }

        pub(crate) fn calls(&self) -> Vec<Value> {
            let v: Value = ureq::get(&format!("{}/_calls", self.base_url))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            v.as_array().cloned().unwrap_or_default()
        }

        pub(crate) fn reset(&self) {
            let _ = ureq::post(&format!("{}/_reset", self.base_url)).send_json(json!({}));
        }
    }

    impl Drop for FakeTelegramGuard {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[test]
    fn harness_approval_via_standin_covers_approve_decline_late_quiet_bot_off_and_bot_chat() {
        let fake = FakeTelegramGuard::spawn();
        let dir = std::env::temp_dir().join(format!("eva-tg-harness-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        crate::approvals_exec::init_schema(&db).unwrap();

        let mut cfg = EvaConfig::default();
        cfg.telegram.enabled = true;
        cfg.telegram.owner_chat_id = 777;
        cfg.telegram.allowed_user_ids = vec![101];
        cfg.telegram.api_base = fake.base_url.clone();
        let tg = Arc::new(Tg::from_config_with_token(&cfg, "test-token"));
        let cfg_arc = Arc::new(cfg.clone());
        let awake_time = chrono::DateTime::parse_from_rfc3339("2026-12-04T14:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        // 1) Approve wakes the waiting harness turn and edits the card.
        let id_ok = db
            .create_harness_approval(
                "forge",
                "Run command in demo-repo",
                "Command:\necho hello <world> & ok",
                "{}",
            )
            .unwrap();
        // Keep the handle and wait on it, as the chat turn does: a decision that lands
        // before the waiting thread has started is then still seen.
        let handle_ok = crate::approvals_exec::register_harness_waiter(&id_ok, "turn-1", "fp-1");
        let card_ok = db.get_approval(&id_ok).unwrap().unwrap();
        let (chat_id, msg_id) = send_harness_approval_with_client(&cfg, &card_ok, "dashboard", awake_time, Some(&tg))
            .unwrap()
            .expect("approval card should be sent");
        assert_eq!(chat_id, 777);

        let calls = fake.calls();
        let send_call = calls.iter().find(|c| c["method"] == "sendMessage").unwrap();
        let sent_text = send_call["body"]["text"].as_str().unwrap();
        assert!(sent_text.contains("Run command in demo-repo"), "{sent_text}");
        assert!(sent_text.contains("echo hello &lt;world&gt; &amp; ok"), "{sent_text}");
        assert!(sent_text.contains("Approving lets Eva run it now"), "{sent_text}");
        let kb = &send_call["body"]["reply_markup"]["inline_keyboard"][0];
        assert_eq!(kb[0]["text"], "Approve");
        assert_eq!(kb[1]["text"], "Decline");

        let id_wait = id_ok.clone();
        let waiter_thread = std::thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            crate::approvals_exec::wait_for_harness_decision_handle(
                handle_ok,
                &id_wait,
                "turn-1",
                "fp-1",
                Duration::from_secs(5),
                &cancel,
            )
        });
        handle_callback(
            &cfg_arc,
            &db,
            &tg,
            &json!({
                "id": "cb-1",
                "from": { "id": 101 },
                "data": callback_data(&id_ok, &CardAction::Approve),
                "message": { "chat": { "id": chat_id }, "message_id": msg_id }
            }),
        );
        assert_eq!(waiter_thread.join().unwrap(), crate::approvals_exec::HarnessWaitOutcome::Approved);
        assert_eq!(db.get_approval(&id_ok).unwrap().unwrap().status, "approved");

        // 2) Decline wakes the waiting harness turn as Denied.
        fake.reset();
        let id_no = db
            .create_harness_approval("forge", "Delete temp file", "Path: demo-repo/tmp.txt", "{}")
            .unwrap();
        let handle_no = crate::approvals_exec::register_harness_waiter(&id_no, "turn-2", "fp-2");
        let card_no = db.get_approval(&id_no).unwrap().unwrap();
        let (chat_no, msg_no) = send_harness_approval_with_client(&cfg, &card_no, "tg:888", awake_time, Some(&tg))
            .unwrap()
            .expect("bot-started turn should send to same chat");
        // Turn started in Telegram chat 888 gets the question in chat 888, not owner_chat_id 777.
        assert_eq!(chat_no, 888);
        let id_wait2 = id_no.clone();
        let waiter_thread2 = std::thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            crate::approvals_exec::wait_for_harness_decision_handle(
                handle_no,
                &id_wait2,
                "turn-2",
                "fp-2",
                Duration::from_secs(5),
                &cancel,
            )
        });
        handle_callback(
            &cfg_arc,
            &db,
            &tg,
            &json!({
                "id": "cb-2",
                "from": { "id": 101 },
                "data": callback_data(&id_no, &CardAction::Decline),
                "message": { "chat": { "id": chat_no }, "message_id": msg_no }
            }),
        );
        assert!(matches!(
            waiter_thread2.join().unwrap(),
            crate::approvals_exec::HarnessWaitOutcome::Denied(_)
        ));
        assert_eq!(db.get_approval(&id_no).unwrap().unwrap().status, "declined");

        // 3) Late answer after time limit says so and runs nothing.
        fake.reset();
        let id_late = db
            .create_harness_approval("forge", "Run slow step", "Command:\necho late", "{}")
            .unwrap();
        let card_late = db.get_approval(&id_late).unwrap().unwrap();
        let (chat_l, msg_l) = send_harness_approval_with_client(&cfg, &card_late, "dashboard", awake_time, Some(&tg))
            .unwrap()
            .unwrap();
        db.expire_pending_approval(&id_late, Some("Timed out waiting for your approval.")).unwrap();
        handle_callback(
            &cfg_arc,
            &db,
            &tg,
            &json!({
                "id": "cb-3",
                "from": { "id": 101 },
                "data": callback_data(&id_late, &CardAction::Approve),
                "message": { "chat": { "id": chat_l }, "message_id": msg_l }
            }),
        );
        let late_calls = fake.calls();
        let cb_ans = late_calls.iter().find(|c| c["method"] == "answerCallbackQuery").unwrap();
        let cb_text = cb_ans["body"]["text"].as_str().unwrap().to_ascii_lowercase();
        assert!(cb_text.contains("timed out") && cb_text.contains("nothing was run"), "{cb_text}");

        // 4) Quiet hours suppress approval push.
        fake.reset();
        let mut quiet_cfg = cfg.clone();
        quiet_cfg.telegram.quiet_hours_start_utc = Some(22);
        quiet_cfg.telegram.quiet_hours_end_utc = Some(7);
        let quiet_time = chrono::DateTime::parse_from_rfc3339("2026-12-04T23:30:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            send_harness_approval_with_client(&quiet_cfg, &card_late, "dashboard", quiet_time, Some(&tg)).unwrap(),
            None
        );
        assert!(fake.calls().is_empty(), "quiet hours must not send to Telegram");

        // 5) Bot switched off suppresses approval push.
        let mut off_cfg = cfg.clone();
        off_cfg.telegram.enabled = false;
        assert_eq!(
            send_harness_approval_with_client(&off_cfg, &card_late, "dashboard", awake_time, Some(&tg)).unwrap(),
            None
        );
        assert!(fake.calls().is_empty(), "disabled bot must not send to Telegram");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_reply_includes_judge_model_when_present() {
        let v = crate::evidence_gate::EvidenceVerdict {
            verdict: "SAFE".into(),
            send_allowed: true,
            evidence_sufficiency_pct: 95,
            hazards: Vec::new(),
            summary: "All checks verified.".into(),
            judge_model: "gemini-4-neon".into(),
            judge_tier: "primary".into(),
            duration_ms: 420,
            risk_score: 5,
            deterministic_secret_hits: Vec::new(),
            small_checks: Vec::new(),
        };
        let reply = format_verify_reply(&v);
        assert!(reply.contains("**Judge:** `gemini-4-neon`"), "{reply}");
        assert!(reply.contains("Ready to send"), "{reply}");

        let mut no_judge = v.clone();
        no_judge.judge_model.clear();
        let reply2 = format_verify_reply(&no_judge);
        assert!(!reply2.contains("**Judge:**"), "{reply2}");
    }

    #[test]
    fn workbench_notice_includes_interface_url_when_set_and_omits_when_unset() {
        let fake = FakeTelegramGuard::spawn();
        let dir = std::env::temp_dir().join(format!("eva-tg-wb-url-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        crate::approvals_exec::init_schema(&db).unwrap();

        let title = "Approval needed: run-abc123 (demo-repo)";
        let body = "Ready to merge PR #12";
        let payload = r#"{"wb_run_id":"run-abc123","category":"pending_approval"}"#;
        db.enqueue_approval_if_new("k-url-1", "sentinel", "wb_approval", title, body, payload).unwrap();
        let notes = vec![
            format!("{title}\n{body}\nOpen the Eva dashboard or send /inbox"),
            "Run update: run-xyz (demo-repo)\nFinished check\nOpen the Eva dashboard or send /inbox".to_string(),
        ];

        let mut cfg = EvaConfig::default();
        cfg.telegram.enabled = true;
        cfg.telegram.owner_chat_id = 777;
        cfg.telegram.api_base = fake.base_url.clone();
        cfg.server.public_url = "https://eva.example.com/".into();
        let tg = Tg::from_config_with_token(&cfg, "test-token");
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-04T14:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        // With interface URL configured: both card and plain note include it.
        push_sentinel_notes_with_client(&cfg, &db, &notes, now, Some(&tg));
        let calls = fake.calls();
        let sends: Vec<&str> = calls
            .iter()
            .filter(|c| c["method"] == "sendMessage")
            .filter_map(|c| c["body"]["text"].as_str())
            .collect();
        assert_eq!(sends.len(), 2, "{sends:?}");
        assert!(sends[0].contains("https://eva.example.com"), "card notice missing URL: {}", sends[0]);
        assert!(sends[1].contains("https://eva.example.com"), "plain notice missing URL: {}", sends[1]);

        // Without interface URL configured: neither notice includes any URL.
        fake.reset();
        cfg.server.public_url.clear();
        push_sentinel_notes_with_client(&cfg, &db, &notes, now, Some(&tg));
        let calls2 = fake.calls();
        let sends2: Vec<&str> = calls2
            .iter()
            .filter(|c| c["method"] == "sendMessage")
            .filter_map(|c| c["body"]["text"].as_str())
            .collect();
        assert_eq!(sends2.len(), 2, "{sends2:?}");
        assert!(!sends2[0].contains("http://") && !sends2[0].contains("https://"), "card notice leaked URL: {}", sends2[0]);
        assert!(!sends2[1].contains("http://") && !sends2[1].contains("https://"), "plain notice leaked URL: {}", sends2[1]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn telegram_session_allow_button_renders_only_when_key_present_and_persists_allowance() {
        let fake = FakeTelegramGuard::spawn();
        let dir = std::env::temp_dir().join(format!("eva-tg-session-allow-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        crate::approvals_exec::init_schema(&db).unwrap();

        let mut cfg = EvaConfig::default();
        cfg.telegram.enabled = true;
        cfg.telegram.owner_chat_id = 777;
        cfg.telegram.allowed_user_ids = vec![101];
        cfg.telegram.api_base = fake.base_url.clone();
        let tg = Arc::new(Tg::from_config_with_token(&cfg, "test-token"));
        let cfg_arc = Arc::new(cfg.clone());

        // Callback data round-trips within Telegram's 64-byte limit.
        let sample_id = "0f8fad5b-d9cb-469f-a165-70867728950e";
        let ys = callback_data(sample_id, &CardAction::ApproveSession);
        assert!(ys.len() <= 64, "{ys}");
        assert_eq!(parse_callback(&ys), Some((sample_id.to_string(), CardAction::ApproveSession)));

        // Without session_allow_key -> only 1 row [Approve, Decline].
        let plain_card = card("harness_tool", r#"{"dot_id":"forge","thread_id":"th-1"}"#, "pending");
        let (_, plain_kb) = card_view(&plain_card);
        assert_eq!(plain_kb["inline_keyboard"].as_array().unwrap().len(), 1);
        // A button here does not display the full set of connected methods.
        let reads = card("harness_tool", &json!({
            "dot_id":"eva","thread_id":"one","session_allow_key":"scoped",
            "session_allow_label":"reads from Demo","app":{"read_scope":"reads from Demo"}
        }).to_string(), "pending");
        assert_eq!(card_view(&reads).1["inline_keyboard"].as_array().unwrap().len(), 1);

        // With session_allow_key -> 2nd row has "Allow in this chat".
        let payload = json!({
            "tool": "blender__execute_blender_code",
            "dot_id": "eva",
            "thread_id": "th-tg-session",
            "session_allow_key": "plugin:blender:execute_blender_code",
            "session_allow_label": "Blender: execute_blender_code"
        })
        .to_string();
        let id = db
            .create_harness_approval("eva", "Use Blender: execute_blender_code", "Plugin: Blender", &payload)
            .unwrap();
        let c = db.get_approval(&id).unwrap().unwrap();
        let (_, kb) = card_view(&c);
        let rows = kb["inline_keyboard"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0]["text"], "Approve");
        assert_eq!(rows[0][1]["text"], "Decline");
        assert_eq!(rows[1][0]["text"], "Allow in this chat");
        let session_cb = rows[1][0]["callback_data"].as_str().unwrap().to_string();

        // Register waiter and press "Allow in this chat".
        let handle = crate::approvals_exec::register_harness_waiter(&id, "turn-s1", "fp-s1");
        let id_wait = id.clone();
        let waiter = std::thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            crate::approvals_exec::wait_for_harness_decision_handle(
                handle,
                &id_wait,
                "turn-s1",
                "fp-s1",
                Duration::from_secs(5),
                &cancel,
            )
        });
        handle_callback(
            &cfg_arc,
            &db,
            &tg,
            &json!({
                "id": "cb-session-1",
                "from": { "id": 101 },
                "data": session_cb,
                "message": { "chat": { "id": 777 }, "message_id": 42 }
            }),
        );
        assert_eq!(waiter.join().unwrap(), crate::approvals_exec::HarnessWaitOutcome::Approved);
        assert!(db.has_chat_session_allow("eva", "th-tg-session", "plugin:blender:execute_blender_code"));
        let decided = db.get_approval(&id).unwrap().unwrap();
        assert_eq!(decided.status, "approved");
        assert_eq!(decided.decision_note.as_deref(), Some("Allowed for this chat"));

        let calls = fake.calls();
        let edit = calls.iter().find(|c| c["method"] == "editMessageText").unwrap();
        assert!(
            edit["body"]["text"]
                .as_str()
                .unwrap_or("")
                .contains("Allowed for this chat via Telegram."),
            "{edit}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
