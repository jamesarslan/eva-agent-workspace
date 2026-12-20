use serde::{Deserialize, Serialize};

/// Output budget for chat turns: room for the answer text itself.
pub const DEFAULT_MAX_OUTPUT_TOKENS: u32 = 2048;

/// Default thinking headroom added to Vertex `maxOutputTokens` on top of the answer budget.
pub const DEFAULT_THINKING_HEADROOM_TOKENS: u32 = 6144;

/// Default thinking level for Vertex lanes.
pub const DEFAULT_THINKING_LEVEL: &str = "low";

/// Default `anthropic-version` header sent to Messages API endpoints.
pub const DEFAULT_MESSAGES_ANTHROPIC_VERSION: &str = "2023-06-01";

/// Progress text when no configured model can be reached.
pub const OFFLINE_PROGRESS_TEXT: &str = "No model is reachable right now";

/// Progress text when a model is asked again because its thinking left no room for the answer.
pub const RETHINK_PROGRESS_TEXT: &str = "The model reached its response limit. Retrying with shorter thinking.";

/// Plain reply when no configured model can be reached.
pub fn offline_reply_text(dot_name: &str, adc_needs_reauth: bool) -> String {
    if adc_needs_reauth {
        format!(
            "{dot_name} could not reach any configured model right now. Your Google Vertex sign-in expired, and no backup model answered. Refresh your sign-in or start a local model and try again."
        )
    } else {
        format!(
            "{dot_name} could not reach any configured model right now. Check that your model server is running or your sign-in is active, then try again."
        )
    }
}

/// Turn-progress sink `(stage, human text, model id)`.
pub type Progress<'a> = &'a dyn Fn(&str, &str, Option<&str>);

/// No-op progress sink for callers that do not stream status events.
pub fn no_progress(_stage: &str, _text: &str, _model: Option<&str>) {}

/// What kind of work a model call is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelPurpose {
    /// Deep orchestration, architecture, synthesis.
    Reasoning,
    /// Fast triage, tool loops, drafts, watchers.
    FastTool,
    /// Telegraphic memory compression and gatekeeping.
    Compaction,
}

/// Limits applied to requests sent to a lane.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneLimits {
    pub timeout_secs: u64,
    /// Optional per-lane output token budget; when `None`, the request's `max_tokens` is used.
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    /// Extra output tokens added for thinking on top of the answer budget (Vertex).
    #[serde(default)]
    pub thinking_headroom_tokens: u32,
    /// Thinking level sent to Vertex (`"low"`, `"medium"`, `"high"`, or `""` for model default).
    #[serde(default)]
    pub thinking_level: String,
}

impl Default for LaneLimits {
    fn default() -> Self {
        Self {
            timeout_secs: 60,
            max_output_tokens: None,
            thinking_headroom_tokens: 0,
            thinking_level: String::new(),
        }
    }
}

/// Backend protocol for a lane.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaneKind {
    /// Google Vertex Gemini using the machine's `gcloud` ADC sign-in.
    Vertex {
        project_id: String,
        location: String,
        model: String,
        fast_model: String,
    },
    /// OpenAI-compatible HTTP chat completions server.
    OpenAi {
        base_url: String,
        model: String,
        #[serde(default)]
        api_key: String,
    },
    /// Command-line model tool run as a subprocess with prompt on stdin.
    Cli {
        bin: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        preset: String,
        #[serde(default)]
        probe_bin: String,
    },
}

impl LaneKind {
    /// Sensible default context window in tokens for this lane protocol.
    pub fn default_context_window(&self) -> u32 {
        match self {
            LaneKind::Vertex { .. } => ProviderKind::Vertex.default_context_window(),
            LaneKind::OpenAi { .. } => ProviderKind::OpenAi.default_context_window(),
            LaneKind::Cli { .. } => 128_000,
        }
    }
}

/// Hosted or local provider kind for a model connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderKind {
    /// OpenAI-compatible HTTP chat completions server.
    #[default]
    #[serde(rename = "openai", alias = "open_ai", alias = "openai-compatible")]
    OpenAi,
    /// Google Vertex Gemini.
    #[serde(rename = "vertex")]
    Vertex,
    /// Hosted service speaking the Messages API (`POST /v1/messages`).
    #[serde(rename = "messages", alias = "anthropic-messages", alias = "anthropic_messages")]
    Messages,
    /// Local or remote Ollama server.
    #[serde(rename = "ollama")]
    Ollama,
    /// OpenRouter hosted gateway.
    #[serde(rename = "openrouter", alias = "open_router")]
    OpenRouter,
}

impl ProviderKind {
    /// Sensible default context window in tokens for this provider kind.
    pub fn default_context_window(&self) -> u32 {
        match self {
            ProviderKind::Messages => 200_000,
            ProviderKind::Vertex => 1_000_000,
            ProviderKind::OpenAi | ProviderKind::OpenRouter => 128_000,
            ProviderKind::Ollama => 32_768,
        }
    }
}

