//! Model trait and OpenAI-compatible streaming chat client.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::error::Error as _;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::HarnessError;
use crate::message::{FinishReason, Message, ModelReply, ToolCall, Usage};
use crate::tool::ToolSpec;

/// Per-call options and observations passed between [`crate::Harness`] and [`OpenAiClient`]
/// across arbitrary [`Model`] wrappers (such as skill prompt wrappers).
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct ModelCallMeta {
    pub reduced_thinking: bool,
    pub allow_loading_retry: bool,
    pub waited_for_loading: bool,
    pub stream_ended_early: bool,
}

thread_local! {
    static MODEL_CALL_META: RefCell<ModelCallMeta> = RefCell::new(ModelCallMeta::default());
}

/// Scoped guard that sets per-call options for one `Model::complete_stream` invocation and
/// restores any outer scope on completion or unwind.
pub(crate) struct ModelCallScope {
    prev: ModelCallMeta,
    finished: bool,
}

impl ModelCallScope {
    pub(crate) fn enter(reduced_thinking: bool, allow_loading_retry: bool) -> Self {
        let prev = MODEL_CALL_META.with(|cell| {
            let mut m = cell.borrow_mut();
            let old = *m;
            *m = ModelCallMeta {
                reduced_thinking,
                allow_loading_retry,
                waited_for_loading: false,
                stream_ended_early: false,
            };
            old
        });
        Self {
            prev,
            finished: false,
        }
    }

    pub(crate) fn finish(mut self) -> ModelCallMeta {
        self.finished = true;
        MODEL_CALL_META.with(|cell| {
            let mut m = cell.borrow_mut();
            let observed = *m;
            *m = self.prev;
            observed
        })
    }
}

impl Drop for ModelCallScope {
    fn drop(&mut self) {
        if !self.finished {
            MODEL_CALL_META.with(|cell| {
                *cell.borrow_mut() = self.prev;
            });
        }
    }
}

fn current_reduced_thinking() -> bool {
    MODEL_CALL_META.with(|cell| cell.borrow().reduced_thinking)
}
fn current_allow_loading_retry() -> bool {
    MODEL_CALL_META.with(|cell| cell.borrow().allow_loading_retry)
}


fn mark_waited_for_loading() {
    MODEL_CALL_META.with(|cell| {
        cell.borrow_mut().waited_for_loading = true;
    });
}

fn mark_stream_ended_early() {
    MODEL_CALL_META.with(|cell| {
        cell.borrow_mut().stream_ended_early = true;
    });
}
/// Abstraction over a chat model that can stream text and request tool calls.
pub trait Model: Send + Sync {
    /// Send the conversation and available tools to the model, streaming answer text
    /// chunks to `on_text` as they arrive.
    fn complete(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError>;

    /// Send the conversation and available tools to the model, streaming answer text to
    /// `on_text` and thinking text to `on_thinking` as they arrive, and stopping early if
    /// `cancel` becomes true.
    fn complete_stream(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(ModelReply {
                content: String::new(),
                reasoning: None,
                tool_calls: Vec::new(),
                finish_reason: FinishReason::Cancelled,
                usage: None,
                provider_data: None,
            });
        }
        let reply = self.complete(messages, tools, on_text)?;
        if let Some(ref reasoning) = reply.reasoning {
            if !reasoning.is_empty() {
                on_thinking(reasoning);
            }
        }
        Ok(reply)
    }
}

/// Configuration for [`OpenAiClient`].
#[derive(Debug, Clone)]
pub struct OpenAiConfig {
    /// Base URL of the server (e.g. `http://127.0.0.1:8080` or `http://127.0.0.1:8080/v1`).
    pub base_url: String,
    /// Model identifier sent in the request payload.
    pub model: String,
    /// Optional API key sent only to the configured endpoint URL.
    pub api_key: Option<String>,
    /// HTTP request/read timeout.
    pub timeout: Duration,
    /// Optional max output tokens.
    pub max_tokens: Option<u32>,
    /// Optional sampling temperature.
    pub temperature: Option<f32>,
}

impl OpenAiConfig {
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            model: model.into(),
            api_key: None,
            timeout: Duration::from_secs(120),
            max_tokens: None,
            temperature: None,
        }
    }

    pub fn with_api_key(mut self, api_key: impl Into<String>) -> Self {
        self.api_key = Some(api_key.into());
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = Some(max_tokens);
        self
    }

    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }
}

