//! Streaming Vertex AI Gemini client implementing `eva_harness::Model`.

use std::borrow::Cow;
use std::error::Error as _;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use eva_harness::line::{transport_text, Listening, StreamAgent};
use eva_harness::model::{
    asked_wait, google_retry_delay, note_retry_after, note_sent_back, note_wait, wants_less_thinking,
    wants_max_output_tokens,
};
use eva_harness::{stream_agent, FinishReason, HarnessError, Message, Model, ModelReply, SentBack, Silence, Stage, ToolSpec};
use serde_json::Value;

use eva_router::ApiKey;

use crate::auth::{ApiKeyTokenSource, shared_gcloud, AccessToken, SignInKind, TokenError, TokenSource};
use crate::config::{ThinkingLevel, VertexConfig};
use crate::error::{read_error, scrub_secret, silent, timed_out, without_project, VertexError, THINKING_EXHAUSTED_MESSAGE};
use crate::protocol::{build_request_body, has_unreadable_call, is_broken_call, parse_json_response, parse_sse_stream, Sign, UNREADABLE_CALL};

/// Ask Google whether it takes `key` for the model of `config`. This sends one short question.
pub fn check_key(config: VertexConfig, key: &ApiKey) -> Result<(), VertexError> {
    VertexClient::new(config, Arc::new(ApiKeyTokenSource::new(key)?))?.check()
}

type NoticeCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// Streaming client for Google Vertex AI Gemini (`:streamGenerateContent?alt=sse`).
#[derive(Clone)]
pub struct VertexClient {
    config: VertexConfig,
    endpoint_url: String,
    token_source: Arc<dyn TokenSource>,
    agent: StreamAgent,
    cancel: Option<Arc<AtomicBool>>,
    on_notice: Option<NoticeCallback>,
    on_tool_piece: Option<Arc<dyn Fn() + Send + Sync>>,
    effort_noted: Arc<AtomicBool>,
    /// This model refuses to send its calls in pieces, or it broke one on the way.
    whole_calls: Arc<AtomicBool>,
}

const WAITING_FOR_SIGN_IN: &str = "Waiting for Google's sign-in";
const WAITING_FOR_GOOGLE: &str = "Waiting for Google";

/// What the thread that reads the reply tells the one that asked.
enum Update {
    /// Fetching a Google Cloud access token via `gcloud`.
    SignIn,
    /// The request goes out now. Before that the sign-in can take a while.
    Sent { whole_calls: bool },
    Text(String),
    Thinking(String),
    Sign(Sign),
    Wait(Duration),
    Done(Result<ModelReply, VertexError>),
}

struct ClearWait;

impl Drop for ClearWait {
    fn drop(&mut self) {
        note_wait(None);
    }
}

impl fmt::Debug for VertexClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VertexClient")
            .field("endpoint_url", &self.endpoint_url)
            .field("project", &self.config.project)
            .field("location", &self.config.location)
            .field("model", &self.config.model)
            .field("thinking_level", &self.config.thinking_level)
            .finish()
    }
}

