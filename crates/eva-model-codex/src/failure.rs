//! Codex's failures as the harness knows them, and the ones that need the person.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eva_harness::HarnessError;
use serde_json::{json, Value};

use crate::server::{Server, Trouble};

pub const SIGN_IN: &str = "ChatGPT needs a sign-in. Sign in again with /login chatgpt in the terminal, or under Models";

/// Codex could not be started at all.
pub(crate) fn no_program(error: &std::io::Error) -> HarnessError {
    HarnessError::ModelAccount(match error.kind() {
        std::io::ErrorKind::NotFound => {
            "Codex is not on this computer. Install Codex to use the ChatGPT sign-in, or choose another model.".into()
        }
        _ => "Codex did not start. Run `codex --version` in a terminal to see why, or choose another model.".into(),
    })
}

pub(crate) fn sign_in() -> HarnessError {
    HarnessError::ModelAccount(SIGN_IN.into())
}

/// Whether only a new sign-in helps.
pub fn is_sign_in(error: &HarnessError) -> bool {
    matches!(error, HarnessError::ModelAccount(text) if text == SIGN_IN)
}

const LIMIT: &str = "The ChatGPT plan has reached its limit";

/// Whether the plan has nothing left for now. Another account can go on.
pub fn is_limit(error: &HarnessError) -> bool {
    matches!(error, HarnessError::ModelAccount(text) if text.starts_with(LIMIT))
}

/// Whether the words are about the plan or its sign-in, and not about the program.
pub fn is_of_the_plan(why: &str) -> bool {
    why.starts_with(LIMIT) || why.starts_with(SIGN_IN)
}

/// Codex ended or refused a request that asks no model.
pub(crate) fn of_request(trouble: Trouble) -> HarnessError {
    match trouble {
        Trouble::Gone => gone(false),
        Trouble::Refused(why) => HarnessError::Model(format!("Codex refused the request: {why}")),
    }
}

/// The program ended while the model worked. `begun` is whether a person may have seen a part.
pub(crate) fn gone(begun: bool) -> HarnessError {
    passing(begun, "Codex ended before the answer was complete.".into())
}

fn passing(begun: bool, message: String) -> HarnessError {
    if begun { HarnessError::ModelCut(message) } else { HarnessError::ModelTransient { message } }
}

/// The error at the end of an answer that failed.
pub(crate) fn of_answer(server: &Server, error: &Value, begun: bool) -> HarnessError {
    let message = error["message"].as_str().unwrap_or("Codex gave no reason.").to_string();
    let info = &error["codexErrorInfo"];
    let (kind, details) = match info.as_object().and_then(|fields| fields.iter().next()) {
        Some((kind, details)) => (kind.as_str(), details),
        None => (info.as_str().unwrap_or_default(), &Value::Null),
    };
    let status = details["httpStatusCode"].as_u64().and_then(|status| u16::try_from(status).ok());
    match (kind, status) {
        ("contextWindowExceeded", _) => HarnessError::ModelHttp { status: 400, body: "context_length_exceeded".into() },
        ("usageLimitExceeded", _) => HarnessError::ModelAccount(limit(server)),
        ("unauthorized", _) | (_, Some(401 | 403)) => sign_in(),
        ("rateLimitExceeded", _) | (_, Some(429)) if !begun => HarnessError::ModelHttp { status: 429, body: message },
        (
            "serverOverloaded" | "internalServerError" | "rateLimitExceeded" | "httpConnectionFailed"
            | "responseStreamConnectionFailed" | "responseStreamDisconnected" | "responseTooManyFailedAttempts",
            _,
        ) => passing(begun, message),
        _ => HarnessError::Model(message),
    }
}

/// The words Eva Native uses when the ChatGPT plan has reached its limit.
pub fn plan_limit(left: Option<Duration>) -> String {
    plan_limit_for(None, left)
}

/// The same, naming the exhausted window when known (for example `5 hours` or `week`).
pub fn plan_limit_for(window: Option<&str>, left: Option<Duration>) -> String {
    let what = match window.map(str::trim).filter(|w| !w.is_empty()) {
        Some(name) => format!("{LIMIT} ({name})"),
        None => LIMIT.into(),
    };
    match left {
        Some(left) => format!(
            "{what} and starts again in about {}. Choose another model until then.",
            spell(left)
        ),
        None => format!("{what}. Choose another model until it starts again."),
    }
}

