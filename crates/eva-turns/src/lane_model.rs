//! Convert a configured router [`Lane`] into a boxed harness [`Model`].

use std::fmt;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use eva_harness::{HarnessError, Message, Model, ModelReply, OpenAiClient, ModelProgress, OpenAiConfig, Refusals, ServerNews, ToolSpec};
use eva_model_api::{ApiClient, ApiConfig, Memory, Service};
use eva_model_codex::{CodexConfig, CodexModel, SignIn};
use eva_model_vertex::{
    is_listed, shared_gcloud, ApiKeyTokenSource, ThinkingLevel, TokenSource, VertexClient, VertexConfig, VertexError, VideoLook,
    DEFAULT_LOCATION, DEFAULT_TIMEOUT_SECS,
};
pub use eva_model_vertex::gcloud_on_path;
pub use eva_router::normalize_tool_schema_for_openai;
use eva_router::{Lane, LaneKind, ModelPurpose, DEFAULT_MAX_OUTPUT_TOKENS};

use crate::facts::model_facts;
use crate::plan;

/// Options controlling how a [`Lane`] is turned into a harness [`Model`].
#[derive(Clone)]
pub struct LaneModelOptions {
    /// Token source for Vertex AI lanes (defaults to Google's `gcloud` CLI).
    pub token_source: Arc<dyn TokenSource>,
    /// Optional base URL override for Vertex AI lanes (used for loopback tests).
    pub vertex_base_url: Option<String>,
    /// Fallback answer token budget when a lane does not set `limits.max_output_tokens`.
    pub default_answer_budget: u32,
    /// Optional working context override bound to a single lane ID.
    pub context_window: Option<(String,usize)>,
    /// The lowest effort level the server lists, for requests that need little thinking.
    pub least_effort: Option<String>,
    /// What the server refused before in this turn.
    pub refusals: Refusals,
    /// The same for a model that Eva asks through the service's own interface.
    pub api_memory: Memory,
    /// Called with a plain sentence when a model answers in another way than the one asked for,
    /// such as at a lower effort level, or when its server says that it cannot use tools.
    pub on_notice: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    /// How a Google model looks at a video in the request.
    pub video: VideoLook,
    /// Called for every piece of a tool call that a model streams. A long file is one tool call,
    /// and no other event shows that the model still writes.
    pub on_tool_piece: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Told what a server on this computer or in the person's own network does before its first word.
    pub on_server: Option<Arc<dyn Fn(ServerNews) + Send + Sync>>,
    /// Told how far such a server is with a request, when it says so.
    pub on_progress: Option<Arc<dyn Fn(ModelProgress) + Send + Sync>>,
    /// Enabled API-key Vertex lanes (or saved key models) that may stand in for the exact same
    /// Google model when `gcloud` sign-in is missing or ran out.
    pub google_key_lanes: Vec<Lane>,
    /// Shared per-session flag so the Google API-key stand-in notice is shown at most once.
    pub google_key_noticed: Option<Arc<AtomicBool>>,
}

impl fmt::Debug for LaneModelOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaneModelOptions")
            .field("vertex_base_url", &self.vertex_base_url)
            .field("default_answer_budget", &self.default_answer_budget)
            .finish_non_exhaustive()
    }
}

impl Default for LaneModelOptions {
    fn default() -> Self {
        Self {
            token_source: shared_gcloud(),
            vertex_base_url: None,
            default_answer_budget: DEFAULT_MAX_OUTPUT_TOKENS,
            context_window: None,
            least_effort: None,
            refusals: Refusals::default(),
            api_memory: Memory::default(),
            on_notice: None,
            video: VideoLook::default(),
            on_tool_piece: None,
            on_server: None,
            on_progress: None,
            google_key_lanes: Vec::new(),
            google_key_noticed: None,
        }
    }
}

impl LaneModelOptions {
    /// Create default options using the machine's `gcloud` sign-in and default output budget.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inject a custom token source (for example, a fake token source in tests).
    pub fn with_token_source(mut self, token_source: Arc<dyn TokenSource>) -> Self {
        self.token_source = token_source;
        self
    }

