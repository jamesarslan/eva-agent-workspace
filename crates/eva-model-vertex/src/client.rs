//! Streaming Vertex AI Gemini client implementing `eva_harness::Model`.

use std::error::Error as _;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use eva_harness::{FinishReason, HarnessError, Message, Model, ModelReply, ToolSpec};
use serde_json::Value;

use crate::auth::{GcloudTokenSource, TokenSource};
use crate::config::{ThinkingLevel, VertexConfig};
use crate::error::{scrub_secret, VertexError, THINKING_EXHAUSTED_MESSAGE};
use crate::protocol::{build_request_body, parse_json_response, parse_sse_stream};

type NoticeCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// Streaming client for Google Vertex AI Gemini (`:streamGenerateContent?alt=sse`).
#[derive(Clone)]
pub struct VertexClient {
    config: VertexConfig,
    endpoint_url: String,
    token_source: Arc<dyn TokenSource>,
    agent: ureq::Agent,
    cancel: Option<Arc<AtomicBool>>,
    on_notice: Option<NoticeCallback>,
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
        let endpoint_url = config.build_endpoint_url()?;
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(config.timeout)
            .build();
        Ok(Self {
            config,
            endpoint_url,
            token_source,
            agent,
            cancel: None,
            on_notice: None,
        })
    }

    /// Create a new client using the default [`GcloudTokenSource`].
    pub fn with_default_gcloud(config: VertexConfig) -> Result<Self, VertexError> {
        Self::new(config, Arc::new(GcloudTokenSource::new()))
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

    /// The validated `:streamGenerateContent?alt=sse` endpoint URL this client posts to.
    pub fn endpoint_url(&self) -> &str {
        &self.endpoint_url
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

        let reply = self.send_attempt(
            &self.config,
            messages,
            tools,
            active_cancel,
            on_text,
            on_thinking,
        )?;

        if is_thinking_exhausted(&reply) {
            if let Some(cb) = &self.on_notice {
                cb(&format!(
                    "{THINKING_EXHAUSTED_MESSAGE}; trying once more at the lowest level with twice the room."
                ));
            }
            let mut retry_cfg = self.config.clone();
            retry_cfg.thinking_level = ThinkingLevel::Low;
            retry_cfg.thinking_room_tokens = self.config.thinking_room_tokens.saturating_mul(2);

            let retry_reply = self.send_attempt(
                &retry_cfg,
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

        if is_empty_reply(&reply) {
            let retry_reply = self.send_attempt(
                &self.config,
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

        Ok(reply)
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

        let body = build_request_body(cfg, messages, tools, true);
        let Some(cancel) = cancel else {
            return self.send_body(cfg, body, None, on_text, on_thinking);
        };
        // Reading HTTP headers and SSE lines can block until the full provider
        // timeout. As in the OpenAI client, isolate the blocking transport from
        // the turn. Only this caller can deliver deltas or accept tool calls.
        enum Update {
            Text(String),
            Thinking(String),
            Done(Result<ModelReply, VertexError>),
        }
        let worker_cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&worker_cancel);
        let (tx, rx) = mpsc::sync_channel(16);
        let client = self.clone();
        let config = cfg.clone();
        std::thread::Builder::new()
            .name("vertex-stream".into())
            .spawn(move || {
                let result = client.send_body(
                    &config,
                    body,
                    Some(&flag),
                    &mut |text| { let _ = tx.send(Update::Text(text.to_owned())); },
                    &mut |text| { let _ = tx.send(Update::Thinking(text.to_owned())); },
                );
                let _ = tx.send(Update::Done(result));
            })
            .map_err(|_| VertexError::Transport("could not start the Vertex stream".into()))?;

        while !cancel.load(Ordering::Relaxed) {
            let update = rx.recv_timeout(Duration::from_millis(50));
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            match update {
                Ok(Update::Text(piece)) => on_text(&piece),
                Ok(Update::Thinking(piece)) => on_thinking(&piece),
                Ok(Update::Done(result)) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(VertexError::Transport("the Vertex stream ended unexpectedly".into()));
                }
            }
        }
        worker_cancel.store(true, Ordering::Relaxed);
        Err(VertexError::Cancelled)
    }

    fn send_body(
        &self,
        cfg: &VertexConfig,
        mut body: Value,
        cancel: Option<&AtomicBool>,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, VertexError> {
        if is_cancelled(cancel) {
            return Err(VertexError::Cancelled);
        }
        let token = self.token_source.access_token()?;
        let secret = token.as_str();

        let send = |body: &Value| {
            let mut req = self
                .agent
                .post(&self.endpoint_url)
                .set("Authorization", &format!("Bearer {secret}"))
                .set("Content-Type", "application/json")
                .set("Accept", "text/event-stream");
            let project = cfg.project.trim();
            if !project.is_empty() {
                req = req.set("x-goog-user-project", project);
            }
            req.send_json(body.clone())
        };

        if is_cancelled(cancel) {
            return Err(VertexError::Cancelled);
        }
        let sent_at = std::time::Instant::now();
        let attempt = send(&body);
        if is_cancelled(cancel) {
            return Err(VertexError::Cancelled);
        }

        // If a model rejects `thinkingConfig` with HTTP 400, retry once without it.
        let attempt = match attempt {
            Err(ureq::Error::Status(400, resp)) if cfg.thinking_level.as_api_str().is_some() => {
                let raw = resp.into_string().unwrap_or_default();
                if is_thinking_config_rejection(&raw) {
                    if let Some(gen) = body["generationConfig"].as_object_mut() {
                        gen.remove("thinkingConfig");
                    }
                    if is_cancelled(cancel) {
                        return Err(VertexError::Cancelled);
                    }
                    send(&body)
                } else {
                    return Err(VertexError::Http {
                        status: 400,
                        body: scrub_secret(&raw, secret),
                    });
                }
            }
            other => other,
        };
        if is_cancelled(cancel) {
            return Err(VertexError::Cancelled);
        }
        let resp = match attempt {
            Ok(resp) => resp,
            Err(ureq::Error::Status(401, _)) => {
                self.token_source.invalidate();
                return Err(VertexError::AuthExpired);
            }
            Err(ureq::Error::Status(code, resp)) => {
                let raw = resp.into_string().unwrap_or_default();
                return Err(VertexError::Http {
                    status: code,
                    body: scrub_secret(&raw, secret),
                });
            }
            Err(ureq::Error::Transport(err)) => {
                // The platform may report a generic I/O error for a
                // deadline. Preserve that distinction without the URL,
                // response body, localized OS message or bearer token.
                if (!cfg.timeout.is_zero() && sent_at.elapsed() >= cfg.timeout)
                    || io_timeout(&err) {
                    return Err(VertexError::TransportTransient("the request timed out".into()));
                }
                let msg = scrub_secret(&err.to_string(), secret);
                if is_transient_transport(&err) {
                    return Err(VertexError::TransportTransient(msg));
                }
                return Err(VertexError::Transport(msg));
            }
        };

        let status = resp.status();
        if (300..400).contains(&status) {
            return Err(VertexError::Transport(format!(
                "server returned redirect HTTP {status}; redirects are not followed"
            )));
        }

        let content_type = resp.content_type().to_ascii_lowercase();
        let result = if content_type.contains("application/json") {
            let raw = resp
                .into_string()
                .map_err(|e| VertexError::Stream(scrub_secret(&e.to_string(), secret)))?;
            parse_json_response(&raw, on_text, on_thinking)
        } else {
            parse_sse_stream(resp.into_reader(), on_text, on_thinking, cancel)
        };

        result.map_err(|err| scrub_vertex_error(err, secret))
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
            if matches!(io.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) {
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

fn scrub_vertex_error(err: VertexError, secret: &str) -> VertexError {
    match err {
        VertexError::Config(m) => VertexError::Config(scrub_secret(&m, secret)),
        VertexError::GcloudMissing => VertexError::GcloudMissing,
        VertexError::AuthExpired => VertexError::AuthExpired,
        VertexError::Token(t) => VertexError::Token(t),
        VertexError::Http { status, body } => VertexError::Http {
            status,
            body: scrub_secret(&body, secret),
        },
        VertexError::TransportTransient(m) => {
            VertexError::TransportTransient(scrub_secret(&m, secret))
        }
        VertexError::Transport(m) => VertexError::Transport(scrub_secret(&m, secret)),
        VertexError::Stream(m) => VertexError::Stream(scrub_secret(&m, secret)),
        VertexError::ThinkingExhausted => VertexError::ThinkingExhausted,
        VertexError::EmptyReply => VertexError::EmptyReply,
        VertexError::Cancelled => VertexError::Cancelled,
    }
}