/// The same when Codex gave a clock or calendar time instead of a duration.
pub fn plan_limit_at(when: &str) -> String {
    format!("{LIMIT} and starts again at {when}. Choose another model until then.")
}

/// The plan has nothing left. Codex knows when it starts again.
fn limit(server: &Server) -> String {
    let limits = server.call("account/rateLimits/read", json!({})).unwrap_or_default();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let (window, reset) = exhausted_window(&limits["rateLimits"]);
    plan_limit_for(window.as_deref(), reset.and_then(|at| at.checked_sub(now)).map(Duration::from_secs))
}

/// One part of a ChatGPT plan, as Codex counts it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanLimit {
    /// The time that it is counted over, `5 hours` or `7 days`. Empty when Codex does not say.
    pub over: String,
    pub used_percent: u64,
    /// How long until it starts again, in words.
    pub again: Option<String>,
}

/// One quota window with its exact reset epoch and optional model scope.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowLimit {
    /// Human window name such as `"5 hours"`, `"week"`, or a model-specific label.
    pub label: String,
    /// Model name when this window belongs to one model rather than the whole plan.
    pub model: Option<String>,
    pub window_mins: Option<u64>,
    pub used_percent: f64,
    /// Unix timestamp in seconds when this window resets.
    pub resets_at: Option<u64>,
}

/// Credits reported alongside a ChatGPT plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanCredits {
    pub has_credits: bool,
    pub unlimited: bool,
    pub balance: Option<String>,
}

/// Everything `account/rateLimits/read` reported for a Codex sign-in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanReport {
    pub plan_type: Option<String>,
    pub windows: Vec<WindowLimit>,
    pub credits: Option<PlanCredits>,
}

/// What `account/rateLimits/read` says about the plan. Nothing is made up: a part without a
/// number is left out.
pub(crate) fn limits_of(limits: &Value, now: u64) -> Vec<PlanLimit> {
    let part = |window: &Value| {
        Some(PlanLimit {
            used_percent: window["usedPercent"].as_f64()?.round() as u64,
            over: window["windowDurationMins"].as_u64().map(|minutes| spell(Duration::from_secs(minutes * 60))).unwrap_or_default(),
            again: window["resetsAt"].as_u64().and_then(|at| at.checked_sub(now)).map(|left| spell(Duration::from_secs(left))),
        })
    };
    ["primary", "secondary"].into_iter().filter_map(|window| part(&limits[window])).collect()
}