    /// Override the Vertex AI base URL (HTTPS only, or HTTP on loopback for tests).
    pub fn with_vertex_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.vertex_base_url = Some(base_url.into());
        self
    }

    /// Set the fallback answer token budget used when a lane leaves `max_output_tokens` unset.
    pub fn with_default_answer_budget(mut self, tokens: u32) -> Self {
        self.default_answer_budget = tokens;
        self
    }
}

/// A harness [`Model`] built from a configured lane together with the resolved model ID.
pub struct BuiltLaneModel {
    pub model: Box<dyn Model>,
    pub model_id: String,
}

/// Errors produced when converting a [`Lane`] into a harness [`Model`].
#[derive(Debug)]
pub enum LaneModelError {
    /// Command-line lanes cannot run harness tool loops and must be skipped.
    UnsupportedCli { lane_id: String, label: String },
    /// The lane's configuration is missing required fields or has invalid settings.
    InvalidConfig { lane_id: String, message: String },
    /// The account behind the lane cannot be used now. The text is Eva's own, for the person.
    Account(String),
    /// Building the Vertex AI client failed (e.g. invalid project, model, or thinking level).
    Vertex(VertexError),
}

impl fmt::Display for LaneModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LaneModelError::UnsupportedCli { label, .. } => write!(
                f,
                "{label} is a command-line tool and cannot run harness tools."
            ),
            LaneModelError::InvalidConfig { lane_id, message } => {
                write!(f, "lane '{lane_id}' has invalid configuration: {message}")
            }
            LaneModelError::Account(message) => f.write_str(message),
            LaneModelError::Vertex(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for LaneModelError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LaneModelError::Vertex(err) => Some(err),
            _ => None,
        }
    }
}

/// The program and the account behind a lane that uses a ChatGPT sign-in.
pub fn codex_sign_in(lane: &Lane) -> Option<SignIn> {
    let LaneKind::Codex { bin, home, .. } = &lane.kind else { return None };
    let bin = Some(bin.trim()).filter(|bin| !bin.is_empty()).unwrap_or("codex");
    let home = Some(home.trim()).filter(|home| !home.is_empty()).map(Into::into);
    Some(SignIn { program: bin.into(), home })
}

