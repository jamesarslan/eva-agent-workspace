//! Model trait and OpenAI-compatible streaming chat client.

mod calls;
mod circles;
mod effort;
mod history;
mod learned;
pub(crate) mod overflow;
mod place;
mod queue;
mod reply;
mod service;
mod silence;
mod thinking;
mod wait;

use std::cell::{Cell, RefCell};
use std::error::Error as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use self::calls::Calls;
use self::circles::Circles;
use self::history::HistoryRules;
use self::learned::Known;
pub use self::overflow::{prompt_exceeds_window, stated_limit as stated_context_limit};
pub use self::place::ServerNews;
use self::place::{Slots, Watch, LOOK_AFTER};
pub use self::queue::{crowd, places, readers, set_places, Crowd};
pub use self::reply::{is_llama, stream_error};
pub use self::service::{is_nearby, is_opencode, OPENCODE_SESSION_HEADER};
pub use self::reply::was_unreadable;
use self::reply::{Item, Request};
use self::service::Service;
pub use self::silence::{in_words, Silence, Stage};
pub use self::thinking::names_field;
pub use self::wait::{asked_wait, first_word_wait, google_retry_delay, reading_time};
use crate::context::{too_long_reason, SentBack};
use crate::error::HarnessError;
use crate::line::{stream_agent, transport_text, Listening, StreamAgent};
use crate::message::{FinishReason, Message, ModelReply, Usage};
use crate::tool::ToolSpec;

/// Whether a server refused a request because of the images in it. Servers say so in their own
/// words and with different codes, also with HTTP 500 (llama.cpp without an image projector).
/// Google's words can also mean a PDF.
pub fn refused_images(error: &HarnessError) -> bool {
    let HarnessError::ModelHttp { status, body } = error else { return false };
    let body = body.to_ascii_lowercase();
    matches!(status, 400 | 404 | 415 | 422 | 500 | 501)
        && ["image", "vision", "multimodal", "mmproj", UNREADABLE_FILE].iter().any(|word| body.contains(word))
}

/// How Google begins when it cannot open a file, whatever it is.
const UNREADABLE_FILE: &str = "provided file is malformed";

/// Whether a model that can see could not open the picture it got. `error` is a refusal about pictures.
pub fn damaged_picture(error: &HarnessError) -> bool {
    let HarnessError::ModelHttp { body, .. } = error else { return false };
    let body = body.to_ascii_lowercase();
    // The words of Google, Anthropic, OpenAI, llama.cpp and vLLM.
    let words = ["process input image", "process image", "valid image", "unsupported image. please", "failed to load image", "identify image file", UNREADABLE_FILE];
    refused_images(error) && words.iter().any(|word| body.contains(word)) && !["not support", "mmproj"].iter().any(|word| body.contains(word))
}

/// Whether the trouble is one picture and not the model: it is damaged, or larger than the service
/// takes. The last words are those of a relay.
pub fn picture_not_taken(error: &HarnessError) -> bool {
    let HarnessError::ModelHttp { body, .. } = error else { return false };
    let body = body.to_ascii_lowercase();
    let words = ["image exceeds", "image dimensions", "image_parse_error", "does not take this image"];
    damaged_picture(error) || refused_images(error) && words.iter().any(|word| body.contains(word))
}

/// Tells the person something about the picture at `about`, which this request does not hold or holds
/// in another form. The harness says it once in a turn, and only in the turn in which that picture
/// came. Call it on the thread the model was called on.
pub fn note_about_picture(about: &Path, text: String) {
    PICTURE_NOTES.with(|notes| notes.borrow_mut().push((about.to_path_buf(), text)));
}

pub(crate) fn take_picture_notes() -> Vec<(PathBuf, String)> {
    PICTURE_NOTES.with(RefCell::take)
}

thread_local! {
    static PICTURE_NOTES: RefCell<Vec<(PathBuf, String)>> = const { RefCell::new(Vec::new()) };
}

/// Per-call options and observations passed between [`crate::Harness`] and [`OpenAiClient`]
/// across arbitrary [`Model`] wrappers (such as skill prompt wrappers).
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct ModelCallMeta {
    pub reduced_thinking: bool,
    /// An upper bound on output tokens for this single request, when shorter than the client's own.
    pub max_output_tokens: Option<u32>,
    /// A side request that waits on a single-place server until nothing else is asked for, and
    /// says nothing on the live server/progress hooks.
    pub wait_when_busy: bool,
    pub allow_loading_retry: bool,
    /// How many of the newest replies go back with their thinking, see `HarnessTuning::reasoning_back`.
    pub thinking_replies: usize,
    pub waited_for_loading: bool,
    pub stream_ended_early: bool,
    /// The answer came to its end without a word about why it stopped.
    pub no_end_mark: bool,
    /// The model wrote one passage again and again, and the reply was stopped there.
    pub in_circles: bool,
    /// The thinking of this reply will go back to this server when it is asked for.
    pub takes_thinking: bool,
    /// How long the server asked to be left alone.
    pub retry_after: Option<Duration>,
    /// What the model does while the turn waits for it.
    pub stage: Stage,
    /// What the model waits for before the first word of its reply.
    pub wait: Option<&'static str>,
    /// What the client sent back of earlier replies.
    pub sent_back: SentBack,
}

thread_local! {
    static MODEL_CALL_META: RefCell<ModelCallMeta> = RefCell::new(ModelCallMeta::default());
}

thread_local! {
    /// Provider-reported USD cost from the most recent canonical OpenRouter model call on this thread.
    static LAST_REPORTED_COST: Cell<Option<f64>> = const { Cell::new(None) };
    /// Scoped provider-reported USD cost while a `UsageObserver` runs on this thread.
    static SCOPED_REPORTED_COST: Cell<Option<Option<f64>>> = const { Cell::new(None) };
}

pub(crate) fn clear_reported_cost() {
    LAST_REPORTED_COST.with(|cell| cell.set(None));
}

fn note_reported_cost(cost: Option<f64>) {
    LAST_REPORTED_COST.with(|cell| cell.set(cost));
}

pub(crate) fn take_reported_cost() -> Option<f64> {
    LAST_REPORTED_COST.with(|cell| cell.replace(None))
}