/// Full structured report from `account/rateLimits/read` (primary, secondary, per-model windows,
/// credits and plan type).
pub fn report_of(raw: &Value) -> PlanReport {
    let root = raw.get("rateLimits").filter(|v| v.is_object()).unwrap_or(raw);
    let plan_type = root["planType"]
        .as_str()
        .or_else(|| root["plan_type"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut windows = Vec::new();
    collect_windows(root, None, &mut windows);
    if let Some(by_id) = raw.get("rateLimitsByLimitId").and_then(Value::as_object) {
        let mut keys: Vec<&String> = by_id.keys().collect();
        keys.sort();
        for key in keys {
            if key == "codex" || key == "default" {
                continue;
            }
            let entry = &by_id[key];
            let model_name = entry["limitName"]
                .as_str()
                .or_else(|| entry["limit_name"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(key.as_str());
            collect_windows(entry, Some(model_name), &mut windows);
        }
    }
    let credits = parse_credits(&root["credits"]);
    PlanReport { plan_type, windows, credits }
}

fn collect_windows(bucket: &Value, model: Option<&str>, out: &mut Vec<WindowLimit>) {
    for slot in ["primary", "secondary"] {
        let window = &bucket[slot];
        let Some(used_percent) = window["usedPercent"].as_f64().or_else(|| window["used_percent"].as_f64()) else {
            continue;
        };
        if !used_percent.is_finite() {
            continue;
        }
        let window_mins = window["windowDurationMins"]
            .as_u64()
            .or_else(|| window["window_duration_mins"].as_u64())
            .or_else(|| window["limit_window_seconds"].as_u64().map(|s| s / 60));
        let resets_at = window["resetsAt"]
            .as_u64()
            .or_else(|| window["resets_at"].as_u64())
            .or_else(|| window["reset_at"].as_u64());
        let label = window_label(window_mins, slot);
        out.push(WindowLimit {
            label,
            model: model.map(str::to_string),
            window_mins,
            used_percent: used_percent.clamp(0.0, 100.0),
            resets_at,
        });
    }
}

fn window_label(window_mins: Option<u64>, slot: &str) -> String {
    match window_mins {
        Some(10_080) => "week".into(),
        Some(1_440) => "day".into(),
        Some(mins) if mins > 0 => spell(Duration::from_secs(mins * 60)),
        _ => match slot {
            "primary" => "5 hours".into(),
            "secondary" => "week".into(),
            _ => slot.into(),
        },
    }
}

fn parse_credits(credits: &Value) -> Option<PlanCredits> {
    if !credits.is_object() {
        return None;
    }
    let has_credits = credits["hasCredits"].as_bool().or_else(|| credits["has_credits"].as_bool()).unwrap_or(false);
    let unlimited = credits["unlimited"].as_bool().unwrap_or(false);
    let balance = credits["balance"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| credits["balance"].as_f64().map(|n| format!("{n:.2}")));
    (has_credits || unlimited || balance.is_some()).then_some(PlanCredits { has_credits, unlimited, balance })
}

/// How much of the plan is used. Empty when Codex does not say.
pub(crate) fn limits(server: &Server) -> Vec<PlanLimit> {
    let limits = server.call("account/rateLimits/read", json!({})).unwrap_or_default();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    limits_of(&limits["rateLimits"], now)
}

/// Structured plan report from `account/rateLimits/read`.
pub(crate) fn report(server: &Server) -> Option<PlanReport> {
    let raw = server.call("account/rateLimits/read", json!({})).ok()?;
    let report = report_of(&raw);
    (!report.windows.is_empty() || report.credits.is_some() || report.plan_type.is_some()).then_some(report)
}

/// The exhausted window with the latest reset time, when one or more parts of the plan are at 100%.
fn exhausted_window(limits: &Value) -> (Option<String>, Option<u64>) {
    let mut best: Option<(String, Option<u64>)> = None;
    for slot in ["primary", "secondary"] {
        let window = &limits[slot];
        let used = window["usedPercent"].as_f64().or_else(|| window["used_percent"].as_f64());
        if !used.is_some_and(|u| u >= 100.0) {
            continue;
        }
        let mins = window["windowDurationMins"].as_u64().or_else(|| window["window_duration_mins"].as_u64());
        let label = window_label(mins, slot);
        let reset = window["resetsAt"].as_u64().or_else(|| window["resets_at"].as_u64());
        let replace = match &best {
            None => true,
            Some((_, prev)) => reset.unwrap_or(0) >= prev.unwrap_or(0),
        };
        if replace {
            best = Some((label, reset));
        }
    }
    match best {
        Some((label, reset)) => (Some(label), reset),
        None => (None, None),
    }
}

fn spell(left: Duration) -> String {
    let minutes = left.as_secs().div_ceil(60).max(1);
    let count = |number: u64, one: &str| format!("{number} {one}{}", if number == 1 { "" } else { "s" });
    match minutes {
        0..=89 => count(minutes, "minute"),
        90..=2_879 => count((minutes + 30) / 60, "hour"),
        _ => count((minutes + 720) / 1_440, "day"),
    }
}

/// Failure read from `codex exec --json` (`turn.failed` / `error`) or its error text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecFailure {
    Limit(String),
    SignIn(String),
    Sentence(String),
}

impl ExecFailure {
    pub fn message(&self) -> &str {
        match self {
            Self::Limit(text) | Self::SignIn(text) | Self::Sentence(text) => text,
        }
    }

    pub fn into_message(self) -> String {
        match self {
            Self::Limit(text) | Self::SignIn(text) | Self::Sentence(text) => text,
        }
    }

    fn priority(&self) -> u8 {
        match self {
            Self::Limit(text) if text.contains("starts again ") => 3,
            Self::Limit(_) | Self::SignIn(_) => 2,
            Self::Sentence(_) => 1,
        }
    }

    /// Keep the more specific failure across multiple `error` / `turn.failed` events.
    pub fn merge(prev: Option<Self>, next: Option<Self>) -> Option<Self> {
        match (prev, next) {
            (Some(a), Some(b)) => Some(if b.priority() >= a.priority() { b } else { a }),
            (a, b) => a.or(b),
        }
    }
}

/// Classify a `turn.failed` or `error` JSON event emitted by `codex exec --json`.
pub fn from_event(event: &Value, now: u64) -> Option<ExecFailure> {
    let err_obj = event.get("error").filter(|v| v.is_object());
    let message = event
        .get("error")
        .and_then(|e| e.as_str().or_else(|| e.get("message").and_then(Value::as_str)))
        .or_else(|| event.get("message").and_then(Value::as_str))
        .map(str::trim)
        .unwrap_or_default();
    let info = err_obj
        .and_then(|e| e.get("codexErrorInfo"))
        .or_else(|| event.get("codexErrorInfo"))
        .unwrap_or(&Value::Null);
    let (kind, details) = match info.as_object().and_then(|fields| fields.iter().next()) {
        Some((kind, details)) => (kind.as_str(), details),
        None => (info.as_str().unwrap_or_default(), &Value::Null),
    };
    let code = err_obj
        .and_then(|e| e.get("code").or_else(|| e.get("type")).and_then(Value::as_str))
        .or_else(|| event.get("code").and_then(Value::as_str))
        .unwrap_or_default();
    let find_u64 = |keys: &[&str]| -> Option<u64> {
        for obj in [Some(details), err_obj, Some(event)].into_iter().flatten() {
            for key in keys {
                if let Some(n) = obj.get(*key).and_then(Value::as_u64) {
                    return Some(n);
                }
            }
        }
        None
    };
    let status = find_u64(&["httpStatusCode", "http_status_code", "status"])
        .and_then(|n| u16::try_from(n).ok());
    let resets_in = find_u64(&["resets_in_seconds", "resetsInSeconds", "retry_after_seconds", "retryAfterSeconds"])
        .map(Duration::from_secs);
    let resets_at = find_u64(&["resets_at", "resetsAt"])
        .and_then(|at| at.checked_sub(now))
        .map(Duration::from_secs);
    let limit_structured = kind == "usageLimitExceeded"
        || matches!(code, "usage_limit_reached" | "usage_limit_exceeded");
    if limit_structured || is_usage_limit_text(message) {
        return Some(ExecFailure::Limit(limit_from_parts(resets_in.or(resets_at), message)));
    }
    let sign_in_structured = kind == "unauthorized"
        || matches!(status, Some(401 | 403))
        || matches!(code, "refresh_token_reused" | "invalid_token" | "token_expired" | "authentication_failed");
    if sign_in_structured || is_sign_in_text(message) {
        return Some(ExecFailure::SignIn(SIGN_IN.into()));
    }
    if message.to_ascii_lowercase().starts_with("reconnecting") {
        return None;
    }
    safe_sentence(message).map(ExecFailure::Sentence)
}

/// Classify a plain failure text (such as stderr or an app-server error).
pub fn from_text(text: &str) -> Option<ExecFailure> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with(LIMIT) {
        return Some(ExecFailure::Limit(trimmed.to_string()));
    }
    if trimmed == SIGN_IN || trimmed.starts_with("ChatGPT needs a sign-in") {
        return Some(ExecFailure::SignIn(SIGN_IN.into()));
    }
    if is_usage_limit_text(trimmed) {
        return Some(ExecFailure::Limit(limit_from_parts(None, trimmed)));
    }
    if is_sign_in_text(trimmed) {
        return Some(ExecFailure::SignIn(SIGN_IN.into()));
    }
    if trimmed.to_ascii_lowercase().starts_with("reconnecting") {
        return None;
    }
    safe_sentence(trimmed).map(ExecFailure::Sentence)
}

/// Parse NDJSON `codex exec --json` output (falling back to stderr) for a failure reason.
pub fn from_output(stdout: &str, stderr: &str, now: u64) -> Option<ExecFailure> {
    let mut found = None;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else { continue };
        if matches!(v.get("type").and_then(Value::as_str), Some("turn.failed" | "error")) {
            found = ExecFailure::merge(found, from_event(&v, now));
        }
    }
    found.or_else(|| from_text(stderr))
}

fn is_usage_limit_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "usage limit",
        "usage_limit_reached",
        "usage_limit_exceeded",
        "plan has reached its limit",
        "reached your limit",
        "hit your limit",
        "quota exceeded",
        "out of usage",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || (lower.contains("rate limit")
            && ["upgrade to", "try again at", "try again in", "resets", "settings/usage"]
                .iter()
                .any(|cue| lower.contains(cue)))
}

