use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{json, Value};

use crate::env::{Clock, CommandRunner, HttpClient, HttpError, StdCommandRunner, SystemClock, UreqHttpClient};
use crate::thinking::strip_thinking;
use crate::types::{
    offline_reply_text, EndpointHealth, HostedLaneConfig, Lane, LaneKind, MessagesReply, MessagesUsage, ModelPurpose,
    Progress, RouteRequest, RouterReply, DEFAULT_MESSAGES_ANTHROPIC_VERSION, OFFLINE_PROGRESS_TEXT,
    RETHINK_PROGRESS_TEXT,
};

/// Ordered failover router over a list of neutral model [`Lane`]s.
#[derive(Clone, Debug)]
pub struct Router<H = UreqHttpClient, C = StdCommandRunner, K = SystemClock> {
    lanes: Vec<Lane>,
    not_ready: BTreeMap<String, String>,
    http: H,
    cmd: C,
    clock: K,
}

impl Router<UreqHttpClient, StdCommandRunner, SystemClock> {
    /// Create a router using the real HTTP client, subprocess runner, and system clock.
    pub fn new(lanes: Vec<Lane>) -> Self {
        Self {
            lanes,
            not_ready: BTreeMap::new(),
            http: UreqHttpClient,
            cmd: StdCommandRunner,
            clock: SystemClock,
        }
    }
}

impl<H, C, K> Router<H, C, K> {
    /// Create a router with injected I/O and clock implementations (for tests).
    pub fn with_env(lanes: Vec<Lane>, http: H, cmd: C, clock: K) -> Self {
        Self {
            lanes,
            not_ready: BTreeMap::new(),
            http,
            cmd,
            clock,
        }
    }

    /// Mark specific lanes (keyed by `lane.id`) as not ready with a plain reason.
    ///
    /// Not-ready lanes are skipped by [`Self::chat`] without trying, and reported with their
    /// reason by [`Self::probe_lane`] without touching the network or spawning subprocesses.
    pub fn with_not_ready(mut self, reasons: BTreeMap<String, String>) -> Self {
        self.not_ready = reasons;
        self
    }

    /// Plain not-ready reason for `lane_id`, if the lane was marked not ready.
    pub fn not_ready_reason(&self, lane_id: &str) -> Option<&str> {
        self.not_ready.get(lane_id).map(String::as_str)
    }

    /// Configured lanes in failover order.
    pub fn lanes(&self) -> &[Lane] {
        &self.lanes
    }

    /// Return a copy of the lanes with all CLI subprocess lanes removed (tool-free calls).
    pub fn without_cli_lanes(&self) -> Vec<Lane> {
        self.lanes
            .iter()
            .filter(|l| !matches!(l.kind, LaneKind::Cli { .. }))
            .cloned()
            .collect()
    }
}

/// Why one attempt on a lane failed.
#[derive(Debug)]
struct LaneError {
    /// Vertex only: the ADC login has to be renewed.
    reauth: bool,
    /// The model used its whole output limit on thinking and wrote no answer.
    out_of_room: bool,
    msg: String,
}

impl LaneError {
    fn plain(msg: impl Into<String>) -> Self {
        Self { reauth: false, out_of_room: false, msg: msg.into() }
    }
    fn out_of_room(who: &str) -> Self {
        Self {
            reauth: false,
            out_of_room: true,
            msg: format!("{who} used the whole output limit on thinking and returned no text"),
        }
    }
}

/// One lane's answer. `cut`: the model stopped at the output limit, so the text ends mid-answer.
#[derive(Debug)]
struct LaneAnswer {
    model: String,
    text: String,
    cut: bool,
}

/// Report the next router hop: "Routing to X" on the first attempt, "<prev> unavailable — falling back to X" after.
fn announce_hop(progress: Progress<'_>, prev_failed: Option<&str>, target: &str, model: &str) {
    match prev_failed {
        None => progress("routing", &format!("Routing to {target}"), Some(model)),
        Some(prev) => progress("failover", &format!("{prev} unavailable — falling back to {target}"), Some(model)),
    }
}

/// Record one failed attempt to stderr and the turn's error list.
fn note_failure(errors: &mut Vec<String>, line: String) {
    eprintln!("router: {line}");
    errors.push(line);
}

/// Ask once with `attempt(false)`. When the model's thinking used up the output limit (no answer
/// at all, or an answer cut off mid-sentence), ask the same model once more with `attempt(true)`.
fn with_second_try(
    name: &str,
    model: &str,
    progress: Progress<'_>,
    errors: &mut Vec<String>,
    attempt: impl Fn(bool) -> Result<LaneAnswer, LaneError>,
) -> Result<(String, String), LaneError> {
    let partial = match attempt(false) {
        Ok(a) if !a.cut => return Ok((a.model, a.text)),
        Ok(a) => {
            note_failure(errors, format!("{name}: the answer was cut off at the output limit"));
            Some(a)
        }
        Err(e) if e.out_of_room => {
            note_failure(errors, format!("{name}: {}", e.msg));
            None
        }
        Err(e) => return Err(e),
    };
    progress("rethink", RETHINK_PROGRESS_TEXT, Some(model));
    match (attempt(true), partial) {
        (Ok(a), _) => Ok((a.model, a.text)),
        // The second try failed: a cut-off answer is still better than none.
        (Err(_), Some(a)) => Ok((a.model, a.text)),
        (Err(e), None) => Err(e),
    }
}

/// Answer text of a Vertex `generateContent` reply (thought parts left out), and whether the
/// model stopped at the output limit.
pub(crate) fn vertex_answer(val: &Value) -> (String, bool) {
    let cand = &val["candidates"][0];
    let mut out = String::new();
    if let Some(parts) = cand["content"]["parts"].as_array() {
        for p in parts {
            if p["thought"].as_bool() == Some(true) {
                continue;
            }
            if let Some(t) = p["text"].as_str() {
                out.push_str(t);
            }
        }
    }
    (out.trim().to_string(), cand["finishReason"].as_str() == Some("MAX_TOKENS"))
}

/// Answer text of an OpenAI-style chat reply, whether the model stopped at the output limit, and
/// whether it spent output on thinking (`reasoning_content`).
pub(crate) fn openai_answer(val: &Value) -> (String, bool, bool) {
    let choice = &val["choices"][0];
    let content = choice["message"]["content"].as_str().unwrap_or("").trim().to_string();
    let thought = !choice["message"]["reasoning_content"].as_str().unwrap_or("").trim().is_empty();
    (content, choice["finish_reason"].as_str() == Some("length"), thought)
}

/// Normalize a Messages API base URL to `<base>/v1/messages`.
pub(crate) fn messages_endpoint_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/v1/messages") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/messages")
    } else {
        format!("{trimmed}/v1/messages")
    }
}

/// Remove any occurrence of `secret` from `text` so credentials are never echoed in errors.
fn scrub_secret(text: &str, secret: &str) -> String {
    let key = secret.trim();
    if key.is_empty() {
        return text.to_string();
    }
    let scrubbed = text.replace(key, "[REDACTED]");
    if secret != key {
        scrubbed.replace(secret, "[REDACTED]")
    } else {
        scrubbed
    }
}

/// Parse a Messages API response body into joined text blocks, token usage, and stop reason.
pub(crate) fn messages_answer(val: &Value) -> (String, MessagesUsage, Option<String>) {
    let text = val["content"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| {
                    let kind = block.get("type").and_then(Value::as_str);
                    if matches!(kind, None | Some("text")) {
                        block.get("text").and_then(Value::as_str)
                    } else {
                        None
                    }
                })
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    let usage = MessagesUsage {
        input_tokens: val["usage"]["input_tokens"].as_u64().unwrap_or(0) as u32,
        output_tokens: val["usage"]["output_tokens"].as_u64().unwrap_or(0) as u32,
    };
    let stop_reason = val["stop_reason"].as_str().map(str::to_string);
    (text, usage, stop_reason)
}

fn format_messages_http_error(label: &str, err: HttpError, api_key: &str) -> String {
    let raw = match err {
        HttpError::Status(401, detail) => {
            let clean = scrub_secret(detail.trim(), api_key);
            if clean.is_empty() {
                format!("{label}: authentication failed (HTTP 401) — check your API key")
            } else {
                format!("{label}: authentication failed (HTTP 401) — check your API key ({clean})")
            }
        }
        HttpError::Status(429, detail) => {
            let clean = scrub_secret(detail.trim(), api_key);
            if clean.is_empty() {
                format!("{label}: rate limited (HTTP 429) — retry shortly")
            } else {
                format!("{label}: rate limited (HTTP 429) — retry shortly ({clean})")
            }
        }
        HttpError::Status(code, detail) if code >= 500 => {
            let clean = scrub_secret(detail.trim(), api_key);
            if clean.is_empty() {
                format!("{label}: service error (HTTP {code})")
            } else {
                format!("{label}: service error (HTTP {code}) — {clean}")
            }
        }
        HttpError::Status(code, detail) => {
            let clean = scrub_secret(detail.trim(), api_key);
            if clean.is_empty() {
                format!("{label}: request rejected (HTTP {code})")
            } else {
                format!("{label}: request rejected (HTTP {code}) — {clean}")
            }
        }
        HttpError::Transport(msg) => {
            format!("{label}: request failed — {}", scrub_secret(msg.trim(), api_key))
        }
    };
    scrub_secret(&raw, api_key)
}