/// Turn a Vertex, Codex or OpenAI-style [`Lane`] into a boxed harness [`Model`], carrying the lane's
/// timeout, answer budget, and (for Vertex) thinking room and thinking level.
///
/// Command-line lanes return [`LaneModelError::UnsupportedCli`] because they cannot run tools
/// through the harness.
pub fn lane_to_model(
    lane: &Lane,
    purpose: ModelPurpose,
    opts: &LaneModelOptions,
) -> Result<BuiltLaneModel, LaneModelError> {
    match &lane.kind {
        LaneKind::Vertex {
            project_id,
            location,
            model,
            fast_model,
            api_key,
            credentials_file,
        } => {
            let selected_model = match purpose {
                ModelPurpose::FastTool | ModelPurpose::Compaction => {
                    let fast = fast_model.trim();
                    if fast.is_empty() {
                        model.trim()
                    } else {
                        fast
                    }
                }
                ModelPurpose::Reasoning => model.trim(),
            };
            let loc = {
                let trimmed = location.trim();
                if trimmed.is_empty() {
                    DEFAULT_LOCATION
                } else {
                    trimmed
                }
            };
            let thinking_level = ThinkingLevel::parse(&lane.limits.thinking_level)
                .map_err(LaneModelError::Vertex)?;
            let mut cfg = VertexConfig::new(project_id.trim(), selected_model)
                .with_location(loc)
                .with_thinking_level(thinking_level)
                .with_thinking_room_tokens(lane.limits.thinking_headroom_tokens)
                .with_video_look(opts.video.clone());
            if lane.limits.timeout_secs > 0 {
                cfg = cfg.with_timeout(Duration::from_secs(lane.limits.timeout_secs));
            }
            // The lane's own limit counts. Without one a listed model may use all it can write.
            if lane.limits.max_output_tokens.is_some() || !is_listed(selected_model) {
                cfg = cfg.with_answer_budget_tokens(lane.effective_max_tokens(opts.default_answer_budget));
            }
            if let Some(ref base_url) = opts.vertex_base_url {
                cfg = cfg.with_base_url(base_url.clone());
            }

            // A lane with a key or service account never falls back to the ambient Google sign-in.
            let sign_in: Arc<dyn TokenSource> = match (api_key, credentials_file) {
                (Some(key), _) => Arc::new(ApiKeyTokenSource::new(key).map_err(LaneModelError::Vertex)?),
                (None, Some(path)) => eva_model_vertex::shared_gcloud_for_file(path),
                (None, None) => Arc::clone(&opts.token_source),
            };
            let mut client = VertexClient::new(cfg, sign_in)
                .map_err(LaneModelError::Vertex)?;
            if let Some(note) = opts.on_notice.clone() {
                client = client.with_on_notice(move |text| note(text));
            }
            if let Some(tell) = opts.on_tool_piece.clone() {
                client = client.with_on_tool_piece(tell);
            }
            Ok(BuiltLaneModel {
                model: Box::new(client),
                model_id: selected_model.to_string(),
            })
        }
        LaneKind::OpenAi {
            base_url,
            model,
            api_key,
            ..
        } => {
            let base = base_url.trim();
            if base.is_empty() {
                return Err(LaneModelError::InvalidConfig {
                    lane_id: lane.id.clone(),
                    message: "base_url must not be empty.".to_string(),
                });
            }
            let model_name = model.trim();
            if model_name.is_empty() {
                return Err(LaneModelError::InvalidConfig {
                    lane_id: lane.id.clone(),
                    message: "model must not be empty.".to_string(),
                });
            }

            if let Some(service) = Service::at(lane.kind.service_url()) {
                let model = Box::new(service_model(service, lane, base, model_name, api_key.trim(), opts));
                return Ok(BuiltLaneModel { model, model_id: model_name.to_string() });
            }

            let mut cfg = OpenAiConfig::new(base, model_name).with_service(lane.kind.service_url().trim());
            let key = api_key.trim();
            if !key.is_empty() {
                cfg = cfg.with_api_key(key);
            }
            if lane.limits.timeout_secs > 0 {
                cfg = cfg.with_timeout(Duration::from_secs(lane.limits.timeout_secs));
            }
            // Local servers count thinking against `max_tokens`, as Vertex does: the answer
            // budget plus the lane's room to think.
            let max_tokens = lane
                .effective_max_tokens(opts.default_answer_budget)
                .saturating_add(lane.limits.thinking_headroom_tokens);
            if max_tokens > 0 {
                cfg = cfg.with_max_tokens(max_tokens);
            }
            let effort = lane.effort();
            if !effort.is_empty() {
                cfg = cfg.with_reasoning_effort(effort);
            }
            cfg.least_effort = opts.least_effort.clone();
            cfg.refusals = opts.refusals.clone();

            let mut client = OpenAiClient::new(cfg);
            client.on_tool_piece = opts.on_tool_piece.clone();
            client.on_server = opts.on_server.clone();
            client.on_progress = opts.on_progress.clone();
            Ok(BuiltLaneModel {
                model: Box::new(NormalizedToolSchemaModel::new(client)),
                model_id: model_name.to_string(),
            })
        }
        LaneKind::Codex { model, .. } => {
            let sign_in = codex_sign_in(lane).unwrap_or_else(|| unreachable!("this is a Codex lane"));
            let effort = lane.limits.thinking_level.trim().to_string();
            let config = CodexConfig { sign_in, model: model.trim().to_string(), effort };
            Ok(BuiltLaneModel { model: Box::new(CodexModel::new(config)), model_id: model.trim().to_string() })
        }
        LaneKind::ChatGpt { model, .. } => {
            let model = model.trim();
            Ok(BuiltLaneModel { model: Box::new(plan_model(lane, model, opts)), model_id: model.to_string() })
        }
        LaneKind::Cli { .. } => Err(LaneModelError::UnsupportedCli {
            lane_id: lane.id.clone(),
            label: lane.display_label(&lane.id).to_string(),
        }),
    }
}