fn is_sign_in_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if [
        "missing bearer",
        "unexpected status 401",
        "401 unauthorized",
        "http 401",
        "not logged in",
        "log out and sign in again",
        "sign in again",
        "please log in",
        "login required",
        "token expired",
        "session expired",
        "authentication failed",
        "unauthorized",
        "chatgpt needs a sign-in",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return true;
    }
    (lower.contains("refresh token") || lower.contains("access token"))
        && ["expired", "invalid", "revoked", "could not be refreshed", "reused"]
            .iter()
            .any(|cue| lower.contains(cue))
}

fn limit_from_parts(structured: Option<Duration>, message: &str) -> String {
    if let Some(left) = structured.or_else(|| extract_duration(message)) {
        return plan_limit(Some(left));
    }
    if let Some(when) = extract_reset_at(message) {
        return plan_limit_at(&when);
    }
    plan_limit(None)
}

fn extract_duration(text: &str) -> Option<Duration> {
    let lower = text.to_ascii_lowercase();
    for marker in ["try again in ", "resets in ", "starts again in ", "available in ", "available again in "] {
        let Some(pos) = lower.find(marker) else { continue };
        let tail = &lower[pos + marker.len()..];
        let mut secs: u64 = 0;
        let mut matched = false;
        let mut words = tail.split_whitespace();
        while let Some(word) = words.next() {
            let clean = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            if clean == "about" || clean == "and" {
                continue;
            }
            if let Ok(n) = clean.parse::<u64>() {
                let Some(unit_raw) = words.next() else { break };
                let unit = unit_raw.trim_matches(|c: char| !c.is_ascii_alphabetic());
                let mult = match unit {
                    "d" | "day" | "days" => 86_400,
                    "h" | "hr" | "hrs" | "hour" | "hours" => 3_600,
                    "m" | "min" | "mins" | "minute" | "minutes" => 60,
                    "s" | "sec" | "secs" | "second" | "seconds" => 1,
                    _ => break,
                };
                secs = secs.saturating_add(n.saturating_mul(mult));
                matched = true;
                if unit_raw.ends_with(['.', ';', '\n']) {
                    break;
                }
            } else {
                break;
            }
        }
        if matched && secs > 0 {
            return Some(Duration::from_secs(secs));
        }
    }
    None
}