/// Prompt for CLI lanes, which take one text: system prompt, the recent thread, the message.
pub(crate) fn cli_prompt(system_prompt: &str, history: &[(String, String)], user_msg: &str) -> String {
    let mut p = String::from(system_prompt);
    let recent: Vec<&(String, String)> = history.iter().rev().take(12).rev().collect();
    if !recent.is_empty() {
        p.push_str("\n\nCONVERSATION SO FAR (oldest first):\n");
        for (sender, text) in recent {
            let who = if sender == "user" { "USER" } else { "ASSISTANT" };
            let clipped: String = text.chars().take(4000).collect();
            p.push_str(&format!("{who}: {clipped}\n\n"));
        }
    }
    p.push_str("\n\nUSER:\n");
    p.push_str(user_msg);
    p
}

impl<H: HttpClient, C: CommandRunner, K: Clock> Router<H, C, K> {
    fn fetch_gcloud_adc_token(&self) -> Result<String, (bool, String)> {
        let out = self
            .cmd
            .run(
                "gcloud",
                &["auth", "application-default", "print-access-token"],
                None,
                Duration::from_secs(15),
            )
            .map_err(|e| (false, format!("gcloud CLI not found: {e}")))?;
        if out.success {
            let tok = out.stdout.trim().to_string();
            if !tok.is_empty() {
                return Ok(tok);
            }
        }
        let err = out.stderr.trim().to_string();
        let low = err.to_lowercase();
        let reauth = low.contains("invalid_rapt")
            || low.contains("invalid_grant")
            || low.contains("reauth")
            || low.contains("expired")
            || low.contains("could not automatically determine credentials")
            || low.contains("login");
        Err((
            reauth,
            if err.is_empty() {
                "ADC token command failed".into()
            } else {
                err.chars().take(220).collect()
            },
        ))
    }

    /// Probe all configured lanes in order.
    pub fn probe_all(&self) -> Vec<EndpointHealth> {
        self.lanes.iter().map(|lane| self.probe_lane(lane)).collect()
    }