/// A model of Anthropic or OpenAI itself, with a key. Behind Eva's relay the address is that of the
/// relay, and the lane names the service.
fn service_model(
    service: Service, lane: &Lane, base: &str, model: &str, key: &str, opts: &LaneModelOptions,
) -> NormalizedToolSchemaModel<ApiClient> {
    let facts = model_facts(lane.kind.service_url(), model).unwrap_or_default();
    let most = facts.answer.map_or(u32::MAX, |most| most.try_into().unwrap_or(u32::MAX));
    let mut client = ApiClient::new(ApiConfig {
        service,
        base_url: base.to_string(),
        relayed: Service::at(base).is_none(),
        model: model.to_string(),
        api_key: key.to_string(),
        tokens: None,
        timeout: Duration::from_secs(if lane.limits.timeout_secs > 0 {
            lane.limits.timeout_secs
        } else {
            DEFAULT_TIMEOUT_SECS
        }),
        max_tokens: Some(opts.answer_tokens(lane) as u32).filter(|n| *n > 0).map(|n| n.min(most)),
        effort: lane.effort(),
        least_effort: opts.least_effort.clone(),
        adaptive: facts.adaptive,
        memory: opts.api_memory.clone(),
    });
    client.on_tool_piece = opts.on_tool_piece.clone();
    NormalizedToolSchemaModel::new(client)
}

/// A model of a ChatGPT plan, with Eva's own sign-in.
fn plan_model(lane: &Lane, model: &str, opts: &LaneModelOptions) -> NormalizedToolSchemaModel<ApiClient> {
    let sign_in = plan::SignIn::of(lane).unwrap_or_else(|| unreachable!("this is a lane of a ChatGPT plan"));
    let mut client = ApiClient::new(ApiConfig {
        service: Service::ChatGptPlan,
        base_url: sign_in.address(),
        relayed: false,
        model: model.to_string(),
        api_key: String::new(),
        tokens: Some(Arc::new(sign_in)),
        timeout: Duration::from_secs(lane.limits.timeout_secs.max(DEFAULT_TIMEOUT_SECS)),
        // OpenAI takes no limit from a plan.
        max_tokens: None,
        effort: lane.effort(),
        least_effort: opts.least_effort.clone(),
        adaptive: None,
        memory: opts.api_memory.clone(),
    });
    client.on_tool_piece = opts.on_tool_piece.clone();
    NormalizedToolSchemaModel::new(client)
}

/// Model adapter that normalizes boolean JSON subschemas (`true` -> `{}`, `false` -> `{"not": {}}`)
/// on every tool specification before forwarding to an OpenAI-compatible backend.
struct NormalizedToolSchemaModel<M> {
    inner: M,
}

impl<M> NormalizedToolSchemaModel<M> {
    fn new(inner: M) -> Self {
        Self { inner }
    }
}

fn normalize_tool_specs(tools: &[ToolSpec]) -> Vec<ToolSpec> {
    tools
        .iter()
        .map(|spec| {
            let mut cloned = spec.clone();
            normalize_tool_schema_for_openai(&mut cloned.parameters_schema);
            cloned
        })
        .collect()
}

impl<M: Model> Model for NormalizedToolSchemaModel<M> {
    fn complete(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        let normalized = normalize_tool_specs(tools);
        self.inner.complete(messages, &normalized, on_text)
    }