fn extract_reset_at(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    for marker in ["try again at ", "resets at ", "starts again at ", "available at "] {
        let Some(pos) = lower.find(marker) else { continue };
        let tail = &text[pos + marker.len()..];
        let end = tail
            .find(|c| matches!(c, '.' | ';' | '\n' | '\r' | '('))
            .unwrap_or(tail.len());
        let when = tail[..end].trim();
        if !when.is_empty()
            && when.len() <= 40
            && when.bytes().any(|b| b.is_ascii_digit())
            && when.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | ':' | ',' | '-' | '/'))
            && safe_sentence(when).is_some()
        {
            return Some(when.to_string());
        }
    }
    None
}

/// Pass through Codex's own sentence only when it is short and holds no address and no key.
pub fn safe_sentence(raw: &str) -> Option<String> {
    let text = raw.trim();
    if text.is_empty()
        || text.chars().count() > 160
        || text.chars().any(char::is_control)
        || text.starts_with(['{', '['])
        || text.contains("://")
        || text.contains("::")
        || text.contains('\\')
    {
        return None;
    }
    for word in text.split_whitespace() {
        for part in word.split('=') {
            if holds_address(part) || holds_key(part) {
                return None;
            }
        }
    }
    Some(text.to_string())
}

fn strip_punct(word: &str) -> &str {
    word.trim_matches(|c: char| matches!(c, '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '.' | ',' | ';' | ':' | '!' | '?'))
}

fn holds_address(raw: &str) -> bool {
    let token = strip_punct(raw);
    if token.is_empty() {
        return false;
    }
    let lower = token.to_ascii_lowercase();
    if lower.contains("://")
        || lower.starts_with("www.")
        || lower == "localhost"
        || lower.starts_with("localhost:")
        || raw.starts_with(['/', '~'])
        || raw.starts_with("./")
        || raw.starts_with("../")
    {
        return true;
    }
    if let Some((before, after)) = token.split_once('@') {
        if !before.is_empty() && !after.is_empty() {
            return true;
        }
    }
    // IPv4 with optional :port.
    let host_part = token.split_once(':').map_or(token, |(h, _)| h);
    let octets: Vec<_> = host_part.split('.').collect();
    if octets.len() == 4 && octets.iter().all(|o| !o.is_empty() && o.parse::<u8>().is_ok()) {
        return true;
    }
    // Hostname / domain (e.g. chatgpt.com, api.openai.com, example.com/path), without rejecting
    // version numbers such as gpt-5.4.
    if let Some((head, tail)) = token.rsplit_once('.') {
        let tld = tail.split(['/', ':']).next().unwrap_or(tail);
        let has_path_or_port = tail.contains('/')
            || tail.split_once(':').is_some_and(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        let domain_head = !head.is_empty()
            && head.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'));
        let alpha_tld = (2..=12).contains(&tld.len()) && tld.bytes().all(|b| b.is_ascii_alphabetic());
        if domain_head && (alpha_tld || has_path_or_port) {
            return true;
        }
    }
    false
}

fn holds_key(raw: &str) -> bool {
    let token = strip_punct(raw);
    if token.is_empty() {
        return false;
    }
    let lower = token.to_ascii_lowercase();
    if matches!(lower.as_str(), "bearer" | "authorization") {
        return true;
    }
    const PREFIXES: &[&str] = &[
        "sk-", "sk_", "gsk_", "xai-", "hf_", "ghp_", "gho_", "ghu_", "ghs_",
        "github_pat_", "aiza", "aq.", "eyj", "pk_", "rk_", "sess-",
    ];
    if PREFIXES.iter().any(|p| lower.starts_with(p)) && token.len() >= 10 {
        return true;
    }
    token.len() >= 24
        && token.bytes().any(|b| b.is_ascii_digit())
        && token.bytes().any(|b| b.is_ascii_alphabetic())
        && token.bytes().all(|b| b.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_is_the_longest_one_that_still_blocks() {
        let limits = json!({"primary": {"usedPercent": 100, "resetsAt": 500}, "secondary": {"usedPercent": 100, "resetsAt": 900}});
        assert_eq!(exhausted_window(&limits), (Some("week".into()), Some(900)));
        let limits = json!({"primary": {"usedPercent": 100, "resetsAt": 500}, "secondary": {"usedPercent": 40, "resetsAt": 900}});
        assert_eq!(exhausted_window(&limits), (Some("5 hours".into()), Some(500)));
        assert_eq!(exhausted_window(&json!({"primary": {"usedPercent": 12, "resetsAt": 500}, "secondary": null})), (None, None));
    }

    #[test]
    fn report_of_reads_primary_secondary_per_model_windows_and_credits() {
        let raw = json!({
            "rateLimits": {
                "planType": "plus",
                "primary": {"usedPercent": 34.0, "windowDurationMins": 300, "resetsAt": 1798010000},
                "secondary": {"usedPercent": 74.0, "windowDurationMins": 10080, "resetsAt": 1798300000},
                "credits": {"hasCredits": true, "unlimited": false, "balance": "14.50"}
            },
            "rateLimitsByLimitId": {
                "codex": {"primary": {"usedPercent": 34.0}},
                "codex_spark": {
                    "limitName": "GPT-5.3 Codex Spark",
                    "primary": {"usedPercent": 12.0, "windowDurationMins": 300, "resetsAt": 1798015000}
                }
            }
        });
        let r = report_of(&raw);
        assert_eq!(r.plan_type.as_deref(), Some("plus"));
        assert_eq!(r.windows.len(), 3);
        assert_eq!((r.windows[0].label.as_str(), r.windows[0].model.as_deref()), ("5 hours", None));
        assert_eq!((r.windows[1].label.as_str(), r.windows[1].model.as_deref()), ("week", None));
        assert_eq!((r.windows[2].label.as_str(), r.windows[2].model.as_deref()), ("5 hours", Some("GPT-5.3 Codex Spark")));
        assert_eq!(r.credits.unwrap().balance.as_deref(), Some("14.50"));
        assert!(plan_limit_for(Some("week"), Some(Duration::from_secs(7200))).contains("(week)"));
    }

    #[test]
    fn the_plan_says_only_what_codex_counted() {
        let limits = json!({
            "primary": {"usedPercent": 42, "windowDurationMins": 300, "resetsAt": 7_200},
            "secondary": {"usedPercent": 7.6, "windowDurationMins": 10_080, "resetsAt": null},
        });
        assert_eq!(limits_of(&limits, 0), [
            PlanLimit { over: "5 hours".into(), used_percent: 42, again: Some("2 hours".into()) },
            PlanLimit { over: "7 days".into(), used_percent: 8, again: None },
        ]);
        assert_eq!(limits_of(&json!({"primary": {"usedPercent": 3, "resetsAt": 5}, "secondary": null}), 9), [
            PlanLimit { over: String::new(), used_percent: 3, again: None },
        ]);
        assert_eq!(limits_of(&Value::Null, 0), []);
    }

    #[test]
    fn a_wait_is_told_in_the_unit_that_a_person_would_use() {
        let told = |minutes: u64| spell(Duration::from_secs(minutes * 60));
        assert_eq!(told(0), "1 minute");
        assert_eq!(told(45), "45 minutes");
        assert_eq!(told(119), "2 hours");
        assert_eq!(told(4 * 1_440), "4 days");
    }

    #[test]
    fn codex_exec_events_carry_plan_limit_sign_in_and_safe_sentences_only() {
        let with_clock = json!({
            "type": "turn.failed",
            "error": {
                "message": "You've hit your usage limit. Upgrade to Pro (https://example.com/pro) or try again at 4:32 PM."
            }
        });
        assert_eq!(
            from_event(&with_clock, 1_000),
            Some(ExecFailure::Limit(
                "The ChatGPT plan has reached its limit and starts again at 4:32 PM. Choose another model until then.".into()
            ))
        );

        let with_ts = json!({
            "type": "turn.failed",
            "error": {
                "message": "You've hit your usage limit.",
                "codexErrorInfo": "usageLimitExceeded",
                "resets_at": 8_200
            }
        });
        assert_eq!(
            from_event(&with_ts, 1_000),
            Some(ExecFailure::Limit(
                "The ChatGPT plan has reached its limit and starts again in about 2 hours. Choose another model until then.".into()
            ))
        );

        let with_duration = json!({
            "type": "error",
            "message": "You've hit your usage limit. Try again in 45 minutes."
        });
        assert_eq!(
            from_event(&with_duration, 1_000),
            Some(ExecFailure::Limit(
                "The ChatGPT plan has reached its limit and starts again in about 45 minutes. Choose another model until then.".into()
            ))
        );

        let plain_limit = json!({"type": "error", "message": "Usage limit reached."});
        assert_eq!(
            from_event(&plain_limit, 1_000),
            Some(ExecFailure::Limit(
                "The ChatGPT plan has reached its limit. Choose another model until it starts again.".into()
            ))
        );

        let expired = json!({
            "type": "turn.failed",
            "error": {"message": "Your access token could not be refreshed because your refresh token was already used. Please log out and sign in again."}
        });
        assert_eq!(from_event(&expired, 1_000), Some(ExecFailure::SignIn(SIGN_IN.into())));

        let short_ok = json!({"type": "turn.failed", "error": {"message": "Model gpt-5.4 is temporarily overloaded."}});
        assert_eq!(
            from_event(&short_ok, 1_000),
            Some(ExecFailure::Sentence("Model gpt-5.4 is temporarily overloaded.".into()))
        );

        for blocked in [
            "Failed talking to https://api.example.com/v1",
            "Visit example.com for details.",
            "Contact user@example.com for help.",
            "Could not reach 192.0.2.10:8080.",
            "Could not reach localhost:4310.",
            "Bad key sk-proj-demo-0001.",
            "Bad token eyJhbGciOiJIUzI1NiJ9.",
            "Could not open /home/user/demo.toml.",
            &"x".repeat(161),
        ] {
            let ev = json!({"type": "turn.failed", "error": {"message": blocked}});
            assert_eq!(from_event(&ev, 1_000), None, "{blocked}");
        }

        // Across multiple events, a plan limit wins over a reconnect notice or generic turn failure.
        let stream = concat!(
            r#"{"type":"error","message":"Reconnecting... 1/5"}"#, "\n",
            r#"{"type":"error","message":"You've hit your usage limit. Try again at 4:32 PM."}"#, "\n",
            r#"{"type":"turn.failed","error":{"message":"Turn failed."}}"#, "\n",
        );
        assert_eq!(
            from_output(stream, "", 1_000).map(ExecFailure::into_message).as_deref(),
            Some("The ChatGPT plan has reached its limit and starts again at 4:32 PM. Choose another model until then."),
        );
    }
}