/// Streaming client for the OpenAI `/v1/chat/completions` protocol over `ureq` 2.12.
pub struct OpenAiClient {
    endpoint_url: String,
    health_url: String,
    model: String,
    api_key: Option<String>,
    timeout: Duration,
    max_tokens: Option<u32>,
    temperature: Option<f32>,
    agent: ureq::Agent,
}

impl OpenAiClient {
    /// Create a new client bound to a single endpoint URL. Redirects are disabled so
    /// credentials can never be forwarded to another host.
    pub fn new(config: OpenAiConfig) -> Self {
        let endpoint_url = build_endpoint_url(&config.base_url);
        let health_url = build_health_url(&config.base_url);
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(config.timeout)
            .build();
        Self {
            endpoint_url,
            health_url,
            model: config.model,
            api_key: config.api_key,
            timeout: config.timeout,
            max_tokens: config.max_tokens,
            temperature: config.temperature,
            agent,
        }
    }

    /// The resolved `/v1/chat/completions` URL this client posts to.
    pub fn endpoint_url(&self) -> &str {
        &self.endpoint_url
    }

    fn build_request_body(&self, messages: &[Message], tools: &[ToolSpec]) -> Value {
        let api_messages: Vec<Value> = messages.iter().map(message_to_openai_json).collect();
        let mut body = json!({
            "model": self.model,
            "messages": api_messages,
            "stream": true,
        });

        if !tools.is_empty() {
            let api_tools: Vec<Value> = tools
                .iter()
                .map(|t| {
                    let mut parameters = t.parameters_schema.clone();
                    normalize_boolean_subschemas(&mut parameters);
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": parameters,
                        }
                    })
                })
                .collect();
            body["tools"] = Value::Array(api_tools);
        }

        if let Some(max_tokens) = self.max_tokens {
            body["max_tokens"] = json!(max_tokens);
        }
        if let Some(temperature) = self.temperature {
            body["temperature"] = json!(temperature);
        }
        if current_reduced_thinking() {
            body["chat_template_kwargs"] = json!({ "enable_thinking": false });
        }

        body
    }

    /// Probe `<origin>/health` with the given timeout.
    fn probe_health(&self, timeout: Duration) -> HealthStatus {
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(timeout.max(Duration::from_millis(50)))
            .build();
        let mut req = agent.get(&self.health_url);
        if let Some(key) = &self.api_key {
            if !key.is_empty() {
                req = req.set("Authorization", &format!("Bearer {key}"));
            }
        }
        match req.call() {
            Ok(resp) => {
                let code = resp.status();
                let ct = resp.content_type().to_ascii_lowercase();
                if (200..300).contains(&code) && !ct.contains("text/event-stream") {
                    HealthStatus::Ready
                } else {
                    HealthStatus::Unreachable
                }
            }
            Err(ureq::Error::Status(503, resp)) => {
                let body = resp.into_string().unwrap_or_default().to_ascii_lowercase();
                if body.contains("loading") || body.is_empty() {
                    HealthStatus::Loading
                } else {
                    HealthStatus::Unreachable
                }
            }
            Err(_) => HealthStatus::Unreachable,
        }
    }

    /// Wait while the server's `/health` endpoint reports alive/loading, bounded by `budget`.
    /// Returns `Some(remaining)` if the server is alive and worth one retry, or `None` if dead
    /// or cancelled.
    fn wait_while_loading(&self, budget: Duration, cancel: &AtomicBool) -> Option<Duration> {
        let deadline = Instant::now() + budget;
        let poll_step = (budget / 20).clamp(Duration::from_millis(20), Duration::from_millis(500));
        let mut saw_alive = false;

        loop {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return if saw_alive { Some(Duration::ZERO) } else { None };
            }
            match self.probe_health(remaining) {
                HealthStatus::Ready => {
                    return Some(deadline.saturating_duration_since(Instant::now()));
                }
                HealthStatus::Loading => {
                    saw_alive = true;
                    let sleep_for = poll_step.min(deadline.saturating_duration_since(Instant::now()));
                    if sleep_for.is_zero() {
                        return Some(Duration::ZERO);
                    }
                    let wake = Instant::now() + sleep_for;
                    while Instant::now() < wake {
                        if cancel.load(Ordering::Relaxed) {
                            return None;
                        }
                        let left = wake.saturating_duration_since(Instant::now());
                        std::thread::sleep(left.min(Duration::from_millis(25)));
                    }
                }
                HealthStatus::Unreachable => {
                    return if saw_alive {
                        Some(deadline.saturating_duration_since(Instant::now()))
                    } else {
                        None
                    };
                }
            }
        }
    }

    fn run_stream_once(
        &self,
        agent: ureq::Agent,
        body: Value,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<(ModelReply, bool), (HarnessError, bool)> {
        let endpoint_url = self.endpoint_url.clone();
        let api_key = self.api_key.clone();
        let worker_cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel_bg = Arc::clone(&worker_cancel);
        let (tx, rx) = mpsc::channel::<StreamItem>();

        std::thread::spawn(move || {
            run_stream_worker(
                agent,
                endpoint_url,
                api_key,
                body,
                worker_cancel_bg,
                tx,
            );
        });

        let mut content = String::new();
        let mut reasoning = String::new();
        let mut partials: BTreeMap<usize, PartialToolCall> = BTreeMap::new();
        let mut finish_reason: Option<FinishReason> = None;
        let mut usage: Option<Usage> = None;
        let mut any_output = false;

        loop {
            if cancel.load(Ordering::Relaxed) {
                worker_cancel.store(true, Ordering::Relaxed);
                drop(rx);
                return Ok((
                    ModelReply {
                        content,
                        reasoning: if reasoning.is_empty() {
                            None
                        } else {
                            Some(reasoning)
                        },
                        tool_calls: Vec::new(),
                        finish_reason: FinishReason::Cancelled,
                        usage,
                        provider_data: None,
                    },
                    false,
                ));
            }

            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(StreamItem::Text(piece)) => {
                    any_output = true;
                    content.push_str(&piece);
                    on_text(&piece);
                }
                Ok(StreamItem::Thinking(thought)) => {
                    any_output = true;
                    reasoning.push_str(&thought);
                    on_thinking(&thought);
                }
                Ok(StreamItem::ToolDelta {
                    index,
                    id,
                    name,
                    arguments,
                }) => {
                    any_output = true;
                    let idx = index.unwrap_or_else(|| {
                        if partials.is_empty() {
                            0
                        } else {
                            partials.len() - 1
                        }
                    });
                    let entry = partials.entry(idx).or_default();
                    if let Some(id) = id {
                        if !id.is_empty() {
                            entry.id = id;
                        }
                    }
                    if let Some(name) = name {
                        entry.name.push_str(&name);
                    }
                    if let Some(args) = arguments {
                        entry.arguments.push_str(&args);
                    }
                }
                Ok(StreamItem::Usage(u)) => {
                    usage = Some(u);
                }
                Ok(StreamItem::Finish(r)) => {
                    finish_reason = Some(r);
                }
                Ok(StreamItem::Done) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(StreamItem::Err(err)) => {
                    if cancel.load(Ordering::Relaxed) {
                        worker_cancel.store(true, Ordering::Relaxed);
                        return Ok((
                            ModelReply {
                                content,
                                reasoning: if reasoning.is_empty() {
                                    None
                                } else {
                                    Some(reasoning)
                                },
                                tool_calls: Vec::new(),
                                finish_reason: FinishReason::Cancelled,
                                usage,
                                provider_data: None,
                            },
                            false,
                        ));
                    }
                    let err = if any_output {
                        match err {
                            HarnessError::ModelTransient { message } => {
                                HarnessError::Model(message)
                            }
                            other => other,
                        }
                    } else {
                        err
                    };
                    return Err((err, any_output));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }

        let tool_calls: Vec<ToolCall> = partials
            .into_iter()
            .map(|(idx, p)| ToolCall {
                id: if p.id.is_empty() {
                    format!("call_{idx}")
                } else {
                    p.id
                },
                name: p.name,
                arguments: p.arguments,
                provider_data: None,
            })
            .collect();

        let stream_ended_early = !any_output && finish_reason.is_none() && tool_calls.is_empty();
        let finish_reason = finish_reason.unwrap_or_else(|| {
            if tool_calls.is_empty() {
                FinishReason::Stop
            } else {
                FinishReason::ToolCalls
            }
        });

        Ok((
            ModelReply {
                content,
                reasoning: if reasoning.is_empty() {
                    None
                } else {
                    Some(reasoning)
                },
                tool_calls,
                finish_reason,
                usage,
                provider_data: None,
            },
            stream_ended_early,
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HealthStatus {
    Ready,
    Loading,
    Unreachable,
}

impl Model for OpenAiClient {
    fn complete(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        let cancel = AtomicBool::new(false);
        self.complete_stream(messages, tools, &cancel, on_text, &mut |_| {})
    }

    fn complete_stream(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(ModelReply {
                content: String::new(),
                reasoning: None,
                tool_calls: Vec::new(),
                finish_reason: FinishReason::Cancelled,
                usage: None,
                provider_data: None,
            });
        }

        let body = self.build_request_body(messages, tools);
        let turn_start = Instant::now();

        match self.run_stream_once(
            self.agent.clone(),
            body.clone(),
            cancel,
            on_text,
            on_thinking,
        ) {
            Ok((reply, ended_early)) => {
                if ended_early {
                    mark_stream_ended_early();
                }
                Ok(reply)
            }
            Err((err, any_output)) => {
                if any_output || cancel.load(Ordering::Relaxed) || !current_allow_loading_retry() {
                    return Err(err);
                }
                let is_loading_503 = is_loading_http_error(&err);
                let is_timeout = is_timeout_error(&err);
                if !is_loading_503 && !is_timeout {
                    return Err(err);
                }

                // For HTTP 503 "loading", stay within the remaining lane timeout;
                // for a request that already hit the lane timeout, probe `/health` and allow
                // one retry bounded by the lane's own timeout limit.
                let wait_budget = if is_loading_503 {
                    self.timeout.saturating_sub(turn_start.elapsed())
                } else {
                    self.timeout
                };
                if wait_budget.is_zero() {
                    return Err(err);
                }
                let Some(remaining) = self.wait_while_loading(wait_budget, cancel) else {
                    return Err(err);
                };
                let retry_timeout = if is_loading_503 {
                    remaining
                } else {
                    remaining.max(self.timeout)
                };
                if retry_timeout.is_zero() {
                    return Err(err);
                }

                mark_waited_for_loading();
                let retry_agent = ureq::AgentBuilder::new()
                    .redirects(0)
                    .timeout(retry_timeout)
                    .build();
                match self.run_stream_once(retry_agent, body, cancel, on_text, on_thinking) {
                    Ok((reply, ended_early)) => {
                        if ended_early {
                            mark_stream_ended_early();
                        }
                        Ok(reply)
                    }
                    Err((retry_err, _)) => Err(retry_err),
                }
            }
        }
    }
}

enum StreamItem {
    Text(String),
    Thinking(String),
    ToolDelta {
        index: Option<usize>,
        id: Option<String>,
        name: Option<String>,
        arguments: Option<String>,
    },
    Usage(Usage),
    Finish(FinishReason),
    Done,
    Err(HarnessError),
}

fn run_stream_worker(
    agent: ureq::Agent,
    endpoint_url: String,
    api_key: Option<String>,
    body: Value,
    cancel: Arc<AtomicBool>,
    tx: mpsc::Sender<StreamItem>,
) {
    let mut req = agent
        .post(&endpoint_url)
        .set("Content-Type", "application/json")
        .set("Accept", "text/event-stream");

    if let Some(key) = &api_key {
        if !key.is_empty() {
            req = req.set("Authorization", &format!("Bearer {key}"));
        }
    }

    let resp = match req.send_json(body) {
        Ok(resp) => resp,
        Err(ureq::Error::Status(code, resp)) => {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let text = resp.into_string().unwrap_or_default();
            let _ = tx.send(StreamItem::Err(HarnessError::ModelHttp {
                status: code,
                body: text,
            }));
            return;
        }
        Err(ureq::Error::Transport(err)) => {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = tx.send(StreamItem::Err(classify_transport_error(&err)));
            return;
        }
    };

    if cancel.load(Ordering::Relaxed) {
        return;
    }

    let status = resp.status();
    if (300..400).contains(&status) {
        let _ = tx.send(StreamItem::Err(HarnessError::Model(format!(
            "model server returned redirect HTTP {status}; redirects are not followed"
        ))));
        return;
    }

    let content_type = resp.content_type().to_ascii_lowercase();
    if content_type.contains("application/json") {
        let text = match resp.into_string() {
            Ok(t) => t,
            Err(e) => {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let err = if is_timeout_io_error(&e) {
                    HarnessError::ModelTransient {
                        message: format!("model response timed out: {e}"),
                    }
                } else if is_transient_io_error(&e) {
                    HarnessError::ModelTransient {
                        message: format!("failed reading model response: {e}"),
                    }
                } else {
                    HarnessError::Model(format!("failed reading model response: {e}"))
                };
                let _ = tx.send(StreamItem::Err(err));
                return;
            }
        };
        send_non_streaming_response(&text, &tx);
        return;
    }

    stream_sse_reader(resp.into_reader(), &cancel, &tx);
}

fn classify_transport_error(err: &ureq::Transport) -> HarnessError {
    if is_timeout_transport(err) {
        return HarnessError::ModelTransient {
            message: format!("model request timed out: {err}"),
        };
    }
    let message = format!("failed to reach model server: {err}");
    if is_transient_transport(err) {
        HarnessError::ModelTransient { message }
    } else {
        HarnessError::Model(message)
    }
}

fn is_timeout_transport(err: &ureq::Transport) -> bool {
    let mut source = err.source();
    while let Some(s) = source {
        if let Some(io_err) = s.downcast_ref::<std::io::Error>() {
            if is_timeout_io_error(io_err) {
                return true;
            }
        }
        source = s.source();
    }
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("timed out") || lower.contains("timeout")
}

fn is_transient_transport(err: &ureq::Transport) -> bool {
    if err.kind() == ureq::ErrorKind::ConnectionFailed {
        return true;
    }
    let mut source = err.source();
    while let Some(s) = source {
        if let Some(io_err) = s.downcast_ref::<std::io::Error>() {
            if is_transient_io_error(io_err) {
                return true;
            }
        }
        source = s.source();
    }
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("connection refused")
        || lower.contains("connection reset")
        || lower.contains("connection aborted")
}

fn is_timeout_io_error(err: &std::io::Error) -> bool {
    if matches!(
        err.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ) {
        return true;
    }
    if matches!(err.raw_os_error(), Some(10060 | 10035)) {
        return true;
    }
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("timed out") || lower.contains("timeout")
}

fn is_transient_io_error(err: &std::io::Error) -> bool {
    if is_timeout_io_error(err) {
        return true;
    }
    matches!(
        err.kind(),
        std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::UnexpectedEof
    )
}

fn build_endpoint_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    }
}
/// Tool-call arguments as they go back to the model server in the history.
///
/// A reply that hits the output limit can end in the middle of a call and leave half-written
/// JSON. Servers that read the history as JSON (llama.cpp does) answer HTTP 500 to that, which
/// ends the turn. Such a call goes back with an empty object; the tool result after it tells
/// the model what was wrong.
fn wire_tool_arguments(raw: &str) -> &str {
    if serde_json::from_str::<serde::de::IgnoredAny>(raw).is_ok() {
        raw
    } else {
        "{}"
    }
}

fn build_health_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if let Some(scheme_end) = trimmed.find("://") {
        let rest = &trimmed[scheme_end + 3..];
        if let Some(slash) = rest.find('/') {
            return format!("{}/health", &trimmed[..scheme_end + 3 + slash]);
        }
    }
    format!("{trimmed}/health")
}

fn is_loading_http_error(err: &HarnessError) -> bool {
    matches!(
        err,
        HarnessError::ModelHttp { status: 503, body }
            if body.to_ascii_lowercase().contains("loading")
    )
}

fn is_timeout_error(err: &HarnessError) -> bool {
    match err {
        HarnessError::ModelTransient { message } | HarnessError::Model(message) => {
            let low = message.to_ascii_lowercase();
            low.contains("timed out") || low.contains("timeout")
        }
        _ => false,
    }
}

fn message_to_openai_json(msg: &Message) -> Value {
    match msg {
        Message::System { content } => json!({
            "role": "system",
            "content": content,
        }),
        Message::User { content } => json!({
            "role": "user",
            "content": content,
        }),
        Message::Assistant {
            content,
            tool_calls,
            ..
        } => {
            if tool_calls.is_empty() {
                json!({
                    "role": "assistant",
                    "content": content,
                })
            } else {
                let calls: Vec<Value> = tool_calls
                    .iter()
                    .map(|tc| {
                        json!({
                            "id": tc.id,
                            "type": "function",
                            "function": {
                                "name": tc.name,
                                "arguments": wire_tool_arguments(&tc.arguments),
                            }
                        })
                    })
                    .collect();
                let content_val = if content.is_empty() {
                    Value::Null
                } else {
                    Value::String(content.clone())
                };
                json!({
                    "role": "assistant",
                    "content": content_val,
                    "tool_calls": calls,
                })
            }
        }
        Message::Tool {
            tool_call_id,
            name,
            content,
            ..
        } => json!({
            "role": "tool",
            "tool_call_id": tool_call_id,
            "name": name,
            "content": content,
        }),
    }
}

#[derive(Default)]
struct PartialToolCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Deserialize)]
struct StreamChunk {
    // Providers can fail inside a successful HTTP response. Never retain
    // provider diagnostics, which may contain a prompt, key or private URL.
    #[serde(default)]
    error: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    choices: Vec<StreamChoice>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct StreamChoice {
    #[serde(default)]
    delta: StreamDelta,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct StreamDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<StreamToolCallDelta>>,
}

#[derive(Deserialize)]
struct StreamToolCallDelta {
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<StreamFunctionDelta>,
}

#[derive(Deserialize)]
struct StreamFunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

fn stream_sse_reader<R: std::io::Read>(
    reader: R,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<StreamItem>,
) {
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();
    let mut any_output = false;
    let mut finished = false;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        line.clear();
        let bytes = match buf_reader.read_line(&mut line) {
            Ok(n) => n,
            Err(e) => {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let err = if is_timeout_io_error(&e) {
                    let message = format!("model stream timed out: {e}");
                    if !any_output {
                        HarnessError::ModelTransient { message }
                    } else {
                        HarnessError::Model(message)
                    }
                } else if !any_output && is_transient_io_error(&e) {
                    HarnessError::ModelTransient {
                        message: format!("error reading model stream: {e}"),
                    }
                } else {
                    HarnessError::Model(format!("error reading model stream: {e}"))
                };
                let _ = tx.send(StreamItem::Err(err));
                return;
            }
        };
        if bytes == 0 {
            if any_output && !finished {
                let _ = tx.send(StreamItem::Err(HarnessError::Model(
                    "The model stream ended before the reply was complete.".into(),
                )));
                return;
            }
            break;
        }

        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() || trimmed.starts_with(':') {
            continue;
        }

        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let payload = data.trim();
        if payload.is_empty() {
            continue;
        }
        if payload == "[DONE]" {
            break;
        }

        let chunk: StreamChunk = match serde_json::from_str(payload) {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(StreamItem::Err(HarnessError::Model(format!(
                    "invalid JSON in model stream chunk: {e}"
                ))));
                return;
            }
        };