fn default_enabled() -> bool {
    true
}

fn default_timeout_secs() -> u64 {
    60
}

/// Connection configuration for a hosted or local model lane with optional
/// per-connection context window override.
///
/// All optional fields use `#[serde(default)]` so existing configs parse identically.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostedLaneConfig {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub kind: ProviderKind,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    /// Optional per-connection context window size in tokens (e.g. `128000`, `200000`).
    #[serde(default)]
    pub context_window: Option<u32>,
    /// Optional per-lane output token budget.
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    /// Request timeout in seconds (`0` uses the default).
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    /// When true, callers treat answers from this lane as read-only / safe-degrade.
    #[serde(default)]
    pub read_only: bool,
}

impl Default for HostedLaneConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            enabled: true,
            kind: ProviderKind::OpenAi,
            base_url: String::new(),
            model: String::new(),
            api_key: String::new(),
            context_window: None,
            max_output_tokens: None,
            timeout_secs: default_timeout_secs(),
            read_only: false,
        }
    }
}

impl HostedLaneConfig {
    /// Effective context window in tokens: configured `context_window` (when > 0)
    /// or the provider kind's default.
    pub fn effective_context_window(&self) -> u32 {
        self.context_window
            .filter(|&w| w > 0)
            .unwrap_or_else(|| self.kind.default_context_window())
    }

    /// Effective answer token budget clamped to `effective_context_window()`.
    pub fn effective_max_tokens(&self, request_max_tokens: u32) -> u32 {
        let requested = self.max_output_tokens.unwrap_or(request_max_tokens);
        requested.min(self.effective_context_window())
    }

    /// Display label, falling back to `fallback` when `self.label` is blank.
    pub fn display_label<'a>(&'a self, fallback: &'a str) -> &'a str {
        let t = self.label.trim();
        if t.is_empty() { fallback } else { t }
    }
}

/// Token usage reported by a Messages API response.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagesUsage {
    #[serde(default)]
    pub input_tokens: u32,
    #[serde(default)]
    pub output_tokens: u32,
}

/// Parsed response from a Messages API (`POST /v1/messages`) call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessagesReply {
    pub model: String,
    pub content: String,
    pub usage: MessagesUsage,
    pub stop_reason: Option<String>,
}

/// One configurable model lane in the router's ordered failover chain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lane {
    /// Stable identifier reported in `RouterReply::tier_used` and `EndpointHealth::tier`.
    pub id: String,
    /// Human-readable label shown in progress events and health views.
    pub label: String,
    /// Whether this lane is active.
    pub enabled: bool,
    /// Backend protocol and connection details.
    pub kind: LaneKind,
    /// Purposes this lane serves. Empty means all purposes.
    #[serde(default)]
    pub purposes: Vec<ModelPurpose>,
    /// Timeout, output budget, and thinking limits.
    #[serde(default)]
    pub limits: LaneLimits,
    /// When true, callers should treat answers from this lane as read-only / safe-degrade.
    #[serde(default)]
    pub read_only: bool,
}

impl Lane {
    /// Whether this lane accepts a request with `purpose`.
    pub fn matches_purpose(&self, purpose: ModelPurpose) -> bool {
        self.purposes.is_empty() || self.purposes.contains(&purpose)
    }

    /// Display label, falling back to `fallback` when `self.label` is blank.
    pub fn display_label<'a>(&'a self, fallback: &'a str) -> &'a str {
        let t = self.label.trim();
        if t.is_empty() { fallback } else { t }
    }

    /// Effective answer token budget for this lane given a request budget.
    pub fn effective_max_tokens(&self, request_max_tokens: u32) -> u32 {
        self.limits.max_output_tokens.unwrap_or(request_max_tokens)
    }

    /// Effective context window in tokens for this lane.
    pub fn effective_context_window(&self) -> u32 {
        self.kind.default_context_window()
    }
}

/// Input to [`crate::Router::chat`].
#[derive(Clone, Copy, Debug)]
pub struct RouteRequest<'a> {
    pub dot_name: &'a str,
    pub purpose: ModelPurpose,
    pub system_prompt: &'a str,
    pub history: &'a [(String, String)],
    pub user_msg: &'a str,
    pub max_tokens: u32,
}

/// Result returned by [`crate::Router::chat`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouterReply {
    pub model_used: String,
    pub tier_used: String,
    pub lane_label: String,
    pub read_only: bool,
    pub content: String,
    pub adc_needs_reauth: bool,
}

/// Health probe result for one configured lane.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EndpointHealth {
    pub tier: String,
    pub label: String,
    pub base_url: String,
    pub model: String,
    pub enabled: bool,
    pub reachable: bool,
    pub needs_reauth: bool,
    pub detail: String,
    pub available_models: Vec<String>,
}