/// Run `work` while exposing `cost` to [`reported_cost`] on this thread without consuming it until
/// `work` finishes (so chained [`crate::UsageObserver`] closures observe the same value).
pub(crate) fn with_reported_cost<T>(cost: Option<f64>, work: impl FnOnce() -> T) -> T {
    struct Reset(Option<Option<f64>>);
    impl Drop for Reset {
        fn drop(&mut self) {
            SCOPED_REPORTED_COST.with(|cell| cell.set(self.0));
        }
    }
    let prev = SCOPED_REPORTED_COST.with(|cell| cell.replace(Some(cost)));
    let _reset = Reset(prev);
    work()
}

/// Provider-reported USD cost for the model reply currently being recorded on this thread, when
/// reported by canonical OpenRouter (`usage.cost`). Returns `None` for all other endpoints or when
/// the provider did not report a cost.
pub fn reported_cost() -> Option<f64> {
    SCOPED_REPORTED_COST.with(|scoped| match scoped.get() {
        Some(cost) => cost,
        None => LAST_REPORTED_COST.with(|cell| cell.replace(None)),
    })
}

/// Scoped guard that sets per-call options for one `Model::complete_stream` invocation and
/// restores any outer scope on completion or unwind.
pub(crate) struct ModelCallScope {
    prev: ModelCallMeta,
    finished: bool,
}

impl ModelCallScope {
    pub(crate) fn enter(reduced_thinking: bool, allow_loading_retry: bool, thinking_replies: usize) -> Self {
        clear_reported_cost();
        let prev = MODEL_CALL_META.with(|cell| {
            let mut m = cell.borrow_mut();
            let old = *m;
            *m = ModelCallMeta {
                reduced_thinking,
                allow_loading_retry,
                thinking_replies,
                ..Default::default()
            };
            old
        });
        Self {
            prev,
            finished: false,
        }
    }