        if chunk.error.is_some() || chunk.choices.iter().any(|c| c.finish_reason.as_deref() == Some("error")) {
            let _ = tx.send(StreamItem::Err(HarnessError::Model(
                "The provider stopped the reply before it was complete.".into(),
            )));
            return;
        }
        if let Some(u) = chunk.usage {
            if tx.send(StreamItem::Usage(u)).is_err() {
                return;
            }
        }

        if let Some(choice) = chunk.choices.into_iter().next() {
            if let Some(reason) = choice.finish_reason {
                if !reason.is_empty() {
                    finished = true;
                    if tx.send(StreamItem::Finish(FinishReason::from_api(&reason))).is_err() {
                        return;
                    }
                }
            }

            if let Some(thought) = choice.delta.reasoning_content {
                if !thought.is_empty() {
                    any_output = true;
                    if tx.send(StreamItem::Thinking(thought)).is_err() {
                        return;
                    }
                }
            }

            if let Some(piece) = choice.delta.content {
                if !piece.is_empty() {
                    any_output = true;
                    if tx.send(StreamItem::Text(piece)).is_err() {
                        return;
                    }
                }
            }

            if let Some(call_deltas) = choice.delta.tool_calls {
                for delta in call_deltas {
                    any_output = true;
                    let (name, arguments) = match delta.function {
                        Some(f) => (f.name, f.arguments),
                        None => (None, None),
                    };
                    if tx
                        .send(StreamItem::ToolDelta {
                            index: delta.index,
                            id: delta.id,
                            name,
                            arguments,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }
        }
    }

    let _ = tx.send(StreamItem::Done);
}

#[derive(Deserialize)]
struct NonStreamingResponse {
    #[serde(default)]
    error: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    choices: Vec<NonStreamingChoice>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct NonStreamingChoice {
    #[serde(default)]
    message: NonStreamingMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct NonStreamingMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<NonStreamingToolCall>>,
}

#[derive(Deserialize)]
struct NonStreamingToolCall {
    #[serde(default)]
    id: String,
    function: NonStreamingFunction,
}

#[derive(Deserialize)]
struct NonStreamingFunction {
    name: String,
    #[serde(default)]
    arguments: String,
}

fn send_non_streaming_response(raw: &str, tx: &mpsc::Sender<StreamItem>) {
    let parsed: NonStreamingResponse = match serde_json::from_str(raw) {
        Ok(p) => p,
        Err(e) => {
            let _ = tx.send(StreamItem::Err(HarnessError::Model(format!(
                "invalid JSON from model server: {e}"
            ))));
            return;
        }
    };

    if parsed.error.is_some() || parsed.choices.iter().any(|c| c.finish_reason.as_deref() == Some("error")) {
        let _ = tx.send(StreamItem::Err(HarnessError::Model(
            "The provider could not complete the reply.".into(),
        )));
        return;
    }
    let Some(choice) = parsed.choices.into_iter().next() else {
        let _ = tx.send(StreamItem::Err(HarnessError::Model(
            "model response contained no choices".to_string(),
        )));
        return;
    };

    if let Some(u) = parsed.usage {
        if tx.send(StreamItem::Usage(u)).is_err() {
            return;
        }
    }

    if let Some(thought) = choice.message.reasoning_content {
        if !thought.is_empty() && tx.send(StreamItem::Thinking(thought)).is_err() {
            return;
        }
    }

    if let Some(content) = choice.message.content {
        if !content.is_empty() && tx.send(StreamItem::Text(content)).is_err() {
            return;
        }
    }

    if let Some(tool_calls) = choice.message.tool_calls {
        for (idx, tc) in tool_calls.into_iter().enumerate() {
            let id = if tc.id.is_empty() {
                Some(format!("call_{idx}"))
            } else {
                Some(tc.id)
            };
            if tx
                .send(StreamItem::ToolDelta {
                    index: Some(idx),
                    id,
                    name: Some(tc.function.name),
                    arguments: Some(tc.function.arguments),
                })
                .is_err()
            {
                return;
            }
        }
    }

    if let Some(reason) = choice.finish_reason {
        if !reason.is_empty()
            && tx
                .send(StreamItem::Finish(FinishReason::from_api(&reason)))
                .is_err()
        {
            return;
        }
    }

    let _ = tx.send(StreamItem::Done);
}

/// Convert boolean JSON subschemas (`true` -> `{}`, `false` -> `{"not": {}}`) recursively in
/// subschema positions so local OpenAI-compatible servers (such as `llama.cpp`) accept schemas
/// emitted by MCP or plugin tools without rejecting boolean schemas.
fn normalize_boolean_subschemas(schema: &mut Value) {
    match schema {
        Value::Bool(true) => {
            *schema = Value::Object(serde_json::Map::new());
        }
        Value::Bool(false) => {
            let mut not_map = serde_json::Map::new();
            not_map.insert("not".to_string(), Value::Object(serde_json::Map::new()));
            *schema = Value::Object(not_map);
        }
        Value::Object(map) => {
            for key in [
                "properties",
                "patternProperties",
                "$defs",
                "definitions",
                "dependentSchemas",
            ] {
                if let Some(Value::Object(entries)) = map.get_mut(key) {
                    for sub in entries.values_mut() {
                        normalize_boolean_subschemas(sub);
                    }
                }
            }
            for key in [
                "additionalProperties",
                "additionalItems",
                "contains",
                "propertyNames",
                "not",
                "if",
                "then",
                "else",
                "unevaluatedProperties",
                "unevaluatedItems",
            ] {
                if let Some(sub) = map.get_mut(key) {
                    normalize_boolean_subschemas(sub);
                }
            }
            if let Some(items) = map.get_mut("items") {
                match items {
                    Value::Array(arr) => {
                        for sub in arr.iter_mut() {
                            normalize_boolean_subschemas(sub);
                        }
                    }
                    other => normalize_boolean_subschemas(other),
                }
            }
            for key in ["anyOf", "oneOf", "allOf", "prefixItems"] {
                if let Some(Value::Array(arr)) = map.get_mut(key) {
                    for sub in arr.iter_mut() {
                        normalize_boolean_subschemas(sub);
                    }
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_streams_never_commit_partial_text_or_tools() {
        for delta in [
            r#"{"content":"unfinished"}"#,
            r#"{"tool_calls":[{"index":0,"function":{"name":"write","arguments":"{}"}}]}"#,
        ] {
            for ending in [
                "",
                "data: {\"error\":{\"message\":\"private diagnostic\"}}\n\ndata: [DONE]\n\n",
                "data: {\"choices\":[{\"finish_reason\":\"error\"}]}\n\n",
            ] {
                let stream = format!("data: {{\"choices\":[{{\"delta\":{delta}}}]}}\n\n{ending}");
                let (tx, rx) = mpsc::channel();
                stream_sse_reader(stream.as_bytes(), &AtomicBool::new(false), &tx);
                let items: Vec<_> = rx.try_iter().collect();
                assert!(matches!(items.first(), Some(StreamItem::Text(_) | StreamItem::ToolDelta { .. })));
                let Some(StreamItem::Err(err)) = items.last() else { panic!("incomplete response accepted") };
                assert!(!err.is_retryable());
                assert!(!err.to_string().contains("private diagnostic"));
                assert!(!items.iter().any(|e| matches!(e, StreamItem::Done)));
            }
        }
    }

    #[test]
    fn stream_accepts_done_or_an_explicit_finish_and_ignores_null_errors() {
        for ending in ["data: [DONE]\n\n", "data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\n"] {
            let stream = format!("data: {{\"error\":null,\"choices\":[{{\"delta\":{{\"content\":\"ok\"}}}}]}}\n\n{ending}");
            let (tx, rx) = mpsc::channel();
            stream_sse_reader(stream.as_bytes(), &AtomicBool::new(false), &tx);
            assert!(matches!(rx.try_iter().last(), Some(StreamItem::Done)));
        }
    }

    #[test]
    fn provider_error_overrides_non_streaming_content_without_echoing_details() {
        for body in [
            r#"{"error":{"message":"private diagnostic"},"choices":[{"message":{"content":"partial"}}]}"#,
            r#"{"choices":[{"finish_reason":"error","message":{"content":"partial"}}]}"#,
        ] {
            let (tx, rx) = mpsc::channel();
            send_non_streaming_response(body, &tx);
            let StreamItem::Err(err) = rx.try_recv().unwrap() else { panic!("partial response accepted") };
            assert!(!err.to_string().contains("private diagnostic"));
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn half_written_tool_arguments_go_back_as_an_empty_object() {
        assert_eq!(wire_tool_arguments(r#"{"path":"a.txt"}"#), r#"{"path":"a.txt"}"#);
        assert_eq!(wire_tool_arguments(r#"{"task":"Create a 3D model of a gar"#), "{}");
        assert_eq!(wire_tool_arguments(""), "{}");
    }

    #[test]
    fn windows_style_timeout_io_error_is_classified_as_timeout() {
        // On Windows, WSAETIMEDOUT (10060) formats without the words "timed out" or "timeout".
        let win_err = std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "A connection attempt failed because the connected party did not properly respond after a period of time",
        );
        assert!(is_timeout_io_error(&win_err));
        assert!(is_transient_io_error(&win_err));

        let wrapped = HarnessError::ModelTransient {
            message: format!("model request timed out: {win_err}"),
        };
        assert!(is_timeout_error(&wrapped));

        let non_timeout = std::io::Error::new(std::io::ErrorKind::Other, "connection refused");
        assert!(!is_timeout_io_error(&non_timeout));
    }
}