    fn complete_stream(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        let normalized = normalize_tool_specs(tools);
        self.inner
            .complete_stream(messages, &normalized, cancel, on_text, on_thinking)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_harness::FinishReason;
    use serde_json::json;
    use std::sync::Mutex;

    struct RecordingModel {
        seen_specs: Mutex<Vec<ToolSpec>>,
    }

    impl Model for RecordingModel {
        fn complete(
            &self,
            _messages: &[Message],
            tools: &[ToolSpec],
            _on_text: &mut dyn FnMut(&str),
        ) -> Result<ModelReply, HarnessError> {
            *self.seen_specs.lock().unwrap() = tools.to_vec();
            Ok(ModelReply {
                content: "ok".into(),
                reasoning: None,
                tool_calls: Vec::new(),
                finish_reason: FinishReason::Stop,
                usage: None,
                provider_data: None,
            })
        }
    }

    #[test]
    fn openai_model_adapter_normalizes_boolean_tool_schemas() {
        let rec = RecordingModel {
            seen_specs: Mutex::new(Vec::new()),
        };
        let wrapped = NormalizedToolSchemaModel::new(rec);
        let tools = vec![
            ToolSpec {
                name: "mcp_dynamic".into(),
                description: "Dynamic MCP tool".into(),
                parameters_schema: json!({
                    "type": "object",
                    "properties": {
                        "payload": true,
                        "arr": { "type": "array", "items": true },
                        "choice": { "anyOf": [true, false] }
                    },
                    "additionalProperties": true
                }),
            },
            ToolSpec {
                name: "normal_tool".into(),
                description: "Normal schema".into(),
                parameters_schema: json!({
                    "type": "object",
                    "properties": {
                        "flag": { "type": "boolean", "default": true, "nullable": true },
                        "path": { "type": "string" }
                    },
                    "required": ["path"]
                }),
            },
        ];

        let cancel = AtomicBool::new(false);
        wrapped
            .complete_stream(&[], &tools, &cancel, &mut |_| {}, &mut |_| {})
            .unwrap();

        let seen = wrapped.inner.seen_specs.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].parameters_schema["properties"]["payload"], json!({}));
        assert_eq!(
            seen[0].parameters_schema["properties"]["arr"]["items"],
            json!({})
        );
        assert_eq!(
            seen[0].parameters_schema["properties"]["choice"]["anyOf"],
            json!([{}, { "not": {} }])
        );
        assert_eq!(seen[0].parameters_schema["additionalProperties"], json!({}));
        // Normal schema stayed completely untouched
        assert_eq!(seen[1].parameters_schema, tools[1].parameters_schema);
    }

    struct StaticToken;
    impl TokenSource for StaticToken {
        fn access_token(&self) -> Result<eva_model_vertex::AccessToken, eva_model_vertex::TokenError> {
            Ok(eva_model_vertex::AccessToken::new("demo-token"))
        }
    }

    #[test]
    fn vertex_lane_preserves_user_timeout_override_below_default() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let mut buf = [0u8; 4096];
                let _ = std::io::Read::read(&mut stream, &mut buf);
                let _ = release_rx.recv_timeout(Duration::from_secs(4));
            }
        });

        let lane = Lane {
            id: "vertex-short".into(),
            label: "Vertex Short".into(),
            enabled: true,
            kind: LaneKind::Vertex {
                project_id: "demo-project".into(),
                location: "global".into(),
                model: "gemini-4-neon".into(),
                fast_model: String::new(),
                api_key: None,
                credentials_file: None,
            },
            purposes: Vec::new(),
            limits: eva_router::LaneLimits {
                timeout_secs: 1,
                ..Default::default()
            },
            read_only: false,
        };
        let opts = LaneModelOptions::new()
            .with_token_source(Arc::new(StaticToken))
            .with_vertex_base_url(base_url);
        let built = lane_to_model(&lane, ModelPurpose::Reasoning, &opts).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let res = built.model.complete_stream(
                &[Message::user("Wait")],
                &[],
                &cancel_worker,
                &mut |_| {},
                &mut |_| {},
            );
            let _ = done_tx.send(res);
        });

        let result = done_rx.recv_timeout(Duration::from_secs(2));
        if result.is_err() {
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let _ = release_tx.send(());
        let _ = worker.join();
        let _ = server.join();

        let err = result
            .expect("user-set timeout_secs = 1 on Vertex lane was overridden (did not time out within 2s)")
            .expect_err("silent Vertex server must time out");
        assert!(err.to_string().contains("timed out"), "{err}");
    }
}