    /// For a short background reply (such as a chat name): lowest thinking, few tokens, quiet, and
    /// waiting on a one-place server until nothing else is asked for.
    pub(crate) fn for_short_reply(max_tokens: u32) -> Self {
        let scope = Self::enter(true, false, 0);
        MODEL_CALL_META.with(|cell| {
            let mut m = cell.borrow_mut();
            m.max_output_tokens = Some(max_tokens);
            m.wait_when_busy = true;
        });
        scope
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

/// Whether the model should think less than usual in this request: its last reply had no room left
/// for an answer, or the turn reached a limit. Call it on the thread the model was called on.
pub fn wants_less_thinking() -> bool {
    current_reduced_thinking()
}

/// Upper bound on output tokens for this request, when the caller asked for a short side reply.
pub fn wants_max_output_tokens() -> Option<u32> {
    MODEL_CALL_META.with(|cell| cell.borrow().max_output_tokens)
}

fn current_wait_when_busy() -> bool {
    MODEL_CALL_META.with(|cell| cell.borrow().wait_when_busy)
}

/// Run one short background request on this thread with no or the lowest thinking, at most
/// `max_tokens` output tokens, silent progress/server hooks, and waiting on a one-place server
/// until nothing else is asked for.
pub fn with_short_reply<T>(max_tokens: u32, f: impl FnOnce() -> T) -> T {
    let _scope = ModelCallScope::for_short_reply(max_tokens);
    f()
}
fn current_allow_loading_retry() -> bool {
    MODEL_CALL_META.with(|cell| cell.borrow().allow_loading_retry)
}

fn set_retry_after(wait: Option<Duration>) {
    MODEL_CALL_META.with(|cell| cell.borrow_mut().retry_after = wait);
}

/// Tells the harness how long a server asked to be left alone, before a [`Model`] returns its
/// error. Call it on the thread the model was called on.
pub fn note_retry_after(wait: Duration) {
    set_retry_after(Some(wait));
}

/// Tells the harness what a request holds of earlier replies besides their text and calls, so that
/// it can count it. Call it on the thread the model was called on.
pub fn note_sent_back(sent_back: SentBack) {
    MODEL_CALL_META.with(|cell| cell.borrow_mut().sent_back = sent_back);
}

fn note_stage(stage: Stage) {
    MODEL_CALL_META.with(|cell| cell.borrow_mut().stage = stage);
}

/// What the model that runs on this thread does.
pub(crate) fn current_stage() -> Stage {
    MODEL_CALL_META.with(|cell| cell.borrow().stage)
}

/// Tells the harness what this request waits for before the first word of the reply (such as a
/// sign-in or the service itself). Cleared when a call begins and at the first word. Call it on
/// the thread the model was called on.
pub fn note_wait(wait: Option<&'static str>) {
    MODEL_CALL_META.with(|cell| cell.borrow_mut().wait = wait);
}

/// What the model that runs on this thread waits for before its first word.
pub(crate) fn current_wait() -> Option<&'static str> {
    MODEL_CALL_META.with(|cell| cell.borrow().wait)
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

fn mark_in_circles() {
    MODEL_CALL_META.with(|cell| {
        cell.borrow_mut().in_circles = true;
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
    ///
    /// A client that waits for its server calls `on_thinking` with an empty text about once a second
    /// (see [`Silence::check`]), so that the turn can say that the model is still at work.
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
    /// Longest wait for the next piece of an answer. A slow model that keeps writing is not cut off.
    pub timeout: Duration,
    /// Optional max output tokens.
    pub max_tokens: Option<u32>,
    /// Optional sampling temperature.
    pub temperature: Option<f32>,
    /// Optional `reasoning_effort`, for endpoints that accept one.
    pub reasoning_effort: Option<String>,
    /// The lowest level a person's own server lists, for requests that need little thinking.
    pub least_effort: Option<String>,
    /// What the server refused before. Clients of the same turn share it.
    pub refusals: Refusals,
    /// The service behind `base_url` when that is a relay. Empty when `base_url` is the service.
    pub service: String,
}

impl OpenAiConfig {
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            model: model.into(),
            api_key: None,
            timeout: Duration::from_secs(eva_router::DEFAULT_SILENCE_TIMEOUT_SECS),
            max_tokens: None,
            temperature: None,
            reasoning_effort: None,
            least_effort: None,
            refusals: Refusals::default(),
            service: String::new(),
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

    pub fn with_reasoning_effort(mut self, effort: impl Into<String>) -> Self {
        self.reasoning_effort = Some(effort.into());
        self
    }

    pub fn with_least_effort(mut self, effort: impl Into<String>) -> Self {
        self.least_effort = Some(effort.into());
        self
    }

    pub fn with_service(mut self, service: impl Into<String>) -> Self {
        self.service = service.into();
        self
    }
}

/// Google's OpenAI-compatible address. Its models sign their tool calls, and refuse the next
/// request of the same turn when the signature does not come back with the call.
#[cfg(test)]
const GEMINI_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/openai";

/// Streaming client for the OpenAI `/v1/chat/completions` protocol over `ureq` 2.12.
pub struct OpenAiClient {
    endpoint_url: String,
    health_url: String,
    model: String,
    api_key: Option<String>,
    timeout: Duration,
    max_tokens: Option<u32>,
    temperature: Option<f32>,
    reasoning_effort: Option<String>,
    least_effort: Option<String>,
    /// The address of the server or service that answers in the end, also behind a relay.
    server: String,
    service: Service,
    known: Known,
    /// How long the first word may take, without the time to read the request.
    first_word: Duration,
    /// The server is in the person's own network and may be slow to read.
    nearby: bool,
    refused: Arc<Refused>,
    agent: StreamAgent,
    /// Called for every piece of a tool call, which has no event of its own.
    pub on_tool_piece: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Told what a server on this computer or in the person's own network does before its first word.
    pub on_server: Option<Arc<dyn Fn(ServerNews) + Send + Sync>>,
    /// Told how far a llama.cpp server nearby is with a request.
    pub on_progress: Option<Arc<dyn Fn(ModelProgress) + Send + Sync>>,
}

/// How far a server is with one request, as it counts itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ModelProgress {
    /// It reads: this many tokens of so many.
    Reads { done: u64, total: u64 },
    /// It writes this many tokens a second.
    Writes { per_second: f64 },
}

/// Optional fields a server refused, for all clients made from copies of one [`OpenAiConfig`].
#[derive(Debug, Clone, Default)]
pub struct Refusals(Arc<Refused>);

/// Tells the clients of one turn from those of all others.
#[derive(Debug)]
struct Turn(u64);

impl Default for Turn {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Optional fields this server refused. They stay away for as long as the client lives.
#[derive(Debug, Default)]
struct Refused {
    turn: Turn,
    usage: AtomicBool,
    answer_limit: AtomicBool,
    effort: AtomicBool,
    /// The level in a request for less thinking.
    least_effort: AtomicBool,
    less_thinking: AtomicBool,
    /// The service did not take a history in which some thinking is missing.
    thinking_history: AtomicBool,
}

impl OpenAiClient {
    /// Create a new client bound to a single endpoint URL. Redirects are disabled so
    /// credentials can never be forwarded to another host.
    pub fn new(config: OpenAiConfig) -> Self {
        let endpoint_url = build_endpoint_url(&config.base_url);
        let health_url = build_health_url(&config.base_url);
        let server = if config.service.is_empty() { endpoint_url.clone() } else { config.service };
        let known = Known::new(&server, &config.model);
        let first_word = first_word_wait(&server, config.timeout);
        let (service, nearby) = (Service::of(&server), is_nearby(&server));
        let agent = stream_agent(first_word);
        Self {
            endpoint_url,
            health_url,
            model: config.model,
            api_key: config.api_key,
            timeout: config.timeout,
            max_tokens: config.max_tokens,
            temperature: config.temperature,
            reasoning_effort: config.reasoning_effort,
            least_effort: config.least_effort,
            server,
            service,
            known,
            first_word,
            nearby,
            refused: config.refusals.0,
            agent,
            on_tool_piece: None,
            on_server: None,
            on_progress: None,
        }
    }

    /// What a service wants beside the key. OpenCode asks every program for the conversation.
    fn extra_headers(&self, messages: &[Message]) -> Vec<(&'static str, String)> {
        if self.service == Service::OpenCode { vec![(OPENCODE_SESSION_HEADER, name_of(messages))] } else { Vec::new() }
    }

    /// The resolved `/v1/chat/completions` URL this client posts to.
    pub fn endpoint_url(&self) -> &str {
        &self.endpoint_url
    }

    /// All of a request but its messages, which have an empty place, and how to write those.
    fn request_fields(&self, messages: &[Message], tools: &[ToolSpec]) -> (Value, HistoryRules) {
        let refused = |field: &AtomicBool| field.load(Ordering::Relaxed);
        let rules = HistoryRules::new(self.service, &self.model, self.thinking_back(messages, tools));
        note_sent_back(rules.sent_back());
        let mut body = json!({
            "model": self.model,
            "messages": null,
            "stream": true,
        });
        if self.service.asks_for_usage() && !refused(&self.refused.usage) {
            body["stream_options"] = json!({ "include_usage": true });
        }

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

        let known = self.known.get();
        if known.is_llama && self.nearby {
            body["return_progress"] = json!(true);
            if self.on_progress.is_some() {
                body["timings_per_token"] = json!(true);
            }
        }
        let max_tokens = match (self.max_tokens, wants_max_output_tokens()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if let Some(max_tokens) = max_tokens {
            let field = match (self.service.answer_limit_field(), refused(&self.refused.answer_limit)) {
                (field, false) => field,
                ("max_tokens", true) => "max_completion_tokens",
                (_, true) => "max_tokens",
            };
            body[field] = json!(known.most_output.map_or(max_tokens, |most| most.min(max_tokens)));
        }
        if let Some(temperature) = self.temperature {
            body["temperature"] = json!(temperature);
        }
        let takes_effort = !refused(&self.refused.effort) && (known.refused_effort.is_none() || known.refused_effort != self.reasoning_effort);
        let effort = self.reasoning_effort.as_deref().filter(|_| takes_effort);
        let less_thinking = current_reduced_thinking() && !refused(&self.refused.less_thinking);
        if less_thinking || refused(&self.refused.thinking_history) {
            let taken = |_: &&str| takes_effort && !refused(&self.refused.least_effort);
            self.service.think_less(&mut body, effort.filter(taken), self.least_effort.as_deref().filter(taken));
        } else if let Some(effort) = effort {
            body["reasoning_effort"] = json!(effort);
        }

        (body, rules)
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

    /// The request as it is sent, and its fields without the messages and tools. A conversation is
    /// long and the server slow, so nobody keeps it as a value while the server works.
    fn request_text(&self, messages: &[Message], tools: &[ToolSpec], room: Option<u32>) -> (Vec<u8>, Value) {
        let (mut body, rules) = self.request_fields(messages, tools);
        if let (Some(field), Some(room)) = (limit_field(&body), room) {
            if body[field].as_u64() > Some(room.into()) {
                body[field] = json!(room);
            }
        }
        let words: usize = messages.iter().map(message_bytes).sum();
        let mut text = Vec::with_capacity(words + words / 8 + 16 * 1024);
        if let Some(fields) = body.as_object_mut() {
            let mut before = b'{';
            for (name, value) in fields.iter() {
                text.push(before);
                before = b',';
                write_json(&mut text, name);
                text.push(b':');
                if name != "messages" {
                    write_json(&mut text, value);
                    continue;
                }
                let mut before = b'[';
                for message in rules.messages(messages) {
                    text.push(before);
                    before = b',';
                    write_json(&mut text, &message);
                }
                if before == b'[' {
                    text.push(b'[');
                }
                text.push(b']');
            }
            text.push(b'}');
            fields.remove("messages");
            fields.remove("tools");
        }
        (text, body)
    }

    /// What is left out or asked for differently when `err` says that this server refuses it.
    /// True when the next request differs from the one with these fields and is worth sending.
    fn adapt(&self, err: &HarnessError, body: &Value, room: &mut Option<u32>, messages: &[Message], tools: &[ToolSpec]) -> bool {
        let limit = limit_field(body);
        if let Some(stated) = overflow::answer_room(err) {
            if limit.is_none_or(|field| body[field].as_u64() <= Some(stated.into())) {
                return false;
            }
            *room = Some(stated);
            return true;
        }
        if effort::is_refused(err, body) {
            let reduced = current_reduced_thinking();
            if !reduced {
                self.known.learn(|server| server.refused_effort = self.reasoning_effort.clone());
            }
            let level = if reduced { &self.refused.least_effort } else { &self.refused.effort };
            if !level.swap(true, Ordering::Relaxed) {
                return true;
            }
        }
        let HarnessError::ModelHttp { status: 400 | 422, body: text } = err else { return false };
        // Such a message can name the answer limit too, but another field would not help.
        if too_long_reason(err).is_some() {
            return false;
        }
        let text = text.to_ascii_lowercase();
        if self.learn_about_thinking(&text, messages, tools) {
            return true;
        }
        let named = |words: &[&str]| words.iter().any(|word| text.contains(word));
        let sent = |field: &str| body.get(field).is_some();
        let refused = if sent("stream_options") && named(&["stream_options", "include_usage"]) {
            &self.refused.usage
        } else if named(&["max_completion_tokens"])
            && named(&["unknown", "unsupported", "not supported", "not permitted", "instead"])
            && limit.is_some()
        {
            &self.refused.answer_limit
        } else if let Some(most) = limit.and_then(|field| overflow::most_output(&text, body[field].as_u64()?)) {
            self.known.learn(|server| server.most_output = Some(most));
            return true;
        } else if self.service.can_stop_thinking() && !sent("thinking") && named(&["reasoning_content"]) {
            &self.refused.thinking_history
        } else if current_reduced_thinking() && named(&["chat_template_kwargs", "enable_thinking", "reasoning", "thinking"]) {
            &self.refused.less_thinking
        } else {
            return false;
        };
        !refused.swap(true, Ordering::Relaxed)
    }

    /// Waits until the server has a place for this conversation, and says what a person was told
    /// meanwhile. `None` when it was stopped. See [`queue`].
    fn place_for(&self, messages: &[Message], cancel: &AtomicBool) -> Option<(queue::Place, Option<ServerNews>)> {
        let quiet = current_wait_when_busy();
        let mut told = false;
        let tell = |news| {
            if !quiet {
                if let Some(tell) = &self.on_server {
                    tell(news);
                }
            }
        };
        let mut waits = |waited| {
            if waited >= LOOK_AFTER && !told {
                told = true;
                tell(ServerNews::Queued);
            }
        };
        let conversation = queue::conversation(self.refused.turn.0, messages);
        let place = queue::enter_with(&self.server, &self.model, conversation, quiet, cancel, &mut waits)?;
        if told {
            tell(ServerNews::Reading);
        }
        Some((place, told.then_some(ServerNews::Reading)))
    }

    fn is_at(&self, progress: ModelProgress) {
        if !current_wait_when_busy() {
            if let Some(tell) = &self.on_progress {
                tell(progress);
            }
        }
    }

    /// Sends the request, and sends it again in another form while [`Self::adapt`] finds one. `room`
    /// is the answer limit that the server named.
    #[allow(clippy::too_many_arguments)]
    fn ask(
        &self,
        room: &mut Option<u32>,
        told: &mut Option<ServerNews>,
        messages: &[Message],
        tools: &[ToolSpec],
        timeout: Duration,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<(ModelReply, bool), (HarnessError, bool)> {
        let mut without_thinking = false;
        loop {
            let (text, body) = self.request_text(messages, tools, *room);
            match self.run_stream_once(text, &body, self.extra_headers(messages), told.take(), timeout, cancel, on_text, on_thinking) {
                Err((err, false)) if self.adapt(&err, &body, room, messages, tools) => {}
                Err((err, false)) if !without_thinking && self.may_refuse_thinking(&err, messages, tools) => {
                    without_thinking = true;
                    thinking::keep_out_of_this_call();
                }
                other => {
                    if without_thinking && other.is_ok() {
                        self.known.learn(|server| server.refuses_thinking = true);
                    }
                    self.note_thinking();
                    return other;
                }
            }
        }
    }

    /// Sends one request. Each silent stretch of the answer may last `timeout`. The first word may
    /// take longer: a server nearby reads the whole request before that, and some services do not
    /// show that a model thinks. `told` is what a person read about this request before.
    #[allow(clippy::too_many_arguments)]
    fn run_stream_once(
        &self,
        text: Vec<u8>,
        body: &Value,
        headers: Vec<(&'static str, String)>,
        told: Option<ServerNews>,
        timeout: Duration,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<(ModelReply, bool), (HarnessError, bool)> {
        let says_when = body["return_progress"] == true && self.known.get().says_when;
        let mut watch = self.on_server.as_deref().filter(|_| self.nearby && !current_wait_when_busy()).map(|tell| {
            let slots = Slots {
                url: build_slots_url(&self.endpoint_url),
                api_key: self.api_key.clone(),
                server: self.server.clone(),
                model: self.model.clone(),
            };
            Watch::new(slots, says_when, told, tell)
        });
        let reading = if self.nearby { wait::reading_time(text.len(), readers(&self.server)) } else { Duration::ZERO };
        let usual = if timeout == self.timeout { self.first_word } else { timeout };
        let first_wait = usual.saturating_add(reading);
        let agent = if first_wait == self.first_word { self.agent.clone() } else { stream_agent(first_wait) };
        let request = Request {
            agent,
            url: self.endpoint_url.clone(),
            api_key: self.api_key.clone(),
            headers,
            body: text,
        };
        clear_reported_cost();
        set_retry_after(None);
        // Dropped on every way out of here, which ends the request.
        let listening = Listening::default();
        let line = listening.line();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || reply::run(request, &line, &tx));

        let mut heard = Heard::default();
        let mut silence = Silence::new(first_wait, timeout);
        loop {
            let item = rx.recv_timeout(Duration::from_millis(50));
            if cancel.load(Ordering::Relaxed) {
                return Ok((heard.cancelled(), false));
            }
            match &item {
                Ok(Item::Text(_) | Item::Call(_)) => silence.word(Stage::Writes),
                Ok(Item::Thinking(..)) => silence.word(Stage::Thinks),
                Ok(Item::Err(_)) | Err(_) => {}
                Ok(_) => silence.sign(),
            }
            if matches!(item, Ok(Item::Text(_) | Item::Thinking(..) | Item::Call(_))) {
                if let Some(watch) = watch.take() {
                    watch.answers();
                }
            }
            match item {
                Ok(Item::Alive) => {}
                Ok(Item::Read { done, total }) => self.is_at(ModelProgress::Reads { done, total }),
                Ok(Item::Speed(per_second)) => self.is_at(ModelProgress::Writes { per_second }),
                Ok(Item::Llama) => self.known.learn(|server| server.is_llama = true),
                Ok(Item::Begun { progress }) => {
                    if progress {
                        self.known.learn(|server| server.says_when = true);
                    }
                    if let Some(watch) = &mut watch {
                        watch.begun();
                    }
                }
                Ok(Item::Text(piece)) => {
                    heard.any = true;
                    heard.content.push_str(&piece);
                    on_text(&piece);
                    if heard.circles[0].cut(&mut heard.content) {
                        return Ok(heard.in_circles());
                    }
                }
                Ok(Item::Thinking(field, thought)) => {
                    if heard.reasoning.is_empty() {
                        self.known.learn(|server| server.thinking = Some(field));
                    }
                    heard.any = true;
                    heard.reasoning.push_str(&thought);
                    on_thinking(&thought);
                    if heard.circles[1].cut(&mut heard.reasoning) {
                        return Ok(heard.in_circles());
                    }
                }
                Ok(Item::Call(piece)) => {
                    heard.any = true;
                    if let Some(tell) = &self.on_tool_piece {
                        tell();
                    }
                    heard.calls.add(piece);
                    if heard.calls.newest().is_some_and(|arguments| heard.circles[2].cut(arguments)) {
                        return Ok(heard.in_circles());
                    }
                }
                Ok(Item::Usage(usage)) => heard.usage = Some(usage),
                Ok(Item::ReportedCost(cost)) if service::is_canonical_openrouter(&self.server) => {
                    heard.reported_cost = Some(cost);
                }
                Ok(Item::ReportedCost(_)) => {}
                Ok(Item::Finish(reason)) => heard.finish_reason = Some(reason),
                Ok(Item::Wait(asked)) => set_retry_after(Some(asked)),
                Ok(Item::NoEndMark) => {
                    // Some servers always end like this. A second answer would end the same way.
                    if !heard.is_whole() {
                        return Err((HarnessError::ModelCut(reply::NOT_COMPLETE.into()), heard.any));
                    }
                    MODEL_CALL_META.with(|cell| cell.borrow_mut().no_end_mark = true);
                }
                Ok(Item::Done) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(heard.finish()),
                Ok(Item::Err(err)) => {
                    let silent = is_timeout_error(&err) && !is_unreached(&err);
                    let err = if silent { silent_error(format!("the model server {}", silence.end()), heard.any) } else { err };
                    return Err((err, heard.any));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(watch) = &mut watch {
                        watch.waits();
                    }
                    if heard.finish_reason.is_some() && silence.lasts() >= timeout.min(LAST_COUNTS) {
                        return Ok(heard.finish());
                    }
                }
            }
            if let Err(end) = silence.check(on_thinking) {
                return Err((silent_error(format!("the model server {end}"), heard.any), heard.any));
            }
        }
    }
}

/// A name for the conversation of this request that says nothing about it. It hangs on the first
/// message of the person, so it stays when the conversation goes on, and on two numbers that this
/// process drew, so nobody can guess a message from it.
fn name_of(messages: &[Message]) -> String {
    use std::hash::{BuildHasher, RandomState};
    static DRAWN: std::sync::OnceLock<[RandomState; 2]> = std::sync::OnceLock::new();
    let first = messages.iter().find_map(|message| match message {
        Message::User { content, .. } => Some(content.as_str()),
        _ => None,
    });
    let [one, two] = DRAWN.get_or_init(|| [RandomState::new(), RandomState::new()]);
    format!("{:016x}{:016x}", one.hash_one(first), two.hash_one(first))
}

/// Texts and values always have a form in JSON, and memory takes every byte.
fn write_json(to: &mut Vec<u8>, value: &(impl serde::Serialize + ?Sized)) {
    let _ = serde_json::to_writer(to, value);
}

/// Nothing of a reply that did not begin was seen, so everybody may ask again.
fn silent_error(message: String, begun: bool) -> HarnessError {
    if begun { HarnessError::ModelCut(message) } else { HarnessError::ModelTransient { message } }
}

/// How long a finished reply may take to add its token counts.
const LAST_COUNTS: Duration = Duration::from_secs(5);

/// About how much of a request this message is, without its pictures.
fn message_bytes(message: &Message) -> usize {
    match message {
        Message::System { content } | Message::User { content, .. } | Message::Tool { content, .. } => content.len() + 100,
        Message::Assistant { content, tool_calls, .. } => {
            content.len() + tool_calls.iter().map(|call| call.arguments.len() + 200).sum::<usize>() + 100
        }
    }
}

/// The field that holds the answer limit in this request.
fn limit_field(body: &Value) -> Option<&'static str> {
    ["max_tokens", "max_completion_tokens"].into_iter().find(|field| body.get(*field).is_some())
}

/// The reply so far.
#[derive(Default)]
struct Heard {
    any: bool,
    content: String,
    reasoning: String,
    calls: Calls,
    finish_reason: Option<FinishReason>,
    usage: Option<Usage>,
    reported_cost: Option<f64>,
    /// For the text, the thinking and the calls.
    circles: [Circles; 3],
}

impl Heard {
    /// Whether what came so far can be a whole answer: a text, or calls with all their arguments.
    fn is_whole(&self) -> bool {
        self.calls.are_whole() && (!self.content.trim().is_empty() || !self.calls.is_empty())
    }

    /// The reply up to where it began to repeat itself. It is not complete, as at the answer limit.
    fn in_circles(mut self) -> (ModelReply, bool) {
        mark_in_circles();
        self.finish_reason = Some(FinishReason::Length);
        self.finish()
    }

    fn cancelled(self) -> ModelReply {
        ModelReply {
            content: self.content,
            reasoning: Some(self.reasoning).filter(|text| !text.is_empty()),
            tool_calls: Vec::new(),
            finish_reason: FinishReason::Cancelled,
            usage: self.usage,
            provider_data: None,
        }
    }

    /// The whole reply, and whether the stream ended before it said anything.
    fn finish(self) -> (ModelReply, bool) {
        let tool_calls = self.calls.finish(self.finish_reason == Some(FinishReason::Length));
        let ended_early = !self.any && self.finish_reason.is_none();
        let finish_reason = self.finish_reason.unwrap_or(if tool_calls.is_empty() {
            FinishReason::Stop
        } else {
            FinishReason::ToolCalls
        });
        note_reported_cost(self.reported_cost);
        let reply = ModelReply {
            content: self.content,
            reasoning: Some(self.reasoning).filter(|text| !text.is_empty()),
            tool_calls,
            finish_reason,
            usage: self.usage,
            provider_data: None,
        };
        (reply, ended_early)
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
        clear_reported_cost();
        if cancel.load(Ordering::Relaxed) {
            return Ok(Heard::default().cancelled());
        }

        let Some((mut place, mut told)) = self.place_for(messages, cancel) else {
            return Ok(Heard::default().cancelled());
        };
        let mut room = None;
        let turn_start = Instant::now();
        match self.ask(&mut room, &mut told, messages, tools, self.timeout, cancel, on_text, on_thinking) {
            Ok((reply, ended_early)) => {
                if ended_early {
                    mark_stream_ended_early();
                }
                if !reply.tool_calls.is_empty() {
                    place.comes_back();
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
                match self.ask(&mut room, &mut told, messages, tools, retry_timeout, cancel, on_text, on_thinking) {
                    Ok((reply, ended_early)) => {
                        if ended_early {
                            mark_stream_ended_early();
                        }
                        if !reply.tool_calls.is_empty() {
                            place.comes_back();
                        }
                        Ok(reply)
                    }
                    Err((retry_err, _)) => Err(retry_err),
                }
            }
        }
    }
}

/// Send one request. When a server refuses and hangs up at once, a Mac allows no change to that connection any
/// more, and `ureq` 2 stops its whole thread over it. Here it is an ordinary lost connection.
pub fn sent(send: impl FnOnce() -> Result<ureq::Response, ureq::Error>) -> Result<ureq::Response, ureq::Error> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(send)).unwrap_or_else(|_| {
        Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "The server closed the connection.").into())
    })
}

/// How the error begins when there was no connection. What follows may speak of a time limit too.
const UNREACHED: &str = "failed to reach model server";

pub(crate) fn is_unreached(err: &HarnessError) -> bool {
    matches!(err, HarnessError::ModelTransient { message } | HarnessError::Model(message) if message.starts_with(UNREACHED))
}

/// The error for a request to `url` that got no answer at all.
pub fn transport_error(err: &ureq::Transport, url: &str) -> HarnessError {
    let said = transport_text(err, url);
    let named = err.kind() != ureq::ErrorKind::Dns;
    let reached = named && err.kind() != ureq::ErrorKind::ConnectionFailed;
    if reached && is_timeout_transport(err) {
        return HarnessError::ModelTransient { message: format!("model request timed out: {said}") };
    }
    let message = format!("{UNREACHED}: {said}");
    // Without a network no name is known, and it can come back at any moment.
    if !named || is_transient_transport(err) {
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
    eva_router::openai_chat_completions_url(base_url)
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

/// Where the server of this chat address shows its places: beside `/v1`, as llama.cpp and Eva's own
/// relay have it.
fn build_slots_url(endpoint_url: &str) -> String {
    let base = endpoint_url.trim_end_matches("/chat/completions");
    format!("{}/slots", base.strip_suffix("/v1").unwrap_or(base))
}

fn is_loading_http_error(err: &HarnessError) -> bool {
    matches!(
        err,
        HarnessError::ModelHttp { status: 503, body }
            if body.to_ascii_lowercase().contains("loading")
    )
}

pub(crate) fn is_timeout_error(err: &HarnessError) -> bool {
    match err {
        HarnessError::ModelTransient { message } | HarnessError::Model(message) | HarnessError::ModelCut(message) => {
            let low = message.to_ascii_lowercase();
            low.contains("timed out") || low.contains("timeout")
        }
        _ => false,
    }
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
    fn a_request_is_written_like_one_value() {
        let call = crate::message::ToolCall { id: "1".into(), name: "read_file".into(), arguments: "{\"path\":\"a\"}".into(), provider_data: None };
        let messages = [
            Message::system("Be \"brief\".\n"),
            Message::user("Look at \u{1F600} and \\"),
            Message::assistant("", None, vec![call]),
            Message::tool_result("1", "read_file", "one\ttwo\u{1}", false),
        ];
        let tools = [ToolSpec { name: "read_file".into(), description: "Reads".into(), parameters_schema: json!({"type": "object"}) }];
        let config = OpenAiConfig::new("http://127.0.0.1:1/v1", "demo").with_max_tokens(900).with_reasoning_effort("low");
        let client = OpenAiClient::new(config);
        let (text, fields) = client.request_text(&messages, &tools, Some(500));
        let body: Value = serde_json::from_slice(&text).unwrap();
        assert_eq!(body.to_string().into_bytes(), text);
        assert_eq!(body["messages"].as_array().unwrap().len(), 4);
        assert_eq!(body["messages"][3]["content"], "one\ttwo\u{1}");
        assert_eq!(body["tools"][0]["function"]["name"], "read_file");
        // Only the small fields stay while the server works.
        assert_eq!(fields, json!({"model": "demo", "stream": true, "stream_options": {"include_usage": true}, "max_tokens": 500, "reasoning_effort": "low"}));
        let (empty, _) = client.request_text(&[], &[], None);
        assert_eq!(serde_json::from_slice::<Value>(&empty).unwrap()["messages"], json!([]));
    }

    #[test]
    fn a_signed_tool_call_returns_its_signature_to_google_only() {
        let message = Message::Assistant {
            content: Default::default(),
            reasoning: None,
            tool_calls: vec![crate::message::ToolCall {
                id: "a".into(),
                name: "read".into(),
                arguments: "{}".into(),
                provider_data: Some("demo-signature".into()),
            }],
            provider_data: None,
        };
        let sent = |base: &str, service: &str| {
            let client = OpenAiClient::new(OpenAiConfig::new(base, "demo").with_service(service));
            let (text, _) = client.request_text(std::slice::from_ref(&message), &[], None);
            let body: Value = serde_json::from_slice(&text).unwrap();
            (client.endpoint_url().to_string(), body["messages"][0]["tool_calls"][0].clone())
        };
        let relay = "http://127.0.0.1:1/v1";
        let (url, call) = sent(GEMINI_BASE, "");
        assert_eq!(url, format!("{GEMINI_BASE}/chat/completions"));
        assert_eq!(call["extra_content"]["google"]["thought_signature"], "demo-signature");
        let (url, call) = sent(relay, GEMINI_BASE);
        assert_eq!(url, format!("{relay}/chat/completions"));
        assert_eq!(call["extra_content"]["google"]["thought_signature"], "demo-signature");
        for service in ["", "https://api.groq.com/openai/v1"] {
            let (_, call) = sent(relay, service);
            assert!(call.get("extra_content").is_none(), "{service}");
        }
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

    #[test]
    fn opencode_requests_carry_a_stable_session_header_and_others_do_not() {
        use std::collections::BTreeMap;
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        fn is_session_id(value: &str) -> bool {
            value.len() == 32 && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        }

        let others = [
            "",
            "https://openrouter.ai/api/v1",
            "http://opencode.ai/inference/v1",
            "https://sub.opencode.ai/inference/v1",
            "https://opencode.ai.example.com/v1",
            "https://example.com/opencode.ai/v1",
        ];
        let expected_requests = 4 + others.len();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut recorded = Vec::with_capacity(expected_requests);
            for _ in 0..expected_requests {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut got = Vec::new();
                let mut part = [0u8; 4096];
                let headers = loop {
                    let read = stream.read(&mut part).unwrap();
                    assert!(read > 0, "expected a full HTTP request");
                    got.extend_from_slice(&part[..read]);
                    let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                    let head = String::from_utf8_lossy(&got[..end]);
                    let mut map = BTreeMap::new();
                    for line in head.lines().skip(1) {
                        if let Some((name, value)) = line.split_once(':') {
                            map.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
                        }
                    }
                    let length: usize = map.get("content-length").and_then(|n| n.parse().ok()).unwrap_or(0);
                    if got.len() >= end + 4 + length {
                        break map;
                    }
                };
                recorded.push(headers);
                let reply = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
                    data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n\
                    data: [DONE]\n\n";
                stream.write_all(reply.as_bytes()).unwrap();
            }
            recorded
        });

        let client_zen = OpenAiClient::new(OpenAiConfig::new(&url, "demo").with_service("https://opencode.ai/inference/v1"));
        assert_eq!(client_zen.complete(&[Message::user("First")], &[], &mut |_| {}).unwrap().content, "ok");
        assert_eq!(
            client_zen
                .complete(
                    &[Message::user("First"), Message::assistant("ok", None, Vec::new()), Message::user("Second")],
                    &[],
                    &mut |_| {},
                )
                .unwrap()
                .content,
            "ok"
        );
        // The next turn has a client of its own, and the conversation is the same.
        let next_turn = OpenAiClient::new(OpenAiConfig::new(&url, "demo").with_service("https://opencode.ai/inference/v1"));
        assert_eq!(next_turn.complete(&[Message::user("First")], &[], &mut |_| {}).unwrap().content, "ok");

        let client_go = OpenAiClient::new(OpenAiConfig::new(&url, "demo").with_service("https://opencode.ai/inference/go/v1"));
        assert_eq!(client_go.complete(&[Message::user("Another talk")], &[], &mut |_| {}).unwrap().content, "ok");

        for service in others {
            let client = OpenAiClient::new(OpenAiConfig::new(&url, "demo").with_service(service));
            assert_eq!(client.complete(&[Message::user("Hi")], &[], &mut |_| {}).unwrap().content, "ok", "{service}");
        }

        let recorded = server.join().unwrap();
        assert_eq!(recorded.len(), expected_requests);
        let zen_id = recorded[0].get(OPENCODE_SESSION_HEADER).expect("OpenCode Zen sends x-opencode-session");
        assert!(is_session_id(zen_id), "{zen_id}");
        assert_eq!(recorded[1].get(OPENCODE_SESSION_HEADER), Some(zen_id));
        assert_eq!(recorded[2].get(OPENCODE_SESSION_HEADER), Some(zen_id));
        assert!(recorded[0].get("user-agent").is_some_and(|ua| ua.starts_with("Eva/")));

        let go_id = recorded[3].get(OPENCODE_SESSION_HEADER).expect("OpenCode Go sends x-opencode-session");
        assert!(is_session_id(go_id), "{go_id}");
        assert_ne!(go_id, zen_id);

        for (service, headers) in others.iter().zip(&recorded[4..]) {
            assert!(!headers.contains_key(OPENCODE_SESSION_HEADER), "unexpected header for {service}");
        }
    }

    #[test]
    fn openai_config_and_client_default_to_600s_silence_and_keep_user_overrides() {
        let local_cfg = OpenAiConfig::new("http://127.0.0.1:8080/v1", "demo-model");
        assert_eq!(local_cfg.timeout, Duration::from_secs(600));
        let local_client = OpenAiClient::new(local_cfg);
        assert_eq!(local_client.timeout, Duration::from_secs(600));
        assert_eq!(local_client.first_word, Duration::from_secs(600));

        let compat_cfg = OpenAiConfig::new("https://models.example.com/v1", "demo-model");
        assert_eq!(compat_cfg.timeout, Duration::from_secs(600));
        let compat_client = OpenAiClient::new(compat_cfg);
        assert_eq!(compat_client.timeout, Duration::from_secs(600));
        assert_eq!(compat_client.first_word, Duration::from_secs(600));

        for custom in [Duration::from_secs(45), Duration::from_secs(900)] {
            let cfg = OpenAiConfig::new("http://127.0.0.1:8080/v1", "demo-model").with_timeout(custom);
            assert_eq!(cfg.timeout, custom);
            let client = OpenAiClient::new(cfg);
            assert_eq!(client.timeout, custom);
            assert_eq!(client.first_word, custom);
        }
    }


    #[test]
    fn openrouter_nitro_sends_exact_id_and_captures_reported_cost_only_for_canonical_endpoint() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let model_id = "demo/demo-v4.1-flash-1214:nitro";
        let sse_with_cost = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
            : OPENROUTER PROCESSING\n\n\
            data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\
            \"usage\":{\"prompt_tokens\":900,\"completion_tokens\":45,\"total_tokens\":945,\
            \"prompt_tokens_details\":{\"cached_tokens\":300},\"cost\":0.0042}}\n\n\
            data: [DONE]\n\n";
        let sse_without_cost = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
            : OPENROUTER PROCESSING\n\n\
            data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\
            \"usage\":{\"prompt_tokens\":120,\"completion_tokens\":30,\"total_tokens\":150}}\n\n\
            data: [DONE]\n\n";
        let responses = [
            sse_with_cost,
            sse_without_cost,
            sse_with_cost,
            sse_with_cost,
            sse_with_cost,
        ];

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut captured = Vec::with_capacity(responses.len());
            for reply in responses {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut got = Vec::new();
                let mut part = [0u8; 4096];
                let (head_end, length) = loop {
                    let read = stream.read(&mut part).unwrap();
                    assert!(read > 0);
                    got.extend_from_slice(&part[..read]);
                    let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                    let head = String::from_utf8_lossy(&got[..end]);
                    let length = head
                        .lines()
                        .skip(1)
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
                        })
                        .unwrap_or(0);
                    if got.len() >= end + 4 + length {
                        break (end, length);
                    }
                };
                let head = String::from_utf8_lossy(&got[..head_end]).into_owned();
                let body: Value = serde_json::from_slice(&got[head_end + 4..head_end + 4 + length]).unwrap();
                captured.push((head, body));
                stream.write_all(reply.as_bytes()).unwrap();
            }
            captured
        });

        let tool = ToolSpec {
            name: "read_file".into(),
            description: "Read a file".into(),
            parameters_schema: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        };

        // 1. Canonical OpenRouter :nitro with provider-reported cost.
        let canonical = OpenAiClient::new(
            OpenAiConfig::new(&url, model_id)
                .with_service("https://openrouter.ai/api/v1")
                .with_api_key("demo-key")
                .with_reasoning_effort("high"),
        );
        let reply = canonical.complete(&[Message::user("Hi")], std::slice::from_ref(&tool), &mut |_| {}).unwrap();
        assert_eq!(reply.content, "ok");
        assert_eq!(
            reply.usage,
            Some(Usage { prompt_tokens: 900, completion_tokens: 45, total_tokens: 945, cached_tokens: 300 })
        );
        assert!((reported_cost().unwrap() - 0.0042).abs() < 1e-12);
        assert_eq!(reported_cost(), None, "direct reported_cost read consumes once");

        // 2. Canonical OpenRouter :nitro without provider-reported cost.
        let reply2 = canonical.complete(&[Message::user("Hi again")], std::slice::from_ref(&tool), &mut |_| {}).unwrap();
        assert_eq!(
            reply2.usage,
            Some(Usage { prompt_tokens: 120, completion_tokens: 30, total_tokens: 150, cached_tokens: 0 })
        );
        assert_eq!(reported_cost(), None);

        // 3. Non-canonical / custom endpoints ignore usage.cost completely.
        for service in [
            "https://custom.example.com/v1",
            "http://openrouter.ai/api/v1",
            "https://openrouter.ai.example.com/api/v1",
        ] {
            let other = OpenAiClient::new(
                OpenAiConfig::new(&url, model_id)
                    .with_service(service)
                    .with_api_key("demo-key"),
            );
            let _ = other.complete(&[Message::user("Hi")], &[], &mut |_| {}).unwrap();
            assert_eq!(reported_cost(), None, "must ignore usage.cost for non-canonical {service}");
        }

        let captured = server.join().unwrap();
        let (head, body) = &captured[0];
        assert!(head.contains("POST /v1/chat/completions HTTP/1.1"), "{head}");
        assert!(head.to_ascii_lowercase().contains("authorization: bearer demo-key"), "{head}");
        assert_eq!(body["model"], model_id);
        assert_eq!(body["reasoning_effort"], "high");
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert_eq!(body["tools"][0]["function"]["name"], "read_file");
        assert!(body.get("provider").is_none(), "no free-model cap or extra provider flags for :nitro");
        assert!(body.get("usage").is_none(), "no additional usage flag in request body");
    }
}