    /// Probe a single lane's health and reachability.
    pub fn probe_lane(&self, lane: &Lane) -> EndpointHealth {
        match &lane.kind {
            LaneKind::Vertex { project_id, location, model, fast_model } => {
                let project = project_id.trim();
                let base_label = lane.display_label("Google Vertex ADC");
                let label = if project.is_empty() {
                    base_label.to_string()
                } else if base_label.contains(project) {
                    base_label.to_string()
                } else {
                    format!("{base_label} ({project})")
                };
                let (model_desc, avail) = if !fast_model.trim().is_empty() && fast_model != model {
                    (
                        format!("{model} (reasoning) · {fast_model} (fast/tools)"),
                        vec![model.clone(), fast_model.clone()],
                    )
                } else {
                    (model.clone(), vec![model.clone()])
                };
                let mut h = EndpointHealth {
                    tier: lane.id.clone(),
                    label,
                    base_url: if project.is_empty() {
                        String::new()
                    } else {
                        format!("vertex://{project}/{location}")
                    },
                    model: model_desc,
                    enabled: lane.enabled,
                    reachable: false,
                    needs_reauth: false,
                    detail: String::new(),
                    available_models: avail,
                };
                if !lane.enabled {
                    h.detail = "disabled".into();
                    return h;
                }
                if let Some(reason) = self.not_ready.get(&lane.id) {
                    h.detail = reason.clone();
                    return h;
                }
                if project.is_empty() {
                    h.detail = "not configured (set project_id in eva.toml)".into();
                    return h;
                }
                match self.fetch_gcloud_adc_token() {
                    Ok(_) => {
                        h.reachable = true;
                        h.detail = "ADC token valid".into();
                    }
                    Err((reauth, msg)) => {
                        h.needs_reauth = reauth;
                        h.detail = msg;
                    }
                }
                h
            }
            LaneKind::OpenAi { base_url, model, api_key } => {
                let mut h = EndpointHealth {
                    tier: lane.id.clone(),
                    label: lane.label.clone(),
                    base_url: base_url.clone(),
                    model: model.clone(),
                    enabled: lane.enabled,
                    reachable: false,
                    needs_reauth: false,
                    detail: String::new(),
                    available_models: Vec::new(),
                };
                if !lane.enabled {
                    h.detail = "disabled".into();
                    return h;
                }
                if let Some(reason) = self.not_ready.get(&lane.id) {
                    h.detail = reason.clone();
                    return h;
                }
                if base_url.trim().is_empty() {
                    h.detail = "disabled".into();
                    return h;
                }
                let url = format!("{}/models", base_url.trim_end_matches('/'));
                let auth = if api_key.trim().is_empty() {
                    None
                } else {
                    Some(format!("Bearer {}", api_key.trim()))
                };
                let headers: Vec<(&str, &str)> = auth.as_deref().map(|a| vec![("Authorization", a)]).unwrap_or_default();
                match self.http.get_json(&url, &headers, Duration::from_secs(2)) {
                    Ok(val) => {
                        h.reachable = true;
                        h.detail = "reachable".into();
                        if let Some(arr) = val.get("data").and_then(|d| d.as_array()) {
                            for item in arr {
                                if let Some(id) = item.get("id").and_then(|x| x.as_str()) {
                                    h.available_models.push(id.to_string());
                                }
                            }
                        }
                    }
                    Err(_) => {
                        h.detail = "offline / asleep".into();
                    }
                }
                h
            }
            LaneKind::Cli { bin, preset, probe_bin, .. } => {
                let main_bin = if bin.trim().is_empty() { "omp" } else { bin.as_str() };
                let model_name = if !preset.trim().is_empty() {
                    preset.clone()
                } else {
                    main_bin.to_string()
                };
                if lane.enabled {
                    if let Some(reason) = self.not_ready.get(&lane.id) {
                        return EndpointHealth {
                            tier: lane.id.clone(),
                            label: lane.display_label(&model_name).to_string(),
                            base_url: format!("cli://{main_bin}"),
                            model: model_name.clone(),
                            enabled: lane.enabled,
                            reachable: false,
                            needs_reauth: false,
                            detail: reason.clone(),
                            available_models: vec![model_name],
                        };
                    }
                }
                let main_ok = self
                    .cmd
                    .run(main_bin, &["--version"], None, Duration::from_secs(5))
                    .map(|o| o.success)
                    .unwrap_or(false);
                let alt_ok = !probe_bin.trim().is_empty()
                    && self
                        .cmd
                        .run(probe_bin, &["--version"], None, Duration::from_secs(5))
                        .map(|o| o.success)
                        .unwrap_or(false);
                let detail = if probe_bin.trim().is_empty() {
                    format!("omp={} preset={}", if main_ok { "ok" } else { "missing" }, preset)
                } else {
                    format!(
                        "omp={} codex={}",
                        if main_ok { "ok" } else { "missing" },
                        if alt_ok { "ok" } else { "missing" }
                    )
                };
                EndpointHealth {
                    tier: lane.id.clone(),
                    label: lane.display_label(&model_name).to_string(),
                    base_url: format!("cli://{}", if main_ok { main_bin } else { probe_bin.as_str() }),
                    model: model_name.clone(),
                    enabled: lane.enabled,
                    reachable: lane.enabled && (main_ok || alt_ok),
                    needs_reauth: false,
                    detail,
                    available_models: vec![model_name],
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn call_vertex(
        &self,
        lane: &Lane,
        project_id: &str,
        location: &str,
        model_name: &str,
        req: &RouteRequest<'_>,
        max_tokens: u32,
        second_try: bool,
    ) -> Result<LaneAnswer, LaneError> {
        if project_id.trim().is_empty() {
            return Err(LaneError {
                reauth: false,
                out_of_room: false,
                msg: "not configured (set project_id in eva.toml)".into(),
            });
        }
        let token = self
            .fetch_gcloud_adc_token()
            .map_err(|(reauth, msg)| LaneError { reauth, out_of_room: false, msg })?;
        let host = if location == "global" {
            "https://aiplatform.googleapis.com".to_string()
        } else {
            format!("https://{location}-aiplatform.googleapis.com")
        };
        let url = format!(
            "{host}/v1/projects/{project_id}/locations/{location}/publishers/google/models/{model_name}:generateContent"
        );
        let mut contents = Vec::new();
        for (sender, text) in req.history.iter().rev().take(14).rev() {
            let role = if sender == "user" { "user" } else { "model" };
            contents.push(json!({"role": role, "parts": [{"text": text}]}));
        }
        contents.push(json!({"role": "user", "parts": [{"text": req.user_msg}]}));

        // Vertex counts thinking against maxOutputTokens: the answer budget plus room to think.
        // A second try thinks at the lowest level and gets twice the room.
        let room = max_tokens.saturating_add(lane.limits.thinking_headroom_tokens);
        let level = if second_try { "low" } else { lane.limits.thinking_level.trim() };
        let mut generation = json!({
            "temperature": 0.25,
            "maxOutputTokens": if second_try { room.saturating_mul(2) } else { room }
        });
        if !level.is_empty() {
            generation["thinkingConfig"] = json!({ "thinkingLevel": level });
        }
        let mut body = json!({
            "systemInstruction": { "parts": [{ "text": req.system_prompt }] },
            "contents": contents,
            "generationConfig": generation
        });
        let timeout = Duration::from_secs(lane.limits.timeout_secs.max(15));
        let auth = format!("Bearer {token}");
        let headers = [
            ("Authorization", auth.as_str()),
            ("x-goog-user-project", project_id),
            ("Content-Type", "application/json"),
        ];
        let mut sent = self.http.post_json(&url, &headers, &body, timeout);
        if !level.is_empty() && matches!(sent, Err(HttpError::Status(400, _))) {
            // A model that does not take a thinking level: ask again without one.
            if let Some(g) = body["generationConfig"].as_object_mut() {
                g.remove("thinkingConfig");
            }
            sent = self.http.post_json(&url, &headers, &body, timeout);
        }
        let val = sent.map_err(|e| {
            let s = e.to_string();
            let reauth = matches!(e, HttpError::Status(401, _))
                || s.contains("401")
                || s.to_lowercase().contains("unauthenticated");
            LaneError { reauth, out_of_room: false, msg: format!("Vertex API error: {s}") }
        })?;
        let (raw, hit_limit) = vertex_answer(&val);
        let clean = strip_thinking(&raw).trim().to_string();
        if clean.is_empty() {
            return Err(if hit_limit || !raw.is_empty() {
                LaneError::out_of_room("Vertex")
            } else {
                LaneError::plain("Vertex returned empty response")
            });
        }
        Ok(LaneAnswer {
            model: format!("vertex/{model_name}"),
            text: clean,
            cut: hit_limit,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn call_openai_chat(
        &self,
        lane: &Lane,
        base_url: &str,
        model: &str,
        api_key: &str,
        req: &RouteRequest<'_>,
        max_tokens: u32,
        thinking: bool,
    ) -> Result<LaneAnswer, LaneError> {
        let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
        let timeout = Duration::from_secs(lane.limits.timeout_secs.max(10));
        let mut messages = vec![json!({"role": "system", "content": req.system_prompt})];
        for (sender, text) in req.history.iter().rev().take(12).rev() {
            let role = if sender == "user" { "user" } else { "assistant" };
            messages.push(json!({"role": role, "content": text}));
        }
        messages.push(json!({"role": "user", "content": req.user_msg}));
        let mut body = json!({
            "model": model,
            "messages": messages,
            "temperature": 0.3,
            "max_tokens": max_tokens,
            "stream": false
        });
        let effort = lane.limits.thinking_level.trim();
        if !matches!(effort, "" | "auto") {
            body["reasoning_effort"] = json!(effort);
        }
        if base_url.trim_end_matches('/') == "https://openrouter.ai/api/v1"
            && (model == "openrouter/free" || model.ends_with(":free"))
        {
            body["provider"] = json!({"max_price":{"prompt":0, "completion":0, "request":0}});
        }
        if !thinking {
            // llama.cpp chat templates (Qwen): answer directly, without a reasoning block.
            body["chat_template_kwargs"] = json!({ "enable_thinking": false });
        }
        let mut headers = vec![("Content-Type", "application/json")];
        let auth;
        if !api_key.trim().is_empty() {
            auth = format!("Bearer {}", api_key.trim());
            headers.push(("Authorization", auth.as_str()));
        }
        let val = self
            .http
            .post_json(&url, &headers, &body, timeout)
            .map_err(|e| LaneError::plain(format!("{} unreachable: {e}", lane.display_label("OpenAI-compatible model"))))?;
        let (raw_content, hit_limit, thought) = openai_answer(&val);
        let cleaned = strip_thinking(&raw_content);
        let stripped_inline = cleaned != raw_content;
        let content = cleaned.trim().to_string();
        let mdl = val["model"].as_str().unwrap_or(model).to_string();
        if content.is_empty() {
            return Err(if hit_limit || thought || !raw_content.is_empty() {
                LaneError::out_of_room(lane.display_label("OpenAI-compatible model"))
            } else {
                LaneError::plain("Model returned empty response")
            });
        }
        // Only thinking makes a second, direct try worthwhile; a long answer from a model that
        // does not think would just be cut at the same place again.
        Ok(LaneAnswer {
            model: mdl,
            text: content,
            cut: hit_limit && (thought || stripped_inline),
        })
    }

    /// Send a chat request to a hosted service speaking the Messages API (`POST /v1/messages`).
    pub fn call_messages_lane(
        &self,
        lane: &HostedLaneConfig,
        req: &RouteRequest<'_>,
    ) -> Result<MessagesReply, String> {
        let label = lane.display_label("Messages API");
        if lane.base_url.trim().is_empty() {
            return Err(format!("{label}: base URL is not configured"));
        }
        let model = lane.model.trim();
        if model.is_empty() {
            return Err(format!("{label}: model is not configured"));
        }
        let url = messages_endpoint_url(&lane.base_url);
        let timeout_secs = if lane.timeout_secs == 0 { 60 } else { lane.timeout_secs };
        let timeout = Duration::from_secs(timeout_secs.max(10));
        let max_tokens = lane.effective_max_tokens(req.max_tokens).max(1);

        let mut messages = Vec::new();
        for (sender, text) in req.history.iter().rev().take(12).rev() {
            let role = if sender == "user" { "user" } else { "assistant" };
            messages.push(json!({ "role": role, "content": text }));
        }
        messages.push(json!({ "role": "user", "content": req.user_msg }));

        let mut body = json!({
            "model": model,
            "max_tokens": max_tokens,
            "messages": messages,
        });
        if !req.system_prompt.trim().is_empty() {
            body["system"] = json!(req.system_prompt);
        }

        let api_key = lane.api_key.trim();
        let headers = [
            ("x-api-key", api_key),
            ("anthropic-version", DEFAULT_MESSAGES_ANTHROPIC_VERSION),
            ("content-type", "application/json"),
        ];
        let val = self
            .http
            .post_json(&url, &headers, &body, timeout)
            .map_err(|e| format_messages_http_error(label, e, api_key))?;
        let (raw_text, usage, stop_reason) = messages_answer(&val);
        let content = strip_thinking(&raw_text).trim().to_string();
        if content.is_empty() {
            return Err(format!("{label}: service returned empty response"));
        }
        let mdl = val["model"].as_str().unwrap_or(model).to_string();
        Ok(MessagesReply {
            model: mdl,
            content,
            usage,
            stop_reason,
        })
    }

    fn call_cli(
        &self,
        lane: &Lane,
        bin: &str,
        args: &[String],
        preset: &str,
        req: &RouteRequest<'_>,
    ) -> Result<(String, String), String> {
        let prompt = cli_prompt(req.system_prompt, req.history, req.user_msg);
        let owned_args: Vec<String> = if !args.is_empty() {
            args.to_vec()
        } else if !preset.trim().is_empty() {
            vec![
                "-p".into(),
                "--no-session".into(),
                "--mode".into(),
                "text".into(),
                "--preset".into(),
                preset.to_string(),
            ]
        } else {
            Vec::new()
        };
        let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
        let timeout = if lane.limits.timeout_secs == 0 {
            None
        } else {
            Some(Duration::from_secs(lane.limits.timeout_secs.max(15)))
        };
        let out = self
            .cmd
            .run_with_optional_timeout(bin, &arg_refs, Some(&prompt), timeout)
            .map_err(|e| {
                let low = e.to_ascii_lowercase();
                if low.contains("did not finish within")
                    || low.contains("timed out")
                    || low.contains("time limit")
                {
                    e
                } else {
                    format!("cli wrapper spawn failed: {e}")
                }
            })?;
        if out.success {
            let raw = out.stdout.trim();
            let text = strip_thinking(raw).trim().to_string();
            if !text.is_empty() {
                let model_id = if !preset.trim().is_empty() {
                    format!("omp/{preset}")
                } else {
                    bin.to_string()
                };
                return Ok((model_id, text));
            }
            if !raw.is_empty() {
                return Err("cli wrapper used the whole reply on thinking and returned no text".into());
            }
        }
        Err(format!(
            "cli wrapper failed: {}",
            out.stderr.trim().chars().take(200).collect::<String>()
        ))
    }

    /// Route `req` across the configured lanes in order, reporting progress hops and failing over
    /// when a lane is unavailable.
    pub fn chat(&self, req: RouteRequest<'_>, progress: Progress<'_>) -> RouterReply {
        let _started_ms = self.clock.now_ms();
        let mut adc_needs_reauth = false;
        let mut errors = Vec::new();
        let mut prev_failed: Option<String> = None;

        for lane in &self.lanes {
            if !lane.enabled || !lane.matches_purpose(req.purpose) {
                continue;
            }
            if self.not_ready.contains_key(&lane.id) {
                continue;
            }
            let max_tokens = lane.effective_max_tokens(req.max_tokens);
            match &lane.kind {
                LaneKind::Vertex { project_id, location, model, fast_model } => {
                    if project_id.trim().is_empty() {
                        continue;
                    }
                    let primary = match req.purpose {
                        ModelPurpose::FastTool | ModelPurpose::Compaction => {
                            if fast_model.trim().is_empty() {
                                model.as_str()
                            } else {
                                fast_model.as_str()
                            }
                        }
                        ModelPurpose::Reasoning => model.as_str(),
                    };
                    let purpose_label = match req.purpose {
                        ModelPurpose::FastTool => "tools",
                        ModelPurpose::Compaction => "compaction",
                        ModelPurpose::Reasoning => "reasoning",
                    };
                    let display_label = lane.display_label("Google Vertex");
                    announce_hop(progress, prev_failed.as_deref(), &format!("{primary} ({purpose_label})"), primary);
                    let attempt = with_second_try(&format!("{}({primary})", lane.id), primary, progress, &mut errors, |second| {
                        self.call_vertex(lane, project_id, location, primary, &req, max_tokens, second)
                    });
                    match attempt {
                        Ok((mdl, content)) => {
                            return RouterReply {
                                model_used: mdl,
                                tier_used: lane.id.clone(),
                                lane_label: display_label.to_string(),
                                read_only: lane.read_only,
                                content,
                                adc_needs_reauth: false,
                            };
                        }
                        Err(e) => {
                            adc_needs_reauth |= e.reauth;
                            note_failure(&mut errors, format!("{}({primary}): {}", lane.id, e.msg));
                            if !e.reauth && !e.out_of_room && primary != model.as_str() {
                                let main = model.as_str();
                                progress("failover", &format!("{primary} failed — retrying on {main}"), Some(main));
                                let again = with_second_try(&format!("{}({main})", lane.id), main, progress, &mut errors, |second| {
                                    self.call_vertex(lane, project_id, location, main, &req, max_tokens, second)
                                });
                                match again {
                                    Ok((mdl, content)) => {
                                        return RouterReply {
                                            model_used: mdl,
                                            tier_used: lane.id.clone(),
                                            lane_label: display_label.to_string(),
                                            read_only: lane.read_only,
                                            content,
                                            adc_needs_reauth: false,
                                        };
                                    }
                                    Err(e2) => {
                                        adc_needs_reauth |= e2.reauth;
                                        note_failure(&mut errors, format!("{}({main}): {}", lane.id, e2.msg));
                                    }
                                }
                            }
                            prev_failed = Some(if e.reauth {
                                format!("{display_label} (sign-in expired)")
                            } else {
                                display_label.to_string()
                            });
                        }
                    }
                }
                LaneKind::OpenAi { base_url, model, api_key } => {
                    if base_url.trim().is_empty() {
                        continue;
                    }
                    let label = lane.display_label("OpenAI-compatible model");
                    announce_hop(progress, prev_failed.as_deref(), label, model);
                    let attempt = with_second_try(&lane.id, model, progress, &mut errors, |second| {
                        self.call_openai_chat(lane, base_url, model, api_key, &req, max_tokens, !second)
                    });
                    match attempt {
                        Ok((mdl, content)) => {
                            return RouterReply {
                                model_used: mdl,
                                tier_used: lane.id.clone(),
                                lane_label: label.to_string(),
                                read_only: lane.read_only,
                                content,
                                adc_needs_reauth,
                            };
                        }
                        Err(e) => {
                            note_failure(&mut errors, format!("{}: {}", lane.id, e.msg));
                            prev_failed = Some(label.to_string());
                        }
                    }
                }
                LaneKind::Cli { bin, args, preset, .. } => {
                    let model_tag = if !preset.trim().is_empty() { preset.as_str() } else { bin.as_str() };
                    let label = lane.display_label(model_tag);
                    announce_hop(progress, prev_failed.as_deref(), label, model_tag);
                    match self.call_cli(lane, bin, args, preset, &req) {
                        Ok((mdl, content)) => {
                            return RouterReply {
                                model_used: mdl,
                                tier_used: lane.id.clone(),
                                lane_label: label.to_string(),
                                read_only: lane.read_only,
                                content,
                                adc_needs_reauth,
                            };
                        }
                        Err(e) => {
                            note_failure(&mut errors, format!("{}: {e}", lane.id));
                            prev_failed = Some(label.to_string());
                        }
                    }
                }
            }
        }

        progress("offline", OFFLINE_PROGRESS_TEXT, None);
        RouterReply {
            model_used: "offline-router".into(),
            tier_used: "offline".into(),
            lane_label: String::new(),
            read_only: false,
            content: offline_reply_text(req.dot_name, adc_needs_reauth),
            adc_needs_reauth,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::{CommandOutput, HttpError};
    use crate::types::{no_progress, LaneLimits, DEFAULT_MAX_OUTPUT_TOKENS, DEFAULT_THINKING_HEADROOM_TOKENS};
    use std::cell::RefCell;
    use std::collections::VecDeque;

    #[derive(Clone, Debug)]
    struct RecordedPost {
        url: String,
        headers: Vec<(String, String)>,
        body: Value,
    }

    struct FakeHttp {
        get_replies: RefCell<VecDeque<Result<Value, HttpError>>>,
        post_replies: RefCell<VecDeque<Result<Value, HttpError>>>,
        posts: RefCell<Vec<RecordedPost>>,
        gets: RefCell<Vec<String>>,
    }

    impl FakeHttp {
        fn new(post_replies: Vec<Result<Value, HttpError>>) -> Self {
            Self {
                get_replies: RefCell::new(VecDeque::new()),
                post_replies: RefCell::new(post_replies.into()),
                posts: RefCell::new(Vec::new()),
                gets: RefCell::new(Vec::new()),
            }
        }

        fn with_gets(get_replies: Vec<Result<Value, HttpError>>) -> Self {
            Self {
                get_replies: RefCell::new(get_replies.into()),
                post_replies: RefCell::new(VecDeque::new()),
                posts: RefCell::new(Vec::new()),
                gets: RefCell::new(Vec::new()),
            }
        }
    }

    impl HttpClient for FakeHttp {
        fn get_json(&self, url: &str, _headers: &[(&str, &str)], _timeout: Duration) -> Result<Value, HttpError> {
            self.gets.borrow_mut().push(url.to_string());
            self.get_replies
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| Err(HttpError::Transport("connection refused".into())))
        }

        fn post_json(&self, url: &str, headers: &[(&str, &str)], body: &Value, _timeout: Duration) -> Result<Value, HttpError> {
            self.posts.borrow_mut().push(RecordedPost {
                url: url.to_string(),
                headers: headers.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
                body: body.clone(),
            });
            self.post_replies
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| Err(HttpError::Transport("connection refused".into())))
        }
    }

    #[derive(Clone, Debug)]
    struct RecordedCmd {
        program: String,
        args: Vec<String>,
        stdin: Option<String>,
        timeout: Option<Duration>,
    }

    struct FakeCmd {
        replies: RefCell<VecDeque<Result<CommandOutput, String>>>,
        calls: RefCell<Vec<RecordedCmd>>,
    }

    impl FakeCmd {
        fn new(replies: Vec<Result<CommandOutput, String>>) -> Self {
            Self {
                replies: RefCell::new(replies.into()),
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl CommandRunner for FakeCmd {
        fn run(&self, program: &str, args: &[&str], stdin: Option<&str>, timeout: Duration) -> Result<CommandOutput, String> {
            self.run_with_optional_timeout(program, args, stdin, Some(timeout))
        }

        fn run_with_optional_timeout(
            &self,
            program: &str,
            args: &[&str],
            stdin: Option<&str>,
            timeout: Option<Duration>,
        ) -> Result<CommandOutput, String> {
            self.calls.borrow_mut().push(RecordedCmd {
                program: program.to_string(),
                args: args.iter().map(|s| s.to_string()).collect(),
                stdin: stdin.map(str::to_string),
                timeout,
            });
            self.replies
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| Err("no fake command reply".into()))
        }
    }

    struct FakeClock(u64);
    impl Clock for FakeClock {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    fn openai_lane(id: &str, label: &str, base_url: &str, model: &str, read_only: bool) -> Lane {
        Lane {
            id: id.into(),
            label: label.into(),
            enabled: true,
            kind: LaneKind::OpenAi {
                base_url: base_url.into(),
                model: model.into(),
                api_key: String::new(),
            },
            purposes: Vec::new(),
            limits: LaneLimits::default(),
            read_only,
        }
    }

    fn vertex_lane(id: &str, project_id: &str, model: &str, fast_model: &str) -> Lane {
        Lane {
            id: id.into(),
            label: "Google Vertex".into(),
            enabled: true,
            kind: LaneKind::Vertex {
                project_id: project_id.into(),
                location: "global".into(),
                model: model.into(),
                fast_model: fast_model.into(),
            },
            purposes: Vec::new(),
            limits: LaneLimits {
                timeout_secs: 60,
                max_output_tokens: None,
                thinking_headroom_tokens: DEFAULT_THINKING_HEADROOM_TOKENS,
                thinking_level: "low".into(),
            },
            read_only: false,
        }
    }

    fn req<'a>(purpose: ModelPurpose) -> RouteRequest<'a> {
        RouteRequest {
            dot_name: "Test",
            purpose,
            system_prompt: "sys",
            history: &[],
            user_msg: "hi",
            max_tokens: DEFAULT_MAX_OUTPUT_TOKENS,
        }
    }

    #[test]
    fn router_reports_hops_and_failover_to_progress() {
        let lanes = vec![
            openai_lane("local-gpu", "Local GPU model", "http://127.0.0.1:1/v1", "qwen3.8-lora", false),
            openai_lane("local-backup", "Backup model on this computer", "http://127.0.0.1:1/v1", "Qwen3.5-9B", true),
        ];
        let router = Router::with_env(lanes, FakeHttp::new(vec![]), FakeCmd::new(vec![]), FakeClock(100));
        let seen = RefCell::new(Vec::new());
        let sink = |stage: &str, text: &str, model: Option<&str>| {
            seen.borrow_mut().push((stage.to_string(), text.to_string(), model.map(str::to_string)));
        };
        let r = router.chat(req(ModelPurpose::FastTool), &sink);
        assert_eq!(r.tier_used, "offline");
        let seen = seen.into_inner();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert_eq!(seen[0], ("routing".into(), "Routing to Local GPU model".into(), Some("qwen3.8-lora".into())));
        assert_eq!(seen[1].0, "failover");
        assert_eq!(seen[1].1, "Local GPU model unavailable — falling back to Backup model on this computer");
        assert_eq!(seen[2], ("offline".into(), OFFLINE_PROGRESS_TEXT.into(), None));
        assert_eq!(router.chat(req(ModelPurpose::Reasoning), &no_progress).tier_used, "offline");
    }

    #[test]
    fn vertex_answer_leaves_out_thoughts_and_flags_the_output_limit() {
        let starved = json!({"candidates": [{"content": {"role": "model"}, "finishReason": "MAX_TOKENS"}]});
        assert_eq!(vertex_answer(&starved), (String::new(), true));
        let ok = json!({"candidates": [{"finishReason": "STOP", "content": {"parts": [
            {"text": "weighing the options", "thought": true},
            {"text": " 85 000 kr ", "thoughtSignature": "abc"}
        ]}}]});
        assert_eq!(vertex_answer(&ok), ("85 000 kr".to_string(), false));
        let cut = json!({"candidates": [{"finishReason": "MAX_TOKENS", "content": {"parts": [{"text": "Ask for"}]}}]});
        assert_eq!(vertex_answer(&cut), ("Ask for".to_string(), true));
    }

    #[test]
    fn openai_answer_flags_thinking_that_used_the_output_limit() {
        let starved = json!({"choices": [{"finish_reason": "length", "message": {"content": "", "reasoning_content": "long thinking"}}]});
        assert_eq!(openai_answer(&starved), (String::new(), true, true));
        let ok = json!({"choices": [{"finish_reason": "stop", "message": {"content": " ok "}}]});
        assert_eq!(openai_answer(&ok), ("ok".to_string(), false, false));
    }

    #[test]
    fn cli_prompt_carries_the_recent_thread() {
        assert_eq!(cli_prompt("sys", &[], "hi"), "sys\n\nUSER:\nhi");
        let history = vec![("user".to_string(), "I earn 65k".to_string()), ("assistant".to_string(), "Noted.".to_string())];
        let p = cli_prompt("sys", &history, "what should I ask for?");
        assert!(p.starts_with("sys\n\nCONVERSATION SO FAR"), "{p}");
        assert!(p.contains("USER: I earn 65k\n\nASSISTANT: Noted."), "{p}");
        assert!(p.ends_with("\n\nUSER:\nwhat should I ask for?"), "{p}");
    }

    #[test]
    fn local_lane_asks_again_without_thinking_when_thinking_used_the_limit() {
        let http = FakeHttp::new(vec![
            Ok(json!({"model":"qwen","choices":[{"finish_reason":"length","message":{"role":"assistant","content":"","reasoning_content":"still thinking"}}]})),
            Ok(json!({"model":"qwen","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"85 000 kr"}}]})),
        ]);
        let router = Router::with_env(
            vec![openai_lane("local-gpu", "Local GPU model", "http://127.0.0.1:9000/v1", "qwen", false)],
            http,
            FakeCmd::new(vec![]),
            FakeClock(100),
        );
        let seen = RefCell::new(Vec::new());
        let sink = |stage: &str, _text: &str, _model: Option<&str>| seen.borrow_mut().push(stage.to_string());
        let r = router.chat(req(ModelPurpose::Reasoning), &sink);
        assert_eq!((r.tier_used.as_str(), r.content.as_str()), ("local-gpu", "85 000 kr"));
        assert_eq!(seen.into_inner(), vec!["routing".to_string(), "rethink".to_string()]);
        let posts = router.http.posts.borrow();
        assert_eq!(posts.len(), 2);
        assert!(posts[0].body.get("chat_template_kwargs").is_none());
        assert_eq!(posts[1].body["chat_template_kwargs"]["enable_thinking"], json!(false));
    }

    #[test]
    fn a_cut_off_answer_gets_a_second_try_and_is_kept_if_that_fails() {
        let cut = json!({"model":"qwen","choices":[{"finish_reason":"length","message":{"content":"Ask for 85","reasoning_content":"long"}}]});
        let full = json!({"model":"qwen","choices":[{"finish_reason":"stop","message":{"content":"Ask for 85 000 kr."}}]});
        let lane = openai_lane("local-gpu", "Local GPU model", "http://127.0.0.1:9000/v1", "qwen", false);

        let router = Router::with_env(
            vec![lane.clone()],
            FakeHttp::new(vec![Ok(cut.clone()), Ok(full)]),
            FakeCmd::new(vec![]),
            FakeClock(100),
        );
        let r = router.chat(req(ModelPurpose::Reasoning), &no_progress);
        assert_eq!((r.tier_used.as_str(), r.content.as_str()), ("local-gpu", "Ask for 85 000 kr."));

        // Second try fails: cut-off answer is preserved.
        let router = Router::with_env(
            vec![lane],
            FakeHttp::new(vec![Ok(cut)]),
            FakeCmd::new(vec![]),
            FakeClock(100),
        );
        let r = router.chat(req(ModelPurpose::Reasoning), &no_progress);
        assert_eq!((r.tier_used.as_str(), r.content.as_str()), ("local-gpu", "Ask for 85"));
    }

    #[test]
    fn a_long_answer_without_thinking_is_not_asked_twice() {
        let long = json!({"model":"plain","choices":[{"finish_reason":"length","message":{"content":"A long answer that stops"}}]});
        let router = Router::with_env(
            vec![openai_lane("local-gpu", "Local GPU model", "http://127.0.0.1:9000/v1", "plain", false)],
            FakeHttp::new(vec![Ok(long.clone()), Ok(long)]),
            FakeCmd::new(vec![]),
            FakeClock(100),
        );
        let r = router.chat(req(ModelPurpose::Reasoning), &no_progress);
        assert_eq!(r.content, "A long answer that stops");
        assert_eq!(router.http.posts.borrow().len(), 1, "must not ask a second time");
    }

    #[test]
    fn empty_vertex_project_reports_unconfigured_and_falls_through_without_reauth() {
        let mut v = vertex_lane("cloud-vertex", "", "gemini-4-neon", "gemini-4-hydrogen");
        v.label = "Google Vertex ADC".into();
        let router = Router::with_env(
            vec![
                v.clone(),
                openai_lane("local-gpu", "Local GPU model", "http://127.0.0.1:9000/v1", "qwen", false),
            ],
            FakeHttp::new(vec![Ok(json!({"model":"qwen","choices":[{"finish_reason":"stop","message":{"content":"fallback ok"}}]}))]),
            FakeCmd::new(vec![]),
            FakeClock(100),
        );
        let h = router.probe_lane(&v);
        assert!(!h.reachable);
        assert!(!h.needs_reauth);
        assert_eq!(h.label, "Google Vertex ADC");
        assert!(h.base_url.is_empty());
        assert!(h.detail.contains("not configured"), "{}", h.detail);

        let r = router.chat(req(ModelPurpose::Reasoning), &no_progress);
        assert_eq!(r.tier_used, "local-gpu");
        assert_eq!(r.content, "fallback ok");
        assert!(!r.adc_needs_reauth);
    }

    #[test]
    fn purpose_filter_skips_non_matching_lanes_and_propagates_read_only() {
        let mut reasoning_only = openai_lane("reasoning-lane", "Reasoning", "http://127.0.0.1:9000/v1", "big", false);
        reasoning_only.purposes = vec![ModelPurpose::Reasoning];
        let backup = openai_lane("backup-ro", "Backup", "http://127.0.0.1:9001/v1", "small", true);

        let router = Router::with_env(
            vec![reasoning_only, backup],
            FakeHttp::new(vec![Ok(json!({"model":"small","choices":[{"finish_reason":"stop","message":{"content":"ok"}}]}))]),
            FakeCmd::new(vec![]),
            FakeClock(100),
        );
        let r = router.chat(req(ModelPurpose::FastTool), &no_progress);
        assert_eq!(r.tier_used, "backup-ro");
        assert!(r.read_only);
        assert_eq!(r.lane_label, "Backup");
        assert_eq!(router.http.posts.borrow().len(), 1);
        assert!(router.http.posts.borrow()[0].url.contains("9001"));
    }

    #[test]
    fn vertex_fast_model_falls_back_to_main_and_retries_400_without_thinking() {
        let token_ok = || Ok(CommandOutput { success: true, stdout: "tok-123\n".into(), stderr: String::new() });
        let router = Router::with_env(
            vec![vertex_lane("cloud-vertex", "demo-proj", "gemini-main", "gemini-fast")],
            FakeHttp::new(vec![
                // fast_model fails with 500
                Err(HttpError::Status(500, "internal".into())),
                // main model gets 400 on thinkingConfig, then succeeds without it
                Err(HttpError::Status(400, "thinkingConfig unsupported".into())),
                Ok(json!({"candidates": [{"finishReason": "STOP", "content": {"parts": [{"text": "main ok"}]}}]})),
            ]),
            FakeCmd::new(vec![token_ok(), token_ok()]),
            FakeClock(100),
        );
        let r = router.chat(req(ModelPurpose::FastTool), &no_progress);
        assert_eq!(r.tier_used, "cloud-vertex");
        assert_eq!(r.model_used, "vertex/gemini-main");
        assert_eq!(r.content, "main ok");
        let posts = router.http.posts.borrow();
        assert_eq!(posts.len(), 3);
        assert!(posts[0].url.contains("gemini-fast:generateContent"));
        assert!(posts[1].url.contains("gemini-main:generateContent"));
        assert!(posts[1].body["generationConfig"].get("thinkingConfig").is_some());
        assert!(posts[2].body["generationConfig"].get("thinkingConfig").is_none());
    }

    #[test]
    fn cli_lane_pipes_history_and_without_cli_lanes_filters_it() {
        let cli = Lane {
            id: "cli-backup".into(),
            label: "CLI backup".into(),
            enabled: true,
            kind: LaneKind::Cli {
                bin: "omp".into(),
                args: Vec::new(),
                preset: "codex-sol".into(),
                probe_bin: "codex".into(),
            },
            purposes: Vec::new(),
            limits: LaneLimits::default(),
            read_only: false,
        };
        let http_lane = openai_lane("local", "Local", "http://127.0.0.1:9000/v1", "qwen", true);
        let router = Router::with_env(
            vec![cli, http_lane],
            FakeHttp::new(vec![]),
            FakeCmd::new(vec![Ok(CommandOutput {
                success: true,
                stdout: "cli answer\n".into(),
                stderr: String::new(),
            })]),
            FakeClock(100),
        );
        assert_eq!(router.without_cli_lanes().len(), 1);
        assert_eq!(router.without_cli_lanes()[0].id, "local");

        let history = vec![("user".to_string(), "prev question".to_string())];
        let r = router.chat(
            RouteRequest {
                dot_name: "Test",
                purpose: ModelPurpose::Reasoning,
                system_prompt: "sys",
                history: &history,
                user_msg: "next",
                max_tokens: DEFAULT_MAX_OUTPUT_TOKENS,
            },
            &no_progress,
        );
        assert_eq!(r.tier_used, "cli-backup");
        assert_eq!(r.model_used, "omp/codex-sol");
        assert_eq!(r.content, "cli answer");
        let calls = router.cmd.calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].program, "omp");
        assert_eq!(calls[0].args, vec!["-p", "--no-session", "--mode", "text", "--preset", "codex-sol"]);
        assert!(calls[0].stdin.as_deref().unwrap().contains("USER: prev question"));
    }

    #[test]
    fn vertex_401_flags_adc_needs_reauth_and_announces_sign_in_expired() {
        let token_ok = Ok(CommandOutput { success: true, stdout: "tok-expired\n".into(), stderr: String::new() });
        let router = Router::with_env(
            vec![
                vertex_lane("cloud-vertex", "demo-proj", "gemini-main", "gemini-fast"),
                openai_lane("local-backup", "Local backup", "http://127.0.0.1:9000/v1", "qwen", true),
            ],
            FakeHttp::new(vec![
                Err(HttpError::Status(401, "UNAUTHENTICATED".into())),
                Ok(json!({"model":"qwen","choices":[{"finish_reason":"stop","message":{"content":"backup ok"}}]})),
            ]),
            FakeCmd::new(vec![token_ok]),
            FakeClock(100),
        );
        let seen = RefCell::new(Vec::new());
        let sink = |stage: &str, text: &str, _model: Option<&str>| seen.borrow_mut().push((stage.to_string(), text.to_string()));
        let r = router.chat(req(ModelPurpose::FastTool), &sink);
        assert_eq!(r.tier_used, "local-backup");
        assert!(r.adc_needs_reauth);
        assert!(r.read_only);
        let events = seen.into_inner();
        assert_eq!(events[1], ("failover".into(), "Google Vertex (sign-in expired) unavailable — falling back to Local backup".into()));
    }

    #[test]
    fn probe_all_checks_vertex_openai_and_cli_lanes() {
        let lanes = vec![
            vertex_lane("cloud-vertex", "demo-proj", "gemini-main", "gemini-fast"),
            openai_lane("local-gpu", "Local GPU", "http://127.0.0.1:9000/v1", "qwen", false),
            Lane {
                id: "cli-lane".into(),
                label: "CLI".into(),
                enabled: true,
                kind: LaneKind::Cli {
                    bin: "omp".into(),
                    args: Vec::new(),
                    preset: "codex-sol".into(),
                    probe_bin: String::new(),
                },
                purposes: Vec::new(),
                limits: LaneLimits::default(),
                read_only: false,
            },
        ];
        let router = Router::with_env(
            lanes,
            FakeHttp::with_gets(vec![Ok(json!({"data": [{"id": "qwen"}]}))]),
            FakeCmd::new(vec![
                Ok(CommandOutput { success: true, stdout: "tok".into(), stderr: String::new() }),
                Ok(CommandOutput { success: true, stdout: "1.0.0".into(), stderr: String::new() }),
            ]),
            FakeClock(100),
        );
        let health = router.probe_all();
        assert_eq!(health.len(), 3);
        assert!(health[0].reachable);
        assert!(health[1].reachable);
        assert_eq!(health[1].available_models, vec!["qwen"]);
        assert!(health[2].reachable);
    }

    #[test]
    fn local_lane_retries_without_thinking_when_cleaning_leaves_empty() {
        let http = FakeHttp::new(vec![
            Ok(json!({"model":"qwen","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"<think>working through it silently</think>"}}]})),
            Ok(json!({"model":"qwen","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"The answer is 42."}}]})),
        ]);
        let router = Router::with_env(
            vec![openai_lane("local", "Local GPU", "http://127.0.0.1:9000/v1", "qwen", false)],
            http,
            FakeCmd::new(vec![]),
            FakeClock(100),
        );
        let stages = RefCell::new(Vec::new());
        let sink = |stage: &str, _text: &str, _model: Option<&str>| stages.borrow_mut().push(stage.to_string());
        let r = router.chat(req(ModelPurpose::Reasoning), &sink);
        assert_eq!(r.tier_used, "local");
        assert_eq!(r.content, "The answer is 42.");
        let posts = router.http.posts.borrow();
        assert_eq!(posts.len(), 2);
        assert!(posts[0].body.get("chat_template_kwargs").is_none());
        assert_eq!(posts[1].body["chat_template_kwargs"]["enable_thinking"], json!(false));
        assert!(stages.into_inner().contains(&"rethink".to_string()));
    }

    #[test]
    fn local_lane_never_returns_empty_or_thinking_when_second_try_also_only_thinks() {
        let http = FakeHttp::new(vec![
            Ok(json!({"model":"qwen","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"just thinking\n</think>"}}]})),
            Ok(json!({"model":"qwen","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"<think>still only thinking"}}]})),
        ]);
        let router = Router::with_env(
            vec![openai_lane("local", "Local GPU", "http://127.0.0.1:9000/v1", "qwen", false)],
            http,
            FakeCmd::new(vec![]),
            FakeClock(100),
        );
        let r = router.chat(req(ModelPurpose::Reasoning), &no_progress);
        assert_eq!(r.tier_used, "offline");
        assert!(!r.content.contains("still only thinking"));
        assert!(!r.content.trim().is_empty());
    }

    #[test]
    fn cli_lane_strips_thinking_and_errors_when_only_thinking() {
        let cli = Lane {
            id: "cli".into(),
            label: "CLI".into(),
            enabled: true,
            kind: LaneKind::Cli {
                bin: "omp".into(),
                args: Vec::new(),
                preset: "demo".into(),
                probe_bin: String::new(),
            },
            purposes: Vec::new(),
            limits: LaneLimits::default(),
            read_only: false,
        };
        let router = Router::with_env(
            vec![cli],
            FakeHttp::new(vec![]),
            FakeCmd::new(vec![
                Ok(CommandOutput {
                    success: true,
                    stdout: "draft\n</think>\nClean CLI answer\n".into(),
                    stderr: String::new(),
                }),
                Ok(CommandOutput {
                    success: true,
                    stdout: "<think>only thoughts</think>\n".into(),
                    stderr: String::new(),
                }),
            ]),
            FakeClock(100),
        );
        let r1 = router.chat(req(ModelPurpose::Reasoning), &no_progress);
        assert_eq!(r1.tier_used, "cli");
        assert_eq!(r1.content, "Clean CLI answer");
        let r2 = router.chat(req(ModelPurpose::Reasoning), &no_progress);
        assert_eq!(r2.tier_used, "offline");
        assert!(!r2.content.contains("only thoughts"));
    }

    #[test]
    fn vertex_empty_project_is_skipped_and_out_of_room_caps_at_two_asks() {
        let empty_vertex = Lane {
            id: "empty-v".into(),
            label: "Empty Vertex".into(),
            enabled: true,
            kind: LaneKind::Vertex {
                project_id: String::new(),
                location: "global".into(),
                model: "gemini-4-neon".into(),
                fast_model: "gemini-4-hydrogen".into(),
            },
            purposes: Vec::new(),
            limits: LaneLimits::default(),
            read_only: false,
        };
        let r_empty = Router::with_env(
            vec![empty_vertex],
            FakeHttp::new(vec![]),
            FakeCmd::new(vec![]),
            FakeClock(100),
        );
        let reply_empty = r_empty.chat(req(ModelPurpose::Reasoning), &no_progress);
        assert_eq!(reply_empty.tier_used, "offline");

        let thinking_only = json!({
            "candidates": [{
                "finishReason": "MAX_TOKENS",
                "content": { "parts": [{ "thought": true, "text": "thinking..." }] }
            }]
        });
        let vertex = Lane {
            id: "v1".into(),
            label: "Vertex".into(),
            enabled: true,
            kind: LaneKind::Vertex {
                project_id: "demo-proj".into(),
                location: "global".into(),
                model: "gemini-4-neon".into(),
                fast_model: "gemini-4-hydrogen".into(),
            },
            purposes: Vec::new(),
            limits: LaneLimits::default(),
            read_only: false,
        };
        let http = FakeHttp::new(vec![
            Ok(thinking_only.clone()),
            Ok(thinking_only.clone()),
            Ok(json!({"candidates": [{"finishReason": "STOP", "content": {"parts": [{"text": "should not reach"}]}}]})),
        ]);
        let cmd = FakeCmd::new(vec![
            Ok(CommandOutput { success: true, stdout: "tok\n".into(), stderr: String::new() }),
            Ok(CommandOutput { success: true, stdout: "tok\n".into(), stderr: String::new() }),
            Ok(CommandOutput { success: true, stdout: "tok\n".into(), stderr: String::new() }),
        ]);
        let router = Router::with_env(vec![vertex], http, cmd, FakeClock(100));
        let reply = router.chat(req(ModelPurpose::FastTool), &no_progress);
        assert_eq!(reply.tier_used, "offline", "must stop at 2 asks per lane when out_of_room repeats");
    }

    #[test]
    fn openai_lane_sends_configured_bearer_key_and_not_ready_lane_is_skipped() {
        let unready = Lane {
            id: "missing-key".into(),
            label: "Missing Key Lane".into(),
            enabled: true,
            kind: LaneKind::OpenAi {
                base_url: "http://127.0.0.1:18001/v1".into(),
                model: "demo-unready".into(),
                api_key: String::new(),
            },
            purposes: Vec::new(),
            limits: LaneLimits::default(),
            read_only: false,
        };
        let ready = Lane {
            id: "cloud-ok".into(),
            label: "Cloud OK".into(),
            enabled: true,
            kind: LaneKind::OpenAi {
                base_url: "http://127.0.0.1:18002/v1".into(),
                model: "demo-ok".into(),
                api_key: "sk-router-bearer-test-token".into(),
            },
            purposes: Vec::new(),
            limits: LaneLimits::default(),
            read_only: false,
        };
        let mut not_ready = BTreeMap::new();
        not_ready.insert(
            "missing-key".to_string(),
            "the key variable DEMO_KEY is not set".to_string(),
        );

        let http = FakeHttp::new(vec![Ok(json!({
            "model": "demo-ok",
            "choices": [{"finish_reason": "stop", "message": {"content": "hello from cloud"}}]
        }))]);
        let router = Router::with_env(
            vec![unready.clone(), ready.clone()],
            http,
            FakeCmd::new(vec![]),
            FakeClock(100),
        )
        .with_not_ready(not_ready.clone());

        let reply = router.chat(req(ModelPurpose::Reasoning), &no_progress);
        assert_eq!(reply.tier_used, "cloud-ok");
        assert_eq!(reply.content, "hello from cloud");
        let posts = router.http.posts.borrow();
        assert_eq!(posts.len(), 1, "not-ready lane must not be tried");
        assert_eq!(posts[0].url, "http://127.0.0.1:18002/v1/chat/completions");
        assert!(
            posts[0]
                .headers
                .iter()
                .any(|(k, v)| k == "Authorization" && v == "Bearer sk-router-bearer-test-token"),
            "expected bearer header, got: {:?}",
            posts[0].headers
        );

        let probe_http = FakeHttp::with_gets(vec![Ok(json!({ "data": [{"id": "demo-ok"}] }))]);
        let probe_router = Router::with_env(
            vec![unready, ready],
            probe_http,
            FakeCmd::new(vec![]),
            FakeClock(100),
        )
        .with_not_ready(not_ready);
        let health = probe_router.probe_all();
        assert_eq!(health.len(), 2);
        assert!(!health[0].reachable);
        assert_eq!(health[0].detail, "the key variable DEMO_KEY is not set");
        assert!(health[1].reachable);
        assert_eq!(probe_router.http.gets.borrow().len(), 1, "not-ready lane must not be probed over HTTP");
    }

    #[test]
    fn cli_lane_respects_unbounded_vs_timed_limits_and_reports_timeout_in_plain_words() {
        let unbounded_lane = Lane {
            id: "cli-old".into(),
            label: "Old CLI".into(),
            enabled: true,
            kind: LaneKind::Cli {
                bin: "demo-cli".into(),
                args: vec!["--flag".into()],
                preset: String::new(),
                probe_bin: String::new(),
            },
            purposes: Vec::new(),
            limits: LaneLimits {
                timeout_secs: 0,
                ..LaneLimits::default()
            },
            read_only: false,
        };
        let router_old = Router::with_env(
            vec![unbounded_lane.clone()],
            FakeHttp::new(vec![]),
            FakeCmd::new(vec![Ok(CommandOutput {
                success: true,
                stdout: "full long answer".into(),
                stderr: String::new(),
            })]),
            FakeClock(1_700_000_000_000),
        );
        let reply_old = router_old.chat(req(ModelPurpose::Reasoning), &no_progress);
        assert_eq!(reply_old.content, "full long answer");
        assert_eq!(router_old.cmd.calls.borrow()[0].timeout, None);

        let timed_lane = Lane {
            id: "cli-new".into(),
            label: "New CLI".into(),
            enabled: true,
            kind: LaneKind::Cli {
                bin: "demo-cli".into(),
                args: vec!["--flag".into()],
                preset: String::new(),
                probe_bin: String::new(),
            },
            purposes: Vec::new(),
            limits: LaneLimits {
                timeout_secs: 5, // below the 15s floor
                ..LaneLimits::default()
            },
            read_only: false,
        };
        let timeout_msg = crate::env::cli_timeout_message(Duration::from_secs(15));
        let router_new = Router::with_env(
            vec![timed_lane.clone()],
            FakeHttp::new(vec![]),
            FakeCmd::new(vec![Err(timeout_msg.clone())]),
            FakeClock(1_700_000_000_000),
        );
        let err = router_new
            .call_cli(&timed_lane, "demo-cli", &["--flag".into()], "", &req(ModelPurpose::Reasoning))
            .unwrap_err();
        assert_eq!(router_new.cmd.calls.borrow()[0].timeout, Some(Duration::from_secs(15)));
        assert_eq!(err, timeout_msg);
        assert!(
            !err.contains("spawn failed"),
            "timeout result must be plain words, not a spawn error: {err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn std_command_runner_stops_child_at_time_limit_and_allows_unbounded() {
        let runner = StdCommandRunner;
        let ok = runner
            .run_with_optional_timeout("sh", &["-c", "printf 'done'"], None, None)
            .expect("unbounded command should succeed");
        assert!(ok.success);
        assert_eq!(ok.stdout, "done");

        let err = runner
            .run_with_optional_timeout("sh", &["-c", "sleep 5"], None, Some(Duration::from_millis(80)))
            .expect_err("timed command should be stopped");
        assert!(
            err.contains("did not finish within") && err.contains("stopped"),
            "expected plain-words timeout message, got: {err}"
        );
    }

    #[test]
    fn messages_api_lane_sends_headers_system_and_parses_content_blocks() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};
        use std::thread;

        #[derive(Clone, Debug)]
        struct CapturedRequest {
            request_line: String,
            headers: BTreeMap<String, String>,
            body: Value,
        }

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let secret_key = "test-messages-secret-key-98765";
        let captured: Arc<Mutex<Vec<CapturedRequest>>> = Arc::new(Mutex::new(Vec::new()));
        let captured_srv = Arc::clone(&captured);
        let secret_srv = secret_key.to_string();

        // Serve 4 sequential requests: 200 OK, 401 Unauthorized (echoing key), 429, 503.
        let handle = thread::spawn(move || {
            let responses: Vec<(&str, String)> = vec![
                (
                    "200 OK",
                    json!({
                        "id": "msg_01",
                        "model": "demo-messages-model",
                        "stop_reason": "end_turn",
                        "content": [
                            { "type": "thinking", "thinking": "internal" },
                            { "type": "text", "text": "First paragraph." },
                            { "type": "text", "text": "Second paragraph." }
                        ],
                        "usage": { "input_tokens": 42, "output_tokens": 17 }
                    })
                    .to_string(),
                ),
                (
                    "401 Unauthorized",
                    format!(r#"{{"error":{{"message":"invalid x-api-key {secret_srv}"}}}}"#),
                ),
                (
                    "429 Too Many Requests",
                    r#"{"error":{"message":"rate limit exceeded"}}"#.to_string(),
                ),
                (
                    "503 Service Unavailable",
                    r#"{"error":{"message":"upstream overloaded"}}"#.to_string(),
                ),
            ];

            for (status, resp_body) in responses {
                let (mut stream, _) = listener.accept().expect("accept");
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .expect("set timeout");
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let n = stream.read(&mut buf).expect("read");
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let hdr_str = String::from_utf8_lossy(&raw[..pos]);
                            for line in hdr_str.lines().skip(1) {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if raw.len() >= end + content_len {
                            break;
                        }
                    }
                }
                let end = header_end.expect("http headers");
                let head = String::from_utf8_lossy(&raw[..end - 4]);
                let mut lines = head.lines();
                let request_line = lines.next().unwrap_or_default().to_string();
                let mut headers = BTreeMap::new();
                for line in lines {
                    if let Some((k, v)) = line.split_once(':') {
                        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                    }
                }
                let body_bytes = &raw[end..end + content_len];
                let body: Value = serde_json::from_slice(body_bytes).expect("json body");
                captured_srv.lock().unwrap().push(CapturedRequest {
                    request_line,
                    headers,
                    body,
                });

                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                stream.write_all(reply.as_bytes()).expect("write reply");
                stream.flush().expect("flush");
            }
        });

        let router = Router::new(Vec::new());
        let lane = HostedLaneConfig {
            id: "hosted-messages".into(),
            label: "Hosted Messages".into(),
            enabled: true,
            kind: crate::types::ProviderKind::Messages,
            base_url: format!("http://{addr}"),
            model: "demo-messages-model".into(),
            api_key: secret_key.into(),
            context_window: Some(200_000),
            max_output_tokens: Some(1024),
            timeout_secs: 15,
            read_only: false,
        };
        let history = vec![
            ("user".to_string(), "Earlier question".to_string()),
            ("assistant".to_string(), "Earlier answer".to_string()),
        ];
        let request = RouteRequest {
            dot_name: "demo",
            purpose: ModelPurpose::Reasoning,
            system_prompt: "You are concise.",
            history: &history,
            user_msg: "Explain the result.",
            max_tokens: 4096,
        };

        let ok = router
            .call_messages_lane(&lane, &request)
            .expect("200 OK should parse");
        assert_eq!(ok.model, "demo-messages-model");
        assert_eq!(ok.content, "First paragraph.\nSecond paragraph.");
        assert_eq!(ok.usage.input_tokens, 42);
        assert_eq!(ok.usage.output_tokens, 17);
        assert_eq!(ok.stop_reason.as_deref(), Some("end_turn"));

        let err_401 = router
            .call_messages_lane(&lane, &request)
            .expect_err("401 should fail");
        assert!(err_401.contains("401"), "expected 401 in error: {err_401}");
        assert!(
            !err_401.contains(secret_key),
            "API key must never leak in error message: {err_401}"
        );

        let err_429 = router
            .call_messages_lane(&lane, &request)
            .expect_err("429 should fail");
        assert!(err_429.contains("429"), "expected 429 in error: {err_429}");
        assert!(!err_429.contains(secret_key));

        let err_503 = router
            .call_messages_lane(&lane, &request)
            .expect_err("503 should fail");
        assert!(err_503.contains("503"), "expected 503 in error: {err_503}");
        assert!(!err_503.contains(secret_key));

        handle.join().expect("server thread");

        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 4);
        let first = &reqs[0];
        assert_eq!(first.request_line, "POST /v1/messages HTTP/1.1");
        assert_eq!(first.headers.get("x-api-key").map(String::as_str), Some(secret_key));
        assert_eq!(
            first.headers.get("anthropic-version").map(String::as_str),
            Some("2023-06-01")
        );
        assert!(
            first
                .headers
                .get("content-type")
                .is_some_and(|v| v.starts_with("application/json")),
            "missing application/json content-type: {:?}",
            first.headers
        );
        assert_eq!(first.body["model"], "demo-messages-model");
        assert_eq!(first.body["max_tokens"], 1024);
        assert_eq!(first.body["system"], "You are concise.");
        assert_eq!(first.body["messages"].as_array().unwrap().len(), 3);
        assert_eq!(first.body["messages"][0]["role"], "user");
        assert_eq!(first.body["messages"][1]["role"], "assistant");
        assert_eq!(first.body["messages"][2]["content"], "Explain the result.");
    }

    #[test]
    fn lane_config_supports_provider_kinds_and_custom_context_window() {
        use crate::types::ProviderKind;

        let cases = [
            ("openai", ProviderKind::OpenAi, 128_000),
            ("vertex", ProviderKind::Vertex, 1_000_000),
            ("messages", ProviderKind::Messages, 200_000),
            ("anthropic-messages", ProviderKind::Messages, 200_000),
            ("ollama", ProviderKind::Ollama, 32_768),
            ("openrouter", ProviderKind::OpenRouter, 128_000),
        ];
        for (raw_kind, expected_kind, expected_default_ctx) in cases {
            let cfg: HostedLaneConfig = serde_json::from_value(json!({
                "id": format!("lane-{raw_kind}"),
                "kind": raw_kind,
                "base_url": "https://example.com",
                "model": "demo-model"
            }))
            .unwrap_or_else(|e| panic!("failed to parse kind '{raw_kind}': {e}"));
            assert_eq!(cfg.kind, expected_kind);
            assert_eq!(cfg.context_window, None);
            assert_eq!(cfg.effective_context_window(), expected_default_ctx);
            assert!(cfg.enabled);
        }

        // Existing minimal config without `kind` or `context_window` still parses via serde(default).
        let legacy: HostedLaneConfig = serde_json::from_str(r#"{"model":"demo"}"#).expect("legacy parse");
        assert_eq!(legacy.kind, ProviderKind::OpenAi);
        assert_eq!(legacy.effective_context_window(), 128_000);

        // Custom context_window overrides the per-kind default and caps effective_max_tokens.
        let custom: HostedLaneConfig = serde_json::from_value(json!({
            "id": "custom",
            "kind": "messages",
            "base_url": "https://example.com",
            "model": "demo-model",
            "context_window": 64000
        }))
        .expect("custom parse");
        assert_eq!(custom.context_window, Some(64_000));
        assert_eq!(custom.effective_context_window(), 64_000);
        assert_eq!(custom.effective_max_tokens(100_000), 64_000);
        assert_eq!(custom.effective_max_tokens(2_048), 2_048);

        // Existing Lane also exposes effective_context_window() without breaking struct shape.
        let lane = Lane {
            id: "v".into(),
            label: "Vertex".into(),
            enabled: true,
            kind: LaneKind::Vertex {
                project_id: "demo-project".into(),
                location: "us-central1".into(),
                model: "demo-model".into(),
                fast_model: String::new(),
            },
            purposes: Vec::new(),
            limits: LaneLimits::default(),
            read_only: false,
        };
        assert_eq!(lane.effective_context_window(), 1_000_000);
    }
}