impl VertexClient {
    /// Create a new client bound to a single validated Vertex AI endpoint URL.
    ///
    /// Redirects are disabled so the Bearer token is never forwarded to another host.
    pub fn new(
        config: VertexConfig,
        token_source: Arc<dyn TokenSource>,
    ) -> Result<Self, VertexError> {
        let endpoint_url = config.build_endpoint_url_for(token_source.kind())?;
        let agent = stream_agent(config.timeout);
        Ok(Self {
            config,
            endpoint_url,
            token_source,
            agent,
            cancel: None,
            on_notice: None,
            on_tool_piece: None,
            effort_noted: Arc::new(AtomicBool::new(false)),
            whole_calls: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Create a new client using the shared [`GcloudTokenSource`](crate::GcloudTokenSource).
    pub fn with_default_gcloud(config: VertexConfig) -> Result<Self, VertexError> {
        Self::new(config, shared_gcloud())
    }

    /// Cancel a turn even when the provider has yet to send a response.
    pub fn with_cancel(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = Some(cancel);
        self
    }

    /// Attach a callback invoked with plain-language notices (for example, when retrying
    /// after the model uses its whole output allowance thinking).
    pub fn with_on_notice(mut self, on_notice: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.on_notice = Some(Arc::new(on_notice));
        self
    }

    /// Called for every piece of a tool call. A long file is one call, and nothing else shows that
    /// the model still writes.
    pub fn with_on_tool_piece(mut self, on_tool_piece: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.on_tool_piece = Some(on_tool_piece);
        self
    }

    fn note(&self, text: &str) {
        if let Some(cb) = &self.on_notice {
            cb(text);
        }
    }

    /// Say once per client that the model ran at another level than the one asked for.
    fn note_effort(&self, asked: ThinkingLevel, used: &str) {
        let (Some(asked), Some(cb)) = (asked.as_api_str(), &self.on_notice) else { return };
        if asked == used || self.effort_noted.swap(true, Ordering::Relaxed) {
            return;
        }
        let asked = eva_router::effort_name(asked);
        cb(&if used.is_empty() {
            format!("This model refused the {asked} effort setting. Used its own default.")
        } else {
            format!("{asked} is not available for this model. Used {}.", eva_router::effort_name(used))
        });
    }

    /// The validated `:streamGenerateContent?alt=sse` endpoint URL this client posts to.
    pub fn endpoint_url(&self) -> &str {
        &self.endpoint_url
    }

    /// Ask the model for a word or two, to find out whether Google takes this sign-in for it.
    pub fn check(&self) -> Result<(), VertexError> {
        let mut config = self.config.clone().with_answer_budget_tokens(16).with_thinking_room_tokens(0);
        config.thinking_level = ThinkingLevel::Low;
        self.send_attempt(&config, &[Message::user("hi")], &[], self.cancel.as_deref(), &mut |_| {}, &mut |_| {}).map(drop)
    }

    /// Execute a streaming completion request, returning a typed [`VertexError`].
    pub fn complete_vertex(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, VertexError> {
        self.complete_vertex_stream(
            messages,
            tools,
            self.cancel.as_deref(),
            on_text,
            &mut |_| {},
        )
    }

    /// Execute a streaming completion request with live text and thinking callbacks and
    /// an optional cancellation flag.
    pub fn complete_vertex_stream(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        cancel: Option<&AtomicBool>,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, VertexError> {
        let active_cancel = cancel.or(self.cancel.as_deref());
        if is_cancelled(active_cancel) {
            return Err(VertexError::Cancelled);
        }

        let config = self.config_for_this_request();
        let reply = self
            .send_attempt(&config, messages, tools, active_cancel, on_text, on_thinking)
            // Some calls get lost only on their way in pieces.
            .inspect_err(|error| if is_broken_call(error) { self.whole_calls.store(true, Ordering::Relaxed) })?;

        if is_thinking_exhausted(&reply) {
            self.note(&format!("{THINKING_EXHAUSTED_MESSAGE}; trying once more at the lowest level."));
            let retry_reply = self.send_attempt(
                &self.config.with_less_thinking(),
                messages,
                tools,
                active_cancel,
                on_text,
                on_thinking,
            )?;

            if is_thinking_exhausted(&retry_reply) {
                return Err(VertexError::ThinkingExhausted);
            }
            if is_empty_reply(&retry_reply) {
                return Err(VertexError::EmptyReply);
            }
            return Ok(retry_reply);
        }

        // A filter that stops one reply often lets the next one through, and a second refusal is
        // no reason to ask a third time: the person hears it instead.
        if is_blocked(&reply) {
            self.note("Google's safety filter stopped the answer. Asking once more.");
            let retry_reply = self.send_attempt(&config, messages, tools, active_cancel, on_text, on_thinking)?;
            if is_blocked(&retry_reply) {
                return Err(VertexError::Blocked);
            }
            if is_empty_reply(&retry_reply) {
                return Err(VertexError::EmptyReply);
            }
            return Ok(retry_reply);
        }

        if has_unreadable_call(&reply) {
            self.whole_calls.store(true, Ordering::Relaxed);
            if !is_empty_reply(&reply) {
                return Err(VertexError::Cut(UNREADABLE_CALL.into()));
            }
        }

        if is_empty_reply(&reply) {
            self.note(if has_unreadable_call(&reply) {
                "Google could not read the tool call that the model wrote. Asking once more."
            } else {
                "The model returned nothing. Asking once more."
            });
            let retry_reply = self.send_attempt(
                &config,
                messages,
                tools,
                active_cancel,
                on_text,
                on_thinking,
            )?;
            if is_thinking_exhausted(&retry_reply) {
                return Err(VertexError::ThinkingExhausted);
            }
            if has_unreadable_call(&retry_reply) {
                return Err(VertexError::Cut(UNREADABLE_CALL.into()));
            }
            if is_empty_reply(&retry_reply) {
                return Err(VertexError::EmptyReply);
            }
            return Ok(retry_reply);
        }

        Ok(reply)
    }

    /// The reply after one that was nothing but thinking, or at a limit, shall think less.
    fn config_for_this_request(&self) -> Cow<'_, VertexConfig> {
        if let Some(cap) = wants_max_output_tokens() {
            let cap = self.config.max_output_tokens().min(cap);
            Cow::Owned(
                self.config
                    .clone()
                    .with_thinking_level(ThinkingLevel::Low)
                    .with_answer_budget_tokens(cap)
                    .with_thinking_room_tokens(0),
            )
        } else if wants_less_thinking() {
            Cow::Owned(self.config.clone().with_thinking_level(ThinkingLevel::Low))
        } else {
            Cow::Borrowed(&self.config)
        }
    }

    fn send_attempt(
        &self,
        cfg: &VertexConfig,
        messages: &[Message],
        tools: &[ToolSpec],
        cancel: Option<&AtomicBool>,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, VertexError> {
        if is_cancelled(cancel) {
            return Err(VertexError::Cancelled);
        }

        let mut cfg = cfg.clone();
        cfg.whole_calls |= self.whole_calls.load(Ordering::Relaxed);
        let body = build_request_body(&cfg, messages, tools, true);
        note_sent_back(SentBack { signatures: true, ..SentBack::default() });
        note_wait(None);
        let _clear_wait = ClearWait;
        // Reading can block for as long as the server is silent. So another thread reads, and this
        // one keeps the time and hears the stop button. Only this one passes the reply on.
        let limits = [cfg.silence(), (cfg.timeout, cfg.timeout)];
        let clock = |whole_calls| {
            let (first, between) = limits[usize::from(whole_calls)];
            Silence::new(first, between)
        };
        let mut silence = clock(false);
        let worker_cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&worker_cancel);
        // Dropped on every way out of here, which ends the request.
        let listening = Listening::default();
        let line = listening.line();
        let (tx, rx) = mpsc::sync_channel(16);
        let client = self.clone();
        std::thread::Builder::new()
            .name("vertex-stream".into())
            .spawn(move || {
                // Google names the project in its errors, and these are kept and passed on.
                let result = line
                    .during(|| client.send_body(&cfg, body, &flag, &tx))
                    .map_err(|err| reworded(err, |text| without_project(text, &cfg.project)));
                let _ = tx.send(Update::Done(result));
            })
            .map_err(|_| VertexError::Transport("could not start the Vertex stream".into()))?;

        loop {
            let update = rx.recv_timeout(Duration::from_millis(50));
            if is_cancelled(cancel) {
                worker_cancel.store(true, Ordering::Relaxed);
                return Err(VertexError::Cancelled);
            }
            match update {
                Ok(Update::SignIn) => {
                    note_wait(Some(WAITING_FOR_SIGN_IN));
                    on_thinking("");
                }
                Ok(Update::Sent { whole_calls }) => {
                    silence = clock(whole_calls);
                    note_wait(Some(WAITING_FOR_GOOGLE));
                    on_thinking("");
                }
                Ok(Update::Text(piece)) => {
                    silence.word(Stage::Writes);
                    on_text(&piece);
                }
                Ok(Update::Thinking(piece)) => {
                    silence.word(Stage::Thinks);
                    on_thinking(&piece);
                }
                Ok(Update::Sign(Sign::Alive)) => silence.sign(),
                Ok(Update::Sign(Sign::CallPiece)) => {
                    silence.word(Stage::Writes);
                    if let Some(tell) = &self.on_tool_piece {
                        tell();
                    }
                }
                Ok(Update::Wait(wait)) => note_retry_after(wait),
                Ok(Update::Done(Err(VertexError::Silent { begun, .. }))) => {
                    return Err(VertexError::Silent { what: silence.end(), begun });
                }
                Ok(Update::Done(result)) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(VertexError::Transport("the Vertex stream ended unexpectedly".into()));
                }
            }
            if let Err(what) = silence.check(on_thinking) {
                worker_cancel.store(true, Ordering::Relaxed);
                return Err(VertexError::Silent { what, begun: silence.has_begun() });
            }
        }
    }

    fn send_body(
        &self,
        cfg: &VertexConfig,
        mut body: Value,
        cancel: &AtomicBool,
        tell: &mpsc::SyncSender<Update>,
    ) -> Result<ModelReply, VertexError> {
        let cancel = Some(cancel);
        // Nobody listens any more after a stop, so what cannot be told needs no answer.
        let say = |update| drop(tell.send(update));
        if is_cancelled(cancel) {
            return Err(VertexError::Cancelled);
        }
        if self.token_source.kind() == SignInKind::Google && !self.token_source.has_cached_token() {
            say(Update::SignIn);
        }
        let mut sign_in = SignIn::new(self.token_source.as_ref(), self.on_notice.as_ref())?;
        if is_cancelled(cancel) {
            return Err(VertexError::Cancelled);
        }
        let levels = eva_router::gemini_effort_levels(&cfg.model);
        let mut level = cfg.thinking_level.clamp_for(&cfg.model).as_api_str().unwrap_or("");
        // For a model that refuses this level: the next weaker one, then its own default.
        let mut weaker = [eva_router::weaker_effort(levels, level), ""].into_iter().skip(usize::from(level.is_empty()));
        let mut refused = false;
        let attempt = loop {
            say(Update::Sent { whole_calls: self.whole_calls.load(Ordering::Relaxed) });
            let attempt = self.post(cfg, &mut sign_in, &body, cancel, &say)?;
            if is_cancelled(cancel) {
                return Err(VertexError::Cancelled);
            }
            let resp = match attempt {
                Err(ureq::Error::Status(400, resp)) => resp,
                other => break other,
            };
            let raw = resp.into_string().unwrap_or_default();
            if let Some(problem) = self.key_problem(400, &raw) {
                return Err(problem);
            }
            if is_pieces_rejection(&raw) && drop_pieces(&mut body) {
                self.whole_calls.store(true, Ordering::Relaxed);
            } else if let Some(next) = weaker.next().filter(|_| is_thinking_config_rejection(&raw)) {
                refused = true;
                level = next;
                set_thinking_level(&mut body, level);
            } else {
                return Err(VertexError::Http { status: 400, body: scrub_secret(&raw, sign_in.token.as_str()) });
            }
        };
        if attempt.is_ok() && (refused || !level.is_empty()) {
            self.note_effort(cfg.thinking_level, level);
        }
        let secret = sign_in.token.as_str();
        let resp = match attempt {
            Ok(resp) => resp,
            Err(ureq::Error::Status(401, _)) if self.token_source.kind() == SignInKind::Google => {
                self.token_source.invalidate();
                return Err(VertexError::AuthExpired);
            }
            Err(ureq::Error::Status(code, resp)) => {
                let asked = asked_wait(&resp);
                let raw = resp.into_string().unwrap_or_default();
                if let Some(problem) = self.key_problem(code, &raw) {
                    return Err(problem);
                }
                if let Some(wait) = asked.or_else(|| google_retry_delay(&raw)) {
                    say(Update::Wait(wait));
                }
                return Err(VertexError::Http {
                    status: code,
                    body: scrub_secret(&raw, secret),
                });
            }
            Err(ureq::Error::Transport(err)) => {
                let reached = !matches!(err.kind(), ureq::ErrorKind::ConnectionFailed | ureq::ErrorKind::Dns);
                if reached && io_timeout(&err) {
                    return Err(silent(false));
                }
                let msg = scrub_secret(&transport_text(&err, &self.endpoint_url), secret);
                return Err(match (is_transient_transport(&err), reached) {
                    (true, true) => VertexError::Dropped(msg),
                    (true, false) => VertexError::TransportTransient(msg),
                    (false, _) => VertexError::Transport(msg),
                });
            }
        };

        let status = resp.status();
        if (300..400).contains(&status) {
            return Err(VertexError::Transport(format!(
                "server returned redirect HTTP {status}; redirects are not followed"
            )));
        }

        let content_type = resp.content_type().to_ascii_lowercase();
        let on_text = &mut |text: &str| say(Update::Text(text.to_owned()));
        let on_thinking = &mut |text: &str| say(Update::Thinking(text.to_owned()));
        let result = if content_type.contains("application/json") {
            let raw = resp
                .into_string()
                .map_err(|e| reworded(read_error(&e, false), |text| scrub_secret(text, secret)))?;
            parse_json_response(&raw, on_text, on_thinking)
        } else {
            parse_sse_stream(resp.into_reader(), on_text, on_thinking, &mut |sign| say(Update::Sign(sign)), cancel)
        };

        result.map_err(|err| reworded(err, |text| scrub_secret(text, secret)))
    }

    /// What an answer of Google says about the API key, for a client that has one.
    fn key_problem(&self, status: u16, body: &str) -> Option<VertexError> {
        (self.token_source.kind() == SignInKind::ApiKey)
            .then(|| eva_router::google_key_problem(status, body))?
            .map(VertexError::Key)
    }

    /// Send `body` once. When Google says that the sign-in is not valid any more, renew it once
    /// for this whole request and send the same body again.
    #[allow(clippy::result_large_err)] // The outer error is ours; the inner one belongs to ureq.
    fn post(
        &self,
        cfg: &VertexConfig,
        sign_in: &mut SignIn<'_>,
        body: &Value,
        cancel: Option<&AtomicBool>,
        say: &impl Fn(Update),
    ) -> Result<Result<ureq::Response, ureq::Error>, VertexError> {
        let kind = self.token_source.kind();
        loop {
            let req = self.agent.post(&self.endpoint_url);
            let mut req = match kind {
                SignInKind::ApiKey => req.set(eva_router::GOOGLE_KEY_HEADER, sign_in.token.as_str()),
                _ => req.set("Authorization", &format!("Bearer {}", sign_in.token.as_str())),
            }
                .set("Content-Type", "application/json")
                .set("Accept", "text/event-stream");
            let project = cfg.project.trim();
            if !project.is_empty() && kind != SignInKind::ApiKey {
                req = req.set("x-goog-user-project", project);
            }
            let sent = eva_harness::sent(|| req.send_json(body));
            if kind != SignInKind::Google
                || sign_in.renewed
                || !matches!(sent, Err(ureq::Error::Status(401, _)))
            {
                return Ok(sent);
            }
            if is_cancelled(cancel) {
                return Err(VertexError::Cancelled);
            }
            say(Update::SignIn);
            sign_in.renew()?;
            say(Update::Sent { whole_calls: self.whole_calls.load(Ordering::Relaxed) });
        }
    }
}

/// The Google sign-in of one request. A token can end while a long turn runs, so one renewal is
/// allowed; when Google refuses the new token as well, the person has to sign in.
struct SignIn<'a> {
    source: &'a dyn TokenSource,
    on_notice: Option<&'a NoticeCallback>,
    token: AccessToken,
    renewed: bool,
}

impl<'a> SignIn<'a> {
    fn new(
        source: &'a dyn TokenSource,
        on_notice: Option<&'a NoticeCallback>,
    ) -> Result<Self, VertexError> {
        let token = fetch_token(source, on_notice)?;
        Ok(Self {
            source,
            on_notice,
            token,
            renewed: false,
        })
    }

    fn renew(&mut self) -> Result<(), VertexError> {
        self.renewed = true;
        self.source.invalidate();
        self.token = fetch_token(self.source, self.on_notice)?;
        Ok(())
    }
}

fn fetch_token(
    source: &dyn TokenSource,
    on_notice: Option<&NoticeCallback>,
) -> Result<AccessToken, TokenError> {
    match on_notice {
        Some(cb) => source.access_token_telling(&|text| cb(text)),
        None => source.access_token(),
    }
}

impl Model for VertexClient {
    fn complete(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.complete_vertex(messages, tools, on_text)
            .map_err(HarnessError::from)
    }

    fn complete_stream(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        match self.complete_vertex_stream(messages, tools, Some(cancel), on_text, on_thinking) {
            Ok(reply) => Ok(reply),
            Err(VertexError::Cancelled) => Ok(ModelReply {
                content: String::new(),
                reasoning: None,
                tool_calls: Vec::new(),
                finish_reason: FinishReason::Cancelled,
                usage: None,
                provider_data: None,
            }),
            Err(err) => Err(HarnessError::from(err)),
        }
    }
}

fn is_thinking_exhausted(reply: &ModelReply) -> bool {
    reply.finish_reason == FinishReason::Length
        && reply.content.trim().is_empty()
        && reply.tool_calls.is_empty()
}

fn is_empty_reply(reply: &ModelReply) -> bool {
    reply.finish_reason != FinishReason::Cancelled
        && reply.content.trim().is_empty()
        && reply.tool_calls.is_empty()
}

/// Google's safety filter stopped the reply and nothing came through. A reply that was stopped
/// after some words keeps them, and the person reads what there is.
fn is_blocked(reply: &ModelReply) -> bool {
    reply.finish_reason == FinishReason::ContentFilter && is_empty_reply(reply)
}

fn set_thinking_level(body: &mut Value, level: &str) {
    if !level.is_empty() {
        body["generationConfig"]["thinkingConfig"]["thinkingLevel"] = level.into();
    } else if let Some(generation) = body["generationConfig"].as_object_mut() {
        generation.remove("thinkingConfig");
    }
}

fn is_pieces_rejection(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("streamfunctioncallarguments") || lower.contains("stream_function_call_arguments")
}

/// Ask for whole calls instead. False when `body` did so already.
fn drop_pieces(body: &mut Value) -> bool {
    body.as_object_mut().is_some_and(|body| body.remove("toolConfig").is_some())
}

fn is_thinking_config_rejection(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("thinkingconfig")
        || lower.contains("thinkinglevel")
        || lower.contains("thinking_config")
        || lower.contains("thinking_level")
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

fn io_timeout(err: &ureq::Transport) -> bool {
    let mut source = err.source();
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            if timed_out(io) {
                return true;
            }
        }
        source = cause.source();
    }
    false
}

fn is_transient_transport(err: &ureq::Transport) -> bool {
    if err.kind() == ureq::ErrorKind::ConnectionFailed {
        return true;
    }
    let mut source = err.source();
    while let Some(s) = source {
        if let Some(io_err) = s.downcast_ref::<std::io::Error>() {
            if matches!(
                io_err.kind(),
                std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::UnexpectedEof
            ) {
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

/// The same error with other words in the texts that came from the server or the connection.
fn reworded(err: VertexError, words: impl Fn(&str) -> String) -> VertexError {
    match err {
        VertexError::Config(m) => VertexError::Config(words(&m)),
        VertexError::GcloudMissing => VertexError::GcloudMissing,
        VertexError::AuthExpired => VertexError::AuthExpired,
        key @ VertexError::Key(_) => key,
        VertexError::Token(t) => VertexError::Token(t),
        VertexError::Http { status, body } => VertexError::Http {
            status,
            body: words(&body),
        },
        VertexError::TransportTransient(m) => {
            VertexError::TransportTransient(words(&m))
        }
        VertexError::Transport(m) => VertexError::Transport(words(&m)),
        VertexError::Dropped(m) => VertexError::Dropped(words(&m)),
        silent @ VertexError::Silent { .. } => silent,
        VertexError::Cut(m) => VertexError::Cut(words(&m)),
        VertexError::Stream(m) => VertexError::Stream(words(&m)),
        VertexError::ThinkingExhausted => VertexError::ThinkingExhausted,
        VertexError::EmptyReply => VertexError::EmptyReply,
        VertexError::Blocked => VertexError::Blocked,
        VertexError::Cancelled => VertexError::Cancelled,
    }
}
